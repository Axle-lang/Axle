//! `TryCatchLayout` — allocas and basic blocks owned by a single
//! `try { … } catch …` site. Allocated up front in
//! [`super::try_catch::lower_try_catch`] and threaded through the
//! body / dispatch / handler emission phases.

use axle_common::abi::EXCEPTION_CLASS_ID_KIND;
use axle_hir::{HirBlock, Rethrow};

use axle_codegen_kernel::ir::{Addr, Block, Function};

use super::exit_release::EXIT_RELEASE_SELECTOR_KIND;
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

pub(super) struct TryCatchLayout<'ctx> {
    /// Slot holding the thrown exception's pointer payload, read by handlers
    /// and the rethrow tail. An [`Addr`] like its sibling, so the type each
    /// holds travels from the allocation to readers several files away.
    pub(super) value_slot: Addr<'ctx>,
    /// Slot holding the thrown exception's static `TypeId.0`.
    /// Read by the dispatch chain to pick a handler.
    pub(super) class_slot: Addr<'ctx>,
    /// Slot holding the selector of the raising site whose exit release the
    /// in-flight exception owes if it leaves the frame — see
    /// [`super::exit_release`].
    pub(super) exit_release_slot: Addr<'ctx>,
    /// First BB of the dispatch chain. `throw` statements inside
    /// the try body branch here after writing to the slots.
    pub(super) dispatch_bb: Block<'ctx>,
    /// Common merge point — fall-through path of the try body and
    /// the tail of every handler land here.
    pub(super) exit_bb: Block<'ctx>,
    /// One entry per catch clause.
    pub(super) handler_bbs: Vec<Block<'ctx>>,
    /// Tail block reached when no catch clause matched. Owned by the layout
    /// rather than minted inside `emit_dispatch_chain` because two phases need
    /// the same block: the dispatch chain branches to it (as the last
    /// `next_bb`, or directly when the site carries no catch clause) and
    /// `emit_rethrow_tail` fills it. Nested try-sites sharing the
    /// `LL_TRY_RETHROW` name is harmless — a block name is cosmetic, LLVM
    /// renames the collision, and the CSE caches key on SSA identity rather
    /// than on block names.
    ///
    /// `None` when sema proved ([`Rethrow::Never`]) every class that can arrive
    /// is covered by a clause: there is then no tail to fill, and the last
    /// clause is entered without a test.
    pub(super) rethrow_bb: Option<Block<'ctx>>,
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
    ///
    /// `finally` is read for its presence alone: a site that carries one also
    /// gets the shared normal-completion block that
    /// [`super::finally::RunnableFinally`] fills.
    pub(super) fn allocate<'hir>(
        cg: &mut ProgramCodegen<'ctx, 'hir>,
        function: Function<'ctx>,
        n_catches: usize,
        finally: Option<&HirBlock>,
        rethrow: Rethrow,
    ) -> Result<Self, CodegenError> {
        let ptr_ty = cg.pointer_type();
        // The class slot's width is the runtime's, not this site's — every
        // reader below takes it off the `Addr`, so it is stated once here and
        // read from `abi` rather than spelled.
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
        let rethrow_bb = match rethrow {
            Rethrow::Possible => Some(cg.ir().append_in(function, labels::LL_TRY_RETHROW)),
            Rethrow::Never => None,
        };
        let finally_bb = finally.map(|_| cg.ir().append_in(function, labels::LL_TRY_FINALLY));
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
