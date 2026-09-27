//! Same-array affine-shift recognition — `a[i + d] = a[i + s]` with
//! `d < s` — rewritten to [`HirStmtKind::ArrayMove`]
//! (`@llvm.memmove`). See [`super`]'s module doc for the full
//! direction-soundness argument: only `d < s` is equivalent to the
//! original sequential loop, so the opposite direction (a
//! self-cascading write) is never rewritten here.

use std::collections::HashMap;

use axle_diagnostics::Span;
use axle_hir::{
    ArithOp, HirArrayMoveStmt, HirExpr, HirExprKind, HirRangeBinary, HirStmt, HirStmtKind, LocalId,
    PlaceRef,
};

use super::alias::peel_local;
use super::recognise::{clone_range, is_local_with_id, proven_buffer_count, same_element_type};

/// Recognise `a[i + dst_off] = a[i + src_off]` — a same-array shift by
/// a compile-time constant offset — and settle it into an
/// [`HirStmtKind::ArrayMove`]. See the module doc for why only
/// `dst_off < src_off` is sound to rewrite.
pub(super) fn try_rewrite_array_move(
    induction: LocalId,
    range: &HirRangeBinary,
    dst_receiver: &HirExpr,
    dst_idx: &HirExpr,
    rhs: &HirExpr,
    span: Span,
    buf_counts: &HashMap<LocalId, u64>,
) -> Option<HirStmt> {
    let dst_offset = affine_offset(dst_idx, induction)?;
    let PlaceRef::Index(src_index) = rhs.as_place()? else {
        return None;
    };
    let src_offset = affine_offset(&src_index.idx, induction)?;
    // Only the direction provably equivalent to the sequential loop
    // (see the module doc) is rewritten; `dst_offset >= src_offset`
    // (including the degenerate `==` self-store) is left as a loop.
    if dst_offset >= src_offset {
        return None;
    }
    let src_receiver = src_index.receiver.as_ref();
    if !dst_receiver.ty.is_pointer_like() || !src_receiver.ty.is_pointer_like() {
        return None;
    }
    if !same_element_type(&dst_receiver.ty, &src_receiver.ty) {
        return None;
    }
    // The direction proof above only holds when both indices address
    // the SAME buffer; a shift between two different arrays has no
    // aliasing hazard in the first place and is left to the ordinary
    // element-wise loop (out of scope for this idiom).
    let dst_root = peel_local(dst_receiver)?;
    let src_root = peel_local(src_receiver)?;
    if dst_root != src_root {
        return None;
    }
    // Memory-safety gate: the `@llvm.memmove` addresses the buffer at the
    // *shifted* span `[lo + offset, hi + offset)` on each side with no
    // per-iteration bounds guard, so only rewrite when that whole span is
    // proven within the buffer. Both indices root at the same buffer
    // (checked above), so one count bounds both sides.
    // The offsets are computed at the literal's width and stamped at the
    // buffer's. An offset no `i64` can name is not an offset into any buffer
    // this compiler can allocate, so the idiom is refused rather than narrowed:
    // a wrapped offset would name the wrong elements, and a memmove is the one
    // rewrite where that is silent.
    let (Ok(dst_offset), Ok(src_offset)) = (i64::try_from(dst_offset), i64::try_from(src_offset))
    else {
        return None;
    };
    if !shifted_span_within_buffer(
        dst_receiver,
        range,
        i128::from(dst_offset),
        i128::from(src_offset),
        buf_counts,
    ) {
        return None;
    }
    let elem_ty = dst_receiver.ty.peel_indexable()?.clone();
    Some(HirStmt::new(
        HirStmtKind::ArrayMove(HirArrayMoveStmt {
            dst: dst_receiver.clone(),
            src: src_receiver.clone(),
            elem_ty,
            range: clone_range(range),
            dst_offset,
            src_offset,
        }),
        span,
    ))
}

