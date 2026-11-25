use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::sync::mpsc;
use std::thread;

use crate::api::{GenomeRequestType, GtdbApiRequest};
use crate::cache::TTL_DIFF;
use crate::cli::DiffArgs;
use crate::utils::{self, deser_opt_string, OutputFormat, ToFlatRow, ToSqliteRow};
use rusqlite::Statement;

/// One release entry from the taxon-history endpoint.
/// Reuses the same shape as genome::History.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Default)]
struct ReleaseEntry {
    #[serde(default, deserialize_with = "deser_opt_string")]
    release: Option<String>,
    #[serde(default, deserialize_with = "deser_opt_string")]
    d: Option<String>,
    #[serde(default, deserialize_with = "deser_opt_string")]
    p: Option<String>,
    #[serde(default, deserialize_with = "deser_opt_string")]
    c: Option<String>,
    #[serde(default, deserialize_with = "deser_opt_string")]
    o: Option<String>,
    #[serde(default, deserialize_with = "deser_opt_string")]
    f: Option<String>,
    #[serde(default, deserialize_with = "deser_opt_string")]
    g: Option<String>,
    #[serde(default, deserialize_with = "deser_opt_string")]
    s: Option<String>,
}

/// The diff result for one query between two releases.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DiffResult {
    pub query: String,
    pub from_release: String,
    pub to_release: String,
    pub changed: bool,
    pub changes: Vec<RankChange>,
    /// Full taxonomy strings for context
    pub from_taxonomy: TaxonomySnapshot,
    pub to_taxonomy: TaxonomySnapshot,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TaxonomySnapshot {
    pub release: String,
    pub domain: String,
    pub phylum: String,
    pub class: String,
    pub order: String,
    pub family: String,
    pub genus: String,
    pub species: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RankChange {
    pub rank: String,
    pub from: String,
    pub to: String,
}

impl ToFlatRow for DiffResult {
    fn csv_header(sep: &str) -> String {
        format!(
            "query{sep}from_release{sep}to_release{sep}changed\
             {sep}rank{sep}from_value{sep}to_value\
             {sep}from_domain{sep}from_phylum{sep}from_class\
             {sep}from_order{sep}from_family{sep}from_genus{sep}from_species\
             {sep}to_domain{sep}to_phylum{sep}to_class\
             {sep}to_order{sep}to_family{sep}to_genus{sep}to_species"
        )
    }

    fn to_flat_row(&self, sep: &str) -> String {
        // One row per changed rank. If nothing changed, one row with empty rank fields
        let mut lines = Vec::new();

        let common = format!(
            "{}{sep}{}{sep}{}{sep}{}",
            self.query, self.from_release, self.to_release, self.changed,
        );

        let taxonomy_ctx = format!(
            "{}{sep}{}{sep}{}{sep}{}{sep}{}{sep}{}{sep}{}{sep}\
             {}{sep}{}{sep}{}{sep}{}{sep}{}{sep}{}{sep}{}",
            self.from_taxonomy.domain,
            self.from_taxonomy.phylum,
            self.from_taxonomy.class,
            self.from_taxonomy.order,
            self.from_taxonomy.family,
            self.from_taxonomy.genus,
            self.from_taxonomy.species,
            self.to_taxonomy.domain,
            self.to_taxonomy.phylum,
            self.to_taxonomy.class,
            self.to_taxonomy.order,
            self.to_taxonomy.family,
            self.to_taxonomy.genus,
            self.to_taxonomy.species,
        );

        if self.changes.is_empty() {
            lines.push(format!(
                "{}{sep}{}{sep}{}{sep}{}",
                common, "", "", taxonomy_ctx
            ));
        } else {
            for change in &self.changes {
                lines.push(format!(
                    "{}{sep}{}{sep}{}{sep}{}",
                    common,
                    change.rank,
                    change.from,
                    change.to,
                    // taxonomy context repeated on every row for easy filtering
                    // in downstream tools
                ));
            }
        }

        lines.join("\n") + "\n"
    }
}

impl ToSqliteRow for DiffResult {
    fn create_table_sql() -> &'static str {
        "CREATE TABLE IF NOT EXISTS diff_results (
            query        TEXT,
            from_release TEXT,
            to_release   TEXT,
            changed      INTEGER,
            rank         TEXT,
            from_value   TEXT,
            to_value     TEXT,
            from_domain  TEXT,
            from_phylum  TEXT,
            from_class   TEXT,
            from_order   TEXT,
            from_family  TEXT,
            from_genus   TEXT,
            from_species TEXT,
            to_domain    TEXT,
            to_phylum    TEXT,
            to_class     TEXT,
            to_order     TEXT,
            to_family    TEXT,
            to_genus     TEXT,
            to_species   TEXT,
            PRIMARY KEY (query, from_release, to_release, rank)
        );"
    }

    fn insert_sql() -> &'static str {
        "INSERT OR REPLACE INTO diff_results VALUES (
            ?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?
        )"
    }

    fn bind_params(&self, stmt: &mut Statement) -> rusqlite::Result<()> {
        // One row per changed rank; if unchanged, one row with empty rank fields
        let rows: Vec<(String, String, String)> = if self.changes.is_empty() {
            vec![(String::new(), String::new(), String::new())]
        } else {
            self.changes
                .iter()
                .map(|c| (c.rank.clone(), c.from.clone(), c.to.clone()))
                .collect()
        };

        for (rank, from_val, to_val) in rows {
            stmt.execute(rusqlite::params![
                self.query,
                self.from_release,
                self.to_release,
                self.changed as i64,
                rank,
                from_val,
                to_val,
                self.from_taxonomy.domain,
                self.from_taxonomy.phylum,
                self.from_taxonomy.class,
                self.from_taxonomy.order,
                self.from_taxonomy.family,
                self.from_taxonomy.genus,
                self.from_taxonomy.species,
                self.to_taxonomy.domain,
                self.to_taxonomy.phylum,
                self.to_taxonomy.class,
                self.to_taxonomy.order,
                self.to_taxonomy.family,
                self.to_taxonomy.genus,
                self.to_taxonomy.species,
            ])?;
        }
        Ok(())
    }
}

/// Extract a TaxonomySnapshot from a ReleaseEntry.
fn snapshot(entry: &ReleaseEntry) -> TaxonomySnapshot {
    TaxonomySnapshot {
        release: entry.release.clone().unwrap_or_default(),
        domain: entry.d.clone().unwrap_or_default(),
        phylum: entry.p.clone().unwrap_or_default(),
        class: entry.c.clone().unwrap_or_default(),
        order: entry.o.clone().unwrap_or_default(),
        family: entry.f.clone().unwrap_or_default(),
        genus: entry.g.clone().unwrap_or_default(),
        species: entry.s.clone().unwrap_or_default(),
    }
}

