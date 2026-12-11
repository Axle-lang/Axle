//! Single allocation-tier resolver + tier-correct buffer free.
//!
//! `resolve_tier` maps a sema-stamped [`HirAllocStrategy`] to the runtime
//! allocator codegen emits, so a tier is never re-derived from a recomputed size
//! and the alloc and free sides stay paired. A strategy that owns no runtime
//! buffer (stack alloca, arena bump, stdlib FFI handle) has no allocator and is
//! refused with a typed `internal_err` rather than collapsed to libc.
//!
//! `emit_buffer_free` is the one tier-correct buffer deallocation behind
//! `Free`, `FreeArray` and `DropArray`. The sema-stamped `free_size` picks the
//! tier: `Some(n)` is the mmap'd huge tier, `None` the libc tier.

use axle_common::abi::symbol;
use axle_common::limits::ARRAY_HEADER_SIZE;
use axle_common::IntBits;
use axle_hir::HirAllocStrategy;

use axle_codegen_llvm_kernel::ir::Pointer;

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::runtime_call::RuntimeCall;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Which allocator family backs a heap buffer. Carried by the plan so a caller
/// asks the tier, never the spelling of a symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::hir_codegen) enum TierKind {
    /// `malloc` / `calloc`, released by `free`.
    Libc,
    /// mmap'd pages, released by size.
    Huge,
    /// The refcounted allocator (`axle_shared_alloc`).
    Shared,
}

/// The runtime allocator and header prefix of one allocation tier.
pub(in crate::hir_codegen) struct TierOps {
    pub kind: TierKind,
    /// `axle_common::abi::symbol` name of the allocator.
    pub allocator: &'static str,
    /// Byte prefix a dynamic array carries ahead of its elements. In the
    /// shared tier it sits behind the allocator's own refcount header.
    pub header_size: u64,
}

impl TierOps {
    /// Whether the buffer came from the huge tier.
    pub fn is_huge(&self) -> bool {
        self.kind == TierKind::Huge
    }
}

/// The runtime allocator for a sema-stamped [`HirAllocStrategy`]. The
/// storage-only tiers (`StackAlloca`, `ArenaBump`, `StdlibFfiHandle`) own no
/// runtime buffer, and a heap-buffer site never carries one.
///
/// # Errors
/// An internal error when `strategy` is a storage-only tier.
pub(in crate::hir_codegen) fn resolve_tier(
    strategy: HirAllocStrategy,
) -> Result<TierOps, CodegenError> {
    let (kind, allocator) = match strategy {
        HirAllocStrategy::LibcMalloc => (TierKind::Libc, symbol::MALLOC),
        HirAllocStrategy::LibcCalloc => (TierKind::Libc, symbol::CALLOC),
        HirAllocStrategy::HugeAlloc => (TierKind::Huge, symbol::HUGE_ALLOC),
        HirAllocStrategy::HugeCalloc => (TierKind::Huge, symbol::HUGE_CALLOC),
        HirAllocStrategy::SharedAlloc => (TierKind::Shared, symbol::SHARED_ALLOC),
        HirAllocStrategy::StackAlloca
        | HirAllocStrategy::ArenaBump
        | HirAllocStrategy::StdlibFfiHandle => {
            return Err(internal_err(msg::TIER_RESOLVER_NON_HEAP_STRATEGY))
        }
    };
    Ok(TierOps {
        kind,
        allocator,
        header_size: ARRAY_HEADER_SIZE,
    })
}

/// Releases the array buffer at `base` (the allocation base, already
/// header-adjusted). `Some(n)` unmaps the `n` bytes sema stamped for the huge
/// tier; `None` frees through libc. The stamp is the tier fact, so the
/// deallocator matches the allocator the paired site emitted.
pub(in crate::hir_codegen) fn emit_buffer_free<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    base: Pointer<'ctx>,
    free_size: Option<u64>,
) -> Result<(), CodegenError> {
    match free_size {
        Some(n) => {
            let size = cg
                .ir()
                .const_exact(cg.types().int(IntBits::B64), i128::from(n))?;
            RuntimeCall::new(cg, symbol::HUGE_FREE)
                .arg(base)
                .arg(size)
                .build(labels::LL_HUGE_FREE_CALL)?;
        }
        None => {
            RuntimeCall::new(cg, symbol::FREE)
                .arg(base)
                .build(labels::LL_FREE_CALL)?;
        }
    }
    Ok(())
}
