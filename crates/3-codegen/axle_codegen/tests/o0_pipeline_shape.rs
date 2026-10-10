//! IR-shape gate: `-O0` runs no pass.
//!
//! The level's contract is that the module reaches the backend exactly as
//! codegen wrote it — alloca-shaped, with the `alwaysinline` thunks sema stamps
//! still standing as calls. The pre-optimisation profile is the whole point of
//! the floor: it is what a debugger attaches to, and what makes "sema stamped
//! it" a question with an answer.
//!
//! The property is only observable in the *emitted* IR, and only meaningful
//! against a level that runs a pipeline. So one source — a body carrying a
//! mutable local (an alloca) that calls an `@inline(always)` non-trivial helper
//! (a thunk) — is compiled at `-O0` and `-O1` and the two modules diffed. The
//! front end is level-independent, so any difference between them is the IR
//! pipeline and nothing else.

use axle_codegen::OptLevel;

mod common;

use common::{ir_of_at_level, merged_stdlib_metadata};

/// A mutable local keeps the binding's alloca path (a `Direct` slot would skip
/// it), and an `@inline(always)` body with a branch is not a trivial wrapper,
/// so sema's `inline_trivial` leaves the call for LLVM's `always-inline` to
/// fold — at `-O1` and up, never at `-O0`.
const SOURCE: &str = r#"
@inline(always)
fn clamp(x : i32, lo : i32, hi : i32) : i32 {
    let mut v : i32 = x;
    if (v < lo) { v = lo; }
    if (v > hi) { v = hi; }
    return v;
}

fn main() : i32 {
    return clamp(5, 0, 10);
}
"#;

/// Instructions carrying `keyword`, counted so a gate can assert a difference
/// without naming a mangled symbol.
fn count(ir: &str, keyword: &str) -> usize {
    ir.matches(keyword).count()
}

/// `-O0` emits no pass, so the module keeps the alloca `-O1`'s `mem2reg`/`sroa`
/// promote and the `alwaysinline` call `-O1`'s `always-inline` folds.
#[test]
fn test_o0_module_keeps_the_alloca_and_the_thunk_o1_folds() {
    let meta = merged_stdlib_metadata();
    let o0 = ir_of_at_level(SOURCE, &meta, OptLevel::O0)
        .expect("the focused source must reach codegen at -O0");
    let o1 = ir_of_at_level(SOURCE, &meta, OptLevel::O1)
        .expect("the focused source must reach codegen at -O1");

    // Non-vacuity: both modules carry a real body, so the counts below are not
    // two empty strings agreeing.
    assert!(
        o0.contains("define "),
        "the -O0 module emitted no definition — the gate would pass on nothing:\n{o0}"
    );
    assert!(
        o1.contains("define "),
        "the -O1 module emitted no definition:\n{o1}"
    );

    // Alloca-shaped at the floor: the mutable local is an alloca + store, left
    // untouched. A non-vacuity assert that the source actually produced one.
    let o0_alloca = count(&o0, "alloca ");
    let o1_alloca = count(&o1, "alloca ");
    assert!(
        o0_alloca > 0,
        "the -O0 module must be alloca-shaped (no pass promoted the binding \
         alloca) — got:\n{o0}"
    );
    // The canonicalisation promotes what -O0 left: strictly fewer allocas.
    assert!(
        o1_alloca < o0_alloca,
        "the -O1 canonicalisation must promote allocas -O0 keeps: {o1_alloca} \
         at -O1 vs {o0_alloca} at -O0 — got:\n{o1}"
    );

    // No thunk folding at the floor: the alwaysinline attribute is present, and
    // the call it tags survives at -O0. -O1's always-inline folds it, so the
    // call count strictly drops.
    assert!(
        o0.contains("alwaysinline"),
        "the helper was stamped alwaysinline by sema but the -O0 module lost the \
         attribute:\n{o0}"
    );
    let o0_calls = count(&o0, "call ");
    let o1_calls = count(&o1, "call ");
    assert!(
        o1_calls < o0_calls,
        "the -O0 module must keep a call the -O1 canonicalisation folds \
         (always-inline): {o1_calls} at -O1 vs {o0_calls} at -O0 — got:\n{o1}"
    );
}

/// The gate's own error case: a source that does not parse is reported by
/// stage, so a red gate can tell "the pipeline changed" from "the source never
/// reached codegen".
#[test]
fn test_o0_gate_reports_the_stage_on_a_malformed_source() {
    let err = ir_of_at_level(
        "fn main( : i32 { return 0; }",
        &merged_stdlib_metadata(),
        OptLevel::O0,
    )
    .expect_err("a malformed source must not reach codegen");
    assert!(
        matches!(err.as_str(), "lexer" | "parser" | "sema"),
        "a malformed source must report its failing stage, got {err:?}"
    );
}