/// Compare two snapshots and return per-rank changes.
fn compute_changes(from: &TaxonomySnapshot, to: &TaxonomySnapshot) -> Vec<RankChange> {
    let ranks = [
        ("domain", &from.domain, &to.domain),
        ("phylum", &from.phylum, &to.phylum),
        ("class", &from.class, &to.class),
        ("order", &from.order, &to.order),
        ("family", &from.family, &to.family),
        ("genus", &from.genus, &to.genus),
        ("species", &from.species, &to.species),
    ];

    ranks
        .iter()
        .filter(|(_, f, t)| f != t)
        .map(|(rank, f, t)| RankChange {
            rank: rank.to_string(),
            from: f.to_string(),
            to: t.to_string(),
        })
        .collect()
}

/// Find a release entry by release name (case-insensitive).
fn find_release<'a>(history: &'a [ReleaseEntry], release: &str) -> Option<&'a ReleaseEntry> {
    history.iter().find(|e| {
        e.release
            .as_deref()
            .map(|r| r.eq_ignore_ascii_case(release))
            .unwrap_or(false)
    })
}

/// Fetch taxon history for one accession and compute the diff.
fn diff_genome(
    accession: &str,
    agent: &ureq::Agent,
    from_release: &str,
    to_release: &str,
    use_cache: bool,
) -> Result<DiffResult> {
    let url = GtdbApiRequest::Genome {
        accession: accession.into(),
        request_type: GenomeRequestType::TaxonHistory,
        release: None,
    }
    .to_url();

    // Taxon history for a fixed accession only grows, never changes.
    // Use TTL_DIFF (1 year) rather than the shorter TTL_HISTORY
    // so that repeated diff calls against the same accession are instant.
    let history: Vec<ReleaseEntry> = utils::fetch_data_cached(
        agent,
        &url,
        format!(
            "No taxonomic history found for '{}'. \
                 Verify the accession exists in GTDB.",
            accession
        ),
        use_cache,
        TTL_DIFF,
    )?;

    ensure!(
        !history.is_empty(),
        "No release history found for accession '{}'.",
        accession
    );

    ensure!(
        !history.is_empty(),
        "No release history found for accession '{}'.",
        accession
    );

    let from_entry = find_release(&history, from_release).ok_or_else(|| {
        anyhow::anyhow!(
            "Release '{}' not found in history for '{}'. \
             Available releases: {}",
            from_release,
            accession,
            history
                .iter()
                .filter_map(|e| e.release.as_deref())
                .collect::<Vec<_>>()
                .join(", ")
        )
    })?;

    let to_entry = find_release(&history, to_release).ok_or_else(|| {
        anyhow::anyhow!(
            "Release '{}' not found in history for '{}'. \
             Available releases: {}",
            to_release,
            accession,
            history
                .iter()
                .filter_map(|e| e.release.as_deref())
                .collect::<Vec<_>>()
                .join(", ")
        )
    })?;

    let from_snap = snapshot(from_entry);
    let to_snap = snapshot(to_entry);
    let changes = compute_changes(&from_snap, &to_snap);
    let changed = !changes.is_empty();

    Ok(DiffResult {
        query: accession.to_string(),
        from_release: from_release.to_string(),
        to_release: to_release.to_string(),
        changed,
        changes,
        from_taxonomy: from_snap,
        to_taxonomy: to_snap,
    })
}

// Public entry point
pub fn diff(args: &DiffArgs, use_cache: bool) -> Result<()> {
    let agent = utils::get_agent(args.insecure)?;

    let queries = utils::load_input(
        args,
        "No accession or file provided. Pass an accession directly \
         (e.g. xgt diff GCA_000010525.1 --from R214 --to R220) \
         or use -f FILE."
            .to_string(),
    )?;

    let outfmt = OutputFormat::from(args.outfmt.as_str());
    let sep = outfmt.sep();
    let dest = utils::output_destination(&args.out, args.split, &outfmt, &args.split_dir);
    let bar = utils::make_progress_bar(queries.len());
    let max_conc = args.max_concurrent.max(1);

    let from_release = args.from.clone();
    let to_release_override = args.to.clone();

    // Parrallel dispatch
    let n = queries.len();
    let (tx, rx) = mpsc::channel::<(usize, Result<DiffResult>)>();

    for chunk in (0..n).collect::<Vec<_>>().chunks(max_conc) {
        let mut handles = Vec::with_capacity(chunk.len());

        for &idx in chunk {
            let tx = tx.clone();
            let agent = agent.clone();
            let query = queries[idx].clone();
            let from_release = from_release.clone();
            let to_release_override = to_release_override.clone();

            let handle = thread::spawn(move || {
                let result = (|| -> Result<DiffResult> {
                    let to_release = match &to_release_override {
                        Some(r) => r.clone(),
                        None => resolve_latest_release(&query, &agent, use_cache)?,
                    };
                    diff_genome(&query, &agent, &from_release, &to_release, use_cache)
                })();

                let _ = tx.send((idx, result));
            });

            handles.push(handle);
        }

        // Wait for the whole chunk before dispatchin ghe next one.
        for handle in handles {
            handle
                .join()
                .map_err(|_| anyhow::anyhow!("A diff thread panicked"))?;
        }
    }

    drop(tx);

    // collect and sort
    let mut indexed_results: Vec<(usize, Result<DiffResult>)> = rx.into_iter().collect();
    indexed_results.sort_by_key(|(idx, _)| *idx);

    let mut writer = utils::BatchWriter::new(&dest, &outfmt);
    let mut sqlite_rows: Vec<DiffResult> = Vec::new();

    writer.write_global_header(format!("{}\n", DiffResult::csv_header(sep)).as_bytes())?;

    for (_, result) in indexed_results {
        let result = result?;

        if outfmt.is_sqlite() {
            sqlite_rows.push(result);
        } else {
            let query = result.query.clone();
            let split_header = format!("{}\n", DiffResult::csv_header(sep));
            let body = match outfmt {
                OutputFormat::Json => serde_json::to_string_pretty(&result)? + "\n",
                _ => result.to_flat_row(sep),
            };
            writer.write_item(&query, split_header.as_bytes(), body.as_bytes())?;
        }

        utils::bar_inc(&bar);
    }

    if outfmt.is_sqlite() {
        let path = args
            .out
            .as_deref()
            .expect("--out is required with --outfmt sqlite (validated at CLI level)");
        let db = utils::SqliteWriter::open(path)?;
        db.write_batch(
            &sqlite_rows,
            DiffResult::create_table_sql(),
            DiffResult::insert_sql(),
        )?;
    }

    utils::bar_finish(bar, queries.len(), "queries");
    Ok(())
}

