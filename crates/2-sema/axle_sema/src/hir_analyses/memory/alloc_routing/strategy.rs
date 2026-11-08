//! Pure classifier: an allocation site's HIR shape and the configured
//! thresholds decide the [`HirAllocStrategy`] codegen emits, so codegen
//! dispatches on the stamped variant and never routes itself.
//!
//! The waterfall:
//!
//! 1. `T[N](v)` with constant `N` and element size, `N * size ≤
//!    STACK_ALLOC_BYTES_MAX`, byte-replicable fill → `StackAlloca`.
//! 2. `T[N](0)`, both constants, total `≥ HUGE_PAGE_MIN_BYTES` → `HugeCalloc`.
//! 3. `T[N](0)`, both constants, below that → `LibcCalloc`.
//! 4. `T[N](v)` (non-zero fill, both constants) → `HugeAlloc`; `new T[N]` with
//!    constant total `≥ HUGE_PAGE_MIN_BYTES` → `HugeCalloc` while its slots must
//!    start zeroed, `HugeAlloc` once `unzeroed_alloc` proved them overwritten.
//! 5. Everything else → `LibcMalloc`.
//!
//! `new T[N]` has a rung ahead of these: a constant-count buffer of plain
//! scalars confined to its frame and fitting `STACK_ALLOC_BYTES_MAX` is
//! `StackAlloca`. The allocation site and the scope-exit release both ask
//! [`decide_new_array`], so a buffer placed in the frame is one nothing frees.
//!
//! Shared, arena and FFI-handle allocations route to their dedicated variant.

use axle_common::limits::{ARRAY_HEADER_SIZE, HUGE_PAGE_MIN_BYTES, STACK_ALLOC_BYTES_MAX};
use axle_hir::decision::{record, Blocker, Decision, Outcome, Subject};
use axle_hir::{
    ArrayCountCheck, DataInit, HirAllocStrategy, HirExpr, HirExprKind, HirNewArray, HirType, Reason,
};

use super::fill_tier;

/// Scope-exit drop plan for a heap **array buffer** local — the
/// `drop_insertion` pass reads this (via [`classify_array_buffer_init`])
/// to free `T[N](v)` / `new T[n]` locals that otherwise leak. `None`
/// from the classifier means "do not free at scope exit" (stack-promoted
/// alloca, arena buffer, or an unknown-size huge buffer — leak rather
/// than risk a wrong free).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ArrayBufferDrop {
    /// `true` for `new T[n]` (a `[capacity|length]` header precedes
    /// the data → free base is `ptr - ARRAY_HEADER_SIZE`); `false` for
    /// `T[N](v)` (no header → free base is `ptr`).
    pub has_header: bool,
    /// `Some(byte_size)` for the huge (mmap) tier → free via
    /// `__axle_runtime_huge_free(base, byte_size)` (munmap); `None` for
    /// the libc tier → `libc::free(base)`. The size is the exact
    /// original allocation (`count * elem + header`), so the munmap
    /// length matches the mmap.
    pub huge_size: Option<u64>,
}

