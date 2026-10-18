//! The `finally` protocol of one `try` site — the single owner of when its
//! body is pushed onto `EmitState::finally_stack`, popped off it, and lowered.
//!
//! Entry: the `finally { … }` block of a try site (or its absence), with the
//! builder positioned anywhere. Exit: the frame is off `finally_stack` and the
//! body has been lowered once at each exit path that owns a continuation of
//! its own.
//!
//! A `finally` body runs on three kinds of exit path, and the split between
//! them is what this module exists to hold:
//!
//! * **abrupt exits** — `return` / `break` / `continue` / a `throw` escaping a
//!   catch body — find the body on `finally_stack` and lower it inline through
//!   [`ProgramCodegen::emit_finallies_above_depth`], which walks every frame
//!   being abandoned at once;
//! * the **rethrow tail**, reached when no catch clause matched, lowers it
//!   inline before propagating the pending exception;
//! * **normal completion** — the try-body fall-through and each catch
//!   fall-through — routes through one shared block that lowers it and then
//!   branches to the merge point.
//!
//! The last two are the ones spelled here, and both are reachable only from
//! [`RunnableFinally`], which cannot be built except by popping the frame. That
//! is the pop-before-emit invariant made structural: a body lowered while its
//! own frame is still on the stack would re-enter that frame on its first
//! `return` or `throw` and recurse without bound, and a `throw` inside it must
//! reach the OUTER construct, not this one.

use axle_hir::HirBlock;

use super::try_layout::TryCatchLayout;
use crate::error::CodegenError;
use crate::hir_codegen::{dispatch_stmt, ProgramCodegen};

/// Whether the insertion block is still open once a `finally` body has been
/// lowered into it.
///
/// A `finally` that exits abruptly on its own (`return` / `throw`) supersedes
/// the transfer that was in flight: the pending exception or return value is
/// dropped and the caller's continuation is never emitted.
#[derive(Debug, Clone, Copy)]
pub(super) enum BlockAfterFinally {
    /// The body fell through — the caller's continuation is still reachable.
    Live,
    /// The body sealed the block — the caller must emit nothing more here.
    Terminated,
}

/// The `finally` body of one try site while its frame sits on
/// `EmitState::finally_stack`, where abrupt exits inside the try and catch
/// bodies find it.
///
/// Consumed by [`Self::pop`]; there is no way to lower the body from here.
pub(super) struct ActiveFinally<'hir> {
    body: Option<&'hir HirBlock>,
}

/// The same body once its frame has been popped — the only type that can
/// lower it. Holding one is the proof that the lowering cannot re-enter its
/// own frame.
pub(super) struct RunnableFinally<'hir> {
    body: Option<&'hir HirBlock>,
}

impl<'hir> ActiveFinally<'hir> {
    /// Push the body onto `finally_stack` so abrupt exits inside the try and
    /// catch bodies run it on their way out. A site with no `finally` pushes
    /// no frame and leaves every depth snapshot untouched.
    ///
    /// The block is cloned because `EmitState` is parameterised by `'ctx`
    /// alone and cannot borrow the HIR.
    pub(super) fn push(cg: &mut ProgramCodegen<'_, '_>, body: Option<&'hir HirBlock>) -> Self {
        if let Some(block) = body {
            cg.state.scopes.finally_stack.push(block.clone());
        }
        Self { body }
    }

    /// Pop the frame and hand back the token the two block-owning exit paths
    /// need to lower the body. `pop` is reached only when `push` pushed a frame,
    /// so an empty `finally_stack` here is a scope removed one time too many —
    /// the typed door names it rather than ignoring the bare `Vec::pop`.
    pub(super) fn pop(
        self,
        cg: &mut ProgramCodegen<'_, '_>,
    ) -> Result<RunnableFinally<'hir>, CodegenError> {
        if self.body.is_some() {
            cg.state.scopes.pop_finally()?;
        }
        Ok(RunnableFinally { body: self.body })
    }
}

impl RunnableFinally<'_> {
    /// Lower the body at the current insertion point. A site with no `finally`
    /// emits nothing and reports the block live.
    pub(super) fn emit_inline(
        &self,
        cg: &mut ProgramCodegen<'_, '_>,
    ) -> Result<BlockAfterFinally, CodegenError> {
        let Some(block) = self.body else {
            return Ok(BlockAfterFinally::Live);
        };
        dispatch_stmt::lower_block(cg, block)?;
        Ok(if cg.current_block_is_terminated() {
            BlockAfterFinally::Terminated
        } else {
            BlockAfterFinally::Live
        })
    }

    /// Fill the shared normal-completion block: lower the body there, then
    /// merge at `exit_bb`. The try-body fall-through and each catch
    /// fall-through branch here instead of to `exit_bb` directly, so the body
    /// is emitted once for all of them.
    ///
    /// A site with no `finally` has no such block and nothing to do — the
    /// fall-through edges already point at `exit_bb`.
    pub(super) fn emit_at_normal_completion<'ctx>(
        &self,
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
}
