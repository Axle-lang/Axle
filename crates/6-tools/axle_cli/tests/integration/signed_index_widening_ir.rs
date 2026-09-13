//! IR-text guard for the **signed** half of index widening.
//!
//! `hir_analyses::index_signedness` stamps `KnownNonNeg` / `Signed` on every
//! index node and `BothNonNeg` / `MixedSigned` on every range, and codegen
//! reads the stamp to pick `zext` over `sext` before the GEP
//! (`mem/index/gep.rs`) and `ult` over `slt` for the loop compare
//! (`loops/range/compare.rs`). The risk is asymmetric: a stamp that is too
//! *conservative* costs a `sext` of a positive value, which is correct; a
//! stamp that is too *generous* turns a negative index into a large positive
//! one — an out-of-bounds read with no diagnostic. Every other guard on the
//! stamp holds the non-negative half, and a generous stamp makes all of them
//! greener. This one holds the direction that miscompiles.
//!
//! It reads a `.axle` source, not a hand-built HIR: a test that sets
//! `IndexSignedness::Signed` itself proves only that codegen follows the
//! field, not that sema declined to raise it. And it reads the module as
//! `LlvmRaw` — before the pass pipeline: `-O1`'s InstCombine rewrites an
//! extension it can range-prove, so the optimised module would stop
//! separating the two probes.
//!
//! The pair is what makes either half mean something: a compiler that emitted
//! `sext` everywhere passes the signed assertions and fails the control.

use std::sync::OnceLock;

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, function_body, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/optimize/signed_index_widening.axle";

/// The sample's raw module, compiled once for the three probes.
fn raw_ir() -> &'static str {
    static IR: OnceLock<String> = OnceLock::new();
    IR.get_or_init(|| {
        let path = workspace_root().join(SAMPLE);
        emit_ir_raw(&path, OptLevel::O1).unwrap_or_else(|e| panic!("emit {SAMPLE}: {e}"))
    })
}

fn count(body: &str, needle: &str) -> usize {
    body.matches(needle).count()
}

/// The loop compares of a function body — every line carrying the range
/// induction compare's label.
fn loop_compares(body: &str) -> Vec<&str> {
    body.lines()
        .map(str::trim)
        // The definition only: the `br i1 %loop.i.cmp` that consumes it
        // names the value too and carries no predicate. LLVM suffixes a
        // repeated name (`%loop.i.cmp1`), so the two halves are matched apart.
        .filter(|l| l.contains("loop.i.cmp") && l.contains("= icmp "))
        .collect()
}

/// An `i % 32` index on a signed dividend spans `[-31, 31]`: not in the
/// proven-non-negative set, so its widening is `sext`, and none of the
/// function's index widenings may be `zext`.
#[test]
fn test_possibly_negative_index_widens_with_sext() {
    let ir = raw_ir();
    let body = function_body(ir, "signedProbe");
    assert!(
        count(body, "= sext i32") >= 1,
        "a possibly-negative i32 index must widen with `sext`:\n{body}"
    );
    assert_eq!(
        count(body, "= zext i32"),
        0,
        "no index in `signedProbe` is proven non-negative, so no `zext` may appear:\n{body}"
    );
}

/// A range over two parameters has no proven-non-negative bound, so the
/// induction compare is the signed predicate.
#[test]
fn test_range_over_parameters_compares_signed() {
    let ir = raw_ir();
    let body = function_body(ir, "signedProbe");
    let cmps = loop_compares(body);
    assert!(
        !cmps.is_empty(),
        "`signedProbe` loops over `lo..hi`, so a range compare must be emitted:\n{body}"
    );
    for cmp in &cmps {
        assert!(
            cmp.contains("icmp slt") || cmp.contains("icmp sle"),
            "a range with an unproven bound compares signed, got `{cmp}`:\n{body}"
        );
    }
}

/// The control: a `for`-of induction seeded at `0` is in the proven set and
/// widens with `zext`; a range with two literal bounds compares unsigned.
/// Without this half, a compiler emitting `sext` and `slt` unconditionally
/// would pass the two tests above.
#[test]
fn test_proven_nonneg_index_widens_with_zext_and_compares_unsigned() {
    let ir = raw_ir();
    let body = function_body(ir, "nonnegProbe");
    assert!(
        count(body, "= zext i32") >= 1,
        "a `for`-of induction seeded at 0 must widen with `zext`:\n{body}"
    );
    let cmps = loop_compares(body);
    assert!(
        cmps.iter()
            .any(|cmp| cmp.contains("icmp ult") || cmp.contains("icmp ule")),
        "a range with two literal non-negative bounds compares unsigned:\n{body}"
    );
}
