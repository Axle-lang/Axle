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
//! - [`ProgramCodegen::entry_slot`] — the canonical spot for
//!   any alloca emission.
//! - [`ProgramCodegen::emit_memset_zero`] — paired with the alloc
//!   helpers in `allocation.rs` to zero a fresh struct slot.
//! - [`ProgramCodegen::zero_of`] — typed zero / null constant for
//!   default-initialisation paths.
//!
//! These methods live on `ProgramCodegen` so all other modules can
//! call `cg.entry_slot(…)` uniformly.

use axle_codegen_kernel::ir::{Addr, Pointer, Value};
use axle_codegen_kernel::types::{Repr, StructRepr};

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::optimization::lifetime::{self, LifetimeSlot};

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Allocate a slot in the **entry** basic block of the current function,
    /// carrying the type it was allocated at, and leaving the builder's
    /// insertion point exactly where the caller left it.
    ///
    /// LLVM's canonical idiom: every `alloca` lives in the function's entry BB
    /// so `mem2reg` can promote it to SSA. Dropping an alloca inside a loop
    /// body would re-allocate a new stack slot per iteration — a long-running
    /// loop then overflows the process stack. Every site allocates through
    /// here rather than through the builder directly.
    ///
    /// The answer is an [`Addr`] because the type is known exactly here and
    /// nowhere better: it is the type the allocation was made at, so a later
    /// read cannot pick its own width. A caller that needs the bare pointer —
    /// to hand to a call, or to compare — asks for it with `.ptr()`, which
    /// leaves the reach for a raw pointer visible at the site that wanted one.
    ///
    /// # Errors
    /// [`CodegenError::Internal`] when there is no enclosing function to find
    /// an entry block in; otherwise propagates the builder's.
    pub(in crate::hir_codegen) fn entry_slot(
        &mut self,
        ty: Repr<'ctx>,
        name: &str,
    ) -> Result<Addr<'ctx>, CodegenError> {
        // The kernel owns the entry-block positioning — a wrong-block alloca
        // is unreachable through this path — and emits it on a detached
        // builder, so this builder never moves.
        let alloca = self.ir().alloca_in_entry(ty, name)?;
        let alloca_inst = alloca
            .instruction()
            .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))?;
        // Only the machine code generator's stack colouring consumes the
        // markers, and it does not run at the `-O0` floor: a pair emitted
        // there is pure instruction noise. The same predicate keeps `end`
        // away, since nothing is registered for it to close.
        if !self.opts.opt_level.runs_ir_pipeline() {
            return Ok(Addr::assume(alloca, ty));
        }
        // The exact padded allocation size feeds the lifetime marker's
        // `immarg i64` size operand (see `LifetimeSlot::size`). `ty` is the
        // very type handed to `alloca_in_entry`, so `abi_size` is the exact
        // reservation — never under-reported, so stack colouring stays sound.
        let size = self.abi_layout().abi_size(ty);
        let slot = LifetimeSlot { ptr: alloca, size };
        // `llvm.lifetime.start` goes right next to its alloca, in the entry
        // block — a scope of its own, so the caller's position is not part of
        // the bargain. The matching `.end` fires on every clean function-exit
        // off the remembered slot.
        self.ir().with_position_after(alloca_inst, |fb| {
            lifetime::emit_start(self.context, &self.mcg.module, fb, slot);
            Ok(())
        })?;
        self.state.scopes.lifetime_slots.push(slot);
        Ok(Addr::assume(alloca, ty))
    }

    /// Store a null pointer into `alloca` right after the alloca
    /// instruction itself. Used by owned-`AxleString` locals so the
    /// exit-path `axle_string_free` reads a defined null on any
    /// control-flow path that didn't pass through the var_decl yet
    /// (e.g. an early `return` upstream of the decl).
    pub(in crate::hir_codegen) fn zero_init_alloca_in_entry(
        &mut self,
        alloca: Addr<'ctx>,
    ) -> Result<(), CodegenError> {
        let alloca_inst = alloca
            .ptr()
            .instruction()
            .ok_or_else(|| internal_err(msg::NO_ENCLOSING_FUNCTION))?;
        let null = self.pointer_type().const_null();
        // The store goes right *after* the alloca — placing it before would
        // make `verify()` fire "Instruction does not dominate all uses!" on
        // the alloca's own pointer. The scope owns both spellings of "after"
        // and leaves this builder's insertion point untouched.
        self.ir().with_position_after(alloca_inst, |fb| {
            fb.store_at(alloca, null)?;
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
        ptr: Pointer<'ctx>,
        st: StructRepr<'ctx>,
    ) -> Result<(), CodegenError> {
        // Skip the store for zero-field structs: LLVM still accepts
        // `store {} zeroinitializer`, but the instruction is dead by
        // construction and only adds IR noise pre-`-O1`.
        if st.field_count() == 0 {
            return Ok(());
        }
        self.ir().store(ptr, st.const_zero())?;
        Ok(())
    }

    /// Return the zero / null constant for `ty`. Covers every
    /// `Repr` arm; useful for default-initialisation paths
    /// that need a type-correct sentinel. Delegates to the kernel's
    /// single exhaustive implementation.
    pub(in crate::hir_codegen) fn zero_of(&self, ty: Repr<'ctx>) -> Value<'ctx> {
        self.ir().zero_of(ty)
    }

    /// Combined "alloca a slot in entry + store `value` into it" —
    /// covers param binding, loop counters,
    /// spill tmps, and other "give me a stack slot pre-loaded
    /// with this value" sites.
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
