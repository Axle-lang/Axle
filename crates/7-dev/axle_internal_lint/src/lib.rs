//! Layer: L4 — Handlers — user entry points.
//! Depends on: nothing in-workspace.
//!
//! `axle_internal_lint` — the invariants of `CONVENTIONS.md`, asked of the
//! syntax tree.
//!
//! **Internal tooling, not a linter for Axle programs.** It reads this
//! repository's own Rust sources and enforces this repository's own
//! conventions; a user of the language never runs it, and it has nothing to
//! say about `.axle` code. The name carries that, because a crate called
//! `axle_lint` in a compiler workspace reads as the thing users lint their
//! programs with.
//!
//! # Why a parser
//!
//! The rules here are properties of *code*: a `.unwrap()` call, a `match` on
//! `HirExprKind` outside a dispatcher, a signature deriving a fact from an HIR
//! node. Asking those of a file's characters is a different question, and it
//! diverges from this one in both directions.
//!
//! A formatter decides where the characters go. A long chain, a wide
//! signature, a `match` whose scrutinee does not fit — each is one construct
//! and any number of line shapes, so a pattern written against one shape holds
//! only until something reflows the source. An AST has no line shapes.
//!
//! And prose spells code. A comment naming the construct it forbids, a
//! diagnostic quoting the symbol it is about, a doc example — a text pattern
//! reports all three, and a rule that reports correct code is a rule somebody
//! silences. A call is a call; text that spells one is not.
//!
//! # What it costs
//!
//! One walk and one parse of the corpus, shared by every pass.
//!
//! # What stays in `tools/watchdogs/`
//!
//! The gates that are not Rust-source scanners: those invoking `cargo` or
//! `rustc` for a cross-build or a toolchain reading, those scanning CI
//! definitions, installer manifests and archives, and those reading `.axle`
//! sources. A Rust parser buys them nothing.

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
    /// Files the parser refuses, with the reason. Reported rather than
    /// skipped: a pass that silently sees nothing is indistinguishable from a
    /// pass that finds nothing, which is the failure this crate exists to end.
    pub unparsed: Vec<(PathBuf, String)>,
    /// How many files every pass ran over — the non-vacuity reading. A clean
    /// report over zero files is not a clean repository.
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
