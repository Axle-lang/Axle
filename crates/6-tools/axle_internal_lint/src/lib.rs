//! Layer: L4 — Handlers — user entry points.
//! Depends on: nothing in-workspace.
//!
//! `axle_internal_lint` — the invariants of `CONVENTIONS.md`, asked of the
//! syntax tree.
//!
//! **Internal tooling, not a linter for Axle programs.** It reads this
//! repository's own Rust sources and enforces this repository's own
//! conventions; a user of the language never runs it, and it has nothing to
//! say about `.axle` code. The name carries that, because `axle_lint` did not:
//! a crate called that in a compiler workspace reads as the thing users lint
//! their programs with.
//!
//! # Why a parser and not a grep
//!
//! The repository's rules are properties of *code*: a `.unwrap()` call, a
//! `match` on `HirExprKind` outside a dispatcher, a `&mut` walker in codegen.
//! `tools/watchdogs/check_*.sh` asked them of the *text*, and the two are the
//! same only until something reformats the text. That is not hypothetical
//! here: `check_no_burst_builder.sh` reported OK over sixty-eight raw builder
//! calls for months because it matched a dotted chain on one line and rustfmt
//! splits a long chain across three. `check_hir_read_is_confined.sh` met the
//! same trap and saw four accesses where fourteen were live.
//!
//! A pass here matches a shape in the tree, which reformatting cannot change,
//! and which a comment or a string literal cannot imitate — the other half of
//! the same problem, and the one that gets a gate switched off rather than
//! merely trusted: the text scanner reported this repository's own advice
//! string, `"replace .unwrap() with ?"`, as a `.unwrap()` violation.
//!
//! # What it costs
//!
//! One walk and one parse of `crates/*/*/src/**/*.rs`, shared by every pass.
//! The suite it replaces ran a `grep` tree walk per gate.
//!
//! # What stays in shell
//!
//! The gates that are not source scanners: the ones invoking `cargo` or
//! `rustc` for a cross-build or a toolchain reading, and the ones scanning CI
//! definitions, installer manifests and `.axle` sources. A parser buys them
//! nothing, and moving them here would only make this crate the place where
//! everything lives.

pub mod corpus;
pub mod passes;
pub mod report;

use std::path::{Path, PathBuf};

use corpus::Corpus;
use report::{Report, Rule};

/// What a run is pointed at.
pub struct Config {
    /// Repository root. Every path in the report is relative to it.
    pub repo: PathBuf,
    /// The rules to run; empty means every rule.
    pub only: Vec<Rule>,
}

impl Config {
    pub fn new(repo: impl AsRef<Path>) -> Self {
        Self {
            repo: repo.as_ref().to_path_buf(),
            only: Vec::new(),
        }
    }
}

/// The outcome of a run: the findings, and what could not be read.
pub struct Outcome {
    pub report: Report,
    /// Files the parser refused, with the reason. Reported rather than
    /// skipped: a pass that silently sees nothing is indistinguishable from a
    /// pass that finds nothing, which is the failure this crate exists to end.
    pub unparsed: Vec<(PathBuf, String)>,
    /// How many files every pass was run over — the non-vacuity reading. A
    /// clean report over zero files is not a clean repository.
    pub files: usize,
}

/// Walk, parse, and run every selected pass.
pub fn run(cfg: &Config) -> Outcome {
    let corpus = Corpus::collect(&cfg.repo);
    let mut report = Report::default();
    for pass in passes::all() {
        if !cfg.only.is_empty() && !cfg.only.contains(&pass.rule()) {
            continue;
        }
        pass.run(&corpus, &mut report);
    }
    report.sort();
    Outcome {
        report,
        unparsed: corpus.unparsed,
        files: corpus.files.len(),
    }
}
