//! The cleanups a `try` withholds from its raising sites, built per site.
//!
//! Entry: the walker with the scope stack and `try` frames of one raising site,
//! and the floor that site's own list starts at. Exit: the statements the rethrow
//! tail of the outermost `try` replays when the exception leaves the frame, which
//! never name a local the site's own list releases.
//!
//! One definition holds everywhere: the scopes below **both** the site's floor
//! and the outermost enclosing `try`. A site no `try` receives has floor `0`, its
//! own list releases every scope, and nothing is left to withhold.
//!
//! Two kinds of site carry the list. A call's exception is built by its callee,
//! so every withheld binding is owed. A `throw` hands out a value this frame
//! built, and a binding that value reads may be the exception itself: it is left
//! out here exactly as the releases ahead of the `throw` leave it out.

use std::collections::HashSet;

use axle_diagnostics::Span;
use axle_hir::{HirStmt, LocalId};

use crate::hir_passes::memory::drop_insertion::ledger::scope::CleanupEntry;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

impl Walker<'_> {
    /// The scopes `[0..end)` the withheld list of a site whose own list starts at
    /// `floor` covers: the ones below both the floor and the outermost enclosing
    /// `try`.
    ///
    /// Capped by the floor so the two lists never overlap. A site no `try`
    /// receives has floor `0`: its own list already releases every scope, and the
    /// rethrow tail would release the ones before the `try` a second time.
    fn withheld_end(&self, floor: usize) -> usize {
        let outermost_try = self.try_frames.first().map_or(0, |frame| frame.depth);
        outermost_try.min(floor)
    }

    /// The entries of the scopes below the site's floor and below the
    /// **outermost** enclosing `try`, in the order they run.
    ///
    /// None for an `async fn`: its locals move into the coroutine frame after
    /// this pass, and a list naming them would address storage that no longer
    /// exists. A `try` deeper than the scope stack is a drifted stack and is
    /// reported, not clamped.
    fn withheld_entries(&mut self, floor: usize) -> Vec<CleanupEntry> {
        if self.in_async_body {
            return Vec::new();
        }
        let end = self.withheld_end(floor);
        self.entries_lifo(0..end)
    }

    /// The cleanups a **call** owes when its exception leaves the frame — what
    /// no handler of this frame reads once the exception has left it, and what
    /// the site's own list does not already release.
    ///
    /// They are owed when the exception is handled by no `try` of the frame and
    /// leaves it, after every `finally` it crosses on the way, so codegen runs
    /// them at the one point that knows it is leaving: the rethrow tail of that
    /// outermost `try`. A local declared before it is defined on every path to
    /// that tail; one declared inside its body is not, and is left to leak.
    pub(in super::super) fn withheld_unwind_decs(
        &mut self,
        floor: usize,
        span: Span,
    ) -> Vec<HirStmt> {
        let entries = self.withheld_entries(floor);
        self.release_batch(entries, span)
    }

    /// [`Self::withheld_unwind_decs`] for a **`throw`**, whose value leaves the
    /// frame with the exception: a binding in `thrown_reads` is kept alive, the
    /// leaking direction, since releasing it could free the object in flight.
    pub(in super::super) fn withheld_throw_decs(
        &mut self,
        floor: usize,
        thrown_reads: &HashSet<LocalId>,
        span: Span,
    ) -> Vec<HirStmt> {
        let entries = self
            .withheld_entries(floor)
            .into_iter()
            .filter(|entry| match entry {
                CleanupEntry::Release(local) => !thrown_reads.contains(local),
                CleanupEntry::Defer(_) => true,
            })
            .collect();
        self.release_batch(entries, span)
    }
}
