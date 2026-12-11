//! `new T[count]` placed in the arena: the same `[ capacity | length ]` header
//! and element block as the heap tiers, bumped out of the function's (or the
//! iteration's) arena instead of an allocator.
//!
//! Sema stamps [`axle_hir::HirAllocStrategy::ArenaBump`] only on an array no
//! release ever targets, so nothing here pairs with a `free`: the scope's
//! rewind is the release. The byte size is the heap path's, overflow trap
//! included, and the bump takes it as a runtime value; a request larger than a
//! chunk is served by the runtime as a standalone block the rewind also
//! releases.
//!
//! Arena memory is recycled chunk bytes, not zeros, so a
//! [`DataInit::Zeroed`] request is cleared here, header included, before the
//! header is laid over it.

use axle_common::limits::ARRAY_HEADER_SIZE;
use axle_common::IntBits;
use axle_hir::{DataInit, HirType};

use axle_codegen_llvm_kernel::ir::{Int, Value};

use super::write_array_header;
use crate::error::CodegenError;
use crate::hir_codegen::alloc::arena_alloc::{arena_block_alignment, emit_arena_alloc};
use crate::hir_codegen::mem::array_size::{array_total_bytes, ArraySize, CountBound};
use crate::hir_codegen::ProgramCodegen;

/// One arena array's inputs.
pub(super) struct ArenaArray<'ctx, 'a> {
    /// The element type whose storage size the byte request is built from.
    pub elem: &'a HirType,
    /// The i64-widened, non-negative element count.
    pub count: Int<'ctx>,
    /// Whether the block must read as zeros.
    pub init: DataInit,
    /// What is known about how large the count can get.
    pub bound: CountBound,
}

/// Bumps `header + count * sizeof(elem)` bytes and returns the user pointer
/// past the header, as the libc tiers do.
pub(super) fn arena_array<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    request: ArenaArray<'ctx, '_>,
) -> Result<Value<'ctx>, CodegenError> {
    let ArenaArray {
        elem,
        count,
        init,
        bound,
    } = request;
    let total = array_total_bytes(
        cg,
        ArraySize {
            count,
            elem,
            header: ARRAY_HEADER_SIZE,
            bound,
        },
    )?;
    // The block is bumped at the arena's own alignment, which the 16-byte
    // header needs.
    let align = arena_block_alignment();
    let base = emit_arena_alloc(cg, total, align)?;
    if init == DataInit::Zeroed {
        let zero = cg.types().int(IntBits::B8).const_zero();
        cg.memset_buffer(base, align.bytes(), zero, total)?;
    }
    let elements = write_array_header(cg, base, count)?;
    Ok(elements.into())
}
