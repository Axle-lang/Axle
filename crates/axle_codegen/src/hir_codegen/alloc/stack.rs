//! Entry-block alloca helpers.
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
//! These methods live on `ProgramCodegen` so all other modules can
//! call `cg.build_entry_alloca(…)` uniformly.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::optimization::lifetime::{self, LifetimeSlot};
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
    /// helper rather than `self.mcg.builder.build_alloca` directly.
    pub(in crate::hir_codegen) fn build_entry_alloca(
        &mut self,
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
        // Emit `llvm.lifetime.start` right next to the alloca and
        // remember the slot so the matching `.end` fires on every
        // clean function-exit. Cheap no-op when the type is unsized.
        let slot = LifetimeSlot { ptr: alloca, ty };
        lifetime::emit_start(self.context, &self.mcg.module, &self.mcg.builder, slot);
        self.state.scopes.lifetime_slots.push(slot);
        self.mcg.builder.position_at_end(saved);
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
        let saved = self
            .mcg
            .builder
            .get_insert_block()
            .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))?;
        let alloca_inst = alloca
            .as_instruction()
            .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))?;
        let parent_bb = alloca_inst.get_parent().unwrap_or(saved);
        // Position right *after* the alloca. Inkwell exposes
        // `position_at(bb, instr)` (= LLVMPositionBuilder), which
        // inserts BEFORE `instr` — so calling it with `&alloca_inst`
        // would land the store BEFORE the alloca and verify would
        // fire "Instruction does not dominate all uses!" on the
        // alloca's pointer. The fuzz harness caught that miss.
        // Two valid positions for "after the alloca":
        //   (a) before the alloca's *next* instruction (if one exists);
        //   (b) at the end of the parent block (fallback when the
        //       alloca is currently the last instruction in the BB).
        match alloca_inst.get_next_instruction() {
            Some(next) => self.mcg.builder.position_before(&next),
            None => self.mcg.builder.position_at_end(parent_bb),
        }
        let null = self.opaque_ptr_type().const_null();
        self.mcg.builder.build_store(alloca, null)?;
        self.mcg.builder.position_at_end(saved);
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
        self.mcg.builder.build_store(ptr, st.const_zero())?;
        Ok(())
    }

    /// Return the zero / null constant for `ty`. Covers every
    /// `BasicTypeEnum` arm; useful for default-initialisation paths
    /// that need a type-correct sentinel.
    pub(in crate::hir_codegen) fn zero_of(&self, ty: BasicTypeEnum<'ctx>) -> BasicValueEnum<'ctx> {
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
        self.mcg.builder.build_store(alloca, value)?;
        Ok(alloca)
    }
}
