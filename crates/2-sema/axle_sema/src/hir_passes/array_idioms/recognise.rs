//! The fill/copy shape matcher: turns one `arr[i] = <fill>` or `dst[i] =
//! src[i]` assignment into the corresponding `HirStmtKind::ArrayFill` /
//! `HirStmtKind::ArrayCopy`, given the loop's `(induction, range)`
//! couple already normalised by [`super::for_loop`] (C-style) or read
//! directly off a `for-of` header.
//!
//! Two callers feed [`recognise_assign`]: [`recognise_fill_or_copy`],
//! for a body that is exactly one statement, and
//! [`super::fission::try_peel`], for one statement picked out of a
//! multi-statement body. Both normalise to the same assignment shape
//! before reaching this matcher, so the recognition rules below apply
//! identically either way.

use std::collections::HashMap;

use axle_common::limits::MEMCPY_INLINE_MAX_BYTES;
use axle_diagnostics::Span;
use axle_hir::{
    array_fill, ArrayBulkMode, BulkBounds, FillByte, HirArrayCopyStmt, HirArrayFillStmt,
    HirAssignExpr, HirBlock, HirExpr, HirExprKind, HirLValue, HirLenSource, HirRangeBinary,
    HirStmt, HirStmtKind, HirType, LiteralRef, LocalId,
};

use super::alias::peel_local;
use super::{array_move, BodyFacts};

/// The shared body matcher both loop forms feed once they have
/// normalised to the same `(induction, range)` couple: extracts the
/// body's single statement, then delegates to [`recognise_assign`].
pub(super) fn recognise_fill_or_copy(
    induction: LocalId,
    range: &HirRangeBinary,
    body: &HirBlock,
    span: Span,
    facts: &BodyFacts<'_>,
) -> Option<HirStmt> {
    let assign = single_index_assign(body)?;
    recognise_assign(induction, range, assign, span, facts)
}

/// The shared assignment matcher both [`recognise_fill_or_copy`] (a
/// single-statement body) and [`super::fission::try_peel`] (one
/// statement picked out of a multi-statement body) feed once they have
/// identified a candidate `arr[i] = …` assignment over the loop's
/// `(induction, range)` couple. Recognises a single `arr[i] = <fill>` or
/// `dst[i] = src[i]` assignment and returns the corresponding
/// `ArrayFill` / `ArrayCopy`, or `None` when the assignment is any other
/// shape.
///
/// `range` is the (hoistable, unit-ascending) loop range — the for-of
/// iterable's `RangeBinary`, or the C-style header lowered to one by
/// [`super::for_loop`]. `span` is the synthesised stmt's span.
pub(super) fn recognise_assign(
    induction: LocalId,
    range: &HirRangeBinary,
    assign: &HirAssignExpr,
    span: Span,
    facts: &BodyFacts<'_>,
) -> Option<HirStmt> {
    let (receiver, idx, dst_len) = match &assign.target {
        HirLValue::Index {
            receiver,
            idx,
            len_source,
            ..
        } => (receiver.as_ref(), idx.as_ref(), *len_source),
        _ => return None,
    };

    // A same-array affine shift (`a[i + d] = a[i + s]`, `d < s`) does not
    // require `idx` to sit exactly on the induction variable the way the
    // fill/copy fast paths below do, so it is tried first; a `d >= s` (or
    // non-affine) shape simply falls through to them.
    if let Some(mv) = array_move::try_rewrite_array_move(
        induction,
        range,
        receiver,
        idx,
        &assign.value,
        span,
        facts.buf_counts,
    ) {
        return Some(mv);
    }
    if !is_local_with_id(idx, induction) {
        return None;
    }
    if let Some(copy) = recognise_copy(induction, range, receiver, dst_len, assign, span, facts) {
        return Some(copy);
    }
    if !receiver.ty.is_pointer_like() {
        return None;
    }
    let elem_ty = receiver.ty.peel_indexable()?.clone();

    // Memory-safety gate: the rewrite collapses the whole loop into one
    // `@llvm.memset` over `[lo, hi)`, which — unlike the per-iteration scalar
    // store it replaces — carries NO bounds guard. Rewrite only when sema can
    // prove that range lies within the destination buffer; otherwise the
    // scalar loop is kept, and its `Checked` store traps a genuine
    // out-of-bounds access through `axle_panic_oob`. The per-iteration guard's
    // own `BoundsCheckPolicy` is not yet stamped at this pre-check pass, so the
    // proof reads the buffer's proven element count — the projection of
    // `static_buf_count` over the bindings this body never re-binds, collected
    // into `buf_counts` (CONV-001).
    if !statically_within(receiver, range, facts) {
        return None;
    }

    // Constant-byte memset fast path.
    if let Some(byte) = array_fill::extract_fill_byte(&assign.value, &elem_ty) {
        return Some(make_array_fill(
            receiver,
            elem_ty,
            range,
            &assign.value,
            FillByte::Const(byte),
            span,
        ));
    }

    // Runtime single-byte memset path: a non-constant but loop-invariant
    // value over a one-byte element (`i8` / `bool`). Codegen feeds the
    // value (evaluated once) as the runtime `i8` memset operand.
    if runtime_fill_admissible(&assign.value, &elem_ty, induction) {
        return Some(make_array_fill(
            receiver,
            elem_ty,
            range,
            &assign.value,
            FillByte::Runtime((*assign.value).clone()),
            span,
        ));
    }

    None
}