/// Classify a local's init expression into a scope-exit array-buffer
/// drop plan, or `None` when it is not a heap array buffer to free
/// (stack-promoted, arena, or not an array allocation). Reuses the same
/// pure tier classifiers `alloc_routing` stamps in phase 5, so the
/// free-site decision can never drift from the alloc-site one.
pub(crate) fn classify_array_buffer_init(init: &HirExpr) -> Option<ArrayBufferDrop> {
    match &init.kind {
        HirExprKind::ArrayRepeat {
            value,
            count,
            uninit_ok,
            headered,
            ..
        } => buffer_drop(
            decide_array_repeat(value, count, *uninit_ok, *headered),
            const_count(count),
            value.ty.storage_size_bytes(),
            // A `headered` buffer carries the `[capacity|length]` prefix, so
            // its free base is `ptr - ARRAY_HEADER_SIZE` — exactly like a
            // `new T[n]` local. A plain (headerless) `T[N]` frees at `ptr`.
            *headered,
        ),
        // A shared array is released by its handle's count, never by a
        // scope-exit free of the binding.
        HirExprKind::NewArray(_) if ArrayHolder::of(&init.ty) == ArrayHolder::Shared => None,
        HirExprKind::NewArray(m) => buffer_drop(
            decide_new_array(m, ArrayHolder::Owned).0,
            const_count(&m.count),
            m.elem.storage_size_bytes(),
            true,
        ),
        // A dynamic `T[]` literal is a header-bearing libc-heap buffer whose free base
        // is `ptr - ARRAY_HEADER_SIZE`, exactly like `new T[n]`. Sema restricts it to
        // scalar / trait elements, so `DropArray` frees the buffer once with no per-slot teardown.
        HirExprKind::HeapArrayInit {
            elements, strategy, ..
        } => buffer_drop(
            *strategy,
            Some(elements.len() as u64),
            init.ty.array_element().and_then(|e| e.storage_size_bytes()),
            true,
        ),
        // A spread/concat result is a header-bearing libc-heap buffer whose free base is
        // `ptr - ARRAY_HEADER_SIZE`, exactly like `new T[n]`. Its total is a runtime
        // value, so the huge tier never applies — `buffer_drop` yields a header-bearing
        // libc-free plan, and per-slot cleanup is classified off the element type.
        HirExprKind::ArrayConcat { strategy, .. } => buffer_drop(*strategy, None, None, true),
        _ => None,
    }
}

/// The drop plan of a `new T[k]` whose count is a compile-time constant and
/// whose tier sema stamped as libc, or `None` for every other allocation.
///
/// The one buffer whose allocator is a fact of its initialiser: a constant count
/// below the huge threshold can only have come from `malloc`, so the matching
/// release is the libc `free` that LLVM pairs with it. A dynamic count, a huge
/// constant and a shared array keep the tier dispatcher, which reads the tier
/// off the buffer's own header.
pub(crate) fn classify_constant_libc_buffer(init: &HirExpr) -> Option<ArrayBufferDrop> {
    let HirExprKind::NewArray(m) = &init.kind else {
        return None;
    };
    const_count(&m.count)
        .and_then(|_| classify_array_buffer_init(init))
        .filter(|plan| plan.huge_size.is_none())
}

/// `true` when `init` allocates its buffer in the frame — a `new T[k]`
/// routed to [`HirAllocStrategy::StackAlloca`].
///
/// The release side's question: such a buffer is reclaimed when the frame pops,
/// so a binding it initialises owes no release at all. Asked of the same
/// classifier the allocation site reads, never of the stamp alone, so the two
/// cannot disagree about a stamped node whose shape the tier declines.
pub(crate) fn allocates_in_frame(init: &HirExpr) -> bool {
    let HirExprKind::NewArray(m) = &init.kind else {
        return false;
    };
    decide_new_array(m, ArrayHolder::of(&init.ty)).0 == HirAllocStrategy::StackAlloca
}

/// Alloc tier for an [`HirExprKind::ArrayConcat`]. A spread/concat total is
/// never a compile-time constant (each spread contributes a runtime
/// length), so the huge tier — which sema can only prove for a constant
/// total — can never apply: always the header-bearing libc-heap path. The
/// actual libc-vs-huge tier is chosen at run time inside
/// `new_array_core`, and the matching free is tier-agnostic (reads the
/// capacity header). This keeps a runtime-sized concat from bypassing the
/// static byte-size threshold the tier decision rests on.
pub(super) fn decide_array_concat() -> HirAllocStrategy {
    HirAllocStrategy::LibcMalloc
}

