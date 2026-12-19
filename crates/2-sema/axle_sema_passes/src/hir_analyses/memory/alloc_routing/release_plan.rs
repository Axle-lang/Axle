//! The release side of the tier: what a scope owes, at its exit, for the array
//! buffer a binding's initialiser allocates.
//!
//! `drop_insertion` runs before `alloc_routing` stamps a tier, so it cannot read
//! the stamp. Every answer here is derived from the same pure classifiers the
//! router stamps with ([`super::strategy`]), so the free filed at a scope exit
//! and the allocator chosen at the site come out of one decision: a buffer its
//! frame reclaims is one nothing frees, and a heap buffer is freed by the
//! deallocator that pairs with its allocator.

use axle_common::limits::ARRAY_HEADER_SIZE;
use axle_hir_core::verdict::{FillElision, HirAllocStrategy};

use axle_hir::expr::{HirExpr, HirExprKind};

use axle_sema_facts::ownership::huge_tier;

use super::strategy::{decide_array_repeat, decide_new_array, ArrayHolder};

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
            fill_elision,
            headered,
            ..
        } => buffer_drop(
            decide_array_repeat(value, count, *fill_elision, *headered),
            huge_tier::constant_count(count),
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
            huge_tier::constant_count(&m.count),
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
    huge_tier::constant_count(&m.count)
        .and_then(|_| classify_array_buffer_init(init))
        .filter(|plan| plan.huge_size.is_none())
}

/// `true` when `init` allocates a buffer its frame reclaims — a `new T[k]`
/// routed to [`HirAllocStrategy::StackAlloca`] (the slot pops with the frame) or
/// to [`HirAllocStrategy::ArenaBump`] (the frame's rewind hands the bytes back).
///
/// The release side's question: a binding such a buffer initialises owes no
/// release at all, and it is the only defence there is, since a release
/// statement carries no tier for codegen to refuse. Asked of the same
/// classifier the allocation site reads, never of the stamp — `drop_insertion`
/// runs before `alloc_routing` writes it — so the two read one verdict.
pub(crate) fn reclaimed_with_frame(init: &HirExpr) -> bool {
    let HirExprKind::NewArray(m) = &init.kind else {
        return false;
    };
    matches!(
        decide_new_array(m, ArrayHolder::of(&init.ty)).0,
        HirAllocStrategy::StackAlloca | HirAllocStrategy::ArenaBump
    )
}

/// The tier an array buffer allocation routes to, asked of the same classifiers
/// the router stamps with, or `None` for an expression that allocates no such
/// buffer. `drop_insertion` runs before the stamp exists, so this is its only
/// way to tell a buffer its frame or arena reclaims from one a scope releases.
pub(crate) fn array_buffer_strategy(init: &HirExpr) -> Option<HirAllocStrategy> {
    match &init.kind {
        HirExprKind::ArrayRepeat {
            value,
            count,
            fill_elision,
            headered,
            ..
        } => Some(decide_array_repeat(value, count, *fill_elision, *headered)),
        HirExprKind::NewArray(m) => Some(decide_new_array(m, ArrayHolder::of(&init.ty)).0),
        HirExprKind::HeapArrayInit { strategy, .. } => Some(*strategy),
        _ => None,
    }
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
        HirAllocStrategy::LibcUnzeroed | HirAllocStrategy::LibcZeroed => Some(ArrayBufferDrop {
            has_header,
            huge_size: None,
        }),
        HirAllocStrategy::HugeUnzeroed | HirAllocStrategy::HugeZeroed => {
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

/// `true` when flipping `fill_elision` on this `ArrayRepeat` still leaves the
/// buffer on a tier `drop_insertion` frees at scope exit
/// ([`classify_array_buffer_init`] returns `Some` for the post-flip shape).
///
/// `unzeroed_alloc` asks before setting `fill_elision`: dropping the zero-fill is
/// sound only for a heap buffer that is freed. A buffer staying on
/// `StackAlloca` (or any tier `buffer_drop` answers `None` for) keeps its
/// fill, since `drop_insertion` registered no free for it. The same tier
/// classifiers keep this guard in step with the free-site decision.
pub(crate) fn array_repeat_freed_when_uninit(value: &HirExpr, count: &HirExpr) -> bool {
    // Evaluate the *pre-flip* tier (`fill_elision = Written`) — the exact shape
    // `drop_insertion` classified when it decided whether to register a free. A
    // `StackAlloca` buffer there got no free, so a flip-then-malloc would leak; only a
    // tier `buffer_drop` frees is safe to flip.
    let strat = decide_array_repeat(value, count, FillElision::Written, false);
    buffer_drop(
        strat,
        huge_tier::constant_count(count),
        value.ty.storage_size_bytes(),
        false,
    )
    .is_some()
}