/// `dst[i] = src[i]` as an `ArrayCopy`, or `None` for any other assignment or
/// when the two buffers are not provably distinct.
///
/// `@llvm.memcpy` is UB on overlapping operands, and an array value is a
/// pointer, so `let b = a; for i { b[i] = a[i] }` would copy a buffer onto
/// itself: the copy is rewritten only when [`receivers_provably_distinct`]
/// holds. Its bounds are [`BulkBounds::Proven`] when the range lies inside
/// both buffers' static counts, else [`BulkBounds::Checked`] against the
/// lengths the two replaced guards read — a copy that would have trapped still
/// traps, before copying rather than after the in-range prefix. The sources are
/// the lowering-time stamps, completed later by `hir_analyses::len_source` by
/// the rule the guards' are; a side that ends `Unknown` had no guard to replace.
fn recognise_copy(
    induction: LocalId,
    range: &HirRangeBinary,
    receiver: &HirExpr,
    dst_len: HirLenSource,
    assign: &HirAssignExpr,
    span: Span,
    facts: &BodyFacts<'_>,
) -> Option<HirStmt> {
    let HirExprKind::Index(read) = &assign.value.kind else {
        return None;
    };
    if !is_local_with_id(&read.idx, induction) {
        return None;
    }
    // Any indexable buffer — a pointer-like one or an array with a header or a
    // static count — resolves to its element 0 at codegen.
    let src_recv = read.receiver.as_ref();
    if !src_recv.names_one_buffer() || super::references_local(src_recv, induction) {
        return None;
    }
    if !same_element_type(&receiver.ty, &src_recv.ty) {
        return None;
    }
    if !receivers_provably_distinct(receiver, src_recv, facts) {
        return None;
    }
    let bounds =
        if statically_within(receiver, range, facts) && statically_within(src_recv, range, facts) {
            BulkBounds::Proven
        } else {
            BulkBounds::Checked {
                dst_len,
                src_len: read.len_source,
            }
        };
    let elem_ty = receiver.ty.peel_indexable()?.clone();
    let lower_mode = pick_bulk_mode(range, &elem_ty);
    Some(HirStmt::new(
        HirStmtKind::ArrayCopy(HirArrayCopyStmt {
            dst: receiver.clone(),
            src: src_recv.clone(),
            elem_ty,
            range: clone_range(range),
            lower_mode,
            bounds,
        }),
        span,
    ))
}

/// Whether `range` lies inside the static element count of `receiver`'s
/// buffer (see [`proven_buffer_count`]).
fn statically_within(receiver: &HirExpr, range: &HirRangeBinary, facts: &BodyFacts<'_>) -> bool {
    proven_buffer_count(receiver, facts.buf_counts).is_some_and(|n| range_within_buffer(range, n))
}

