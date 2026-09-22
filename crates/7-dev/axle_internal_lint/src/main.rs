//! `axle_internal_lint` — run the `CONVENTIONS.md` passes over this repository.
//!
//! Exit 0 when the report is empty over a corpus that is not; exit 1 on a
//! finding, on a file the parser refuses, or on an empty corpus. The last is
//! deliberate: a run that scans nothing must not read as a run that finds
//! nothing.

use std::process::ExitCode;

use clap::Parser;

use axle_internal_lint::report::Rule;
use axle_internal_lint::{run, Config};

#[derive(Parser)]
#[command(about = "Check the CONVENTIONS.md invariants against the syntax tree")]
struct Args {
    /// Repository root to scan.
    #[arg(default_value = ".")]
    repo: String,
    /// Run only this rule, by key. Repeatable.
    #[arg(long = "rule")]
    rules: Vec<String>,
    /// Print every rule and exit.
    #[arg(long)]
    list_rules: bool,
}

fn main() -> ExitCode {
    let args = Args::parse();

    if args.list_rules {
        for r in Rule::ALL {
            println!("{:<24} {}", r.key(), r.conv());
        }
        return ExitCode::SUCCESS;
    }

    let mut cfg = Config::new(&args.repo);
    for name in &args.rules {
        match Rule::ALL.iter().find(|r| r.key() == name) {
            Some(r) => cfg.only.push(*r),
            None => {
                eprintln!("axle_internal_lint: no such rule `{name}` — try --list-rules");
                return ExitCode::FAILURE;
            }
        }
    }

    let outcome = run(&cfg);

    for (path, why) in &outcome.unparsed {
        eprintln!(
            "axle_internal_lint: {} did not parse: {why}",
            path.display()
        );
    }

    if outcome.files == 0 {
        eprintln!("axle_internal_lint: no Rust source read under {} — a clean report over an empty corpus is not a clean repository", args.repo);
        return ExitCode::FAILURE;
    }

    // The same reading for the `.axle` half, and the same refusal. The two
    // corpora fail independently: a tree carrying every `.rs` and no stdlib
    // answers clean for the `.axle` rules over nothing.
    if outcome.axle_files == 0 {
        eprintln!("axle_internal_lint: no `.axle` source read under {} — the stdlib and runtime surfaces are where the `.axle` rules look", args.repo);
        return ExitCode::FAILURE;
    }

    if outcome.report.is_empty() && outcome.unparsed.is_empty() {
        println!(
            "axle_internal_lint — {} Rust + {} axle files, {} rules: OK",
            outcome.files,
            outcome.axle_files,
            if cfg.only.is_empty() {
                Rule::ALL.len()
            } else {
                cfg.only.len()
            }
        );
        return ExitCode::SUCCESS;
    }

    print!("{}", outcome.report.render());
    eprintln!(
        "\naxle_internal_lint: {} finding(s) over {} files",
        outcome.report.len(),
        outcome.files
    );
    ExitCode::FAILURE
}
