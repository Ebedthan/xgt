mod api;
mod cache;
mod cli;
mod cmd;
mod utils;

use crate::cache::Cache;
use crate::cli::{Cli, Commands};

use anyhow::Result;
use clap::CommandFactory;
use clap::Parser;
use clap_complete::generate;

use std::io;

use cmd::{diff, genome, search, taxon};

fn main() -> Result<()> {
    let cli = Cli::parse();

    // check for updates
    if cli.check_update {
        utils::check_update(cli.verbose)?;
        return Ok(());
    }

    if cli.cache_info {
        let cache = Cache::open()?;
        let info = cache.info()?;
        eprintln!("Cache: {}", cache::cache_path().display());
        eprintln!(
            "  Entries:  {} ({} expired)",
            info.entry_count, info.expired_count
        );
        eprintln!("  Size:     {:.1} MB", info.size_bytes as f64 / 1_048_576.0);
        return Ok(());
    }

    if cli.clear_cache {
        let cache = Cache::open()?;
        let n = cache.clear()?;
        eprintln!("Cache cleared ({} entries removed).", n);
        return Ok(());
    }

    // Determine effective cache setting, opt-out by default
    let use_cache = !cli.no_cache;

    // Check GTDB db status
    if cli.verbose {
        if utils::is_gtdb_db_online(false)? {
            eprintln!("GTDB status: online");
        } else {
            eprintln!("GTDB status: offline. Please try again later.");
            std::process::exit(0);
        }

        // Log API Version
        let api_version = utils::get_api_version(false)?;
        eprintln!("GTDB API Version: {}", api_version);
    }

    // Main workflow
    let command = match cli.command {
        Some(cmd) => cmd,
        None => {
            // no subcommand provided.
            // print help and exit.
            use clap::CommandFactory;
            Cli::command().print_help()?;
            println!();
            std::process::exit(0);
        }
    };

    match command {
        Commands::Search(args) => {
            if args.outfmt == "sqlite" {
                anyhow::bail!(
                    "--outfmt sqlite is only supported by `genome` (card/metadata) and `diff`"
                );
            }
            let outfmt = utils::OutputFormat::from(args.outfmt.as_str());
            utils::check_output_path(&args.out, &outfmt)?;
            search::search(&args, use_cache)?;
        }
        Commands::Genome(args) => {
            let outfmt = utils::OutputFormat::from(args.outfmt.as_str());
            utils::check_output_path(&args.out, &outfmt)?;
            // ...existing --out check...
            if args.history && args.outfmt == "sqlite" {
                anyhow::bail!("--outfmt sqlite is not supported with --history");
            }

            if args.outfmt == "sqlite" && args.out.is_none() {
                anyhow::bail!(
                    "--outfmt sqlite requires --out FILE.db \
                     (SQLite output has no meaningful stdout representation)"
                );
            }

            if args.history {
                genome::get_genome_taxon_history(&args, use_cache)?;
            } else if args.metadata {
                genome::get_genome_metadata(&args, use_cache)?;
            } else {
                genome::get_genome_card(&args, use_cache)?
            }
        }
        Commands::Taxon(args) => {
            let outfmt = utils::OutputFormat::from(args.outfmt.as_str());
            utils::check_output_path(&args.out, &outfmt)?;

            if args.outfmt == "sqlite" && args.out.is_none() {
                anyhow::bail!(
                    "--outfmt sqlite requires --out FILE.db \
                     (SQLite output has no meaningful stdout representation)"
                );
            }

            if args.outfmt == "sqlite" {
                anyhow::bail!(
                    "--outfmt sqlite is only supported by `genome` (card/metadata) and `diff`"
                );
            }

            if args.search || args.all {
                taxon::search_taxon(&args, use_cache)?;
            } else if args.genomes {
                taxon::get_taxon_genomes(&args, use_cache)?;
            } else {
                taxon::get_taxon_name(&args, use_cache)?;
            }
        }
        Commands::Diff(args) => {
            if args.outfmt == "sqlite" && args.out.is_none() {
                anyhow::bail!(
                    "--outfmt sqlite requires --out FILE.db \
                     (SQLite output has no meaningful stdout representation)"
                );
            }

            diff::diff(&args, use_cache)?;
        }
        Commands::Completions(args) => {
            let mut cmd = Cli::command();
            let bin_name = cmd.get_name().to_string();
            generate(args.shell, &mut cmd, bin_name, &mut io::stdout());
        }
    };

    Ok(())
}