/// `true` when the memmove's shifted access span is proven to lie within
/// the same-array buffer `receiver` denotes. The loop touches indices
/// `[lo + off, hi + off)` (exclusive) on each side; with `dst_offset <
/// src_offset` the minimum offset is `dst_offset` and the maximum is
/// `src_offset`. Requires literal, non-negative, ascending bounds and a
/// buffer of statically-known count:
///
///   * `lo + dst_offset >= 0` — a shift below the buffer base is an
///     out-of-bounds GEP (poison), even on an exactly-sized buffer;
///   * `last + src_offset < count` — the highest element addressed
///     (`hi - 1` exclusive / `hi` inclusive, plus the larger offset) is a
///     valid slot.
///
/// A runtime bound, a reversed range, or a buffer with no proven count
/// keeps the guarded scalar loop.
fn shifted_span_within_buffer(
    receiver: &HirExpr,
    range: &HirRangeBinary,
    dst_offset: i128,
    src_offset: i128,
    buf_counts: &HashMap<LocalId, u64>,
) -> bool {
    let count = match proven_buffer_count(receiver, buf_counts) {
        Some(n) => n,
        None => return false,
    };
    let (Some(lo), Some(hi)) = (range.lo.as_int_literal(), range.hi.as_int_literal()) else {
        return false;
    };
    if lo < 0 || hi < lo {
        return false;
    }
    // `dst_offset < src_offset` holds at the call site, so the minimum
    // offset is `dst_offset` and the maximum is `src_offset`.
    let low_end = match lo.checked_add(dst_offset) {
        Some(start) => start,
        None => return false,
    };
    if low_end < 0 {
        return false;
    }
    // Highest element index addressed: the last iteration's index (`hi -
    // 1` exclusive, `hi` inclusive) plus the larger offset.
    let last = if range.inclusive { hi } else { hi - 1 };
    let top = match last.checked_add(src_offset) {
        Some(t) => t,
        None => return false,
    };
    top >= 0 && (top as u64) < count
}

/// `Some(k)` when `expr` is `induction`, `induction + k`, `k +
/// induction`, or `induction - k` for an integer-literal `k` — an
/// affine index of unit coefficient. `None` for any other shape (a
/// non-affine index, a different local, or a non-unit coefficient).
fn affine_offset(expr: &HirExpr, induction: LocalId) -> Option<i128> {
    if is_local_with_id(expr, induction) {
        return Some(0);
    }
    let HirExprKind::ArithBinary(b) = &expr.kind else {
        return None;
    };
    match b.op {
        ArithOp::Add if is_local_with_id(&b.lhs, induction) => const_int_leaf(&b.rhs),
        ArithOp::Add if is_local_with_id(&b.rhs, induction) => const_int_leaf(&b.lhs),
        ArithOp::Sub if is_local_with_id(&b.lhs, induction) => {
            const_int_leaf(&b.rhs).and_then(i128::checked_neg)
        }
        _ => None,
    }
}

