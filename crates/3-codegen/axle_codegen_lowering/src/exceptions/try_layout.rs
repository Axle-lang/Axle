//! `TryCatchLayout`: the allocas and basic blocks of one `try { … } catch …`
//! site, allocated up front in [`super::try_catch::lower_try_catch`] and
//! threaded through the body, dispatch and handler emission phases.

use axle_common::abi::EXCEPTION_CLASS_ID_KIND;
use axle_hir_core::verdict::Rethrow;

use axle_hir::stmt::HirTryCatchStmt;

use axle_codegen_llvm_kernel::ir::{Addr, Block, Function};

use super::exit_release::EXIT_RELEASE_SELECTOR_KIND;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::ProgramCodegen;

pub(super) struct TryCatchLayout<'ctx> {
    /// The thrown exception's pointer payload, read by handlers and the rethrow
    /// tail. An [`Addr`] like its siblings, so the held type travels to readers
    /// several files away.
    pub(super) value_slot: Addr<'ctx>,
    /// The thrown exception's static `TypeId.0`, read by the dispatch chain to
    /// pick a handler.
    pub(super) class_slot: Addr<'ctx>,
    /// The selector of the raising site whose exit release the in-flight
    /// exception owes if it leaves the frame; see [`super::exit_release`].
    pub(super) exit_release_slot: Addr<'ctx>,
    /// First block of the dispatch chain, where a `throw` in the try body
    /// branches after writing the slots.
    pub(super) dispatch_bb: Block<'ctx>,
    /// Merge point of the try-body fall-through and the tail of every handler.
    pub(super) exit_bb: Block<'ctx>,
    /// One block per catch clause.
    pub(super) handler_bbs: Vec<Block<'ctx>>,
    /// Tail reached when no catch clause matched; owned by the layout because
    /// the dispatch chain branches to it and `emit_rethrow_tail` fills it.
    ///
    /// `None` when sema proved ([`Rethrow::Never`]) a clause covers every class
    /// that can arrive: there is no tail to fill, and the last clause is entered
    /// without a test.
    pub(super) rethrow_bb: Option<Block<'ctx>>,
    /// Emits the `finally` body for the two normal completions (try-body
    /// fall-through, each catch handler's) then branches to `exit_bb`; `None`
    /// without a `finally`. The rethrow tail and the abrupt exits emit the body
    /// inline because their continuation differs from `exit_bb`.
    pub(super) finally_bb: Option<Block<'ctx>>,
}

impl<'ctx> TryCatchLayout<'ctx> {
    /// Allocates the slots in the entry block (so they survive the dispatch
    /// blocks even inside a loop) and appends the dispatch, exit and handler
    /// blocks at the function's tail.
    ///
    /// The `finally` block is read for its presence alone: a site that carries
    /// one also gets the shared normal-completion block that
    /// [`super::finally::RunnableFinally`] fills.
    pub(super) fn allocate<'hir>(
        cg: &mut ProgramCodegen<'ctx, 'hir>,
        function: Function<'ctx>,
        try_catch: &HirTryCatchStmt,
    ) -> Result<Self, CodegenError> {
        let n_catches = try_catch.catches.len();
        let ptr_ty = cg.pointer_type();
        // The class slot's width is the runtime's (`abi`); readers take it off the `Addr`.
        let class_ty = cg.ir().int_type_of(EXCEPTION_CLASS_ID_KIND);
        let value_slot = cg.entry_slot(ptr_ty.into(), labels::LL_TRY_VALUE)?;
        let class_slot = cg.entry_slot(class_ty.into(), labels::LL_TRY_CLASS)?;
        let selector_ty = cg.ir().int_type_of(EXIT_RELEASE_SELECTOR_KIND);
        let exit_release_slot = cg.entry_slot(selector_ty.into(), labels::LL_TRY_EXIT_RELEASE)?;
        let dispatch_bb = cg.ir().append_in(function, labels::LL_TRY_DISPATCH);
        let exit_bb = cg.ir().append_in(function, labels::LL_TRY_EXIT);
        let mut handler_bbs = Vec::with_capacity(n_catches);
        for i in 0..n_catches {
            handler_bbs.push(cg.ir().append_in(function, &labels::ll_try_handler(i)));
        }
        let rethrow_bb = match try_catch.rethrow {
            Rethrow::Possible => Some(cg.ir().append_in(function, labels::LL_TRY_RETHROW)),
            Rethrow::Never => None,
        };
        let finally_bb = try_catch
            .finally_block
            .as_ref()
            .map(|_| cg.ir().append_in(function, labels::LL_TRY_FINALLY));
        Ok(Self {
            value_slot,
            class_slot,
            exit_release_slot,
            dispatch_bb,
            exit_bb,
            handler_bbs,
            rethrow_bb,
            finally_bb,
        })
    }

    /// The handler block laid out for catch clause `clause`; the layout is built
    /// with one per clause, so a miss is an internal fault.
    pub(super) fn handler_block(&self, clause: usize) -> Result<Block<'ctx>, CodegenError> {
        self.handler_bbs
            .get(clause)
            .copied()
            .ok_or_else(|| internal_err(msg::catch_handler_block_missing(clause)))
    }
}