fn buffer_drop(
    strat: HirAllocStrategy,
    count: Option<u64>,
    elem_size: Option<u64>,
    has_header: bool,
) -> Option<ArrayBufferDrop> {
    match strat {
        // Stack alloca → reclaimed by the frame; arena → reset; the
        // others never back an array buffer init. Never freed here.
        HirAllocStrategy::StackAlloca
        | HirAllocStrategy::ArenaBump
        | HirAllocStrategy::SharedAlloc
        | HirAllocStrategy::StdlibFfiHandle => None,
        HirAllocStrategy::LibcMalloc | HirAllocStrategy::LibcCalloc => Some(ArrayBufferDrop {
            has_header,
            huge_size: None,
        }),
        HirAllocStrategy::HugeAlloc | HirAllocStrategy::HugeCalloc => {
            // Huge fires only on constant N, so the size is known. If it
            // somehow isn't, return `None` (leak) rather than risk a
            // `libc::free` on an mmap'd buffer (deallocator-mismatch UB).
            let payload = count.zip(elem_size).and_then(|(c, e)| e.checked_mul(c))?;
            let total = payload.checked_add(if has_header { ARRAY_HEADER_SIZE } else { 0 })?;
            Some(ArrayBufferDrop {
                has_header,
                huge_size: Some(total),
            })
        }
    }
}

/// Whether an allocation of `total_bytes` routes to the huge-page
/// allocator.
pub(super) fn use_huge_allocator(total_bytes: u64) -> bool {
    total_bytes >= HUGE_PAGE_MIN_BYTES
}

/// Extract a non-negative constant count from a HIR expression
/// (zero included), or `None` for dynamic / negative / non-literal
/// counts.
pub(super) fn const_count(expr: &HirExpr) -> Option<u64> {
    expr.as_int_literal().filter(|n| *n >= 0).map(|n| n as u64)
}

/// Extract the repeating byte of a constant fill value, or `None` for
/// non-constant / non-replicable patterns. This is the single
/// byte-replicability decision: its result is stamped on the
/// `ArrayRepeat` node's `fill_byte` field and codegen reads it to pick
/// the `memset` fast path vs the open-coded element loop — it does not
/// re-classify the lowered value (CONV-001). It also feeds
/// [`decide_array_repeat`]'s stack/calloc/malloc tier choice.
pub(super) fn byte_replicable_fill_byte(value: &HirExpr) -> Option<u8> {
    let (raw, width) = match &value.kind {
        HirExprKind::IntLiteral(n) => (*n as u64, value.ty.storage_bit_width()?),
        HirExprKind::BoolLiteral(b) => (if *b { 1 } else { 0 }, u8::BITS),
        HirExprKind::CharLiteral(c) => (*c as u32 as u64, u32::BITS),
        // IEEE-754: `+0.0 == -0.0` but their bit patterns differ (the sign bit of
        // `-0.0` is set), so only `+0.0` is byte-replicable. Without this gate sema
        // would stamp a uniform `fill_byte` on a `f64[N](-0.0)` whose bytes are not.
        HirExprKind::FloatLiteral(f) if *f == 0.0 && !f.is_sign_negative() => {
            return Some(0);
        }
        HirExprKind::NullLiteral => return Some(0),
        _ => return None,
    };
    if width == 0 || width > u64::BITS {
        return None;
    }
    let lowest = (raw & 0xFF) as u8;
    let bytes = (width / u8::BITS).max(1);
    let mut tiled: u64 = 0;
    for i in 0..bytes {
        tiled |= (lowest as u64) << (i * u8::BITS);
    }
    let mask = if width >= u64::BITS {
        u64::MAX
    } else {
        (1u64 << width) - 1
    };
    if (raw & mask) == (tiled & mask) {
        Some(lowest)
    } else {
        None
    }
}

/// `true` when flipping `uninit_ok` on this `ArrayRepeat` still leaves the
/// buffer on a tier `drop_insertion` frees at scope exit
/// ([`classify_array_buffer_init`] returns `Some` for the post-flip shape).
///
/// `unzeroed_alloc` asks before setting `uninit_ok`: dropping the zero-fill is
/// sound only for a heap buffer that is freed. A buffer staying on
/// `StackAlloca` (or any tier `buffer_drop` answers `None` for) keeps its
/// fill, since `drop_insertion` registered no free for it. The same tier
/// classifiers keep this guard in step with the free-site decision.
pub(crate) fn array_repeat_freed_when_uninit(value: &HirExpr, count: &HirExpr) -> bool {
    // Evaluate the *pre-flip* tier (`uninit_ok = false`) — the exact shape
    // `drop_insertion` classified when it decided whether to register a free. A
    // `StackAlloca` buffer there got no free, so a flip-then-malloc would leak; only a
    // tier `buffer_drop` frees is safe to flip.
    let strat = decide_array_repeat(value, count, false, false);
    buffer_drop(
        strat,
        const_count(count),
        value.ty.storage_size_bytes(),
        false,
    )
    .is_some()
}

