//! Value → pointer spill helpers.
//!
//! Some HIR expressions (`StructInit`, register-sized aggregates)
//! lower to a `BasicValueEnum::StructValue` / `IntValue` / etc.,
//! but the surrounding op (a `field` load, a memcpy) needs a
//! pointer. The spill helper allocates an entry-block slot, stores
//! the value, and returns the slot's pointer — single point of
//! truth so every consumer routes through `entry_slot`
//! rather than ad-hoc mid-block allocas.

use inkwell::values::{BasicValueEnum, PointerValue};

use super::ProgramCodegen;
use crate::error::CodegenError;

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Return `val` as a pointer, spilling into a fresh alloca if
    /// it is a non-pointer value (e.g. a struct value from
    /// `StructInit`).
    ///
    /// The spill alloca is placed in the function's entry BB via
    /// [`ProgramCodegen::entry_slot`] so repeat calls in a
    /// loop don't leak one stack slot per iteration.
    pub(in crate::hir_codegen) fn as_ptr_or_spill(
        &mut self,
        val: BasicValueEnum<'ctx>,
        label: &str,
    ) -> Result<PointerValue<'ctx>, CodegenError> {
        match val {
            BasicValueEnum::PointerValue(p) => Ok(p),
            other => Ok(self
                .entry_alloca_init(other.get_type(), other, label)?
                .ptr()),
        }
    }
}