/// An `IntLiteral` leaf value, or `None` for any other expression shape.
fn const_int_leaf(expr: &HirExpr) -> Option<i128> {
    match &expr.kind {
        HirExprKind::IntLiteral(n) => Some(*n),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, BoundsCheckPolicy, HirArithBinary, HirIndexExpr, HirLenSource, HirNodeId,
        HirType, IndexSignedness, RangeSignedness,
    };

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// A `LocalId → element-count` proof map, shaped like the one
    /// `axle_hir_facts::place::counts::trusted_buf_counts` builds for the
    /// bindings a body never re-binds.
    fn counts(pairs: &[(u32, u64)]) -> HashMap<LocalId, u64> {
        pairs
            .iter()
            .map(|(id, n)| (LocalId::new(*id), *n))
            .collect()
    }

    fn arr_ty() -> HirType {
        HirType::HeapOwned(Box::new(HirType::I32))
    }

    fn e(kind: HirExprKind, ty: HirType) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), ty, kind)
    }

    fn int_lit(v: i128) -> HirExpr {
        e(HirExprKind::IntLiteral(v), HirType::I64)
    }

    fn local(id: u32, ty: HirType) -> HirExpr {
        e(HirExprKind::Local(LocalId::new(id)), ty)
    }

    /// `induction + k` (or `induction` when `k == 0`).
    fn induction_plus(induction: u32, k: i128) -> HirExpr {
        if k == 0 {
            return local(induction, HirType::I64);
        }
        let op = if k >= 0 { ArithOp::Add } else { ArithOp::Sub };
        e(
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op,
                lhs: Box::new(local(induction, HirType::I64)),
                rhs: Box::new(int_lit(k.abs())),
                unified_ty: HirType::I64,
                signedness: Default::default(),
                exactness: Default::default(),
            }),
            HirType::I64,
        )
    }

    fn index_load(array_local: u32, idx: HirExpr) -> HirExpr {
        e(
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(local(array_local, arr_ty())),
                idx: Box::new(idx),
                idx_signedness: IndexSignedness::default(),
                check: BoundsCheckPolicy::default(),
                len_source: HirLenSource::Unknown,
                bytes: AccessBytes::default(),
            }),
            HirType::I32,
        )
    }

    fn range0(hi: i128) -> HirRangeBinary {
        HirRangeBinary {
            inclusive: false,
            lo: Box::new(int_lit(0)),
            hi: Box::new(int_lit(hi)),
            signedness: RangeSignedness::default(),
        }
    }

    /// `a[i] = a[i+1]` — a shift-left: `dst_offset(0) < src_offset(1)`,
    /// the sound direction, so it must rewrite to `ArrayMove`.
    #[test]
    fn test_shift_left_same_array_rewrites_to_array_move() {
        let dst_recv = local(0, arr_ty());
        let dst_idx = induction_plus(1, 0);
        let rhs = index_load(0, induction_plus(1, 1));
        let rewritten = try_rewrite_array_move(
            LocalId::new(1),
            &range0(7),
            &dst_recv,
            &dst_idx,
            &rhs,
            sp(),
            &counts(&[(0, 8)]),
        )
        .expect("shift-left same-array move must rewrite");
        let HirStmtKind::ArrayMove(mv) = rewritten.kind else {
            panic!("expected ArrayMove");
        };
        assert_eq!(mv.dst_offset, 0);
        assert_eq!(mv.src_offset, 1);
    }

    /// `a[i+1] = a[i]` — a shift-right: `dst_offset(1) > src_offset(0)`
    /// is a self-cascading write under sequential ascending iteration,
    /// not a real shift, so it must NOT rewrite to `memmove`.
    #[test]
    fn test_shift_right_same_array_is_not_rewritten() {
        let dst_recv = local(0, arr_ty());
        let dst_idx = induction_plus(1, 1);
        let rhs = index_load(0, induction_plus(1, 0));
        assert!(
            try_rewrite_array_move(
                LocalId::new(1),
                &range0(7),
                &dst_recv,
                &dst_idx,
                &rhs,
                sp(),
                &counts(&[(0, 8)]),
            )
            .is_none(),
            "the cascading direction must never become a memmove"
        );
    }

    /// `a[i] = a[i]` (degenerate, offsets equal) must not rewrite —
    /// no bulk-op benefit and no shift at all.
    #[test]
    fn test_equal_offsets_same_array_is_not_rewritten() {
        let dst_recv = local(0, arr_ty());
        let dst_idx = induction_plus(1, 0);
        let rhs = index_load(0, induction_plus(1, 0));
        assert!(
            try_rewrite_array_move(
                LocalId::new(1),
                &range0(7),
                &dst_recv,
                &dst_idx,
                &rhs,
                sp(),
                &counts(&[(0, 8)]),
            )
            .is_none(),
            "identical dst/src offsets must not rewrite to ArrayMove"
        );
    }

    /// `a[i] = b[i+1]` between two DIFFERENT arrays must not rewrite —
    /// this idiom is scoped to the same-array shift only.
    #[test]
    fn test_different_arrays_is_not_rewritten() {
        let dst_recv = local(0, arr_ty());
        let dst_idx = induction_plus(1, 0);
        let rhs = index_load(3, induction_plus(1, 1));
        assert!(
            try_rewrite_array_move(
                LocalId::new(1),
                &range0(7),
                &dst_recv,
                &dst_idx,
                &rhs,
                sp(),
                &counts(&[(0, 8), (3, 8)]),
            )
            .is_none(),
            "a shift between two different arrays is out of scope for ArrayMove"
        );
    }

    /// `a[i] = a[i + 1]` over `0..7` on a buffer whose size sema cannot
    /// prove (no `static_buf_count` entry) must NOT become a memmove — the
    /// bulk op carries no bounds guard, so an unproven span keeps the
    /// trapping scalar loop.
    #[test]
    fn test_shift_left_no_proven_count_is_not_rewritten() {
        let dst_recv = local(0, arr_ty());
        let dst_idx = induction_plus(1, 0);
        let rhs = index_load(0, induction_plus(1, 1));
        assert!(
            try_rewrite_array_move(
                LocalId::new(1),
                &range0(7),
                &dst_recv,
                &dst_idx,
                &rhs,
                sp(),
                &counts(&[]),
            )
            .is_none(),
            "a same-array shift over a buffer of unproven size must stay a loop"
        );
    }

    /// `a[i] = a[i + 1]` over `0..8` on an 8-element buffer reads index
    /// `7 + 1 = 8` — one past the end. The upper-bound proof must reject
    /// it, keeping the trapping scalar loop rather than over-reading.
    #[test]
    fn test_shift_left_span_exceeds_buffer_is_not_rewritten() {
        let dst_recv = local(0, arr_ty());
        let dst_idx = induction_plus(1, 0);
        let rhs = index_load(0, induction_plus(1, 1));
        assert!(
            try_rewrite_array_move(
                LocalId::new(1),
                &range0(8),
                &dst_recv,
                &dst_idx,
                &rhs,
                sp(),
                &counts(&[(0, 8)]),
            )
            .is_none(),
            "a shift whose source reads one past the buffer must not memmove"
        );
    }

    /// `a[i - 1] = a[i]` over `0..7` — `dst_offset(-1) < src_offset(0)`, the
    /// sound *direction*, but the low end `lo + dst_offset = -1` addresses
    /// below the buffer base (an out-of-bounds GEP even on an exactly-sized
    /// buffer). The negative-low-end proof must reject it.
    #[test]
    fn test_shift_left_negative_low_end_is_not_rewritten() {
        let dst_recv = local(0, arr_ty());
        let dst_idx = induction_plus(1, -1);
        let rhs = index_load(0, induction_plus(1, 0));
        assert!(
            try_rewrite_array_move(
                LocalId::new(1),
                &range0(7),
                &dst_recv,
                &dst_idx,
                &rhs,
                sp(),
                &counts(&[(0, 8)]),
            )
            .is_none(),
            "a shift addressing below the buffer base must not become a memmove"
        );
    }

    /// A runtime (non-literal) upper bound cannot be proven in range, so
    /// even a sound-direction same-array shift keeps the guarded loop.
    #[test]
    fn test_shift_left_runtime_bound_is_not_rewritten() {
        let dst_recv = local(0, arr_ty());
        let dst_idx = induction_plus(1, 0);
        let rhs = index_load(0, induction_plus(1, 1));
        let runtime_range = HirRangeBinary {
            inclusive: false,
            lo: Box::new(int_lit(0)),
            hi: Box::new(local(9, HirType::I64)),
            signedness: RangeSignedness::default(),
        };
        assert!(
            try_rewrite_array_move(
                LocalId::new(1),
                &runtime_range,
                &dst_recv,
                &dst_idx,
                &rhs,
                sp(),
                &counts(&[(0, 1_000_000)]),
            )
            .is_none(),
            "a runtime upper bound cannot be proven in range and must stay a loop"
        );
    }
}
