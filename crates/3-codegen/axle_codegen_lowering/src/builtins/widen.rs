//! Integer widening shared by the builtins that feed a fixed-width ABI slot
//! (`print`'s typed wrappers, `hash_key`'s `i64` mix).
//!
//! Entry: any integer. Exit: an integer at least `target` bits wide; a value
//! already that wide or wider passes through, since an extension to the same
//! or a smaller width is invalid IR.

use axle_common::IntBits;

use axle_codegen_llvm_kernel::compare::Signedness;
use axle_codegen_llvm_kernel::ir::{Int, Value};

use crate::error::CodegenError;
use crate::ProgramCodegen;

/// An extension to `target` bits: `sext` for a signed source and `zext` for an
/// unsigned one, since a `sext` would invent a sign bit an unsigned value lacks.
#[derive(Clone, Copy)]
pub(super) struct Widening<'a> {
    pub(super) target: IntBits,
    pub(super) signedness: Signedness,
    /// The name the extension instruction carries.
    pub(super) label: &'a str,
}

impl Widening<'_> {
    /// Extend `value`, or return it untouched when it is already wide enough.
    pub(super) fn apply_to_int<'ctx>(
        self,
        cg: &ProgramCodegen<'ctx, '_>,
        value: Int<'ctx>,
    ) -> Result<Int<'ctx>, CodegenError> {
        if value.bits() >= self.target.bits() {
            return Ok(value);
        }
        let target_ty = cg.types().int(self.target);
        let widened = match self.signedness {
            Signedness::Signed => cg.ir().int_s_extend(value, target_ty, self.label)?,
            Signedness::Unsigned => cg.ir().int_z_extend(value, target_ty, self.label)?,
        };
        Ok(widened)
    }

    /// [`Self::apply_to_int`] over a value that may not be an integer, which
    /// passes through (the type check upstream makes that case defensive).
    pub(super) fn apply_to_value<'ctx>(
        self,
        cg: &ProgramCodegen<'ctx, '_>,
        value: Value<'ctx>,
    ) -> Result<Value<'ctx>, CodegenError> {
        match value.as_int() {
            Some(int_v) => Ok(self.apply_to_int(cg, int_v)?.into()),
            None => Ok(value),
        }
    }
}
