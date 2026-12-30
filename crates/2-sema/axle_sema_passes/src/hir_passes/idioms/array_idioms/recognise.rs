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
use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{ArrayBulkMode, BulkBounds, HirLenSource};

use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue, HirRangeBinary, LiteralRef};
use axle_hir::query::array_fill;
use axle_hir::stmt::{
    FillByte, HirArrayCopyStmt, HirArrayFillStmt, HirBlock, HirStmt, HirStmtKind,
};

use super::{array_move, BodyFacts};

/// A loop normalised to the `(induction, range)` couple every matcher reads,
/// with the span of the statement the rewrite replaces.
///
/// `range` is the (hoistable, unit-ascending) loop range — the for-of
/// iterable's `RangeBinary`, or the C-style header lowered to one by
/// [`super::for_loop`].
#[derive(Clone, Copy)]
pub(super) struct NormalisedLoop<'a> {
    pub(super) induction: LocalId,
    pub(super) range: &'a HirRangeBinary,
    pub(super) span: Span,
}

impl NormalisedLoop<'_> {
    /// The same loop, for a rewrite spanning `span`.
    pub(super) fn with_span(self, span: Span) -> Self {
        Self { span, ..self }
    }

    /// Assemble an `ArrayFill` stmt from the matched pieces. The store's value
    /// stays the original assignment RHS (so the HIR walkers descend into it);
    /// `fill_byte` is the settled memset-byte source codegen reads.
    fn array_fill(
        self,
        store: &IndexedStore<'_>,
        elem_ty: HirType,
        fill_byte: FillByte,
    ) -> HirStmt {
        HirStmt::new(
            HirStmtKind::ArrayFill(HirArrayFillStmt {
                dst: store.receiver.clone(),
                elem_ty,
                range: clone_range(self.range),
                value: store.value.clone(),
                fill_byte,
            }),
            self.span,
        )
    }
}

/// The destination of `receiver[idx] = value`, with the length source the
/// replaced bounds guard read.
#[derive(Clone, Copy)]
pub(super) struct IndexedStore<'a> {
    pub(super) receiver: &'a HirExpr,
    pub(super) idx: &'a HirExpr,
    pub(super) len_source: HirLenSource,
    pub(super) value: &'a HirExpr,
}

impl<'a> IndexedStore<'a> {
    /// The indexed store `assign` performs, or `None` for any other target.
    pub(super) fn of(assign: &'a HirAssignExpr) -> Option<Self> {
        let HirLValue::Index {
            receiver,
            idx,
            len_source,
            ..
        } = &assign.target
        else {
            return None;
        };
        Some(Self {
            receiver,
            idx,
            len_source: *len_source,
            value: &assign.value,
        })
    }
}

/// Extract the body's single statement and delegate to [`recognise_assign`] —
/// the entry the `for-of` and C-style forms reach once they have normalised.
pub(super) fn recognise_fill_or_copy(
    lp: NormalisedLoop<'_>,
    body: &HirBlock,
    facts: &BodyFacts<'_>,
) -> Option<HirStmt> {
    let assign = body.single_assign()?;
    recognise_assign(lp, assign, facts)
}

/// Recognise a single `arr[i] = <fill>` or `dst[i] = src[i]` assignment over the
/// loop's `(induction, range)` couple and return the corresponding `ArrayFill` /
/// `ArrayCopy`, or `None` when the assignment is any other shape. `lp.span` is
/// the synthesised stmt's span.
pub(super) fn recognise_assign(
    lp: NormalisedLoop<'_>,
    assign: &HirAssignExpr,
    facts: &BodyFacts<'_>,
) -> Option<HirStmt> {
    let store = IndexedStore::of(assign)?;
    let NormalisedLoop {
        induction, range, ..
    } = lp;
    let receiver = store.receiver;

    // A same-array affine shift (`a[i + d] = a[i + s]`, `d < s`) does not
    // require `idx` to sit exactly on the induction variable the way the
    // fill/copy fast paths below do, so it is tried first; a `d >= s` (or
    // non-affine) shape simply falls through to them.
    if let Some(mv) = array_move::try_rewrite_array_move(lp, &store, facts.buf_counts) {
        return Some(mv);
    }
    if !store.idx.is_local(induction) {
        return None;
    }
    if let Some(copy) = recognise_copy(lp, &store, facts) {
        return Some(copy);
    }
    if !receiver.ty.is_pointer_like() {
        return None;
    }
    let elem_ty = receiver.ty.peel_indexable()?.clone();

    // Memory-safety gate: the rewrite collapses the loop into one `@llvm.memset`
    // over `[lo, hi)` with no bounds guard, so it fires only when the range is
    // proven within the buffer. The proof reads `buf_counts` — the guard's own
    // `BoundsCheckPolicy` is not stamped yet at this pre-check.
    if !statically_within(receiver, range, facts) {
        return None;
    }

    // Constant-byte memset fast path.
    if let Some(byte) = array_fill::extract_fill_byte(store.value, &elem_ty) {
        return Some(lp.array_fill(&store, elem_ty, FillByte::Const(byte)));
    }

    // Runtime single-byte memset path: a non-constant but loop-invariant
    // value over a one-byte element (`i8` / `bool`). Codegen feeds the
    // value (evaluated once) as the runtime `i8` memset operand.
    if runtime_fill_admissible(store.value, &elem_ty, induction) {
        return Some(lp.array_fill(&store, elem_ty, FillByte::Runtime(store.value.clone())));
    }

    None
}

