//! One property: **no step after the first reach verdict calls a body it
//! dropped.**
//!
//! # Why this is a contract
//!
//! A build of several crates drops, before the blocking checks, the dependency
//! bodies neither the entry nor the built crate reaches. The checks and the
//! transforms interleaved with them, then the coroutine rewrite, run on what is
//! left. If one of those steps mints a call to a body the first verdict
//! dropped, the second verdict reaches a function with no body: a compiler
//! error on a program that is right.
//!
//! The corpus holds programs of one crate, where the dependency pruning drops
//! nothing. So the same pruning is run here in its strictest form,
//! `UnreachedBodies::DroppedBeforeChecks`, which drops every unreached body of
//! the only crate before the checks.
//!
//! # What is compared
//!
//! Every `compile_pass` sample is analysed for a binary twice: with the bodies
//! dropped after the checks, and before them. The second run must compile, and
//! both must reach the same functions.

mod support;

use std::fs;

use axle_hir_core::verdict::Reach;

use axle_hir::program::HirProgram;
use axle_hir_exports::StdlibMetadata;

use axle_sema::{analyze_with_opts, AnalyzeOptions, UnreachedBodies};

/// Fewer samples dropping a body than this means the corpus stopped
/// exercising the pruning, and the comparison passes for nothing.
const SAMPLES_THAT_MUST_DROP_A_BODY: usize = 100;

fn analyze(source: &str, meta: &StdlibMetadata, bodies: UnreachedBodies) -> Option<HirProgram> {
    let tokens = axle_lexer::tokenize(source).ok()?;
    let program = axle_parser::parse(tokens).ok()?;
    let opts = AnalyzeOptions::with_stdlib(meta).with_unreached_bodies(bodies);
    analyze_with_opts(&program, opts).ok()
}

/// The functions a run keeps, by name, sorted: two runs mint the same
/// functions in different numbers, so positions do not line up.
fn reached_bodies(program: &HirProgram) -> Vec<&str> {
    let mut names: Vec<&str> = program
        .functions
        .iter()
        .filter(|f| !f.is_native && !f.is_template_body && f.reach == Reach::Reached)
        .map(|f| f.name.as_str())
        .collect();
    names.sort_unstable();
    names
}

fn drops_a_body(program: &HirProgram) -> bool {
    program
        .functions
        .iter()
        .any(|f| f.reach == Reach::Unreached)
}

#[test]
fn test_reach_before_the_checks_keeps_every_body_the_program_reaches() {
    let meta = support::stdlib_metadata();
    let mut dropping = 0;
    let mut failures = Vec::new();
    for (relative, path) in support::collect_samples() {
        if support::expect_pass(&relative) != Some(true) {
            continue;
        }
        let source = fs::read_to_string(&path).expect("a listed sample is readable");
        let Some(after) = analyze(&source, &meta, UnreachedBodies::Dropped) else {
            continue;
        };
        dropping += usize::from(drops_a_body(&after));
        match analyze(&source, &meta, UnreachedBodies::DroppedBeforeChecks) {
            None => failures.push(format!("{relative}: does not compile once pruned first")),
            Some(before) if reached_bodies(&before) != reached_bodies(&after) => {
                failures.push(format!(
                    "{relative}: the two runs reach different functions"
                ));
            }
            Some(_) => {}
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(
        dropping >= SAMPLES_THAT_MUST_DROP_A_BODY,
        "only {dropping} samples drop a body: the corpus does not exercise the pruning"
    );
}
