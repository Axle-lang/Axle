//! `TryCatchLayout` — allocas and basic blocks owned by a single
//! `try { … } catch …` site. Allocated up front in
//! [`super::try_catch::lower_try_catch`] and threaded through the
//! body / dispatch / handler emission phases.

use inkwell::types::BasicType;
use inkwell::values::FunctionValue;

use axle_codegen_kernel::ir::{Addr, Block};
use axle_common::abi::EXCEPTION_CLASS_ID_KIND;

use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

pub(super) struct TryCatchLayout<'ctx> {
    /// Slot holding the thrown exception's pointer payload.
    /// Read by handlers + the rethrow tail.
    ///
    /// An [`Addr`], with its sibling: the two are written on the throw path
    /// and read on the dispatch path, several files apart, and a pointer slot
    /// beside an `i32` one is a pair only position tells apart. The type each
    /// holds is stated here, at the allocation, and travels to every reader.
    pub(super) value_slot: Addr<'ctx>,
    /// Slot holding the thrown exception's static `TypeId.0`.
    /// Read by the dispatch chain to pick a handler.
    pub(super) class_slot: Addr<'ctx>,
    /// First BB of the dispatch chain. `throw` statements inside
    /// the try body branch here after writing to the slots.
    pub(super) dispatch_bb: Block<'ctx>,
    /// Common merge point — fall-through path of the try body and
    /// the tail of every handler land here.
    pub(super) exit_bb: Block<'ctx>,
    /// One entry per catch clause.
    pub(super) handler_bbs: Vec<Block<'ctx>>,
    /// Tail block reached when no catch clause matched. Allocated
    /// here (not inside `emit_dispatch_chain`) so the label is
    /// minted once per try-site — sharing the `LL_TRY_RETHROW`
    /// literal across nested try-catches would let LLVM auto-rename
    /// the collisions and break the per-block CSE identity assumed
    /// by the cache subsystems.
    pub(super) rethrow_bb: Block<'ctx>,
    /// `Some` block that emits the `finally` body for the two normal
    /// completion paths — the try-body fall-through and each catch
    /// handler's fall-through — then branches to `exit_bb`. `None`
    /// when the try has no `finally`. The rethrow tail and the abrupt
    /// exits (`return` / `break` / `continue` / `throw`) emit the
    /// `finally` body inline instead, because their continuation
    /// differs from `exit_bb` (propagate / return / loop target).
    pub(super) finally_bb: Option<Block<'ctx>>,
}

impl<'ctx> TryCatchLayout<'ctx> {
    /// Allocate the value/class slots in the entry block (so they
    /// survive across the dispatch BBs even when nested inside a
    /// loop) and append the dispatch / exit / handler blocks at the
    /// function's tail.
    pub(super) fn allocate<'hir>(
        cg: &mut ProgramCodegen<'ctx, 'hir>,
        function: FunctionValue<'ctx>,
        n_catches: usize,
        has_finally: bool,
    ) -> Result<Self, CodegenError> {
        let ptr_ty = cg.opaque_ptr_type();
        // The class slot's width is the runtime's, not this site's — every
        // reader below takes it off the `Addr`, so it is stated once here and
        // read from `abi` rather than spelled.
        let class_ty = cg.ir().int_type_of(EXCEPTION_CLASS_ID_KIND);
        let value_slot = cg.entry_slot(ptr_ty.as_basic_type_enum(), labels::LL_TRY_VALUE)?;
        let class_slot = cg.entry_slot(class_ty.as_basic_type_enum(), labels::LL_TRY_CLASS)?;
        let dispatch_bb = cg.ir().append_in(function, labels::LL_TRY_DISPATCH);
        let exit_bb = cg.ir().append_in(function, labels::LL_TRY_EXIT);
        let mut handler_bbs = Vec::with_capacity(n_catches);
        for i in 0..n_catches {
            handler_bbs.push(cg.ir().append_in(function, &labels::ll_try_handler(i)));
        }
        let rethrow_bb = cg.ir().append_in(function, labels::LL_TRY_RETHROW);
        let finally_bb = if has_finally {
            Some(cg.ir().append_in(function, labels::LL_TRY_FINALLY))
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
