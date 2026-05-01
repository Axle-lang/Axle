//! Entry-block alloca helpers — extracted from `mod.rs` (audit W3.7).
//!
//! Every `alloca` in an Axle function MUST live in the function's
//! entry basic block. LLVM's `mem2reg` pass only promotes allocas
//! placed there to SSA registers; an alloca dropped inside a loop
//! body would re-allocate a fresh stack slot per iteration —
//! after ~60 000 iterations the process overflows.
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
//! Once the W3.2 `EmitFnCtx` rework lands, these methods migrate
//! to that per-function context. Until then they live here on
//! `ProgramCodegen` so all other modules can keep calling
//! `cg.build_entry_alloca(…)` unchanged.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use inkwell::types::{BasicTypeEnum, StructType};
use inkwell::values::{BasicValueEnum, PointerValue};

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Allocate a slot in the **entry** basic block of the
    /// current function and restore the builder to its previous
    /// insertion point.
    ///
    /// LLVM's canonical idiom: every `alloca` lives in the
    /// function's entry BB so `mem2reg` can promote it to SSA.
    /// Dropping an alloca inside a loop body would re-allocate a
    /// new stack slot per iteration — after ~60k iterations the
    /// process overflows its stack. Every site must use this
    /// helper rather than `self.mcg.builder.build_alloca` directly
    /// (audit L.3 / P-CG-06 closed the last bypass in
    /// `bind_parameters`).
    pub(crate) fn build_entry_alloca(
        &self,
        ty: BasicTypeEnum<'ctx>,
        name: &str,
    ) -> Result<PointerValue<'ctx>, CodegenError> {
        let saved = self
            .mcg
            .builder
            .get_insert_block()
            .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))?;
        let function = saved
            .get_parent()
            .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))?;
        let entry = function
            .get_first_basic_block()
            .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))?;
        match entry.get_first_instruction() {
            Some(first) => self.mcg.builder.position_before(&first),
            None => self.mcg.builder.position_at_end(entry),
        }
        let alloca = self.mcg.builder.build_alloca(ty, name)?;
        self.mcg.builder.position_at_end(saved);
        Ok(alloca)
    }

    /// Zero-initialise a pointer target via a single `store`.
    /// Equivalent to `memset(ptr, 0, sizeof(*ptr))` for LLVM
    /// structs. Used by all four alloc paths in `allocation.rs`
    /// before invoking the constructor.
    pub(crate) fn emit_memset_zero(
        &mut self,
        ptr: PointerValue<'ctx>,
        st: StructType<'ctx>,
    ) -> Result<(), CodegenError> {
        self.mcg.builder.build_store(ptr, st.const_zero())?;
        Ok(())
    }

    /// Return the zero / null constant for `ty`. Covers every
    /// `BasicTypeEnum` arm; useful for default-initialisation paths
    /// that need a type-correct sentinel.
    pub(crate) fn zero_of(&self, ty: BasicTypeEnum<'ctx>) -> BasicValueEnum<'ctx> {
        match ty {
            BasicTypeEnum::IntType(it) => it.const_zero().into(),
            BasicTypeEnum::FloatType(ft) => ft.const_zero().into(),
            BasicTypeEnum::PointerType(pt) => pt.const_null().into(),
            BasicTypeEnum::ArrayType(at) => at.const_zero().into(),
            BasicTypeEnum::StructType(st) => st.const_zero().into(),
            BasicTypeEnum::VectorType(vt) => vt.const_zero().into(),
            BasicTypeEnum::ScalableVectorType(vt) => vt.const_zero().into(),
        }
    }

    /// Audit D-05: combined "alloca a slot in entry + store
    /// `value` into it" — covers param binding, loop counters,
    /// spill tmps, and other "give me a stack slot pre-loaded
    /// with this value" sites.
    pub(crate) fn entry_alloca_init(
        &self,
        ty: BasicTypeEnum<'ctx>,
        value: BasicValueEnum<'ctx>,
        name: &str,
    ) -> Result<PointerValue<'ctx>, CodegenError> {
        let alloca = self.build_entry_alloca(ty, name)?;
        self.mcg.builder.build_store(alloca, value)?;
        Ok(alloca)
    }
}
