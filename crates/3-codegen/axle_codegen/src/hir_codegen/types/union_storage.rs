//! The tagged-union storage of an enum body: `[K x iA]` whose element carries
//! the payload's own alignment.
//!
//! Entry: the largest payload's size and alignment. Exit: an array type whose
//! element alignment is that alignment, so a variant payload is addressed at an
//! offset its natural alignment divides.

use axle_common::IntBits;

use axle_codegen_llvm_kernel::types::{array_type_of, ArrayRepr, Repr};

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;

/// Bytes per 64-bit lane, the element width of the union's vector storage.
const STORAGE_LANE_BYTES: u32 = 8;

/// `[K x iA]` storage covering `size` bytes at `align`, with an element whose
/// own alignment is `align`: an over-aligned payload then sits at an offset its
/// natural alignment divides.
pub(super) fn union_storage<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    size: u64,
    align: u32,
) -> Result<ArrayRepr<'ctx>, CodegenError> {
    let (elem, elem_bytes) = union_storage_element(cg, align)?;
    array_type_of(elem, size.div_ceil(elem_bytes).max(1))
        .map_err(|_| internal_err(msg::UNION_STORAGE_TOO_LARGE))
}

/// The element that gives the union its alignment, with its size: an integer
/// up to 64 bits, then a bundle of 64-bit lanes (LLVM aligns a vector to its
/// size).
///
/// The byte width travels with the element because the array is sized in
/// elements of that width: an alignment that is not a whole number of lanes
/// rounds up, and dividing by the alignment instead of by the lanes would
/// leave the last bytes uncovered.
fn union_storage_element<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    align: u32,
) -> Result<(Repr<'ctx>, u64), CodegenError> {
    let bits = match align {
        0 | 1 => IntBits::B8,
        2 => IntBits::B16,
        4 => IntBits::B32,
        8 => IntBits::B64,
        _ => {
            let lanes = storage_lanes(align);
            let elem = cg
                .types()
                .vector(cg.types().int(IntBits::B64), lanes)
                .map(Repr::from)
                .ok_or_else(|| internal_err(msg::UNION_STORAGE_TOO_LARGE))?;
            let lane_bytes = u64::from(lanes) * u64::from(STORAGE_LANE_BYTES);
            return Ok((elem, lane_bytes));
        }
    };
    Ok((cg.types().int(bits).into(), u64::from(align.max(1))))
}

/// The lane count of the vector storage for an alignment past 8 bytes, rounded
/// up so the lanes still cover the alignment they carry.
fn storage_lanes(align: u32) -> u32 {
    debug_assert!(align > STORAGE_LANE_BYTES);
    align.div_ceil(STORAGE_LANE_BYTES)
}

#[cfg(test)]
mod tests {
    use super::storage_lanes;

    /// The union's vector storage widens with the alignment it must carry.
    #[test]
    fn test_storage_lanes_follow_the_alignment() {
        assert_eq!(storage_lanes(16), 2);
        assert_eq!(storage_lanes(32), 4);
        assert_eq!(
            storage_lanes(12),
            2,
            "an alignment that is not whole lanes rounds up"
        );
    }
}
