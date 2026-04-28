//! Value → pointer spill helpers — extracted from `mod.rs` (audit
//! W3.7).
//!
//! Some HIR expressions (`StructInit`, register-sized aggregates)
//! lower to a `BasicValueEnum::StructValue` / `IntValue` / etc.,
//! but the surrounding op (a `field` load, a memcpy) needs a
//! pointer. The spill helper allocates an entry-block slot, stores
//! the value, and returns the slot's pointer — single point of
//! truth so every consumer routes through `build_entry_alloca`
//! rather than ad-hoc mid-block allocas.

use super::HirCodegen;
use crate::error::CodegenError;
use inkwell::values::{BasicValueEnum, PointerValue};

impl<'ctx, 'hir> HirCodegen<'ctx, 'hir> {
    /// Return `val` as a pointer, spilling into a fresh alloca if
    /// it is a non-pointer value (e.g. a struct value from
    /// `StructInit`).
    ///
    /// The spill alloca is placed in the function's entry BB via
    /// [`HirCodegen::build_entry_alloca`] so repeat calls in a
    /// loop don't leak one stack slot per iteration.
    pub(crate) fn as_ptr_or_spill(
        &mut self,
        val: BasicValueEnum<'ctx>,
        label: &str,
    ) -> Result<PointerValue<'ctx>, CodegenError> {
        match val {
            BasicValueEnum::PointerValue(p) => Ok(p),
            other => {
                let ty = other.get_type();
                let tmp = self.build_entry_alloca(ty, label)?;
                self.builder.build_store(tmp, other)?;
                Ok(tmp)
            }
        }
    }
}
