//! The `finally` of one `try` site, on the two paths codegen owns.
//!
//! * the **rethrow tail**, reached when no catch clause matched, lowers it
//!   inline before propagating the pending exception;
//! * **normal completion** — the try-body fall-through and each catch
//!   fall-through — routes through one shared block that lowers it and then
//!   branches to the merge point.
//!
//! An exit that crosses the `try` (`return`, `break`, `continue`) runs a copy
//! sema wrote into the HIR, under a [`HirStmtKind::LeaveTry`]: it is not a path
//! of this module.
//!
//! Entry: the site's own `try` scope is closed, so what the body raises goes to
//! the construct around. Exit: the body is lowered once on each path.
//!
//! [`HirStmtKind::LeaveTry`]: axle_hir::stmt::HirStmtKind::LeaveTry

use axle_hir::stmt::HirBlock;

use super::try_layout::TryCatchLayout;
use crate::ctx::CaughtExceptionOwner;
use crate::error::CodegenError;
use crate::{dispatch_stmt, ProgramCodegen};

/// Whether the insertion block is still open once a `finally` body has been
/// lowered into it.
///
/// A `finally` that exits abruptly on its own (`return` / `throw`) supersedes
/// the transfer that was in flight, whose continuation is never emitted.
#[derive(Debug, Clone, Copy)]
pub(super) enum BlockAfterFinally {
    /// The body fell through — the caller's continuation is still reachable.
    Live,
    /// The body sealed the block — the caller must emit nothing more here.
    Terminated,
}

/// The `finally` body of one try site, or its absence.
#[derive(Clone, Copy)]
pub(super) struct SiteFinally<'hir> {
    pub(super) body: Option<&'hir HirBlock>,
}

impl SiteFinally<'_> {
    /// Lower the body with the site's exception in flight.
    ///
    /// The frame owns that exception until it is propagated: a body that leaves
    /// by its own `return`, jump or raise gives it up, and releases it on the
    /// way like the object of a handler it abandons.
    pub(super) fn emit_with_pending<'ctx>(
        self,
        cg: &mut ProgramCodegen<'ctx, '_>,
        layout: &TryCatchLayout<'ctx>,
    ) -> Result<BlockAfterFinally, CodegenError> {
        cg.state
            .scopes
            .caught_exception_owners
            .push(CaughtExceptionOwner {
                frame_field: None,
                value_slot: layout.value_slot,
            });
        let lowered = self.emit_inline(cg);
        cg.state.scopes.pop_caught_exception_owner()?;
        lowered
    }

    /// Fill the shared normal-completion block: lower the body there, then
    /// merge at `exit_bb`. The try-body fall-through and each catch
    /// fall-through branch here instead of to `exit_bb` directly, so the body
    /// is emitted once for all of them.
    ///
    /// A site with no `finally` has no such block and nothing to do — the
    /// fall-through edges already point at `exit_bb`.
    pub(super) fn emit_at_normal_completion<'ctx>(
        self,
        cg: &mut ProgramCodegen<'ctx, '_>,
        layout: &TryCatchLayout<'ctx>,
    ) -> Result<(), CodegenError> {
        let Some(finally_bb) = layout.finally_bb else {
            return Ok(());
        };
        cg.ir().position(finally_bb);
        match self.emit_inline(cg)? {
            BlockAfterFinally::Terminated => Ok(()),
            BlockAfterFinally::Live => {
                cg.ir().branch_to(layout.exit_bb)?;
                Ok(())
            }
        }
    }

    /// Lower the body at the current insertion point. A site with no `finally`
    /// emits nothing and reports the block live.
    fn emit_inline(
        self,
        cg: &mut ProgramCodegen<'_, '_>,
    ) -> Result<BlockAfterFinally, CodegenError> {
        let Some(block) = self.body else {
            return Ok(BlockAfterFinally::Live);
        };
        dispatch_stmt::lower_block(cg, block)?;
        Ok(match cg.current_block_is_terminated() {
            true => BlockAfterFinally::Terminated,
            false => BlockAfterFinally::Live,
        })
    }
}