/// Decide the strategy for `HirExprKind::ArrayRepeat { value, count, uninit_ok, .. }`.
///
/// `value.ty` is the element type *before* storage widening — the
/// classifier uses [`HirType::storage_size_bytes`] which accounts for
/// the widening (`Bool` → 1 byte, `Char` → 4 bytes, …).
pub(super) fn decide_array_repeat(
    value: &HirExpr,
    count: &HirExpr,
    uninit_ok: bool,
    headered: bool,
) -> HirAllocStrategy {
    // A `headered` store into a dynamic `T[]` slot takes the libc-heap-with-header path:
    // the buffer must survive the frame (never `StackAlloca`) and its `[capacity|length]`
    // header is laid out by `new_array`. `libc::free`, not `munmap`, releases it, so the
    // huge tier is not taken here.
    if headered {
        return HirAllocStrategy::LibcMalloc;
    }
    let (Some(count_const), Some(elem_size)) = (const_count(count), value.ty.storage_size_bytes())
    else {
        return HirAllocStrategy::LibcMalloc;
    };
    let Some(total) = elem_size.checked_mul(count_const) else {
        return HirAllocStrategy::LibcMalloc;
    };

    // `uninit_ok` (set by `unzeroed_alloc`) skips the fill entirely.
    // Routing becomes a plain malloc / huge_alloc decision.
    if uninit_ok {
        if use_huge_allocator(total) {
            return HirAllocStrategy::HugeAlloc;
        }
        return HirAllocStrategy::LibcMalloc;
    }

    let fill_byte = byte_replicable_fill_byte(value);
    let zero_fill = fill_byte == Some(0);

    // Stack-alloca fast path: byte-replicable fill + total ≤ stack
    // threshold. Codegen mirrors this exact precondition via
    // `byte_replicable_fill_byte` + `total <= STACK_ALLOC_BYTES_MAX`.
    if fill_byte.is_some() && total <= STACK_ALLOC_BYTES_MAX {
        return HirAllocStrategy::StackAlloca;
    }
    // Zero-fill above stack threshold → calloc tier.
    if zero_fill {
        if use_huge_allocator(total) {
            return HirAllocStrategy::HugeCalloc;
        }
        return HirAllocStrategy::LibcCalloc;
    }
    // Non-zero fill (replicable or otherwise) above the stack
    // threshold: codegen takes the malloc + memset / open-coded
    // loop path. Pick the alloc tier on size.
    if use_huge_allocator(total) {
        HirAllocStrategy::HugeAlloc
    } else {
        HirAllocStrategy::LibcMalloc
    }
}

/// Who releases the buffer a `new T[n]` allocates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArrayHolder {
    /// A plain array binding or field: its tier is the one its size routes to.
    Owned,
    /// A `Shared<T[]>` handle (`share new T[n]`): the block comes
    /// from the shared tier, whatever size would route an owned buffer, so the
    /// count sits in front of it.
    Shared,
}

impl ArrayHolder {
    /// The holder the allocation's own type names.
    pub(crate) fn of(ty: &HirType) -> Self {
        if matches!(ty, HirType::HeapShared(_)) {
            ArrayHolder::Shared
        } else {
            ArrayHolder::Owned
        }
    }
}

