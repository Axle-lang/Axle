//! Entry-block alloca helpers.
//!
//! Every `alloca` in an Axle function MUST live in the function's
//! entry basic block. LLVM's `mem2reg` pass only promotes allocas
//! placed there to SSA registers; an alloca dropped inside a loop
//! body would re-allocate a fresh stack slot per iteration, so a
//! long-running loop overflows the stack.
//!
//! These three helpers are the load-bearing API:
//!
//! - [`ProgramCodegen::build_entry_alloca`] — the canonical spot for
//!   any alloca emission.
//! - [`ProgramCodegen::emit_memset_zero`] — paired with the alloc
//!   helpers in `allocation.rs` to zero a fresh struct slot.
//! - [`ProgramCodegen::zero_of`] — typed zero / null constant for
//!   default-initialisation paths.
//!
//! These methods live on `ProgramCodegen` so all other modules can
//! call `cg.build_entry_alloca(…)` uniformly.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::optimization::lifetime::{self, LifetimeSlot};
use axle_codegen_kernel::Addr;
use inkwell::types::{BasicTypeEnum, StructType};
use inkwell::values::{BasicValueEnum, PointerValue};

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Allocate a slot in the **entry** basic block of the
    /// current function, leaving the builder's insertion point
    /// exactly where the caller left it.
    ///
    /// LLVM's canonical idiom: every `alloca` lives in the
    /// function's entry BB so `mem2reg` can promote it to SSA.
    /// Dropping an alloca inside a loop body would re-allocate a
    /// new stack slot per iteration — a long-running loop then
    /// process overflows its stack. Every site must use this
    /// helper rather than `self.mcg.builder.build_alloca` directly.
    /// An entry-block slot carrying the type it was allocated at.
    ///
    /// The `Addr` form of [`Self::build_entry_alloca`], and the one to reach
    /// for: the pointee travels with the pointer, so a later read cannot pick
    /// its own width. `Addr::assume` at a call site is a claim about a slot
    /// somebody else made; here the type in the answer is the type the
    /// allocation was made at.
    ///
    /// # Errors
    /// Propagates [`Self::build_entry_alloca`]'s.
    pub(in crate::hir_codegen) fn entry_slot(
        &mut self,
        ty: BasicTypeEnum<'ctx>,
        name: &str,
    ) -> Result<Addr<'ctx>, CodegenError> {
        Ok(Addr::assume(self.build_entry_alloca(ty, name)?, ty))
    }

    pub(in crate::hir_codegen) fn build_entry_alloca(
        &mut self,
        ty: BasicTypeEnum<'ctx>,
        name: &str,
    ) -> Result<PointerValue<'ctx>, CodegenError> {
        // The kernel owns the entry-block positioning — a wrong-block alloca
        // is unreachable through this path — and emits it on a detached
        // builder, so this builder never moves.
        let alloca = self.ir().alloca_in_entry(ty, name)?;
        let alloca_inst = alloca
            .as_instruction()
            .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))?;
        // The exact padded allocation size feeds the lifetime marker's
        // `immarg i64` size operand (see `LifetimeSlot::size`). `ty` is the
        // very type handed to `alloca_in_entry`, so `abi_size` is the exact
        // reservation — never under-reported, so stack colouring stays sound.
        let size = self.abi_layout().abi_size(&ty);
        let slot = LifetimeSlot { ptr: alloca, size };
        // `llvm.lifetime.start` goes right next to its alloca, in the entry
        // block — a scope of its own, so the caller's position is not part of
        // the bargain. The matching `.end` fires on every clean function-exit
        // off the remembered slot.
        self.ir().with_position_after(&alloca_inst, |fb| {
            lifetime::emit_start(self.context, &self.mcg.module, fb, slot);
            Ok(())
        })?;
        self.state.scopes.lifetime_slots.push(slot);
        Ok(alloca)
    }

    /// Store a null pointer into `alloca` right after the alloca
    /// instruction itself. Used by owned-`AxleString` locals so the
    /// exit-path `axle_string_free` reads a defined null on any
    /// control-flow path that didn't pass through the var_decl yet
    /// (e.g. an early `return` upstream of the decl).
    pub(in crate::hir_codegen) fn zero_init_alloca_in_entry(
        &mut self,
        alloca: PointerValue<'ctx>,
    ) -> Result<(), CodegenError> {
        let alloca_inst = alloca
            .as_instruction()
            .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))?;
        let null = self.opaque_ptr_type().const_null();
        // The store goes right *after* the alloca — placing it before would
        // make `verify()` fire "Instruction does not dominate all uses!" on
        // the alloca's own pointer. The scope owns both spellings of "after"
        // and leaves this builder's insertion point untouched.
        self.ir().with_position_after(&alloca_inst, |fb| {
            fb.store(alloca, null)?;
            Ok(())
        })?;
        Ok(())
    }

    /// Zero-initialise a pointer target via a single `store`.
    /// Equivalent to `memset(ptr, 0, sizeof(*ptr))` for LLVM
    /// structs. Used by all four alloc paths in `allocation.rs`
    /// before invoking the constructor.
    pub(in crate::hir_codegen) fn emit_memset_zero(
        &mut self,
        ptr: PointerValue<'ctx>,
        st: StructType<'ctx>,
    ) -> Result<(), CodegenError> {
        // Skip the store for zero-field structs: LLVM still accepts
        // `store {} zeroinitializer`, but the instruction is dead by
        // construction and only adds IR noise pre-`-O1`.
        if st.count_fields() == 0 {
            return Ok(());
        }
        self.ir().store(ptr, st.const_zero())?;
        Ok(())
    }

    /// Return the zero / null constant for `ty`. Covers every
    /// `BasicTypeEnum` arm; useful for default-initialisation paths
    /// that need a type-correct sentinel. Delegates to the kernel's
    /// single exhaustive implementation.
    pub(in crate::hir_codegen) fn zero_of(&self, ty: BasicTypeEnum<'ctx>) -> BasicValueEnum<'ctx> {
        self.ir().zero_of(ty)
    }

    /// Combined "alloca a slot in entry + store `value` into it" —
    /// covers param binding, loop counters,
    /// spill tmps, and other "give me a stack slot pre-loaded
    /// with this value" sites.
    pub(in crate::hir_codegen) fn entry_alloca_init(
        &mut self,
        ty: BasicTypeEnum<'ctx>,
        value: BasicValueEnum<'ctx>,
        name: &str,
    ) -> Result<PointerValue<'ctx>, CodegenError> {
        let alloca = self.build_entry_alloca(ty, name)?;
        self.ir().store(alloca, value)?;
        Ok(alloca)
    }
}
