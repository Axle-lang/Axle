//! `TryCatchLayout` — allocas and basic blocks owned by a single
//! `try { … } catch …` site. Allocated up front in
//! [`super::try_catch::lower_try_catch`] and threaded through the
//! body / dispatch / handler emission phases.

use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;
use inkwell::types::BasicType;
use inkwell::values::PointerValue;

pub(super) struct TryCatchLayout<'ctx> {
    /// `i8*` slot holding the thrown exception's pointer payload.
    /// Read by handlers + the rethrow tail.
    pub(super) value_slot: PointerValue<'ctx>,
    /// `i32` slot holding the thrown exception's static `TypeId.0`.
    /// Read by the dispatch chain to pick a handler.
    pub(super) class_slot: PointerValue<'ctx>,
    /// First BB of the dispatch chain. `throw` statements inside
    /// the try body branch here after writing to the slots.
    pub(super) dispatch_bb: inkwell::basic_block::BasicBlock<'ctx>,
    /// Common merge point — fall-through path of the try body and
    /// the tail of every handler land here.
    pub(super) exit_bb: inkwell::basic_block::BasicBlock<'ctx>,
    /// One entry per catch clause.
    pub(super) handler_bbs: Vec<inkwell::basic_block::BasicBlock<'ctx>>,
    /// Tail block reached when no catch clause matched. Allocated
    /// here (not inside `emit_dispatch_chain`) so the label is
    /// minted once per try-site — sharing the `LL_TRY_RETHROW`
    /// literal across nested try-catches would let LLVM auto-rename
    /// the collisions and break the per-block CSE identity assumed
    /// by the cache subsystems.
    pub(super) rethrow_bb: inkwell::basic_block::BasicBlock<'ctx>,
    /// `Some` block that emits the `finally` body for the two normal
    /// completion paths — the try-body fall-through and each catch
    /// handler's fall-through — then branches to `exit_bb`. `None`
    /// when the try has no `finally`. The rethrow tail and the abrupt
    /// exits (`return` / `break` / `continue` / `throw`) emit the
    /// `finally` body inline instead, because their continuation
    /// differs from `exit_bb` (propagate / return / loop target).
    pub(super) finally_bb: Option<inkwell::basic_block::BasicBlock<'ctx>>,
}

impl<'ctx> TryCatchLayout<'ctx> {
    /// Allocate the value/class slots in the entry block (so they
    /// survive across the dispatch BBs even when nested inside a
    /// loop) and append the dispatch / exit / handler blocks at the
    /// function's tail.
    pub(super) fn allocate<'hir>(
        cg: &mut ProgramCodegen<'ctx, 'hir>,
        function: inkwell::values::FunctionValue<'ctx>,
        n_catches: usize,
        has_finally: bool,
    ) -> Result<Self, CodegenError> {
        let ptr_ty = cg.opaque_ptr_type();
        let i32_ty = cg.context.i32_type();
        let value_slot =
            cg.build_entry_alloca(ptr_ty.as_basic_type_enum(), labels::LL_TRY_VALUE)?;
        let class_slot =
            cg.build_entry_alloca(i32_ty.as_basic_type_enum(), labels::LL_TRY_CLASS)?;
        let dispatch_bb = cg
            .context
            .append_basic_block(function, labels::LL_TRY_DISPATCH);
        let exit_bb = cg.context.append_basic_block(function, labels::LL_TRY_EXIT);
        let mut handler_bbs = Vec::with_capacity(n_catches);
        for i in 0..n_catches {
            handler_bbs.push(
                cg.context
                    .append_basic_block(function, &labels::ll_try_handler(i)),
            );
        }
        let rethrow_bb = cg
            .context
            .append_basic_block(function, labels::LL_TRY_RETHROW);
        let finally_bb = if has_finally {
            Some(
                cg.context
                    .append_basic_block(function, labels::LL_TRY_FINALLY),
            )
        } else {
            None
        };
        Ok(Self {
            value_slot,
            class_slot,
            dispatch_bb,
            exit_bb,
            handler_bbs,
            rethrow_bb,
            finally_bb,
        })
    }
}