/// Decide the strategy + runtime guard for `new T[count]`.
///
/// The huge-page tier compares the **payload** size (`elem_size * count`)
/// against the threshold, not the allocation (`payload + ARRAY_HEADER_SIZE`).
/// Pairing stays safe because `payload ≥ THRESH ⇒ payload + header ≥ THRESH`:
/// a payload routed to `HugeAlloc` is freed via the huge path and one kept on
/// `LibcMalloc` via `libc::free`. A payload within one header of the threshold
/// stays on libc, a heuristic boundary only.
pub(super) fn decide_new_array(
    m: &HirNewArray,
    holder: ArrayHolder,
) -> (HirAllocStrategy, ArrayCountCheck) {
    let runtime_check = if m.count.as_int_literal().is_some_and(|n| n >= 0) {
        ArrayCountCheck::None
    } else {
        ArrayCountCheck::RequireNonNegative
    };
    if holder == ArrayHolder::Shared {
        let node = m.count.id;
        record(move || Decision {
            pass: "alloc_routing",
            function: None,
            node: Some(node),
            subject: Subject::AllocationTier,
            outcome: Outcome::Applied(Reason::SharedHandleHoldsTheArray),
            detail: format!("{:?}, {runtime_check:?}", HirAllocStrategy::SharedAlloc),
        });
        return (HirAllocStrategy::SharedAlloc, runtime_check);
    }
    // The frame holds a buffer the escape stamp confined to it. The node's own
    // question, so the tier here and the release `drop_insertion` withholds read
    // one answer; a literal count is non-negative, so no runtime guard follows.
    if m.lives_in_frame() {
        let node = m.count.id;
        record(move || Decision {
            pass: "alloc_routing",
            function: None,
            node: Some(node),
            subject: Subject::AllocationTier,
            outcome: Outcome::Applied(Reason::FrameConfinedBuffer),
            detail: format!(
                "{:?}, {:?}",
                HirAllocStrategy::StackAlloca,
                ArrayCountCheck::None
            ),
        });
        return (HirAllocStrategy::StackAlloca, ArrayCountCheck::None);
    }
    let strategy = match (const_count(&m.count), m.elem.storage_size_bytes()) {
        (Some(count_const), Some(elem_size)) => match elem_size.checked_mul(count_const) {
            // A zeroed buffer takes the calloc flavour: fresh kernel pages are
            // already zero, so the tier clears nothing a `memset` would fault in.
            Some(total) if use_huge_allocator(total) => match m.data_init {
                DataInit::Zeroed => HirAllocStrategy::HugeCalloc,
                DataInit::Unzeroed => HirAllocStrategy::HugeAlloc,
            },
            // Below the threshold, or a `count * elem_size` that overflows `u64`. The
            // overflow lands on libc deliberately: the huge tier's free needs the exact
            // original size an overflowed product lacks. Such a count never reaches an
            // allocator — `hir_checks::allocation_count` refuses a total the compiler cannot compute.
            Some(_) | None => HirAllocStrategy::LibcMalloc,
        },
        // A dynamic count or an unsized element: the total is not a
        // compile-time constant, so the huge tier — which sema can only prove
        // for a constant total — cannot apply.
        (None, _) | (_, None) => HirAllocStrategy::LibcMalloc,
    };
    let strategy = fill_tier::zeroed_libc_buffer_takes_calloc(strategy, m);
    // Recorded on every path. A buffer that stayed on libc when a reader
    // expected the huge tier left nothing behind saying which half of the
    // premise — a constant count, a sized element — was missing.
    let is_huge = matches!(
        strategy,
        HirAllocStrategy::HugeAlloc | HirAllocStrategy::HugeCalloc
    );
    let static_total = const_count(&m.count).is_some() && m.elem.storage_size_bytes().is_some();
    // The count expression anchors the verdict: it is the node the caller
    // wrote and the one whose shape decided the tier.
    let node = m.count.id;
    record(move || Decision {
        pass: "alloc_routing",
        function: None,
        node: Some(node),
        subject: Subject::AllocationTier,
        outcome: if is_huge {
            Outcome::Applied(Reason::HugeTierExactSize)
        } else if static_total {
            // A known total that simply sits below the threshold is not a
            // missing premise; it is the threshold answering.
            Outcome::Applied(Reason::DeclaringInitConstCount)
        } else {
            Outcome::Declined(Blocker::SizeNotStatic)
        },
        detail: format!("{strategy:?}, {runtime_check:?}"),
    });
    (strategy, runtime_check)
}

#[cfg(test)]
mod tests {
    use axle_common::abi::symbol::HUGE_PAGE_MIN_BYTES;
    use axle_diagnostics::Span;
    use axle_hir::{DataInit, FrameConfinement, HirNodeId, HirType, LocalId};

