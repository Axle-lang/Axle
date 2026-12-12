//! A `new T[k]` buffer that lives in its frame.
//!
//! Sema stamps [`axle_hir_core::verdict::HirAllocStrategy::StackAlloca`] on a constant-count
//! buffer of plain scalars that only its own frame can reach (see
//! `axle_hir::expr::HirNewArray::lives_in_frame`), and this module transcribes it:
//! one entry-block slot holding the `[ capacity | length ]` header and the data,
//! laid out exactly as the heap path lays out a `malloc` block, so any reader of
//! the user pointer sees the same coordinates whichever tier produced it. Sema
//! states every length of such a buffer as a constant (`len_source`), so in
//! practice none reads the header: a header load of a slot shared across loop
//! iterations is one LLVM may hoist above the store that writes it.
//!
//! The slot is allocated once, in the entry block; the header is written **at the
//! allocation site**, so a declaration inside a loop re-initialises it on every
//! iteration while sharing one slot. Nothing is freed: the frame reclaims it, and
//! `drop_insertion` filed no release against the same stamp. The contents are
//! uninitialised, as `malloc`'s are, unless the site asked for a zeroed region
//! (`new T[n]`), which is one `memset` over the slot before the header is laid.
//!
//! Entry: a constant count and the stack-cap bound sema already applied; both are
//! re-checked here and refused as typed errors, because a slot sized from a
//! count that was not constant would be a wrong frame. Exit: the pointer to
//! element 0, past the header.

use axle_common::limits::{ARRAY_HEADER_SIZE, STACK_ALLOC_BYTES_MAX};
use axle_common::{DataInit, IntBits};
use axle_hir_core::ty::HirType;

use axle_codegen_llvm_kernel::ir::{Int, Value};
use axle_codegen_llvm_kernel::types;

use super::array_size::{array_total_bytes, ArraySize, CountBound};
use super::new_array::write_array_header;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::ProgramCodegen;

/// Bytes in one word of the region. The slot is an array of `i64` words rather
/// than of bytes because the header's `i64` slots must be 8-aligned and the
/// slot's alignment is its element's.
const REGION_WORD_BYTES: u64 = 8;

/// Allocate the frame slot for a `new T[count]` site and lay its header
/// down, returning the user pointer past it.
///
/// # Errors
/// [`CodegenError::Internal`] when `count` is not a compile-time constant or the
/// region exceeds [`STACK_ALLOC_BYTES_MAX`] — each a drift from the stamp sema
/// decided on; otherwise the builder's own.
pub(super) fn frame_array<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    elem: &HirType,
    count: Int<'ctx>,
    init: DataInit,
) -> Result<Value<'ctx>, CodegenError> {
    let total = array_total_bytes(
        cg,
        ArraySize {
            count,
            elem,
            header: ARRAY_HEADER_SIZE,
            bound: CountBound::Unproven,
        },
    )?;
    let bytes = total
        .zero_extended()
        .ok_or_else(|| internal_err(msg::NEW_ARRAY_FRAME_SLOT_NOT_CONSTANT))?;
    if bytes > STACK_ALLOC_BYTES_MAX {
        return Err(internal_err(msg::NEW_ARRAY_FRAME_SLOT_PAST_STACK_CAP));
    }
    let word = cg.types().int(IntBits::B64);
    let region_ty = types::array_type_of(word, bytes.div_ceil(REGION_WORD_BYTES))?;
    let region = cg.entry_slot(region_ty.into(), labels::LL_FRAME_ARRAY_REGION)?;
    if init == DataInit::Zeroed {
        let zero = cg.types().int(IntBits::B8).const_zero();
        cg.memset_buffer(region.ptr(), REGION_WORD_BYTES as u32, zero, total)?;
    }
    let user = write_array_header(cg, region.ptr(), count)?;
    Ok(user.into())
}
