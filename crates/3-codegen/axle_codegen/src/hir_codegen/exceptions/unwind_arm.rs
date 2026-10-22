//! When a post-call unwind edge may be bare, and when its arm may be shared.
//!
//! Both are questions about the **frame** around a site's own cleanups: no
//! enclosing `try`, no active `finally`, an empty cleanup chain. They are
//! answered here once so the two askers cannot drift. Entry: a site has already
//! split its guard. Exit: a verdict, nothing emitted.

use axle_hir::{CleanupSetId, HirStmt, UnwindReplay};

use axle_codegen_kernel::ir::Block;

use crate::hir_codegen::ctx::cache::block_cache_state::FailureSource;
use crate::hir_codegen::ctx::cleanup::steps;
use crate::hir_codegen::ProgramCodegen;

impl<'ctx> ProgramCodegen<'ctx, '_> {
    /// Whether the **frame** around a site's cleanups lets its arm be shared: the
    /// set must be one sema interned (a `defer` body never is) and nothing but the
    /// cleanups may contribute to the arm.
    ///
    /// With both, the arm is the take, the cleanups, the re-stash and a terminator
    /// that is a constant of the function. The value operands are then sound across
    /// sites: an `Alloca`-backed binding is *reloaded* inside the shared block, and
    /// a `Direct` one has a single definition that dominates every site.
    pub(super) fn frame_allows_shared_arm(&self, set: CleanupSetId) -> bool {
        set.is_shared() && self.frame_contributes_no_cleanup()
    }

    /// The arm an earlier site of `replay`'s set already emitted, when this site
    /// may branch to it — same cleanups, and the same source to read the failure
    /// from.
    ///
    /// The cleanup count is part of the match: it is the one thing about a reused
    /// arm this site can check for itself, and a list edited apart from its twins
    /// shows up as a count that no longer agrees.
    pub(super) fn shared_arm_for(
        &self,
        replay: UnwindReplay<'_>,
        source: FailureSource,
    ) -> Option<Block<'ctx>> {
        self.state
            .caches
            .unwind_arm(replay.set)
            .filter(|arm| arm.cleanup_len == replay.stmts.len() && arm.source == source)
            .map(|arm| arm.block)
    }

    /// `true` when the post-call unwind edge carries no code at all between its
    /// entry and its terminator, so the exception can stay where the callee left
    /// it.
    ///
    /// One conjunct per thing that edge can emit, in the order it emits them:
    ///
    /// * a try-scope on the stack routes into its dispatch chain, which consumes
    ///   the `(value, class_id)` pair as SSA and so needs the take;
    /// * an active `finally` body is arbitrary user code, and it must not
    ///   re-observe the in-flight exception through its own post-call poll —
    ///   that is the whole reason the take happens before it;
    /// * a non-empty [`steps`] runs `synchronized` unlocks,
    ///   owned-FFI-string frees, the caught objects of the handlers the exception
    ///   is leaving, or the arena rewind;
    /// * a call-site unwind cleanup releases the owned locals live here;
    /// * a failure sitting somewhere this frame's caller does not look has to be
    ///   moved first ([`failure_is_where_the_caller_looks`]).
    ///
    /// The first three are about the frame ([`frame_contributes_no_cleanup`]), the
    /// last two about the site. Any one of the five makes the take load-bearing; with
    /// all five absent, the take plus its matching `__axle_throw` cancel out.
    pub(super) fn is_bare_unwind_edge(
        &self,
        unwind_cleanups: &[HirStmt],
        source: FailureSource,
    ) -> bool {
        self.frame_contributes_no_cleanup()
            && unwind_cleanups.is_empty()
            && self.failure_is_where_the_caller_looks(source)
    }

    /// Whether a failure found at `source` is already what this frame's caller
    /// reads: the runtime slot for a frame the caller polls, the record for a frame
    /// that returns the tag. The last conjunct of [`is_bare_unwind_edge`], and the
    /// only one about the failure rather than the frame or the cleanup list.
    fn failure_is_where_the_caller_looks(&self, source: FailureSource) -> bool {
        match source {
            FailureSource::RuntimeSlot => !self.current_fn_takes_failure_slot(),
            FailureSource::Record => self.current_fn_takes_failure_slot(),
        }
    }

    /// The three conjuncts of [`is_bare_unwind_edge`] that are about the **frame**
    /// rather than about the site's own cleanup list: no enclosing `try`, no active
    /// `finally`, an empty [`steps`] chain.
    ///
    /// Read by [`is_bare_unwind_edge`] and by [`frame_allows_shared_arm`], and it is one
    /// function for the reason the two asks agree: both answer "is there anything
    /// here besides the cleanups". A further contributor written into one caller and
    /// not the other is a site sharing an arm built without it — a `synchronized`
    /// unlock, say, emitted by the arm of a `synchronized`-free site.
    fn frame_contributes_no_cleanup(&self) -> bool {
        !self.state.scopes.has_open_try()
            && self.current_finally_depth() == 0
            && steps::is_empty(self)
    }
}
