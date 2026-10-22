//! Integer widening shared by the builtins that feed a fixed-width ABI slot
//! (`print`'s typed wrappers, `hash_key`'s `i64` mix).
//!
//! Entry: any integer. Exit: an integer at least `target` bits wide; a value
//! already that wide or wider passes through, since an extension to the same
//! or a smaller width is invalid IR.

use axle_common::IntBits;

use axle_codegen_kernel::compare::Signedness;
use axle_codegen_kernel::ir::Int;

use super::ProgramCodegen;
use crate::error::CodegenError;

/// Extend `value` to `target` bits, `sext` for a signed source and `zext` for
/// an unsigned one — a `sext` would invent a sign bit an unsigned value lacks.
pub(super) fn widen_int<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    value: Int<'ctx>,
    target: IntBits,
    signedness: Signedness,
    label: &str,
) -> Result<Int<'ctx>, CodegenError> {
    if value.bits() >= target.bits() {
        return Ok(value);
    }
    let target_ty = cg.types().int(target);
    let widened = match signedness {
        Signedness::Signed => cg.ir().int_s_extend(value, target_ty, label)?,
        Signedness::Unsigned => cg.ir().int_z_extend(value, target_ty, label)?,
    };
    Ok(widened)
}
