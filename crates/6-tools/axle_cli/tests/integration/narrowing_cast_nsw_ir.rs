//! IR-text guard: a narrowing cast carries `nsw` exactly where sema proved its
//! operand fits.
//!
//! The flag's whole value is downstream of the truncation. An API narrower than
//! its callers' values (`get(i : i32)` reached with an `i64`) becomes
//! `sext (trunc x)` once inlining brings the halves together, and nothing in the
//! IR says the high bits were unused — so the pair survives every optimisation
//! level. `trunc nsw` is what lets LLVM fold it back to `x`.
//!
//! Read at `-O1` on the raw module, because `-O1` is the only level where both
//! truncations are still present to be counted: the sample's two loops fold away
//! entirely at `-O3`.
//!
//! The pair is what makes either half mean something. A compiler that flagged
//! every truncation would pass the first assertion and fail the second, and a
//! flag on an unproven narrowing is not a missed optimisation — it is undefined
//! behaviour, since LLVM takes it as a promise and poisons the value when the
//! promise is false.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/optimize/narrowing_cast_keeps_its_value.axle";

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

/// The masked operand is proven inside `[0, 1023]`, so its narrowing is flagged.
#[test]
fn test_proven_narrowing_carries_nsw() {
    let ir = raw_ir();
    let flagged = truncations(&ir)
        .iter()
        .filter(|l| l.contains("nsw"))
        .count();
    assert_eq!(
        flagged, 1,
        "the masked value provably fits i32, so exactly its truncation should \
         carry `nsw`, found {flagged}:\n{ir}"
    );
}

/// The control half: a value the analysis cannot bound must stay unflagged.
#[test]
fn test_unproven_narrowing_carries_no_flag() {
    let ir = raw_ir();
    let all = truncations(&ir);
    let bare = all.iter().filter(|l| !l.contains("nsw")).count();
    assert_eq!(
        bare, 1,
        "a narrowing whose operand comes back through a call is unproven, and a \
         `nsw` it did not earn is undefined behaviour, not an optimisation — \
         truncations found: {all:?}"
    );
}
