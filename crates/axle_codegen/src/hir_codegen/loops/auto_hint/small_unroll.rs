//! Detector for small-trip `0..K` outer loops where full unroll
//! would bloat IR for no perf gain.

use axle_hir::{HirExpr, HirExprKind, HirRangeBinary};

/// `true` when an outer loop's iterable is `0..K` for a small literal
/// `K` (≤ 8) — a trip count where LLVM's UnrollPass is most likely to
/// fully unroll the body and bloat the IR. Returns the trip count for
/// caller-side logging / metadata.
pub(in crate::hir_codegen) fn small_const_zero_to_n(iter: &HirExpr) -> Option<u32> {
    let HirExprKind::RangeBinary(HirRangeBinary {
        inclusive: false,
        lo,
        hi,
    }) = &iter.kind
    else {
        return None;
    };
    let HirExprKind::IntLiteral(0) = lo.kind else {
        return None;
    };
    let HirExprKind::IntLiteral(n) = hi.kind else {
        return None;
    };
    if (1..=8).contains(&n) {
        Some(n as u32)
    } else {
        None
    }
}
