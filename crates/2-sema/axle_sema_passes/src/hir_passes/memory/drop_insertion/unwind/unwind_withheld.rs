//! The cleanups a `try` withholds from its raising sites, built per site.
//!
//! Entry: the entries the kernel's exit frames withhold from one raising site
//! (`Raise::withheld`). Exit: the statements the rethrow
//! tail of the outermost `try` replays when the exception leaves the frame, which
//! never name a local the site's own list releases.
//!
//! One definition holds everywhere: one level per enclosing `try`, innermost
//! first, each the scopes opened before that `try` and after the one around it,
//! below the site's floor. A site no `try` receives has floor `0`, its own list
//! releases every scope, and nothing is left to withhold.
//!
//! Two kinds of site carry the list. A call's exception is built by its callee,
//! so every withheld binding is owed. A `throw` hands out a value this frame
//! built, and a binding that value reads may be the exception itself: it is left
//! out here exactly as the releases ahead of the `throw` leave it out.

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::verdict::MachineForm;

use axle_hir::expr::WithheldLevel;

use crate::hir_passes::memory::drop_insertion::ledger::scope::CleanupEntry;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

impl Walker<'_> {
    /// The withheld entries a site may replay.
    ///
    /// None for a machine: its locals move into the coroutine frame after
    /// this pass, and a list naming them would address storage that no longer
    /// exists.
    fn replayable(&self, withheld: Vec<Vec<CleanupEntry>>) -> Vec<Vec<CleanupEntry>> {
        match self.machine {
            MachineForm::Plain => withheld,
            MachineForm::Unlowered | MachineForm::Resume { .. } => Vec::new(),
        }
    }

    /// The statements of each level, or nothing at all when no level owes
    /// anything — a site that owes nothing later carries no list.
    fn release_levels(&mut self, levels: Vec<Vec<CleanupEntry>>, span: Span) -> Vec<WithheldLevel> {
        let levels: Vec<WithheldLevel> = levels
            .into_iter()
            .map(|entries| WithheldLevel {
                stmts: self.release_batch(entries, span),
            })
            .collect();
        match levels.iter().all(|level| level.stmts.is_empty()) {
            true => Vec::new(),
            false => levels,
        }
    }

    /// The cleanups a **call** owes as its exception leaves each enclosing
    /// `try` unhandled — what that `try`'s handlers could still read, and what
    /// the site's own list does not already release.
    ///
    /// A level is owed once the exception has crossed that `try`'s `finally`, so
    /// codegen runs it at the one point that knows the `try` is being left: its
    /// rethrow tail. The locals of a level were declared before that `try`, on
    /// the way to the site, so they are defined on the path that replays them.
    pub(in super::super) fn withheld_unwind_decs(
        &mut self,
        withheld: Vec<Vec<CleanupEntry>>,
        span: Span,
    ) -> Vec<WithheldLevel> {
        let levels = self.replayable(withheld);
        self.release_levels(levels, span)
    }

    /// [`Self::withheld_unwind_decs`] for a **`throw`**, whose value leaves the
    /// frame with the exception: a binding in `thrown_reads` is kept alive, the
    /// leaking direction, since releasing it could free the object in flight.
    pub(in super::super) fn withheld_throw_decs(
        &mut self,
        withheld: Vec<Vec<CleanupEntry>>,
        thrown_reads: &HashSet<LocalId>,
        span: Span,
    ) -> Vec<WithheldLevel> {
        let levels = self
            .replayable(withheld)
            .into_iter()
            .map(|entries| {
                entries
                    .into_iter()
                    .filter(|entry| match entry.released_local() {
                        Some(local) => !thrown_reads.contains(&local),
                        None => true,
                    })
                    .collect()
            })
            .collect();
        self.release_levels(levels, span)
    }
}
