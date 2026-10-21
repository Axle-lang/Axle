//! IR-text guard: a sign-extension of a truncation sema proved value-preserving
//! is the operand itself, not a `trunc nsw` / `sext` pair.
//!
//! LLVM does not fold `sext (trunc nsw x)` from the flag, so a pair left in the
//! module reaches the machine code as a shift pair on every index it feeds. The
//! sample is a binary heap whose sift loops index an `ArrayList<i64>` through
//! its `i32` accessors; the relational engine proves most of those indices, and
//! each of them used to leave a `trunc nsw` in the module.
//!
//! Read on the **raw** module: this is a claim about what sema handed codegen,
//! before any LLVM pass could change the count. The non-vacuity half matters as
//! much as the first — the one index nothing bounds keeps its plain truncation,
//! so a pass that dropped every cast would fail it.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/optimize/narrowing_roundtrip_folds.axle";

fn raw_ir() -> String {
    let path = workspace_root().join(SAMPLE);
    emit_ir_raw(&path, OptLevel::O1).unwrap_or_else(|e| panic!("emit {SAMPLE}: {e}"))
}

fn truncations(ir: &str) -> Vec<&str> {
    ir.lines()
        .map(str::trim)
        .filter(|l| l.contains(" = trunc "))
        .collect()
}

/// Every proven index is read back as its operand, so none of them leaves a
/// flagged truncation behind.
#[test]
fn test_proven_round_trip_leaves_no_flagged_truncation() {
    let ir = raw_ir();
    let flagged: Vec<&str> = truncations(&ir)
        .into_iter()
        .filter(|l| l.contains("nsw"))
        .collect();
    assert!(
        flagged.is_empty(),
        "a `trunc nsw` that feeds only its own sign-extension is the identity and \
         must not reach codegen: {flagged:?}\n{ir}"
    );
}

/// The control: the index nothing bounds keeps the plain truncation, which is
/// also what makes the first assertion say something.
#[test]
fn test_unproven_index_keeps_its_plain_truncation() {
    let ir = raw_ir();
    let plain: Vec<&str> = truncations(&ir)
        .into_iter()
        .filter(|l| !l.contains("nsw"))
        .collect();
    assert!(
        !plain.is_empty(),
        "`smallest` is joined from two branches and bounded by nothing, so its \
         narrowing must survive as a plain truncation:\n{ir}"
    );
}
