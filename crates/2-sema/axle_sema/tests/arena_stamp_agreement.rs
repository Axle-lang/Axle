//! **Invariant**: after the whole pipeline, `HirFunction::uses_arena` still
//! agrees with the body it was stamped from.
//!
//! `arena_usage` runs once, ahead of four rewrites (`fault_lower`,
//! `accessor_coalesce`, `narrowing_roundtrip` and the later transforms), and each
//! of them declares it destroys no fact. The declaration is a claim: a rewrite
//! that minted an arena allocation would leave a function using an arena while
//! its stamp says otherwise, and codegen's exit paths would skip the
//! `axle_arena_reset` — a use-after-free, with no diagnostic.
//!
//! The check recomputes the answer from the final body through the pure
//! `block_contains_arena_alloc` walk. It compares in one direction only — a body
//! holding an arena allocation under a `false` stamp — because the opposite (a
//! stale `true`) costs an idempotent reset and is the stamp's documented
//! over-approximation. The floor assertion keeps the sweep from passing over a
//! corpus that never allocates in an arena.

mod support;

use std::fs;

use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_hir::HirProgram;

use axle_sema::{analyze_with_opts, AnalyzeOptions};

fn lowered(source: &str, meta: &StdlibMetadata) -> Option<HirProgram> {
    let tokens = axle_lexer::tokenize(source).ok()?;
    let program = axle_parser::parse(tokens).ok()?;
    analyze_with_opts(&program, AnalyzeOptions::with_stdlib(meta)).ok()
}

/// The user functions of `program` whose body holds an arena allocation the
/// stamp does not admit.
fn unstamped_arena_users(program: &HirProgram) -> Vec<String> {
    program
        .iter_user_functions()
        .filter(|f| !f.is_native)
        .filter(|f| axle_hir::block_contains_arena_alloc(&f.body) && !f.uses_arena)
        .map(|f| f.name.clone())
        .collect()
}

#[test]
fn test_no_function_uses_an_arena_its_stamp_denies() {
    let meta = support::stdlib_metadata();
    let mut stamped_users = 0;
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
        stamped_users += program
            .iter_user_functions()
            .filter(|f| f.uses_arena)
            .count();
        for function in unstamped_arena_users(&program) {
            disagreements.push(format!("  {name}: `{function}`"));
        }
    }

    assert!(
        stamped_users > 0,
        "no corpus function is stamped as using an arena, so this sweep compared \
         nothing and would pass vacuously"
    );
    assert!(
        disagreements.is_empty(),
        "a pass after `arena_usage` introduced an arena allocation its \
         `destroys = NONE` declaration denies; codegen would skip the arena reset:\n{}",
        disagreements.join("\n")
    );
}
