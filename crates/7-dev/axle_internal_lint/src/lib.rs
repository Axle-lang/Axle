//! Layer: L4 — Handlers — user entry points.
//! Depends on: axle_ast (L1), axle_lexer (L2), axle_parser (L2).
//!
//! `axle_internal_lint` — the invariants of `CONVENTIONS.md`, asked of the
//! syntax tree.
//!
//! **Internal tooling, not a linter for Axle programs.** It reads this
//! repository's own sources — the Rust it is written in and the `.axle` its
//! stdlib and runtime surfaces are written in — and enforces this repository's
//! own conventions. A user of the language never runs it, and it has nothing to
//! say about a user's `.axle` code: the front-end dependency is there to parse
//! *this* repository's stdlib, not anybody's program. The name carries that, because a crate called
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
//! The gates that are not source scanners at all: those invoking `cargo` or
//! `rustc` for a cross-build or a toolchain reading, and those scanning CI
//! definitions, installer manifests and archives — a question about the tree
//! around the code rather than about the code. Reading `.axle` sources is not
//! one of them: this crate parses the stdlib and the runtime's Axle surface
//! with the compiler's own front end, so a rule about either language is a
//! rule here.

pub mod axle_corpus;
pub mod corpus;
pub mod passes;
pub mod report;

use std::path::{Path, PathBuf};

use axle_corpus::AxleCorpus;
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
    /// The same reading for the `.axle` half. Counted apart because the two
    /// corpora fail independently: a tree with every Rust source and no stdlib
    /// would answer clean for the `.axle` rules over nothing, which is the
    /// shape this crate refuses for the other half already.
    pub axle_files: usize,
}

/// Walk, parse, and run every selected pass over both corpora.
pub fn run(cfg: &Config) -> Outcome {
    let corpus = Corpus::collect(&cfg.repo);
    let axle = AxleCorpus::collect(&cfg.repo);
    let mut report = Report::default();
    let selected = |rule: Rule| cfg.only.is_empty() || cfg.only.contains(&rule);
    for pass in passes::all() {
        if selected(pass.rule()) {
            pass.run(&corpus, &mut report);
        }
    }
    for pass in passes::all_axle() {
        if selected(pass.rule()) {
            pass.run(&axle, &mut report);
        }
    }
    report.sort();
    let axle_files = axle.len();
    let mut unparsed = corpus.unparsed;
    unparsed.extend(axle.unparsed);
    Outcome {
        report,
        unparsed,
        files: corpus.files.len(),
        axle_files,
    }
}
