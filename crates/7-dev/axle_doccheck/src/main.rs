//! CLI entry point for the documentation watchdog.
//!
//! Exits non-zero when anything is broken, so it drops into
//! `tools/watchdogs/`-style CI use without a wrapper. A stale exception exits
//! non-zero too: the allowlist rotting is the failure mode this tool has to
//! survive, and it can only survive it by refusing to ignore it.

use std::env;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;

use axle_doccheck::{find_repo_root, report::Report, run, Config};

#[derive(Parser)]
#[command(
    name = "axle_doccheck",
    about = "Checks the references of the documentation trees and of the Rust comments"
)]
struct Cli {
    /// Repository root. Discovered by walking up from the working directory
    /// when omitted.
    #[arg(long)]
    repo: Option<PathBuf>,

    /// Documentation trees to scan; the first carries the health readings.
    #[arg(long, value_delimiter = ',')]
    roots: Option<Vec<String>>,

    /// The allowlist, repository-relative.
    #[arg(long, default_value = "tools/doccheck.toml")]
    exceptions: String,

    /// Report the link mesh: unreachable pages, orphans, dead ends, hubs.
    #[arg(long)]
    mesh: bool,

    /// Report how much of the compiler the source of truth names.
    #[arg(long)]
    coverage: bool,

    /// Everything: both readings.
    #[arg(long)]
    full: bool,

    /// Regenerate the module-inventory blocks of every registered page from
    /// the tree, instead of checking them.
    #[arg(long)]
    write: bool,

    /// Machine-readable output.
    #[arg(long)]
    json: bool,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let Some(repo) = cli
        .repo
        .clone()
        .or_else(|| env::current_dir().ok().as_deref().and_then(find_repo_root))
    else {
        eprintln!(
            "axle_doccheck: repository not found (no --repo, and no Cargo.toml + .claude/ above)"
        );
        return ExitCode::FAILURE;
    };

    if cli.write {
        return match axle_doccheck::checks::inventory::write_all(&repo) {
            Ok(written) => {
                for line in written {
                    println!("axle_doccheck: {line}");
                }
                ExitCode::SUCCESS
            }
            Err(problem) => {
                eprintln!("axle_doccheck: {problem}");
                ExitCode::FAILURE
            }
        };
    }

    let mut cfg = Config::for_repo(repo);
    if let Some(roots) = cli.roots {
        cfg.roots = roots;
    }
    cfg.exceptions = cli.exceptions;
    cfg.want_mesh = cli.mesh || cli.full;
    cfg.want_coverage = cli.coverage || cli.full;

    let report = run(&cfg);
    emit(&report, cli.json);
    if report.is_clean() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn emit(report: &Report, json: bool) {
    if !json {
        print!("{}", report.render());
        return;
    }
    match serde_json::to_string_pretty(report) {
        Ok(text) => println!("{text}"),
        Err(e) => eprintln!("axle_doccheck: cannot serialise the report — {e}"),
    }
}