/// Assemble an `ArrayFill` stmt from the matched pieces. `value` keeps
/// the original assignment RHS (so the HIR walkers descend into it);
/// `fill_byte` is the settled memset-byte source codegen reads.
fn make_array_fill(
    receiver: &HirExpr,
    elem_ty: HirType,
    range: &HirRangeBinary,
    value: &HirExpr,
    fill_byte: FillByte,
    span: Span,
) -> HirStmt {
    HirStmt::new(
        HirStmtKind::ArrayFill(HirArrayFillStmt {
            dst: receiver.clone(),
            elem_ty,
            range: clone_range(range),
            value: value.clone(),
            fill_byte,
        }),
        span,
    )
}

/// A runtime (non-constant) fill byte is admissible only when
/// `@llvm.memset` can carry it in a single call: the element must be
/// one byte wide (`storage_byte_size == 1`, i.e. `i8` / `bool`) and the
/// value must be loop-invariant, so evaluating it once before the memset
/// preserves the loop's semantics.
///
/// The value is required to be a *pure arithmetic leaf* — a tree of
/// locals / params / literals / arithmetic (no memory load, call, or
/// allocation). That rules out per-iteration variation and side effects
/// in one predicate, and keeps the byte a self-contained scalar codegen
/// lowers directly (no field / index load whose analysis stamps would
/// have to travel onto the codegen-only `FillByte::Runtime` copy).
/// Reading the induction variable is the one remaining way a pure leaf
/// could vary, so it is excluded explicitly.
fn runtime_fill_admissible(value: &HirExpr, elem_ty: &HirType, induction: LocalId) -> bool {
    array_fill::storage_byte_size(elem_ty) == Some(1)
        && value.is_pure_arith_leaf()
        && !super::references_local(value, induction)
}

/// `true` when the `dst` and `src` array receivers are provably distinct
/// buffers. Two ways, both conservative — anything unproven answers `false`
/// (assume overlap, keep the loop):
///
/// - both are bare local reads (`Cast`/rebind peeled) whose `AliasMap` roots
///   are different fresh allocations;
/// - `dst` is a fresh allocation declared earlier in the loop's own block and
///   named nowhere but as an indexed receiver until its one escape, after the
///   copy ([`AliasMap::unshared_until_escape`]), and `src` does not name it.
///   Until it escapes nothing else holds that buffer, so no source can be it.
///   The declaration being a sibling is what makes "before" mean every
///   execution: a loop around both re-declares the buffer each time round.
fn receivers_provably_distinct(dst: &HirExpr, src: &HirExpr, facts: &BodyFacts<'_>) -> bool {
    let Some(d) = peel_local(dst) else {
        return false;
    };
    if peel_local(src).is_some_and(|s| facts.aliases.provably_distinct(d.0, s.0)) {
        return true;
    }
    facts.earlier_decls.contains(&d)
        && facts.aliases.unshared_until_escape(d.0)
        && !super::references_local(src, d)
}

/// The proven element count of the buffer `receiver` denotes, or `None`
/// when its size is not statically known at this pass — a runtime-sized
/// `malloc<T>(n)`, a borrowed / parameter / field array, or a local whose
/// declaration carried no constant count or which this body re-binds. The
/// count is `HirLocal::static_buf_count` — stamped at HIR-build time for a
/// `T[N]` / `malloc<T>(N)` binding with a constant `N` — projected over the
/// bindings the body never re-binds, collected into `buf_counts` and keyed
/// here by the buffer's root local ([`super::alias::peel_local`] peels a
/// `Cast` / rebind).
pub(super) fn proven_buffer_count(
    receiver: &HirExpr,
    buf_counts: &HashMap<LocalId, u64>,
) -> Option<u64> {
    buf_counts.get(&peel_local(receiver)?).copied()
}

