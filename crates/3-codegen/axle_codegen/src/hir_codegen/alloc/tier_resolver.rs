//! Single allocation-tier resolver + tier-correct buffer free.
//!
//! `resolve_tier` is the one place a sema-stamped
//! [`HirAllocStrategy`] is mapped to the runtime allocator /
//! deallocator symbol pair codegen must emit, so a tier is never
//! re-derived from a recomputed size and the alloc/free sides stay
//! paired (CONV-001/005). A strategy that owns no runtime buffer
//! (stack alloca / arena bump / stdlib FFI handle) has no such pair and
//! cannot reach a dynamic heap-buffer site — it is refused with a typed
//! `internal_err` rather than collapsed to libc.
//!
//! `emit_buffer_free` is the single tier-correct buffer deallocation,
//! consumed by every array-teardown variant (`Free`, `FreeArray`,
//! `DropArray`). It reads the sema-stamped `free_size` discriminator —
//! `Some(n)` is the mmap'd huge tier (`__axle_runtime_huge_free(base,
//! n)`), `None` the libc tier (`libc::free(base)`) — the free-side
//! mirror of `resolve_tier`'s deallocator column.

use axle_common::abi::{fn_name, symbol};
use axle_common::limits::ARRAY_HEADER_SIZE;
use axle_common::IntBits;
use axle_hir::HirAllocStrategy;

use axle_codegen_kernel::ir::Pointer;

use super::runtime_call::RuntimeCall;
use super::ProgramCodegen;
use crate::abi_resolver::runtime_symbol;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;

/// The runtime allocator / deallocator symbol pair and header prefix for
/// one allocation tier. `allocator` / `deallocator` are
/// `axle_common::abi::symbol` names (CONV-005). `header_size` is the
/// `[capacity|length]` prefix a dynamic array carries ahead of its elements;
/// in the shared tier that prefix sits behind the allocator's own refcount
/// header, at the start of the payload it hands back.
pub(in crate::hir_codegen) struct TierOps {
    /// Runtime allocator symbol (`malloc` / `calloc` / `huge_alloc` / …).
    pub allocator: &'static str,
    /// Paired deallocator symbol (`free` / `huge_free` / `shared_free`).
    pub deallocator: &'static str,
    /// Byte prefix carried ahead of the user-visible pointer.
    pub header_size: u64,
}

impl TierOps {
    /// `true` when the buffer is released through the huge-page
    /// deallocator (`munmap`), i.e. it came from the huge tier.
    pub fn is_huge(&self) -> bool {
        self.deallocator == symbol::HUGE_FREE
    }
}

/// Map a sema-stamped [`HirAllocStrategy`] to its runtime allocator /
/// deallocator pair. The heap-buffer tiers (`Libc*` / `Huge*` /
/// `SharedAlloc`) resolve to a symbol pair; the storage-only tiers
/// (`StackAlloca` / `ArenaBump` / `StdlibFfiHandle`) own no runtime
/// buffer symbol and are refused — a dynamic heap-buffer site must never
/// see them.
///
/// # Errors
/// [`internal_err`](crate::error::internal_err) when `strategy` is a
/// storage-only tier that cannot reach a runtime allocator site.
pub(in crate::hir_codegen) fn resolve_tier(
    strategy: HirAllocStrategy,
) -> Result<TierOps, CodegenError> {
    let ops = match strategy {
        HirAllocStrategy::LibcMalloc => TierOps {
            allocator: symbol::MALLOC,
            deallocator: symbol::FREE,
            header_size: ARRAY_HEADER_SIZE,
        },
        HirAllocStrategy::LibcCalloc => TierOps {
            allocator: symbol::CALLOC,
            deallocator: symbol::FREE,
            header_size: ARRAY_HEADER_SIZE,
        },
        HirAllocStrategy::HugeAlloc => TierOps {
            allocator: symbol::HUGE_ALLOC,
            deallocator: symbol::HUGE_FREE,
            header_size: ARRAY_HEADER_SIZE,
        },
        HirAllocStrategy::HugeCalloc => TierOps {
            allocator: symbol::HUGE_CALLOC,
            deallocator: symbol::HUGE_FREE,
            header_size: ARRAY_HEADER_SIZE,
        },
        // An array in the shared tier (`Shared::wrap(malloc<T>(n))`) lays its
        // own `[capacity | length]` header at the start of the shared payload;
        // the refcount header in front of it is the allocator's.
        HirAllocStrategy::SharedAlloc => TierOps {
            allocator: symbol::SHARED_ALLOC,
            deallocator: symbol::SHARED_FREE,
            header_size: ARRAY_HEADER_SIZE,
        },
        HirAllocStrategy::StackAlloca
        | HirAllocStrategy::ArenaBump
        | HirAllocStrategy::StdlibFfiHandle => {
            return Err(internal_err(msg::TIER_RESOLVER_NON_HEAP_STRATEGY))
        }
    };
    Ok(ops)
}

/// Tier-correct release of a heap-array backing buffer at `base` (the
/// real allocation base, already header-adjusted by the caller). The
/// single buffer-free emitter behind `Free` / `FreeArray` / `DropArray`:
///
/// * `Some(n)` — the mmap'd huge tier: `__axle_runtime_huge_free(base,
///   n)` unmaps the exact original byte size sema stamped.
/// * `None` — the libc tier: `libc::free(base)`.
///
/// The `free_size` discriminator is the sema-stamped tier fact; codegen
/// only transcribes it, so the deallocator always matches the allocator
/// the paired site emitted (CONV-001).
pub(in crate::hir_codegen) fn emit_buffer_free<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    base: Pointer<'ctx>,
    free_size: Option<u64>,
) -> Result<(), CodegenError> {
    match free_size {
        Some(n) => {
            let sym = runtime_symbol(fn_name::HUGE_FREE)?;
            let size = cg
                .ir()
                .const_exact(cg.types().int(IntBits::B64), i128::from(n))?;
            RuntimeCall::new(cg, sym)
                .arg(base)
                .arg(size)
                .build(labels::LL_HUGE_FREE_CALL)?;
        }
        None => {
            let sym = runtime_symbol(fn_name::FREE)?;
            RuntimeCall::new(cg, sym)
                .arg(base)
                .build(labels::LL_FREE_CALL)?;
        }
    }
    Ok(())
}
