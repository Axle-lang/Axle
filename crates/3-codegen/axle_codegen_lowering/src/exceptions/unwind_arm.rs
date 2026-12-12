//! When a post-call unwind edge may be bare, and when its arm may be shared.
//!
//! Both are questions about the **frame** around a site's own cleanups: no
//! enclosing `try`, no active `finally`, an empty cleanup chain. They are
//! answered here once so the two askers cannot drift. Entry: a site has already
//! split its guard. Exit: a verdict, nothing emitted.

use axle_hir_core::ids::CleanupSetId;

use axle_hir::expr::UnwindReplay;
use axle_hir::stmt::HirStmt;

use axle_codegen_llvm_kernel::ir::Block;

use crate::ctx::cache::block_cache_state::FailureSource;
use crate::ctx::cleanup::steps;
use crate::ProgramCodegen;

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
    /// may branch to it: same cleanups, same source to read the failure from.
    ///
    /// The cleanup count is part of the match because it is the one thing about a
    /// reused arm this site can check itself; a list edited apart from its twins
    /// shows up as a count that disagrees.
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

    /// Whether the post-call unwind edge carries no code between its entry and
    /// its terminator, so the exception can stay where the callee left it.
    ///
    /// One conjunct per thing that edge can emit:
    ///
    /// * a try-scope routes into its dispatch chain, which consumes the
    ///   `(value, class_id)` pair as SSA and so needs the take;
    /// * an active `finally` body is user code that must not re-observe the
    ///   in-flight exception through its own post-call poll, so the take
    ///   happens before it;
    /// * a non-empty [`steps`] chain runs `synchronized` unlocks, FFI-string
    ///   frees, caught-object frees or the arena rewind;
    /// * a call-site unwind cleanup releases the owned locals live here;
    /// * a failure somewhere this frame's caller does not look has to be moved
    ///   first ([`failure_is_where_the_caller_looks`]).
    ///
    /// The first three are about the frame ([`frame_contributes_no_cleanup`]),
    /// the last two about the site. With all five absent, the take and its
    /// matching `__axle_throw` cancel out.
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
    /// reads: the runtime slot for a frame the caller polls, the record for a
    /// frame that returns the tag.
    fn failure_is_where_the_caller_looks(&self, source: FailureSource) -> bool {
        match source {
            FailureSource::RuntimeSlot => !self.current_fn_takes_failure_slot(),
            FailureSource::Record => self.current_fn_takes_failure_slot(),
        }
    }

    /// No enclosing `try`, no active `finally`, an empty [`steps`] chain: the
    /// frame-side conjuncts of [`is_bare_unwind_edge`], shared with
    /// [`frame_allows_shared_arm`] because both ask "is there anything here
    /// besides the cleanups". A contributor known to only one of them would let a
    /// site share an arm built without it.
    fn frame_contributes_no_cleanup(&self) -> bool {
        !self.state.scopes.has_open_try()
            && self.current_finally_depth() == 0
            && steps::is_empty(self)
    }
}
