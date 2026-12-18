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
//! `new T[N]` has two rungs ahead of these, both for a buffer of plain scalars
//! confined to its frame: `StackAlloca` when its count is a constant and its
//! region fits `STACK_ALLOC_BYTES_MAX`, `ArenaBump` for any other such buffer
//! never grown. The allocation site and the scope-exit release
//! ([`super::release_plan`]) both ask [`decide_new_array`], so a buffer its
//! frame reclaims is one nothing frees.
//!
//! Shared, arena and FFI-handle allocations route to their dedicated variant.

use axle_common::limits::STACK_ALLOC_BYTES_MAX;
use axle_common::DataInit;
use axle_hir_core::stamp::Reason;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{ArrayCountCheck, HirAllocStrategy};

use axle_hir::expr::{HirExpr, HirExprKind, HirNewArray};

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};
use axle_sema_facts::ownership::huge_tier;

use super::fill_tier;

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
    let lowest = (raw & u64::from(u8::MAX)) as u8;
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
    let (Some(count_const), Some(elem_size)) = (
        huge_tier::constant_count(count),
        value.ty.storage_size_bytes(),
    ) else {
        return HirAllocStrategy::LibcMalloc;
    };
    let Some(total) = elem_size.checked_mul(count_const) else {
        return HirAllocStrategy::LibcMalloc;
    };

    // `uninit_ok` (set by `unzeroed_alloc`) skips the fill entirely.
    // Routing becomes a plain malloc / huge_alloc decision.
    if uninit_ok {
        if huge_tier::payload_routes_to_huge_tier(total) {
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
        if huge_tier::payload_routes_to_huge_tier(total) {
            return HirAllocStrategy::HugeCalloc;
        }
        return HirAllocStrategy::LibcCalloc;
    }
    // Non-zero fill (replicable or otherwise) above the stack
    // threshold: codegen takes the malloc + memset / open-coded
    // loop path. Pick the alloc tier on size.
    if huge_tier::payload_routes_to_huge_tier(total) {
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
        match matches!(ty, HirType::HeapShared(_)) {
            true => ArrayHolder::Shared,
            false => ArrayHolder::Owned,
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
    let runtime_check = match m.count.as_int_literal().is_some_and(|n| n >= 0) {
        true => ArrayCountCheck::None,
        false => ArrayCountCheck::RequireNonNegative,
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
    // A confined buffer the frame slot cannot take is bumped in the frame's
    // arena, asked of the same node verdict. Its count may be anything at run
    // time, so the guard stays whatever the count's own shape needs.
    if m.lives_in_arena() {
        let node = m.count.id;
        record(move || Decision {
            pass: "alloc_routing",
            function: None,
            node: Some(node),
            subject: Subject::AllocationTier,
            outcome: Outcome::Applied(Reason::FrameConfinedBuffer),
            detail: format!("{:?}, {runtime_check:?}", HirAllocStrategy::ArenaBump),
        });
        return (HirAllocStrategy::ArenaBump, runtime_check);
    }
    let strategy = match huge_tier::constant_payload_bytes(&m.count, m.elem.storage_size_bytes()) {
        // A zeroed buffer takes the calloc flavour: fresh kernel pages are
        // already zero, so the tier clears nothing a `memset` would fault in.
        Some(total) if huge_tier::payload_routes_to_huge_tier(total) => match m.data_init {
            DataInit::Zeroed => HirAllocStrategy::HugeCalloc,
            DataInit::Unzeroed => HirAllocStrategy::HugeAlloc,
        },
        // Below the threshold, or no constant payload: a dynamic count, an
        // unsized element, or a `count * elem_size` that overflows `u64`. The
        // overflow lands on libc deliberately: the huge tier's free needs the exact
        // original size an overflowed product lacks. Such a count never reaches an
        // allocator — `hir_checks::allocation_count` refuses a total the compiler cannot compute.
        Some(_) | None => HirAllocStrategy::LibcMalloc,
    };
    let strategy = fill_tier::zeroed_libc_buffer_takes_calloc(strategy, m);
    // Recorded on every path. A buffer that stayed on libc when a reader
    // expected the huge tier left nothing behind saying which half of the
    // premise — a constant count, a sized element — was missing.
    let is_huge = matches!(
        strategy,
        HirAllocStrategy::HugeAlloc | HirAllocStrategy::HugeCalloc
    );
    let static_total =
        huge_tier::constant_count(&m.count).is_some() && m.elem.storage_size_bytes().is_some();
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
    use axle_common::DataInit;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{ArrayCountProof, FrameConfinement};

    use super::*;
    use crate::hir_analyses::alloc_routing::{
        classify_array_buffer_init, reclaimed_with_frame, ArrayBufferDrop,
    };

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
                count_proof: Default::default(),
                data_init: Default::default(),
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
            count_proof: Box::new(ArrayCountProof {
                check: ArrayCountCheck::RequireNonNegative,
                ..Default::default()
            }),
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
                count_proof: Default::default(),
                data_init: Default::default(),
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

    /// A confined buffer the frame slot cannot take — a region past the stack
    /// cap, a dynamic count — is bumped in the arena, and a runtime count keeps
    /// its guard there as on the heap.
    #[test]
    fn test_decide_new_array_confined_past_the_slot_takes_the_arena() {
        let past_the_cap = int_lit(i128::from(STACK_ALLOC_BYTES_MAX));
        let (strat, check) = decide_new_array_owned(&confined_new_array(past_the_cap));
        assert_eq!(strat, HirAllocStrategy::ArenaBump);
        assert_eq!(check, ArrayCountCheck::None);

        let (strat, check) = decide_new_array_owned(&confined_new_array(dynamic_count()));
        assert_eq!(strat, HirAllocStrategy::ArenaBump);
        assert_eq!(check, ArrayCountCheck::RequireNonNegative);
    }

    /// The element still gates the verdict: a rewind walks no slot, so an
    /// owning element keeps the heap and its per-slot release.
    #[test]
    fn test_decide_new_array_confined_owning_element_stays_libc() {
        let mut owning = confined_new_array(dynamic_count());
        owning.elem = HirType::String;
        let (strat, _) = decide_new_array_owned(&owning);
        assert_eq!(strat, HirAllocStrategy::LibcCalloc);
    }

    /// An escaping buffer of the arena's shape keeps today's routing.
    #[test]
    fn test_decide_new_array_unconfined_dynamic_count_stays_libc() {
        let (strat, check) = decide_new_array_owned(&new_array(dynamic_count()));
        assert_eq!(strat, HirAllocStrategy::LibcCalloc);
        assert_eq!(check, ArrayCountCheck::RequireNonNegative);
    }

    /// A grown buffer is handed to `realloc`, so it keeps the libc tier even
    /// when the verdict confined it.
    #[test]
    fn test_decide_new_array_confined_but_grown_stays_libc() {
        let mut m = confined_new_array(dynamic_count());
        m.supersedes = Some(Box::new(axle_hir::expr::HirReallocSource {
            old: Box::new(dynamic_count()),
            preserved: Box::new(dynamic_count()),
            copy_bounds: axle_hir_core::verdict::CopyBounds::Proven,
        }));
        let (strat, _) = decide_new_array_owned(&m);
        assert_eq!(strat, HirAllocStrategy::LibcMalloc);
    }

    /// A shared handle holds its block in the shared tier, arena shape or not.
    #[test]
    fn test_decide_new_array_confined_dynamic_shared_holder_stays_shared() {
        let (strat, _) =
            decide_new_array(&confined_new_array(dynamic_count()), ArrayHolder::Shared);
        assert_eq!(strat, HirAllocStrategy::SharedAlloc);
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

    /// The release side reads the same classifier: a frame slot and an arena
    /// bump owe nothing, a heap buffer does.
    #[test]
    fn test_reclaimed_with_frame_follows_the_tier_the_allocation_site_reads() {
        let owned = HirType::HeapOwned(Box::new(HirType::I64));
        assert!(reclaimed_with_frame(&new_array_init(
            confined_new_array(int_lit(16)),
            owned.clone()
        )));
        assert!(reclaimed_with_frame(&new_array_init(
            confined_new_array(dynamic_count()),
            owned.clone()
        )));
        assert!(!reclaimed_with_frame(&new_array_init(
            new_array(int_lit(16)),
            owned.clone()
        )));
        assert!(!reclaimed_with_frame(&new_array_init(
            new_array(dynamic_count()),
            owned
        )));
        assert!(!reclaimed_with_frame(&int_lit(16)));
    }

    /// The other half of the same contract: the drop plan a scope files for an
    /// arena buffer is none, as for a frame slot.
    #[test]
    fn test_classify_array_buffer_init_arena_buffer_gets_no_drop() {
        let owned = HirType::HeapOwned(Box::new(HirType::I64));
        let arena = new_array_init(confined_new_array(dynamic_count()), owned.clone());
        assert_eq!(classify_array_buffer_init(&arena), None);
        let heap = new_array_init(new_array(dynamic_count()), owned);
        assert!(classify_array_buffer_init(&heap).is_some());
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
        m.supersedes = Some(Box::new(axle_hir::expr::HirReallocSource {
            old: Box::new(dynamic_count()),
            preserved: Box::new(dynamic_count()),
            copy_bounds: axle_hir_core::verdict::CopyBounds::Proven,
        }));
        let (strat, _) = decide_new_array(&m, ArrayHolder::Owned);
        assert_eq!(strat, HirAllocStrategy::LibcMalloc);
    }

    /// The tier the router stamps and the reclaim's huge-tier gate are one
    /// condition: a buffer the router sends to mmap must be flagged, and one
    /// it keeps on libc must not, across the threshold, a dynamic count and a
    /// negative literal.
    #[test]
    fn test_decide_new_array_huge_tier_agrees_with_reclaim_gate() {
        use axle_sema_facts::ownership::reclaim::is_huge_tier_alloc;

        const ELEMENT_BYTES: u64 = 8;
        let threshold_elements = (HUGE_PAGE_MIN_BYTES / ELEMENT_BYTES) as i128;
        let counts = [
            int_lit(threshold_elements - 1),
            int_lit(threshold_elements),
            int_lit(threshold_elements + 1),
            int_lit(-1),
            int_lit(i128::from(u64::MAX)),
            dynamic_count(),
        ];
        for count in counts {
            let m = new_array(count);
            let (strat, _) = decide_new_array(&m, ArrayHolder::Owned);
            let routed_huge = matches!(
                strat,
                HirAllocStrategy::HugeAlloc | HirAllocStrategy::HugeCalloc
            );
            let init = new_array_init(m, HirType::HeapOwned(Box::new(HirType::I64)));
            assert_eq!(routed_huge, is_huge_tier_alloc(&init), "{:?}", init.kind);
        }
    }
}
