//! Entry-block alloca helpers. Every `alloca` of a function lives in its entry
//! block: `mem2reg` promotes only those, and one dropped into a loop body
//! reallocates a stack slot per iteration and overflows the stack.
//!
//! [`ProgramCodegen::entry_slot`] is the canonical door. `emit_memset_zero`
//! zeroes a fresh struct slot and `zero_of` is the typed zero for
//! default-initialisation; all are methods on `ProgramCodegen`.

use axle_codegen_llvm_kernel::ir::{Addr, Pointer, Value};
use axle_codegen_llvm_kernel::types::{Repr, StructRepr};

use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::optimization::lifetime::{self, LifetimeSlot};
use crate::hir_codegen::ProgramCodegen;

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// A slot in the **entry** block of the current function; the builder's
    /// insertion point does not move. Every site allocates through here.
    ///
    /// An [`Addr`] rather than a pointer because the allocated type is known
    /// exactly here, so a later read cannot pick its own width; `.ptr()` makes
    /// the widening visible at the site.
    ///
    /// # Errors
    /// [`CodegenError::Internal`] when there is no enclosing function; otherwise
    /// the builder's.
    pub(in crate::hir_codegen) fn entry_slot(
        &mut self,
        ty: Repr<'ctx>,
        name: &str,
    ) -> Result<Addr<'ctx>, CodegenError> {
        let alloca = self.ir().alloca_in_entry(ty, name)?;
        let alloca_inst = alloca
            .instruction()
            .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))?;
        // Only stack colouring consumes the lifetime markers, and it does not
        // run at the `-O0` floor; the same predicate keeps `end` away.
        if !self.opts.opt_level.runs_ir_pipeline() {
            return Ok(Addr::assume(alloca, ty));
        }
        // `ty` is the type just allocated, so `abi_size` is the exact
        // reservation and never under-reports, which keeps stack colouring sound.
        let size = self.abi_layout().abi_size(ty);
        let slot = LifetimeSlot { ptr: alloca, size };
        // `.end` fires on every clean function exit off the remembered slot.
        self.ir().with_position_after(alloca_inst, |fb| {
            lifetime::emit_start(self.context, &self.mcg.module, fb, slot)
        })?;
        self.state.scopes.lifetime_slots.push(slot);
        Ok(Addr::assume(alloca, ty))
    }

    /// Stores null into `alloca` right after the alloca itself, so an owned
    /// string local's exit-path `axle_string_free` reads a defined null on a path
    /// that skipped its declaration (an early `return`).
    pub(in crate::hir_codegen) fn zero_init_alloca_in_entry(
        &mut self,
        alloca: Addr<'ctx>,
    ) -> Result<(), CodegenError> {
        let alloca_inst = alloca
            .ptr()
            .instruction()
            .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))?;
        let null = self.pointer_type().const_null();
        // After the alloca: a store before it would not dominate its own pointer.
        self.ir().with_position_after(alloca_inst, |fb| {
            fb.store_at(alloca, null)?;
            Ok(())
        })?;
        Ok(())
    }

    /// Zero-initialises `*ptr` with a single aggregate `store`, the
    /// `memset(ptr, 0, sizeof(*ptr))` of a struct. Runs before the constructor.
    pub(in crate::hir_codegen) fn emit_memset_zero(
        &mut self,
        ptr: Pointer<'ctx>,
        st: StructRepr<'ctx>,
    ) -> Result<(), CodegenError> {
        // A zero-field store is dead by construction.
        if st.field_count() == 0 {
            return Ok(());
        }
        self.ir().store(ptr, st.const_zero())?;
        Ok(())
    }

    /// The zero / null constant of `ty`, over every `Repr` arm.
    pub(in crate::hir_codegen) fn zero_of(&self, ty: Repr<'ctx>) -> Value<'ctx> {
        self.ir().zero_of(ty)
    }

    /// An entry slot pre-loaded with `value` (parameter binding, loop counters,
    /// spill temporaries).
    pub(in crate::hir_codegen) fn entry_alloca_init(
        &mut self,
        ty: Repr<'ctx>,
        value: Value<'ctx>,
        name: &str,
    ) -> Result<Addr<'ctx>, CodegenError> {
        let slot = self.entry_slot(ty, name)?;
        self.ir().store_at(slot, value)?;
        Ok(slot)
    }
}
