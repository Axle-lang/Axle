//! Same-array affine-shift recognition — `a[i + d] = a[i + s]` with `d < s` —
//! settled into [`HirStmtKind::ArrayMove`] (`@llvm.memmove`). Only that
//! direction is equivalent to the sequential loop: the opposite one writes an
//! element the loop has not read yet, so it is a self-cascading write and
//! stays a loop.

use std::collections::HashMap;

use axle_hir_core::ids::LocalId;
use axle_hir_core::ops::ArithOp;

use axle_hir::expr::{HirExpr, HirExprKind, HirRangeBinary, PlaceRef};
use axle_hir::stmt::{HirArrayMoveStmt, HirStmt, HirStmtKind};

use super::recognise::{
    bitwise_copied_element, clone_range, proven_buffer_count, IndexedStore, NormalisedLoop,
};

/// Recognise `a[i + dst_off] = a[i + src_off]` — a same-array shift by
/// a compile-time constant offset — and settle it into an
/// [`HirStmtKind::ArrayMove`]. See the module doc for why only
/// `dst_off < src_off` is sound to rewrite.
pub(super) fn try_rewrite_array_move(
    lp: NormalisedLoop<'_>,
    store: &IndexedStore<'_>,
    buf_counts: &HashMap<LocalId, u64>,
) -> Option<HirStmt> {
    let NormalisedLoop {
        induction,
        range,
        span,
    } = lp;
    let dst_receiver = store.receiver;
    let dst_offset = affine_offset(store.idx, induction)?;
    let PlaceRef::Index(src_index) = store.value.as_place()? else {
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
    let elem_ty = bitwise_copied_element(&dst_receiver.ty, &src_receiver.ty)?.clone();

    // The direction proof above only holds when both indices address
    // the SAME buffer; a shift between two different arrays has no
    // aliasing hazard in the first place and is left to the ordinary
    // element-wise loop (out of scope for this idiom).
    let dst_root = dst_receiver.reads_local_under_casts()?;
    let src_root = src_receiver.reads_local_under_casts()?;
    if dst_root != src_root {
        return None;
    }

    // Memory-safety gate: the `@llvm.memmove` addresses the *shifted* span
    // `[lo + offset, hi + offset)` with no per-iteration guard, so it fires only
    // when that span is proven within the buffer (both indices root at one
    // buffer). An offset no `i64` can name is refused — a wrapped offset moves
    // the wrong elements.
    let (Ok(dst_offset), Ok(src_offset)) = (i64::try_from(dst_offset), i64::try_from(src_offset))
    else {
        return None;
    };
    let shifted = ShiftedSpan {
        range,
        dst_offset: i128::from(dst_offset),
        src_offset: i128::from(src_offset),
    };
    if !shifted.within_buffer(dst_receiver, buf_counts) {
        return None;
    }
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

/// The span a same-array shift addresses: the loop `range` moved by each side's
/// constant offset (`dst_offset < src_offset`).
#[derive(Clone, Copy)]
struct ShiftedSpan<'a> {
    range: &'a HirRangeBinary,
    dst_offset: i128,
    src_offset: i128,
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
impl ShiftedSpan<'_> {
    fn within_buffer(self, receiver: &HirExpr, buf_counts: &HashMap<LocalId, u64>) -> bool {
        let Self {
            range,
            dst_offset,
            src_offset,
        } = self;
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
}

/// `Some(k)` when `expr` is `induction`, `induction + k`, `k +
/// induction`, or `induction - k` for an integer-literal `k` — an
/// affine index of unit coefficient. `None` for any other shape (a
/// non-affine index, a different local, or a non-unit coefficient).
fn affine_offset(expr: &HirExpr, induction: LocalId) -> Option<i128> {
    if expr.is_local(induction) {
        return Some(0);
    }
    let HirExprKind::ArithBinary(b) = &expr.kind else {
        return None;
    };
    match b.op {
        ArithOp::Add if b.lhs.is_local(induction) => b.rhs.as_int_literal(),
        ArithOp::Add if b.rhs.is_local(induction) => b.lhs.as_int_literal(),
        ArithOp::Sub if b.lhs.is_local(induction) => {
            b.rhs.as_int_literal().and_then(i128::checked_neg)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::stamp::Stamped;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{
        AccessBytes, BoundsCheckPolicy, HirLenSource, IndexSignedness, RangeSignedness,
    };

    use axle_hir::expr::{HirArithBinary, HirIndexExpr};

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// Shaped like the map `axle_sema_facts::place::counts::BufferCounts::trusted`
    /// builds for a binding the body never re-binds.
    fn counts(pairs: &[(u32, u64)]) -> HashMap<LocalId, u64> {
        pairs
            .iter()
            .map(|(id, n)| (LocalId::new(*id), *n))
            .collect()
    }

    fn arr_ty() -> HirType {
        HirType::HeapOwned(Box::new(HirType::I32))
    }

    /// Run the matcher over the loop these tests share: induction `i1`, a
    /// store `dst_recv[dst_idx] = rhs`.
    fn rewrite_move(
        range: &HirRangeBinary,
        dst_recv: &HirExpr,
        dst_idx: &HirExpr,
        rhs: &HirExpr,
        buf_counts: &HashMap<LocalId, u64>,
    ) -> Option<HirStmt> {
        let lp = NormalisedLoop {
            induction: LocalId::new(1),
            range,
            span: sp(),
        };
        let store = IndexedStore {
            receiver: dst_recv,
            idx: dst_idx,
            len_source: HirLenSource::Unknown,
            value: rhs,
        };
        try_rewrite_array_move(lp, &store, buf_counts)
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
        element_load(array_local, idx, HirType::I32)
    }

    fn element_load(array_local: u32, idx: HirExpr, elem: HirType) -> HirExpr {
        let array = HirType::HeapOwned(Box::new(elem.clone()));
        e(
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(local(array_local, array)),
                idx: Box::new(idx),
                idx_signedness: IndexSignedness::default(),
                check: Stamped::conservative(BoundsCheckPolicy::Checked),
                len_source: HirLenSource::Unknown,
                bytes: AccessBytes::default(),
            }),
            elem,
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
        let rewritten = rewrite_move(&range0(7), &dst_recv, &dst_idx, &rhs, &counts(&[(0, 8)]))
            .expect("shift-left same-array move must rewrite");
        let HirStmtKind::ArrayMove(mv) = rewritten.kind else {
            panic!("expected ArrayMove");
        };
        assert_eq!(mv.dst_offset, 0);
        assert_eq!(mv.src_offset, 1);
    }

    /// The sound shift over handles: each slot moved owes a count, which a
    /// `memmove` cannot take, so the loop stays.
    #[test]
    fn test_shift_left_of_counted_handles_is_not_rewritten() {
        let shared = HirType::HeapShared(Box::new(HirType::I32));
        for elem in [shared.clone(), HirType::Nullable(Box::new(shared))] {
            let array = local(0, HirType::HeapOwned(Box::new(elem.clone())));
            let read = element_load(0, induction_plus(1, 1), elem.clone());
            let moved = rewrite_move(
                &range0(7),
                &array,
                &induction_plus(1, 0),
                &read,
                &counts(&[(0, 8)]),
            );
            assert!(moved.is_none(), "{elem:?} must keep its counted loop");
        }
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
            rewrite_move(&range0(7), &dst_recv, &dst_idx, &rhs, &counts(&[(0, 8)])).is_none(),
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
            rewrite_move(&range0(7), &dst_recv, &dst_idx, &rhs, &counts(&[(0, 8)])).is_none(),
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
            rewrite_move(
                &range0(7),
                &dst_recv,
                &dst_idx,
                &rhs,
                &counts(&[(0, 8), (3, 8)])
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
            rewrite_move(&range0(7), &dst_recv, &dst_idx, &rhs, &counts(&[])).is_none(),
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
            rewrite_move(&range0(8), &dst_recv, &dst_idx, &rhs, &counts(&[(0, 8)])).is_none(),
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
            rewrite_move(&range0(7), &dst_recv, &dst_idx, &rhs, &counts(&[(0, 8)])).is_none(),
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
            rewrite_move(
                &runtime_range,
                &dst_recv,
                &dst_idx,
                &rhs,
                &counts(&[(0, 1_000_000)])
            )
            .is_none(),
            "a runtime upper bound cannot be proven in range and must stay a loop"
        );
    }

    /// `lo..=hi` as an inclusive range over literal bounds.
    fn range_incl(lo: i128, hi: i128) -> HirRangeBinary {
        HirRangeBinary {
            inclusive: true,
            lo: Box::new(int_lit(lo)),
            hi: Box::new(int_lit(hi)),
            signedness: RangeSignedness::default(),
        }
    }

    /// `lo..hi` as an exclusive range over literal bounds.
    fn range_excl(lo: i128, hi: i128) -> HirRangeBinary {
        HirRangeBinary {
            inclusive: false,
            lo: Box::new(int_lit(lo)),
            hi: Box::new(int_lit(hi)),
            signedness: RangeSignedness::default(),
        }
    }

    /// `a[i] = a[i + 1]` over `0..=6` reads slot 7 of an eight-slot buffer: the
    /// move fits. Over `0..=7` it reads slot 8, one past the end, and must not fire.
    #[test]
    fn test_array_move_inclusive_span_past_the_buffer_is_not_rewritten() {
        let dst_recv = local(0, arr_ty());
        let dst_idx = induction_plus(1, 0);
        let rhs = index_load(0, induction_plus(1, 1));
        assert!(
            rewrite_move(
                &range_incl(0, 6),
                &dst_recv,
                &dst_idx,
                &rhs,
                &counts(&[(0, 8)])
            )
            .is_some(),
            "an inclusive span reading slot 7 is inside the buffer"
        );
        assert!(
            rewrite_move(
                &range_incl(0, 7),
                &dst_recv,
                &dst_idx,
                &rhs,
                &counts(&[(0, 8)])
            )
            .is_none(),
            "an inclusive span reading slot 8 must not become a memmove"
        );
    }

    /// `a[i - 1] = a[i]` shifts towards the base and is the sound direction;
    /// `a[i] = a[i - 1]` copies the first slot across the whole span, a cascade a
    /// memmove cannot express, and must stay a loop.
    #[test]
    fn test_array_move_backward_shift_keeps_only_the_sound_direction() {
        let sound = rewrite_move(
            &range_excl(1, 8),
            &local(0, arr_ty()),
            &induction_plus(1, -1),
            &index_load(0, induction_plus(1, 0)),
            &counts(&[(0, 8)]),
        )
        .expect("a[i - 1] = a[i] is the sound direction");
        let HirStmtKind::ArrayMove(mv) = sound.kind else {
            panic!("expected ArrayMove");
        };
        assert_eq!(mv.dst_offset, -1, "the destination runs one slot below");
        assert_eq!(mv.src_offset, 0, "the source is the induction slot");
        assert!(
            rewrite_move(
                &range_excl(1, 8),
                &local(0, arr_ty()),
                &induction_plus(1, 0),
                &index_load(0, induction_plus(1, -1)),
                &counts(&[(0, 8)]),
            )
            .is_none(),
            "a[i] = a[i - 1] is a cascade, not a shift"
        );
    }

    /// `a[i] = a[2 * i]` is not a unit-coefficient affine index, so it has no
    /// constant shift and stays a loop. `a[i] = a[i + 1]` over the same range is
    /// the control: the product must not be read as an offset of two.
    #[test]
    fn test_array_move_non_affine_source_index_is_not_rewritten() {
        let doubled = e(
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                op: ArithOp::Mul,
                lhs: Box::new(local(1, HirType::I64)),
                rhs: Box::new(int_lit(2)),
                unified_ty: HirType::I64,
                signedness: Default::default(),
                exactness: Default::default(),
            }),
            HirType::I64,
        );
        assert!(
            rewrite_move(
                &range_excl(0, 3),
                &local(0, arr_ty()),
                &induction_plus(1, 0),
                &index_load(0, doubled),
                &counts(&[(0, 8)]),
            )
            .is_none(),
            "a[2 * i] has no constant offset from the induction"
        );
        assert!(
            rewrite_move(
                &range_excl(0, 3),
                &local(0, arr_ty()),
                &induction_plus(1, 0),
                &index_load(0, induction_plus(1, 1)),
                &counts(&[(0, 8)]),
            )
            .is_some(),
            "a[i + 1] over the same range is the control"
        );
    }
}