    use super::*;

    fn decide_new_array_owned(m: &HirNewArray) -> (HirAllocStrategy, ArrayCountCheck) {
        decide_new_array(m, ArrayHolder::Owned)
    }

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn int_lit(n: i128) -> HirExpr {
        expr(HirType::I64, HirExprKind::IntLiteral(n))
    }

    fn dynamic_count() -> HirExpr {
        expr(HirType::I64, HirExprKind::Local(LocalId::new(0)))
    }

    #[test]
    fn test_decide_array_repeat_small_zero_fill_is_stack_alloca() {
        // `i64[8](0)` — 64 bytes, byte-replicable fill → the stack tier.
        let strat = decide_array_repeat(&int_lit(0), &int_lit(8), false, false);
        assert_eq!(strat, HirAllocStrategy::StackAlloca);
    }

    #[test]
    fn test_decide_array_repeat_headered_forces_libc_malloc_not_stack() {
        // `i64[8](0)` into a dynamic `T[]` slot: the same shape that routes
        // to `StackAlloca` when headerless MUST take the libc-heap-with-header
        // tier, never the stack (the buffer has to outlive the frame and its
        // `FreeArray` releases it via `libc::free`).
        //
        // A second pass rests on this one: `hir_analyses::len_source` downgrades a
        // re-bound buffer local to `HirLenSource::Header`, so codegen reads the count
        // from the `[capacity | length]` prefix at `ptr - 8` — truthful only because a
        // re-bindable slot is a dynamic `T[]`, hence headered, hence routed here.
        let strat = decide_array_repeat(&int_lit(0), &int_lit(8), false, true);
        assert_eq!(strat, HirAllocStrategy::LibcMalloc);
    }

    #[test]
    fn test_classify_array_buffer_init_headered_repeat_frees_with_header() {
        // A `headered` `ArrayRepeat` local frees at `ptr - ARRAY_HEADER_SIZE`,
        // exactly like a `new T[n]` buffer — the field/local teardown and
        // the allocation must agree on the header offset.
        let init = expr(
            HirType::HeapOwned(Box::new(HirType::I32)),
            HirExprKind::ArrayRepeat {
                value: Box::new(int_lit(0)),
                count: Box::new(int_lit(8)),
                uninit_ok: false,
                strategy: HirAllocStrategy::LibcMalloc,
                fill_byte: None,
                headered: true,
            },
        );
        assert_eq!(
            classify_array_buffer_init(&init),
            Some(ArrayBufferDrop {
                has_header: true,
                huge_size: None,
            })
        );
    }

    #[test]
    fn test_decide_array_repeat_dynamic_count_is_libc_malloc() {
        // `i64[n](0)` — a dynamic count must never stack-alloca: the
        // frame size is fixed at compile time.
        let strat = decide_array_repeat(&int_lit(0), &dynamic_count(), false, false);
        assert_eq!(strat, HirAllocStrategy::LibcMalloc);
    }

    #[test]
    fn test_decide_array_repeat_zero_fill_above_stack_cap_is_libc_calloc() {
        // One element past the stack cap → the calloc tier (still below
        // the huge-page floor by the limits ordering invariant).
        let count = (STACK_ALLOC_BYTES_MAX / 8 + 1) as i128;
        let strat = decide_array_repeat(&int_lit(0), &int_lit(count), false, false);
        assert_eq!(strat, HirAllocStrategy::LibcCalloc);
    }

    #[test]
    fn test_decide_array_repeat_huge_zero_fill_is_huge_calloc() {
        let count = (HUGE_PAGE_MIN_BYTES / 8) as i128;
        let strat = decide_array_repeat(&int_lit(0), &int_lit(count), false, false);
        assert_eq!(strat, HirAllocStrategy::HugeCalloc);
    }

    #[test]
    fn test_decide_array_repeat_negative_zero_float_fill_is_not_stack_alloca() {
        // `-0.0 == 0.0` but its sign bit makes it non-byte-replicable;
        // stamping StackAlloca here would desync from codegen's fill
        // check (which rejects the pattern).
        let value = expr(HirType::F64, HirExprKind::FloatLiteral(-0.0));
        let strat = decide_array_repeat(&value, &int_lit(8), false, false);
        assert_eq!(strat, HirAllocStrategy::LibcMalloc);
    }

