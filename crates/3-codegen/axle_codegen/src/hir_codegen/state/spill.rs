//! Value-to-pointer spill: a `StructInit` or register-sized aggregate lowers to a
//! value, but a `field` load or a memcpy needs a pointer. The spill goes through
//! `entry_slot` so no consumer emits a mid-block alloca.

use axle_codegen_kernel::ir::{Pointer, Value};

use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// `val` as a pointer, spilled into an entry-block slot when it is not one,
    /// so a loop does not grow the stack per iteration.
    pub(in crate::hir_codegen) fn as_ptr_or_spill(
        &mut self,
        val: Value<'ctx>,
        label: &str,
    ) -> Result<Pointer<'ctx>, CodegenError> {
        match val.as_pointer() {
            Some(p) => Ok(p),
            None => Ok(self.entry_alloca_init(val.repr(), val, label)?.ptr()),
        }
    }
}