/// `dst[i] = src[i]` as an `ArrayCopy`, or `None` for any other assignment, for
/// an element a copy has to count ([`bitwise_copied_element`]), or when the two
/// buffers are not provably distinct.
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
    lp: NormalisedLoop<'_>,
    store: &IndexedStore<'_>,
    facts: &BodyFacts<'_>,
) -> Option<HirStmt> {
    let NormalisedLoop {
        induction,
        range,
        span,
    } = lp;
    let receiver = store.receiver;
    let HirExprKind::Index(read) = &store.value.kind else {
        return None;
    };
    if !read.idx.is_local(induction) {
        return None;
    }
    // Any indexable buffer — a pointer-like one or an array with a header or a
    // static count — resolves to its element 0 at codegen.
    let src_recv = read.receiver.as_ref();
    if !src_recv.names_one_buffer() || src_recv.contains_read_of(induction) {
        return None;
    }
    let elem_ty = bitwise_copied_element(&receiver.ty, &src_recv.ty)?.clone();
    if !receivers_provably_distinct(receiver, src_recv, facts) {
        return None;
    }
    let bounds =
        if statically_within(receiver, range, facts) && statically_within(src_recv, range, facts) {
            BulkBounds::Proven
        } else {
            BulkBounds::Checked {
                dst_len: store.len_source,
                src_len: read.len_source,
            }
        };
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
        && !value.contains_read_of(induction)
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
    let Some(d) = dst.reads_local_under_casts() else {
        return false;
    };
    if src
        .reads_local_under_casts()
        .is_some_and(|s| facts.aliases.provably_distinct(d, s))
    {
        return true;
    }
    facts.earlier_decls.contains(&d)
        && facts.aliases.unshared_until_escape(d)
        && !src.contains_read_of(d)
}

/// The proven element count of the buffer `receiver` denotes, or `None`
/// when its size is not statically known at this pass — a runtime-sized
/// `new T[n]`, a borrowed / parameter / field array, or a local whose
/// declaration carried no constant count or which this body re-binds. The
/// count is `HirLocal::static_buf_count` — stamped at HIR-build time for a
/// `T[N]` / `new T[N]` binding with a constant `N` — projected over the
/// bindings the body never re-binds, collected into `buf_counts` and keyed
/// here by the buffer's root local ([`HirExpr::peel_casts`] peels a
/// `Cast` / rebind).
pub(super) fn proven_buffer_count(
    receiver: &HirExpr,
    buf_counts: &HashMap<LocalId, u64>,
) -> Option<u64> {
    buf_counts
        .get(&receiver.reads_local_under_casts()?)
        .copied()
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

/// The element type `dst` and `src` share, when copying one element is copying
/// its bytes and nothing else. The one door every bulk move passes.
///
/// A `Shared<T>` slot holds a count of its own, taken by the `RefcountInc`
/// `refcount_balance` writes in front of each element store. That pass runs
/// after this one and finds no store in a bulk move, so the handles would be
/// duplicated uncounted and freed while still in use. The set refused here is
/// the set that pass counts, [`HirType::is_strong_refcounted`].
pub(super) fn bitwise_copied_element<'t>(dst: &'t HirType, src: &HirType) -> Option<&'t HirType> {
    let element = dst.peel_indexable()?;
    let same = src.peel_indexable() == Some(element);
    (same && !element.is_strong_refcounted()).then_some(element)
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
    // `checked_sub` guards an `(lo=-1, hi=i64::MAX)` pairing that overflows
    // i64 in debug builds: `HirRangeBinary` is permissive enough at
    // construction that the subtraction could trip on a non-idiomatic range.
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
