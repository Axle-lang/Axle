//! **Invariant**: after the whole pipeline, a function `purity` proves to
//! write and free nothing is summarised as writing nothing.
//!
//! The write summary (`HirFunction::writes_when_called`) is floored by the
//! purity proof: a reader that lifts a field barrier on it must never see a
//! callee it used to trust read as writing something. The check compares in
//! that one direction; the summary is meant to say `Nothing` of more bodies
//! than purity does, since it admits loops and branches.
//!
//! The floors keep the sweep from passing over a corpus where the summary is
//! inert: at least one function summarised `Nothing` that purity does not
//! prove, and at least one summarised as scalar stores.

mod support;

use std::fs;

use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_hir::{CalleeWrites, HirProgram};

use axle_sema::{analyze_with_opts, AnalyzeOptions};

fn lowered(source: &str, meta: &StdlibMetadata) -> Option<HirProgram> {
    let tokens = axle_lexer::tokenize(source).ok()?;
    let program = axle_parser::parse(tokens).ok()?;
    analyze_with_opts(&program, AnalyzeOptions::with_stdlib(meta)).ok()
}

#[test]
fn test_every_purity_proven_function_is_summarised_as_writing_nothing() {
    let meta = support::stdlib_metadata();
    let mut beyond_purity = 0;
    let mut scalar_stores = 0;
    let mut disagreements = Vec::new();

    for (name, path) in support::collect_samples() {
        if support::expect_pass(&name) != Some(true) {
            continue;
        }
        let Ok(source) = fs::read_to_string(&path) else {
            continue;
        };
        let Some(program) = lowered(&source, &meta) else {
            continue;
        };
        for f in &program.functions {
            let proven = program
                .purity
                .get(&f.id)
                .is_some_and(|p| p.writes_nothing_and_frees_nothing());
            match (&f.writes_when_called, proven) {
                (CalleeWrites::Nothing, false) => beyond_purity += 1,
                (CalleeWrites::Nothing, true) => {}
                (CalleeWrites::ScalarStores { .. }, _) => scalar_stores += 1,
                (CalleeWrites::Anything, _) => {}
            }
            if proven && !f.writes_when_called.is_nothing() {
                disagreements.push(format!("  {name}: `{}`", f.name));
            }
        }
    }

    assert!(
        beyond_purity > 0,
        "no corpus function is summarised as writing nothing beyond what purity \
         proves, so the summary adds nothing and this sweep would pass vacuously"
    );
    assert!(
        scalar_stores > 0,
        "no corpus function is summarised as scalar stores"
    );
    assert!(
        disagreements.is_empty(),
        "a function purity proves to write and free nothing is summarised as \
         writing something; a reader that trusted the proof now loses it:\n{}",
        disagreements.join("\n")
    );
}
