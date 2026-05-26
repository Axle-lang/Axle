//! Detector for small-trip `0..K` outer loops. Moved from
//! `axle_codegen::hir_codegen::loops::auto_hint::small_unroll`.

use axle_hir::{HirExpr, HirExprKind, HirRangeBinary};

/// `true` when `iter` is `0..K` for a small literal `K` (1..=8).
pub(super) fn small_const_zero_to_n(iter: &HirExpr) -> Option<u32> {
    let HirExprKind::RangeBinary(HirRangeBinary {
        inclusive: false,
        lo,
        hi,
        ..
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