    fn new_array(count: HirExpr) -> HirNewArray {
        HirNewArray {
            elem: HirType::I64,
            count: Box::new(count),
            strategy: HirAllocStrategy::LibcMalloc,
            runtime_check: ArrayCountCheck::RequireNonNegative,
            data_init: DataInit::default(),
            supersedes: None,
            confinement: FrameConfinement::default(),
        }
    }

    /// A `new i64[count]` the escape stamp confined to its frame.
    fn confined_new_array(count: HirExpr) -> HirNewArray {
        let mut m = new_array(count);
        m.set_confinement(FrameConfinement::Confined);
        m
    }

    #[test]
    fn test_decide_new_array_positive_literal_count_skips_guard() {
        // `new i64[4]` — provably non-negative count → no runtime guard.
        let (strat, check) = decide_new_array_owned(&new_array(int_lit(4)));
        assert_eq!(strat, HirAllocStrategy::LibcCalloc);
        assert_eq!(check, ArrayCountCheck::None);
    }

    #[test]
    fn test_decide_new_array_zero_literal_count_skips_guard() {
        // `new i64[0]` — a literal zero is a valid empty allocation
        // (header-only buffer), known non-negative → no runtime guard.
        let (strat, check) = decide_new_array_owned(&new_array(int_lit(0)));
        assert_eq!(strat, HirAllocStrategy::LibcCalloc);
        assert_eq!(check, ArrayCountCheck::None);
    }

    #[test]
    fn test_decide_new_array_dynamic_count_keeps_nonneg_guard() {
        // `new i64[n]` — sema cannot prove `n >= 0`, so codegen must
        // emit the guard; eliding it would let a negative count reach
        // malloc and underflow the byte-size product.
        let (strat, check) = decide_new_array_owned(&new_array(dynamic_count()));
        assert_eq!(strat, HirAllocStrategy::LibcCalloc);
        assert_eq!(check, ArrayCountCheck::RequireNonNegative);
    }

    fn array_repeat_init(value: HirExpr, count: HirExpr) -> HirExpr {
        expr(
            HirType::Ptr(Some(Box::new(HirType::I64))),
            HirExprKind::ArrayRepeat {
                value: Box::new(value),
                count: Box::new(count),
                uninit_ok: false,
                strategy: HirAllocStrategy::LibcMalloc,
                fill_byte: None,
                headered: false,
            },
        )
    }

    #[test]
    fn test_classify_array_buffer_init_stack_alloca_gets_no_drop() {
        // A stack-promoted buffer is reclaimed by the frame — a
        // registered free here would be a wild `free` on an alloca.
        let init = array_repeat_init(int_lit(0), int_lit(8));
        assert_eq!(classify_array_buffer_init(&init), None);
    }

    #[test]
    fn test_classify_array_buffer_init_libc_malloc_gets_headerless_free() {
        // A non-replicable fill (7) stays on LibcMalloc → freed at scope
        // exit via `libc::free(ptr)` with no header offset.
        let init = array_repeat_init(int_lit(7), int_lit(8));
        assert_eq!(
            classify_array_buffer_init(&init),
            Some(ArrayBufferDrop {
                has_header: false,
                huge_size: None,
            })
        );
    }

    /// A `Shared<T[]>` takes the shared tier whatever its size would route an
    /// owned buffer to — a constant total past the huge threshold included.
    #[test]
    fn test_decide_new_array_shared_holder_takes_the_shared_tier() {
        let (strat, _) = decide_new_array(&new_array(int_lit(4)), ArrayHolder::Shared);
        assert_eq!(strat, HirAllocStrategy::SharedAlloc);
    }

    /// A confined constant-count buffer of plain scalars takes the frame, and a
    /// literal count needs no runtime guard.
    #[test]
    fn test_decide_new_array_confined_constant_small_is_stack_alloca() {
        let (strat, check) = decide_new_array_owned(&confined_new_array(int_lit(16)));
        assert_eq!(strat, HirAllocStrategy::StackAlloca);
        assert_eq!(check, ArrayCountCheck::None);
    }