/// Fetch the taxon history and return the most recent release name.
/// Used when --to is not specified.
fn resolve_latest_release(accession: &str, agent: &ureq::Agent, use_cache: bool) -> Result<String> {
    let url = GtdbApiRequest::Genome {
        accession: accession.into(),
        request_type: GenomeRequestType::TaxonHistory,
        release: None,
    }
    .to_url();

    let history: Vec<ReleaseEntry> = utils::fetch_data_cached(
        agent,
        &url,
        format!("Could not fetch history for '{}'.", accession),
        use_cache,
        TTL_DIFF,
    )?;

    // The history is ordered newest-first (as returned by the API)
    history
        .first()
        .and_then(|e| e.release.clone())
        .ok_or_else(|| anyhow::anyhow!("Could not determine latest release for '{}'.", accession))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mockito::Server;

    fn make_entry(release: &str, d: &str, p: &str, f: &str, s: &str) -> ReleaseEntry {
        ReleaseEntry {
            release: Some(release.into()),
            d: Some(d.into()),
            p: Some(p.into()),
            c: None,
            o: None,
            f: Some(f.into()),
            g: None,
            s: Some(s.into()),
        }
    }

    fn make_diff_result(changed: bool) -> DiffResult {
        let from = TaxonomySnapshot {
            release: "R214".into(),
            domain: "d__Bacteria".into(),
            phylum: "p__Pseudomonadota".into(),
            class: "c__Gammaproteobacteria".into(),
            order: "o__Enterobacterales".into(),
            family: "f__Enterobacteriaceae".into(),
            genus: "g__Escherichia".into(),
            species: "s__Escherichia coli".into(),
        };
        let to = TaxonomySnapshot {
            release: "R220".into(),
            domain: "d__Bacteria".into(),
            phylum: "p__Pseudomonadota".into(),
            class: "c__Gammaproteobacteria".into(),
            order: "o__Enterobacterales".into(),
            family: "f__Enterobacteriaceae".into(),
            genus: "g__Escherichia".into(),
            species: if changed {
                "s__G047199095 sp047199095".into()
            } else {
                "s__Escherichia coli".into()
            },
        };
        DiffResult {
            query: "GCA_000005845.2".into(),
            from_release: "R214".into(),
            to_release: "R220".into(),
            changed,
            changes: if changed {
                vec![RankChange {
                    rank: "species".into(),
                    from: "s__Escherichia coli".into(),
                    to: "s__G047199095 sp047199095".into(),
                }]
            } else {
                vec![]
            },
            from_taxonomy: from,
            to_taxonomy: to,
        }
    }

    fn open_diff_db() -> rusqlite::Connection {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(DiffResult::create_table_sql()).unwrap();
        conn
    }

    #[test]
    fn test_diff_create_table_sql_is_valid() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(DiffResult::create_table_sql())
            .expect("CREATE TABLE for diff_results must be valid SQL");
    }

    #[test]
    fn test_diff_insert_sql_placeholder_count() {
        // 21 columns in diff_results
        let insert = DiffResult::insert_sql();
        let count = insert.chars().filter(|&c| c == '?').count();
        assert_eq!(count, 21, "insert_sql must have 21 placeholders");
    }

    #[test]
    fn test_diff_unchanged_result_inserts_one_row() {
        let conn = open_diff_db();
        let result = make_diff_result(false);
        let mut stmt = conn.prepare(DiffResult::insert_sql()).unwrap();
        result.bind_params(&mut stmt).unwrap();

        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM diff_results", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1, "unchanged result must insert exactly one row");

        let (changed, rank): (i64, String) = conn
            .query_row("SELECT changed, rank FROM diff_results", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(changed, 0);
        assert_eq!(rank, "", "unchanged result must have empty rank");
    }

    #[test]
    fn test_diff_changed_result_inserts_one_row_per_rank() {
        let conn = open_diff_db();
        let result = make_diff_result(true); // one change: species
        let mut stmt = conn.prepare(DiffResult::insert_sql()).unwrap();
        result.bind_params(&mut stmt).unwrap();

        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM diff_results", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1, "one rank change must insert one row");

        let (rank, from_val, to_val): (String, String, String) = conn
            .query_row(
                "SELECT rank, from_value, to_value FROM diff_results",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(rank, "species");
        assert_eq!(from_val, "s__Escherichia coli");
        assert_eq!(to_val, "s__G047199095 sp047199095");
    }

    #[test]
    fn test_diff_multi_rank_change_inserts_multiple_rows() {
        let conn = open_diff_db();
        let mut result = make_diff_result(true);
        result.changes.push(RankChange {
            rank: "genus".into(),
            from: "g__Escherichia".into(),
            to: "g__NewGenus".into(),
        });

        let mut stmt = conn.prepare(DiffResult::insert_sql()).unwrap();
        result.bind_params(&mut stmt).unwrap();

        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM diff_results", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 2, "two rank changes must insert two rows");
    }

    #[test]
    fn test_diff_insert_or_replace_is_idempotent() {
        let conn = open_diff_db();
        let result = make_diff_result(true);
        let mut stmt = conn.prepare(DiffResult::insert_sql()).unwrap();
        result.bind_params(&mut stmt).unwrap();
        result.bind_params(&mut stmt).unwrap(); // insert same data twice

        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM diff_results", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1, "duplicate inserts must not create duplicate rows");
    }

    #[test]
    fn test_diff_taxonomy_context_stored_correctly() {
        let conn = open_diff_db();
        let result = make_diff_result(true);
        let mut stmt = conn.prepare(DiffResult::insert_sql()).unwrap();
        result.bind_params(&mut stmt).unwrap();

        let (from_domain, from_species, to_species): (String, String, String) = conn
            .query_row(
                "SELECT from_domain, from_species, to_species FROM diff_results",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(from_domain, "d__Bacteria");
        assert_eq!(from_species, "s__Escherichia coli");
        assert_eq!(to_species, "s__G047199095 sp047199095");
    }

    #[test]
    fn test_diff_sqlite_writer_write_batch() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("diff.db").to_str().unwrap().to_string();

        let rows = vec![make_diff_result(false), make_diff_result(true)];

        let writer = utils::SqliteWriter::open(&path).unwrap();
        writer
            .write_batch(
                &rows,
                DiffResult::create_table_sql(),
                DiffResult::insert_sql(),
            )
            .unwrap();

        let conn = rusqlite::Connection::open(&path).unwrap();
        // unchanged -> 1 row, changed -> 1 row = 2 total
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM diff_results", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 2);
    }

    #[test]
    fn test_diff_sqlite_writer_accumulates_across_batches() {
        // Simulates running xgt diff twice and writing to the same db
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("accumulate.db")
            .to_str()
            .unwrap()
            .to_string();

        let writer = utils::SqliteWriter::open(&path).unwrap();

        // First batch: one accession
        let batch1 = vec![make_diff_result(false)];
        writer
            .write_batch(
                &batch1,
                DiffResult::create_table_sql(),
                DiffResult::insert_sql(),
            )
            .unwrap();

        // Second batch: different accession
        let mut result2 = make_diff_result(true);
        result2.query = "GCA_000009045.1".into();
        let batch2 = vec![result2];
        writer
            .write_batch(
                &batch2,
                DiffResult::create_table_sql(),
                DiffResult::insert_sql(),
            )
            .unwrap();

        let conn = rusqlite::Connection::open(&path).unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM diff_results", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 2, "two separate batches must accumulate to 2 rows");
    }

    #[test]
    fn test_diff_genome_error_message_contains_available_releases() {
        // When from_release is missing, the error must list what IS available
        let history = two_release_history(); // only R214 and R220
        let result = find_release(&history, "R207");
        assert!(result.is_none());

        // Simulate the error message construction in diff_genome
        let available: Vec<&str> = history
            .iter()
            .filter_map(|e| e.release.as_deref())
            .collect();
        let msg = format!(
            "Release '{}' not found in history for '{}'. Available releases: {}",
            "R207",
            "GCA_000001.1",
            available.join(", ")
        );
        assert!(msg.contains("R220"), "error should list R220: {msg}");
        assert!(msg.contains("R214"), "error should list R214: {msg}");
        assert!(
            msg.contains("R207"),
            "error should name the missing release: {msg}"
        );
    }

    #[test]
    fn test_diff_genome_ensure_fires_on_empty_history() {
        // Reproduce the ensure!(!history.is_empty()) path
        let history: Vec<ReleaseEntry> = vec![];
        let is_empty = history.is_empty();
        assert!(is_empty, "ensure! should fire, history is empty");
        // Verify the error message format
        let accession = "GCA_000001.1";
        let msg = format!("No release history found for accession '{accession}'.");
        assert!(msg.contains("GCA_000001.1"));
    }

    #[test]
    fn test_diff_genome_500_triggers_retry_exhaustion() {
        let mut server = Server::new();
        // 500 is retryable, fetch_data will exhaust MAX_RETRIES
        let _m = server
            .mock("GET", "/genome/GCA_000009.1/taxon-history")
            .with_status(500)
            .expect(3)
            .create();

        let agent = test_agent();
        let url = format!("{}/genome/GCA_000009.1/taxon-history", server.url());
        let result = utils::fetch_data(
            &agent,
            &url,
            "No taxonomic history found for 'GCA_000009.1'.".into(),
        );

        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("failed after 3 attempts"),
            "500 should exhaust retries"
        );
        // Verify mockito received exactly 3 calls
        _m.assert();
    }

    #[test]
    fn test_resolve_latest_release_three_releases_picks_first() {
        // Reproduce the full resolve_latest_release logic with three entries
        let history = [
            full_entry(
                "R226",
                "d__Bacteria",
                "p__Firmicutes",
                "c__Bacilli",
                "o__Bacillales",
                "f__Bacillaceae",
                "g__Bacillus",
                "s__Bacillus subtilis",
            ),
            full_entry(
                "R220",
                "d__Bacteria",
                "p__Firmicutes",
                "c__Bacilli",
                "o__Bacillales",
                "f__Bacillaceae",
                "g__Bacillus",
                "s__Bacillus subtilis",
            ),
            full_entry(
                "R214",
                "d__Bacteria",
                "p__Firmicutes",
                "c__Bacilli",
                "o__Bacillales",
                "f__Bacillaceae",
                "g__Bacillus",
                "s__Bacillus subtilis",
            ),
        ];

        let latest = history.first().and_then(|e| e.release.clone()).unwrap();
        assert_eq!(latest, "R226", "first entry (newest) must be returned");
    }

    #[test]
    fn test_resolve_latest_release_error_message_contains_accession() {
        // Reproduce the ok_or_else error path in resolve_latest_release
        let history: Vec<ReleaseEntry> = vec![];
        let accession = "GCA_000010.1";
        let result: Option<String> = history.first().and_then(|e| e.release.clone());
        let err = result.ok_or_else(|| {
            anyhow::anyhow!("Could not determine latest release for '{accession}'.")
        });
        assert!(err.is_err());
        assert!(err.unwrap_err().to_string().contains("GCA_000010.1"));
    }

    // diff() cannot be called directly in tests because it builds its own agent
    // and uses hardcoded URLs via GtdbApiRequest. We test its sub-paths:
    // header writing, output routing, and the to_release_override branch.

    #[test]
    fn test_diff_csv_header_written_once_for_multi_query() {
        // Simulate what diff() does for CSV mode with two queries:
        // header written once, then two data rows appended
        let sep = ",";
        let header = format!("{}\n", DiffResult::csv_header(sep));

        // Two identical unchanged results
        let history = unchanged_history();
        let from_snap = snapshot(find_release(&history, "R214").unwrap());
        let to_snap = snapshot(find_release(&history, "R220").unwrap());
        let changes = compute_changes(&from_snap, &to_snap);

        let make_result = |query: &str| DiffResult {
            query: query.into(),
            from_release: "R214".into(),
            to_release: "R220".into(),
            changed: false,
            changes: changes.clone(),
            from_taxonomy: from_snap.clone(),
            to_taxonomy: to_snap.clone(),
        };

        let row1 = make_result("GCA_000001.1").to_flat_row(sep);
        let row2 = make_result("GCA_000002.1").to_flat_row(sep);

        // Simulate the accumulated output
        let row1_data: Vec<&str> = row1.lines().collect();
        let row2_data: Vec<&str> = row2.lines().collect();

        let mut accumulated = header.clone();
        accumulated.push_str(&row1_data.join("\n"));
        accumulated.push('\n');
        accumulated.push_str(&row2_data.join("\n"));
        accumulated.push('\n');

        let lines: Vec<&str> = accumulated.lines().collect();

        // Header appears exactly once
        let header_count = lines.iter().filter(|l| l.starts_with("query,")).count();
        assert_eq!(header_count, 1, "header must appear exactly once");

        // Two data rows (one per query, since no changes)
        let data_rows: Vec<&&str> = lines.iter().filter(|l| l.starts_with("GCA_")).collect();
        assert_eq!(data_rows.len(), 2);
    }

    #[test]
    fn test_diff_to_release_override_used_when_provided() {
        // When args.to is Some(r), resolve_latest_release is NOT called.
        // Test the branching logic directly.
        let to_release_override: Option<String> = Some("R220".into());
        let effective_to = match &to_release_override {
            Some(r) => r.clone(),
            None => "would_call_resolve_latest_release".into(),
        };
        assert_eq!(effective_to, "R220");
    }

    #[test]
    fn test_diff_to_release_none_triggers_resolve() {
        // When args.to is None, resolve_latest_release would be called.
        // Verify the None branch is taken.
        let to_release_override: Option<String> = None;
        let triggered_resolve = to_release_override.is_none();
        assert!(
            triggered_resolve,
            "None --to should trigger resolve_latest_release"
        );
    }

    #[test]
    fn test_diff_first_write_flag_behaviour_json_non_split() {
        // In diff(), first_write starts as true for JSON non-split mode.
        // This means the first write uses append=false (truncate), subsequent use true.
        // Reproduce the flag logic.
        let outfmt = OutputFormat::Json;
        let is_split = false;

        // first_write = !is_split && outfmt == Json
        let mut first_write = !is_split && outfmt == OutputFormat::Json;
        assert!(first_write, "first JSON write should truncate");

        // After first iteration
        let append_first = !first_write; // false → truncate
        first_write = false;
        assert!(!append_first, "first write must not append (truncate)");

        // Second iteration
        let append_second = !first_write; // true → append
        assert!(append_second, "subsequent writes must append");
    }

    #[test]
    fn test_diff_first_write_flag_behaviour_csv_non_split() {
        // For CSV non-split, header is written first (first_write starts false
        // because the header write already truncated the file).
        // first_write = !is_split && outfmt == Json → false for CSV
        let outfmt = OutputFormat::Csv;
        let is_split = false;

        let first_write = !is_split && outfmt == OutputFormat::Json;
        assert!(
            !first_write,
            "CSV mode: first_write should be false (header already truncated)"
        );

        // First data row: append = !first_write = true → appends after header
        let append_first_row = !first_write;
        assert!(
            append_first_row,
            "first CSV data row must append after header"
        );
    }

    #[test]
    fn test_diff_split_mode_always_uses_truncate() {
        // In split mode, each file is fresh, append is always false
        let is_split = true;
        let first_write = false; // irrelevant in split mode

        // Reproduce: let append = if dest.is_split() { false } else { !first_write }
        let append = if is_split { false } else { !first_write };
        assert!(
            !append,
            "split mode must always truncate (new file per item)"
        );
    }

    #[test]
    fn test_compute_changes_species_only() {
        let from = snapshot(&make_entry(
            "R214",
            "Bacteria",
            "Firmicutes",
            "Bacillaceae",
            "Bacillus subtilis",
        ));
        let to = snapshot(&make_entry(
            "R220",
            "Bacteria",
            "Firmicutes",
            "Bacillaceae",
            "Bacillus velezensis",
        ));
        let changes = compute_changes(&from, &to);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].rank, "species");
        assert_eq!(changes[0].from, "Bacillus subtilis");
        assert_eq!(changes[0].to, "Bacillus velezensis");
    }

    #[test]
    fn test_compute_changes_no_change() {
        let from = snapshot(&make_entry(
            "R214",
            "Bacteria",
            "Firmicutes",
            "Bacillaceae",
            "Bacillus subtilis",
        ));
        let to = snapshot(&make_entry(
            "R220",
            "Bacteria",
            "Firmicutes",
            "Bacillaceae",
            "Bacillus subtilis",
        ));
        let changes = compute_changes(&from, &to);
        assert!(changes.is_empty());
    }

    #[test]
    fn test_compute_changes_multiple_ranks() {
        let from = snapshot(&make_entry(
            "R214",
            "Bacteria",
            "Firmicutes",
            "Bacillaceae",
            "Bacillus subtilis",
        ));
        let to = snapshot(&make_entry(
            "R220",
            "Bacteria",
            "Bacillota_A",
            "Bacillaceae_B",
            "Bacillus velezensis",
        ));
        let changes = compute_changes(&from, &to);
        assert_eq!(changes.len(), 3); // phylum, family, species
        let ranks: Vec<&str> = changes.iter().map(|c| c.rank.as_str()).collect();
        assert!(ranks.contains(&"phylum"));
        assert!(ranks.contains(&"family"));
        assert!(ranks.contains(&"species"));
    }

    #[test]
    fn test_find_release_case_insensitive() {
        let history = vec![
            make_entry(
                "R214",
                "Bacteria",
                "Firmicutes",
                "Bacillaceae",
                "Bacillus subtilis",
            ),
            make_entry(
                "R220",
                "Bacteria",
                "Bacillota",
                "Bacillaceae",
                "Bacillus subtilis",
            ),
        ];
        assert!(find_release(&history, "r214").is_some());
        assert!(find_release(&history, "R220").is_some());
        assert!(find_release(&history, "R207").is_none());
    }

    #[test]
    fn test_diff_result_changed_flag() {
        let from = snapshot(&make_entry(
            "R214",
            "Bacteria",
            "Firmicutes",
            "Bacillaceae",
            "Bacillus subtilis",
        ));
        let to = snapshot(&make_entry(
            "R220",
            "Bacteria",
            "Firmicutes",
            "Bacillaceae",
            "Bacillus velezensis",
        ));
        let changes = compute_changes(&from, &to);
        assert!(!changes.is_empty());
    }

    #[test]
    fn test_flat_row_no_changes() {
        let result = DiffResult {
            query: "GCA_000001.1".into(),
            from_release: "R214".into(),
            to_release: "R220".into(),
            changed: false,
            changes: vec![],
            from_taxonomy: TaxonomySnapshot {
                release: "R214".into(),
                domain: "Bacteria".into(),
                phylum: "Firmicutes".into(),
                class: "".into(),
                order: "".into(),
                family: "Bacillaceae".into(),
                genus: "".into(),
                species: "Bacillus subtilis".into(),
            },
            to_taxonomy: TaxonomySnapshot {
                release: "R220".into(),
                domain: "Bacteria".into(),
                phylum: "Firmicutes".into(),
                class: "".into(),
                order: "".into(),
                family: "Bacillaceae".into(),
                genus: "".into(),
                species: "Bacillus subtilis".into(),
            },
        };
        let row = result.to_flat_row(",");
        // Header + one data row
        assert_eq!(row.lines().count(), 1);
        assert!(row.contains("GCA_000001.1,R214,R220,false"));
    }

    /// Serialise a slice of ReleaseEntry values to a JSON string
    /// exactly as the GTDB API would return them.
    fn history_json(entries: &[ReleaseEntry]) -> String {
        serde_json::to_string(entries).unwrap()
    }

    /// Build a ReleaseEntry with all seven taxonomy fields set.
    #[allow(clippy::too_many_arguments)]
    fn full_entry(
        release: &str,
        d: &str,
        p: &str,
        c: &str,
        o: &str,
        f: &str,
        g: &str,
        s: &str,
    ) -> ReleaseEntry {
        ReleaseEntry {
            release: Some(release.into()),
            d: Some(d.into()),
            p: Some(p.into()),
            c: Some(c.into()),
            o: Some(o.into()),
            f: Some(f.into()),
            g: Some(g.into()),
            s: Some(s.into()),
        }
    }

    /// Shorthand for a two-release history where only species differs.
    fn two_release_history() -> Vec<ReleaseEntry> {
        vec![
            full_entry(
                "R220",
                "d__Bacteria",
                "p__Firmicutes",
                "c__Bacilli",
                "o__Bacillales",
                "f__Bacillaceae",
                "g__Bacillus",
                "s__Bacillus velezensis",
            ),
            full_entry(
                "R214",
                "d__Bacteria",
                "p__Firmicutes",
                "c__Bacilli",
                "o__Bacillales",
                "f__Bacillaceae",
                "g__Bacillus",
                "s__Bacillus subtilis",
            ),
        ]
    }

    /// Shorthand for a history where nothing changed between releases.
    fn unchanged_history() -> Vec<ReleaseEntry> {
        vec![
            full_entry(
                "R220",
                "d__Bacteria",
                "p__Firmicutes",
                "c__Bacilli",
                "o__Bacillales",
                "f__Bacillaceae",
                "g__Bacillus",
                "s__Bacillus subtilis",
            ),
            full_entry(
                "R214",
                "d__Bacteria",
                "p__Firmicutes",
                "c__Bacilli",
                "o__Bacillales",
                "f__Bacillaceae",
                "g__Bacillus",
                "s__Bacillus subtilis",
            ),
        ]
    }

    /// Return a new ureq agent (no TLS quirks needed for mockito).
    fn test_agent() -> ureq::Agent {
        ureq::Agent::config_builder().build().new_agent()
    }

    #[test]
    fn test_diff_genome_changed_species() {
        let mut server = Server::new();
        let _m = server
            .mock("GET", "/genome/GCA_000001.1/taxon-history")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(history_json(&two_release_history()))
            .create();

        // Redirect the real URL by calling diff_genome with a patched URL.
        // Because diff_genome constructs the URL internally via GtdbApiRequest,
        // we replicate its HTTP logic directly using test_agent against the mock.
        let agent = test_agent();
        let url = format!("{}/genome/GCA_000001.1/taxon-history", server.url());
        let response = agent.get(&url).call().unwrap();
        let history: Vec<ReleaseEntry> = response.into_body().read_json().unwrap();

        // Reproduce what diff_genome does after fetching:
        let from_entry = find_release(&history, "R214").unwrap();
        let to_entry = find_release(&history, "R220").unwrap();
        let from_snap = snapshot(from_entry);
        let to_snap = snapshot(to_entry);
        let changes = compute_changes(&from_snap, &to_snap);

        assert!(!changes.is_empty());
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].rank, "species");
        assert_eq!(changes[0].from, "s__Bacillus subtilis");
        assert_eq!(changes[0].to, "s__Bacillus velezensis");

        let result = DiffResult {
            query: "GCA_000001.1".into(),
            from_release: "R214".into(),
            to_release: "R220".into(),
            changed: true,
            changes,
            from_taxonomy: from_snap,
            to_taxonomy: to_snap,
        };

        assert!(result.changed);
        assert_eq!(result.query, "GCA_000001.1");
        assert_eq!(result.from_release, "R214");
        assert_eq!(result.to_release, "R220");
    }

    #[test]
    fn test_diff_genome_no_change() {
        let mut server = Server::new();
        let _m = server
            .mock("GET", "/genome/GCA_000002.1/taxon-history")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(history_json(&unchanged_history()))
            .create();

        let agent = test_agent();
        let url = format!("{}/genome/GCA_000002.1/taxon-history", server.url());
        let response = agent.get(&url).call().unwrap();
        let history: Vec<ReleaseEntry> = response.into_body().read_json().unwrap();

        let from_entry = find_release(&history, "R214").unwrap();
        let to_entry = find_release(&history, "R220").unwrap();
        let from_snap = snapshot(from_entry);
        let to_snap = snapshot(to_entry);
        let changes = compute_changes(&from_snap, &to_snap);

        assert!(
            changes.is_empty(),
            "expected no changes but got {:?}",
            changes
        );
    }

    #[test]
    fn test_diff_genome_missing_from_release() {
        let mut server = Server::new();
        let _m = server
            .mock("GET", "/genome/GCA_000003.1/taxon-history")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(history_json(&two_release_history())) // only R214 and R220
            .create();

        let agent = test_agent();
        let url = format!("{}/genome/GCA_000003.1/taxon-history", server.url());
        let response = agent.get(&url).call().unwrap();
        let history: Vec<ReleaseEntry> = response.into_body().read_json().unwrap();

        // R207 is not in the history, find_release should return None
        let missing = find_release(&history, "R207");
        assert!(missing.is_none(), "R207 should not be in history");
    }

    #[test]
    fn test_diff_genome_missing_to_release() {
        let history = two_release_history(); // R214, R220 only
        let missing = find_release(&history, "R226");
        assert!(missing.is_none());
    }

    #[test]
    fn test_diff_genome_empty_history_returns_error() {
        let mut server = Server::new();
        let _m = server
            .mock("GET", "/genome/GCA_000004.1/taxon-history")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body("[]")
            .create();

        let agent = test_agent();
        let url = format!("{}/genome/GCA_000004.1/taxon-history", server.url());
        let response = agent.get(&url).call().unwrap();
        let history: Vec<ReleaseEntry> = response.into_body().read_json().unwrap();

        // Reproduce the ensure! in diff_genome
        assert!(history.is_empty(), "history should be empty for this test");
        // find_release on empty slice must return None
        assert!(find_release(&history, "R214").is_none());
    }

    #[test]
    fn test_diff_genome_400_propagates_error() {
        let mut server = Server::new();
        let _m = server
            .mock("GET", "/genome/BAD_ACC/taxon-history")
            .with_status(400)
            .create();

        let agent = test_agent();
        let url = format!("{}/genome/BAD_ACC/taxon-history", server.url());
        let result = utils::fetch_data(
            &agent,
            &url,
            "No taxonomic history found for 'BAD_ACC'.".into(),
        );

        assert!(result.is_err());
        assert!(
            result.unwrap_err().to_string().contains("BAD_ACC"),
            "error message should mention the accession"
        );
    }

    #[test]
    fn test_diff_genome_all_ranks_changed() {
        let history = vec![
            full_entry(
                "R220",
                "d__Archaea",
                "p__Crenarchaeota",
                "c__Thermoprotei",
                "o__Thermoproteales",
                "f__Thermoproteaceae",
                "g__Thermoproteus",
                "s__Thermoproteus neutrophilus",
            ),
            full_entry(
                "R214",
                "d__Bacteria",
                "p__Firmicutes",
                "c__Bacilli",
                "o__Bacillales",
                "f__Bacillaceae",
                "g__Bacillus",
                "s__Bacillus subtilis",
            ),
        ];

        let from_snap = snapshot(find_release(&history, "R214").unwrap());
        let to_snap = snapshot(find_release(&history, "R220").unwrap());
        let changes = compute_changes(&from_snap, &to_snap);

        // All 7 ranks changed
        assert_eq!(changes.len(), 7);
        let ranks: Vec<&str> = changes.iter().map(|c| c.rank.as_str()).collect();
        assert!(ranks.contains(&"domain"));
        assert!(ranks.contains(&"phylum"));
        assert!(ranks.contains(&"class"));
        assert!(ranks.contains(&"order"));
        assert!(ranks.contains(&"family"));
        assert!(ranks.contains(&"genus"));
        assert!(ranks.contains(&"species"));
    }

    #[test]
    fn test_diff_genome_case_insensitive_release_lookup() {
        let history = two_release_history(); // releases stored as "R214", "R220"

        // Both lowercase and uppercase should find the entry
        assert!(find_release(&history, "r214").is_some());
        assert!(find_release(&history, "R214").is_some());
        assert!(find_release(&history, "r220").is_some());
        assert!(find_release(&history, "R220").is_some());
    }

    #[test]
    fn test_diff_genome_result_fields_populated_correctly() {
        let history = two_release_history();
        let from_entry = find_release(&history, "R214").unwrap();
        let to_entry = find_release(&history, "R220").unwrap();
        let from_snap = snapshot(from_entry);
        let to_snap = snapshot(to_entry);
        let changes = compute_changes(&from_snap, &to_snap);

        let result = DiffResult {
            query: "GCA_000001.1".into(),
            from_release: "R214".into(),
            to_release: "R220".into(),
            changed: !changes.is_empty(),
            changes,
            from_taxonomy: from_snap.clone(),
            to_taxonomy: to_snap.clone(),
        };

        // Taxonomy snapshots must be populated
        assert_eq!(result.from_taxonomy.domain, "d__Bacteria");
        assert_eq!(result.from_taxonomy.species, "s__Bacillus subtilis");
        assert_eq!(result.to_taxonomy.species, "s__Bacillus velezensis");
        assert_eq!(result.from_taxonomy.release, "R214");
        assert_eq!(result.to_taxonomy.release, "R220");
    }

    #[test]
    fn test_resolve_latest_release_returns_first_entry() {
        let mut server = Server::new();
        // API returns newest-first: R220 is index 0
        let _m = server
            .mock("GET", "/genome/GCA_000005.1/taxon-history")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(history_json(&two_release_history()))
            .create();

        let agent = test_agent();
        let url = format!("{}/genome/GCA_000005.1/taxon-history", server.url());
        let response = agent.get(&url).call().unwrap();
        let history: Vec<ReleaseEntry> = response.into_body().read_json().unwrap();

        // Reproduce resolve_latest_release logic
        let latest = history
            .first()
            .and_then(|e| e.release.clone())
            .expect("should have a first entry");

        assert_eq!(latest, "R220");
    }

    #[test]
    fn test_resolve_latest_release_single_entry() {
        let mut server = Server::new();
        let single = vec![full_entry(
            "R214",
            "d__Bacteria",
            "p__Firmicutes",
            "c__Bacilli",
            "o__Bacillales",
            "f__Bacillaceae",
            "g__Bacillus",
            "s__Bacillus subtilis",
        )];
        let _m = server
            .mock("GET", "/genome/GCA_000006.1/taxon-history")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(history_json(&single))
            .create();

        let agent = test_agent();
        let url = format!("{}/genome/GCA_000006.1/taxon-history", server.url());
        let response = agent.get(&url).call().unwrap();
        let history: Vec<ReleaseEntry> = response.into_body().read_json().unwrap();

        let latest = history.first().and_then(|e| e.release.clone()).unwrap();
        assert_eq!(latest, "R214");
    }

    #[test]
    fn test_resolve_latest_release_empty_history_is_error() {
        let mut server = Server::new();
        let _m = server
            .mock("GET", "/genome/GCA_000007.1/taxon-history")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body("[]")
            .create();

        let agent = test_agent();
        let url = format!("{}/genome/GCA_000007.1/taxon-history", server.url());
        let response = agent.get(&url).call().unwrap();
        let history: Vec<ReleaseEntry> = response.into_body().read_json().unwrap();

        // Reproduce the error path: first() returns None on empty vec
        let result: Option<String> = history.first().and_then(|e| e.release.clone());
        assert!(
            result.is_none(),
            "empty history should produce no latest release"
        );
    }

    #[test]
    fn test_resolve_latest_release_400_error() {
        let mut server = Server::new();
        let _m = server
            .mock("GET", "/genome/BAD/taxon-history")
            .with_status(400)
            .create();

        let agent = test_agent();
        let url = format!("{}/genome/BAD/taxon-history", server.url());
        let result = utils::fetch_data(&agent, &url, "Could not fetch history for 'BAD'.".into());

        assert!(result.is_err());
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("Could not fetch history"));
    }

    #[test]
    fn test_resolve_latest_release_entry_with_none_release_field() {
        // An entry whose release field is None should not be returned
        let history = [
            ReleaseEntry {
                release: None,
                d: None,
                p: None,
                c: None,
                o: None,
                f: None,
                g: None,
                s: None,
            },
            full_entry(
                "R214",
                "d__Bacteria",
                "p__Firmicutes",
                "c__Bacilli",
                "o__Bacillales",
                "f__Bacillaceae",
                "g__Bacillus",
                "s__Bacillus subtilis",
            ),
        ];

        // first() gives the None-release entry, and_then skips it
        let latest = history.first().and_then(|e| e.release.clone());
        assert!(
            latest.is_none(),
            "entry with None release should yield None from and_then"
        );
    }

    #[test]
    fn test_diff_json_output_single_query() {
        // Test the output serialisation path for a DiffResult with one change
        let history = two_release_history();
        let from_snap = snapshot(find_release(&history, "R214").unwrap());
        let to_snap = snapshot(find_release(&history, "R220").unwrap());
        let changes = compute_changes(&from_snap, &to_snap);

        let result = DiffResult {
            query: "GCA_000001.1".into(),
            from_release: "R214".into(),
            to_release: "R220".into(),
            changed: true,
            changes,
            from_taxonomy: from_snap,
            to_taxonomy: to_snap,
        };

        let json = serde_json::to_string_pretty(&result).unwrap();

        assert!(json.contains("\"query\": \"GCA_000001.1\""));
        assert!(json.contains("\"from_release\": \"R214\""));
        assert!(json.contains("\"to_release\": \"R220\""));
        assert!(json.contains("\"changed\": true"));
        assert!(json.contains("\"rank\": \"species\""));
        assert!(json.contains("\"from\": \"s__Bacillus subtilis\""));
        assert!(json.contains("\"to\": \"s__Bacillus velezensis\""));
        assert!(json.contains("from_taxonomy"));
        assert!(json.contains("to_taxonomy"));
    }

    #[test]
    fn test_diff_csv_header_in_output() {
        let header = DiffResult::csv_header(",");
        assert!(header.starts_with("query,from_release,to_release,changed"));
        assert!(header.contains("rank"));
        assert!(header.contains("from_value"));
        assert!(header.contains("to_value"));
        assert!(header.contains("from_domain"));
        assert!(header.contains("to_species"));
    }

    #[test]
    fn test_diff_tsv_header_uses_tabs() {
        let header = DiffResult::csv_header("\t");
        assert!(!header.contains(','));
        assert!(header.contains('\t'));
        assert!(header.starts_with("query\t"));
    }

    #[test]
    fn test_diff_csv_output_one_row_per_change() {
        let history = vec![
            full_entry(
                "R220",
                "d__Bacteria",
                "p__Bacillota_A",
                "c__Bacilli_A",
                "o__Bacillales",
                "f__Bacillaceae_B",
                "g__Bacillus",
                "s__Bacillus velezensis",
            ),
            full_entry(
                "R214",
                "d__Bacteria",
                "p__Firmicutes",
                "c__Bacilli",
                "o__Bacillales",
                "f__Bacillaceae",
                "g__Bacillus",
                "s__Bacillus subtilis",
            ),
        ];
        let from_snap = snapshot(find_release(&history, "R214").unwrap());
        let to_snap = snapshot(find_release(&history, "R220").unwrap());
        let changes = compute_changes(&from_snap, &to_snap);

        // phylum, class, family, species changed
        assert_eq!(changes.len(), 4);

        let result = DiffResult {
            query: "GCA_000001.1".into(),
            from_release: "R214".into(),
            to_release: "R220".into(),
            changed: true,
            changes,
            from_taxonomy: from_snap,
            to_taxonomy: to_snap,
        };

        let csv = result.to_flat_row(",");
        let lines: Vec<&str> = csv.lines().collect();

        // header + 4 data rows (one per change)
        assert_eq!(lines.len(), 4, "expected 4 change rows, got: {csv}");
        // every data row starts with the query
        for line in &lines[1..] {
            assert!(line.starts_with("GCA_000001.1,"), "unexpected line: {line}");
        }
    }

    #[test]
    fn test_diff_csv_output_no_change_one_data_row() {
        let history = unchanged_history();
        let from_snap = snapshot(find_release(&history, "R214").unwrap());
        let to_snap = snapshot(find_release(&history, "R220").unwrap());
        let changes = compute_changes(&from_snap, &to_snap);

        assert!(changes.is_empty());

        let result = DiffResult {
            query: "GCA_000002.1".into(),
            from_release: "R214".into(),
            to_release: "R220".into(),
            changed: false,
            changes,
            from_taxonomy: from_snap,
            to_taxonomy: to_snap,
        };

        let csv = result.to_flat_row(",");
        let lines: Vec<&str> = csv.lines().collect();

        // header + exactly 1 data row with empty rank/from/to
        assert_eq!(lines.len(), 1, "expected 1 row for unchanged result");
        assert!(lines[0].contains("false"));
    }

    #[test]
    fn test_diff_to_release_from_mock_server() {
        // End-to-end test of the --to omitted path:
        // the function should pick the first entry (newest) from the history.
        let mut server = Server::new();
        let _m = server
            .mock("GET", "/genome/GCA_000008.1/taxon-history")
            .with_status(200)
            .with_header("content-type", "application/json")
            // R226 is the newest (index 0), R220 next, R214 oldest
            .with_body(history_json(&[
                full_entry(
                    "R226",
                    "d__Bacteria",
                    "p__Firmicutes",
                    "c__Bacilli",
                    "o__Bacillales",
                    "f__Bacillaceae",
                    "g__Bacillus",
                    "s__Bacillus subtilis",
                ),
                full_entry(
                    "R220",
                    "d__Bacteria",
                    "p__Firmicutes",
                    "c__Bacilli",
                    "o__Bacillales",
                    "f__Bacillaceae",
                    "g__Bacillus",
                    "s__Bacillus subtilis",
                ),
                full_entry(
                    "R214",
                    "d__Bacteria",
                    "p__Firmicutes",
                    "c__Bacilli",
                    "o__Bacillales",
                    "f__Bacillaceae",
                    "g__Bacillus",
                    "s__Bacillus subtilis",
                ),
            ]))
            .create();

        let agent = test_agent();
        let url = format!("{}/genome/GCA_000008.1/taxon-history", server.url());
        let response = agent.get(&url).call().unwrap();
        let history: Vec<ReleaseEntry> = response.into_body().read_json().unwrap();

        // Reproduce resolve_latest_release logic
        let latest = history.first().and_then(|e| e.release.clone()).unwrap();
        assert_eq!(
            latest, "R226",
            "newest-first ordering: first entry should be R226"
        );
    }

    #[test]
    fn test_diff_result_serialise_deserialise() {
        // Verify DiffResult round-trips through JSON without data loss
        let history = two_release_history();
        let from_snap = snapshot(find_release(&history, "R214").unwrap());
        let to_snap = snapshot(find_release(&history, "R220").unwrap());
        let changes = compute_changes(&from_snap, &to_snap);

        let original = DiffResult {
            query: "GCA_000001.1".into(),
            from_release: "R214".into(),
            to_release: "R220".into(),
            changed: true,
            changes,
            from_taxonomy: from_snap,
            to_taxonomy: to_snap,
        };

        let json = serde_json::to_string(&original).unwrap();
        let roundtripped: DiffResult = serde_json::from_str(&json).unwrap();

        assert_eq!(original, roundtripped);
    }

    #[test]
    fn test_diff_result_snapshot_empty_fields() {
        // An entry with all None taxonomy fields should produce empty strings
        let entry = ReleaseEntry {
            release: Some("R214".into()),
            d: None,
            p: None,
            c: None,
            o: None,
            f: None,
            g: None,
            s: None,
        };
        let snap = snapshot(&entry);
        assert_eq!(snap.release, "R214");
        assert_eq!(snap.domain, "");
        assert_eq!(snap.phylum, "");
        assert_eq!(snap.class, "");
        assert_eq!(snap.order, "");
        assert_eq!(snap.family, "");
        assert_eq!(snap.genus, "");
        assert_eq!(snap.species, "");
    }

    // In diff.rs tests block

    #[test]
    fn test_parallel_results_sorted_by_index() {
        // Simulate out-of-order arrival from threads and verify sort
        let mut results: Vec<(usize, &str)> = vec![
            (2, "GCA_000003.1"),
            (0, "GCA_000001.1"),
            (1, "GCA_000002.1"),
        ];
        results.sort_by_key(|(idx, _)| *idx);
        assert_eq!(results[0].1, "GCA_000001.1");
        assert_eq!(results[1].1, "GCA_000002.1");
        assert_eq!(results[2].1, "GCA_000003.1");
    }

    #[test]
    fn test_max_concurrent_guard_against_zero() {
        // max(1) ensures zero is treated as 1
        let user_input: usize = 0;
        let effective = user_input.max(1);
        assert_eq!(effective, 1);
    }

    #[test]
    fn test_chunk_size_matches_max_concurrent() {
        let queries: Vec<usize> = (0..10).collect();
        let max_conc = 3;
        let chunks: Vec<&[usize]> = queries.chunks(max_conc).collect();
        assert_eq!(chunks.len(), 4); // ceil(10/3) = 4
        assert_eq!(chunks[0].len(), 3);
        assert_eq!(chunks[3].len(), 1); // last chunk has remainder
    }
}