/// `true` when every element index a fill/copy over `range` touches is a
/// valid slot of a `count`-element buffer — i.e. `[lo, hi)` (or the
/// inclusive `[lo, hi]`) lies within `[0, count)`. Requires literal,
/// non-negative, ascending bounds; a runtime or reversed bound cannot be
/// proven in range here and keeps the guarded scalar loop (which traps a
/// genuine out-of-bounds access) in place.
pub(super) fn range_within_buffer(range: &HirRangeBinary, count: u64) -> bool {
    let (Some(lo), Some(hi)) = (range.lo.as_int_literal(), range.hi.as_int_literal()) else {
        return false;
    };
    if lo < 0 || hi < lo {
        return false;
    }
    // Highest element index written is `hi - 1` for the exclusive `[lo,
    // hi)` and `hi` for the inclusive `[lo, hi]`; the buffer holds slots
    // `0..count`, so the exclusive bound needs `hi <= count` and the
    // inclusive one `hi < count`.
    if range.inclusive {
        (hi as u64) < count
    } else {
        (hi as u64) <= count
    }
}

fn single_index_assign(body: &HirBlock) -> Option<&HirAssignExpr> {
    if body.stmts.len() != 1 || body.result.is_some() {
        return None;
    }
    let stmt = &body.stmts[0];
    let expr = match &stmt.kind {
        HirStmtKind::Expression(e) => e,
        _ => return None,
    };
    match &expr.kind {
        HirExprKind::Assign(a) => Some(a),
        _ => None,
    }
}

pub(super) fn is_local_with_id(expr: &HirExpr, target: LocalId) -> bool {
    matches!(&expr.kind, HirExprKind::Local(id) if *id == target)
}

pub(super) fn same_element_type(a: &HirType, b: &HirType) -> bool {
    let Some(ea) = a.peel_indexable() else {
        return false;
    };
    let Some(eb) = b.peel_indexable() else {
        return false;
    };
    ea == eb
}

pub(super) fn clone_range(r: &HirRangeBinary) -> HirRangeBinary {
    HirRangeBinary {
        inclusive: r.inclusive,
        lo: r.lo.clone(),
        hi: r.hi.clone(),
        signedness: r.signedness,
    }
}

/// Pick the `ArrayBulkMode` codegen will emit for an `ArrayCopy`.
/// Returns `Inline { bytes }` when sema can prove a static byte
/// count of `1..=MEMCPY_INLINE_MAX_BYTES` ; the codegen path then
/// routes through `@llvm.memcpy.inline`. Falls back to
/// `RuntimeIntrinsic` for dynamic bounds, zero-byte ranges, oversized
/// counts, and non-primitive elements whose storage size sema can't
/// fold here.
fn pick_bulk_mode(range: &HirRangeBinary, elem_ty: &HirType) -> ArrayBulkMode {
    let lo = range.lo.as_literal().and_then(const_int);
    let hi = range.hi.as_literal().and_then(const_int);
    let (Some(lo), Some(hi)) = (lo, hi) else {
        return ArrayBulkMode::RuntimeIntrinsic;
    };
    // `checked_sub` guards against an `(lo=-1, hi=i64::MAX)` pairing
    // that overflows i64 in debug builds. Idiomatic Axle ranges are
    // non-negative and small, but `HirRangeBinary` is permissive
    // enough at construction that the i64 subtraction could trip
    // without this guard.
    let Some(raw_diff) = hi.checked_sub(lo) else {
        return ArrayBulkMode::RuntimeIntrinsic;
    };
    if raw_diff < 0 {
        return ArrayBulkMode::RuntimeIntrinsic;
    }
    let raw_count = raw_diff as u64;
    let count = if range.inclusive {
        raw_count.saturating_add(1)
    } else {
        raw_count
    };
    let Some(elem_bytes) = array_fill::storage_byte_size(elem_ty) else {
        return ArrayBulkMode::RuntimeIntrinsic;
    };
    let Some(total) = (elem_bytes as u64).checked_mul(count) else {
        return ArrayBulkMode::RuntimeIntrinsic;
    };
    if total == 0 || total > MEMCPY_INLINE_MAX_BYTES {
        return ArrayBulkMode::RuntimeIntrinsic;
    }
    ArrayBulkMode::Inline {
        bytes: total as u32,
    }
}

fn const_int(lit: LiteralRef) -> Option<i128> {
    match lit {
        LiteralRef::Int(n) => Some(n),
        _ => None,
    }
}