    /// The verdict alone places nothing: an unstamped buffer keeps the heap, so a
    /// pass that never ran costs the heap round trip and nothing else.
    #[test]
    fn test_decide_new_array_unconfined_constant_small_stays_libc() {
        let (strat, _) = decide_new_array_owned(&new_array(int_lit(16)));
        assert_eq!(strat, HirAllocStrategy::LibcCalloc);
    }

    /// The shape still gates a verdict: a region past the stack cap, a dynamic
    /// count and an element that owns storage each keep the heap.
    #[test]
    fn test_decide_new_array_confined_but_misshapen_stays_libc() {
        let past_the_cap = int_lit(i128::from(STACK_ALLOC_BYTES_MAX));
        let (strat, _) = decide_new_array_owned(&confined_new_array(past_the_cap));
        assert_eq!(strat, HirAllocStrategy::LibcCalloc);

        let (strat, check) = decide_new_array_owned(&confined_new_array(dynamic_count()));
        assert_eq!(strat, HirAllocStrategy::LibcCalloc);
        assert_eq!(check, ArrayCountCheck::RequireNonNegative);

        let mut owning = confined_new_array(int_lit(16));
        owning.elem = HirType::String;
        let (strat, _) = decide_new_array_owned(&owning);
        assert_eq!(strat, HirAllocStrategy::LibcCalloc);
    }

    /// A `Shared<T[]>` handle holds its block in the shared tier whatever the
    /// verdict says.
    #[test]
    fn test_decide_new_array_confined_shared_holder_stays_shared() {
        let (strat, _) = decide_new_array(&confined_new_array(int_lit(16)), ArrayHolder::Shared);
        assert_eq!(strat, HirAllocStrategy::SharedAlloc);
    }

    fn new_array_init(m: HirNewArray, ty: HirType) -> HirExpr {
        expr(ty, HirExprKind::NewArray(m))
    }

    /// The release side reads the same classifier: a frame buffer owes nothing,
    /// a heap one does.
    #[test]
    fn test_allocates_in_frame_follows_the_tier_the_allocation_site_reads() {
        let owned = HirType::HeapOwned(Box::new(HirType::I64));
        assert!(allocates_in_frame(&new_array_init(
            confined_new_array(int_lit(16)),
            owned.clone()
        )));
        assert!(!allocates_in_frame(&new_array_init(
            new_array(int_lit(16)),
            owned.clone()
        )));
        assert!(!allocates_in_frame(&new_array_init(
            confined_new_array(dynamic_count()),
            owned
        )));
        assert!(!allocates_in_frame(&int_lit(16)));
    }

    /// A zeroed libc buffer is one `calloc`; a buffer whose data is proven
    /// overwritten keeps `malloc`, since nothing is left to clear.
    #[test]
    fn test_decide_new_array_uninitialised_libc_buffer_stays_malloc() {
        let mut m = new_array(dynamic_count());
        m.data_init = DataInit::Unzeroed;
        let (strat, _) = decide_new_array(&m, ArrayHolder::Owned);
        assert_eq!(strat, HirAllocStrategy::LibcMalloc);
        m.data_init = DataInit::Zeroed;
        let (strat, _) = decide_new_array(&m, ArrayHolder::Owned);
        assert_eq!(strat, HirAllocStrategy::LibcCalloc);
    }

    /// A buffer a `realloc` grows never reaches the allocator, so it is not
    /// routed to `calloc`: its tail is cleared where it is grown.
    #[test]
    fn test_decide_new_array_buffer_grown_by_realloc_stays_malloc() {
        let mut m = new_array(dynamic_count());
        m.supersedes = Some(Box::new(axle_hir::HirReallocSource {
            old: Box::new(dynamic_count()),
            preserved: Box::new(dynamic_count()),
            copy_bounds: axle_hir::CopyBounds::Proven,
        }));
        let (strat, _) = decide_new_array(&m, ArrayHolder::Owned);
        assert_eq!(strat, HirAllocStrategy::LibcMalloc);
    }
}
