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

use axle_diagnostics::Span;
use axle_hir::HirStmt;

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

    /// The cleanups of the scopes below the site's floor and below the
    /// **outermost** enclosing `try` — what no handler of this frame reads once
    /// the exception has left it, and what the site's own list does not already
    /// release.
    ///
    /// They are owed when the exception is handled by no `try` of the frame and
    /// leaves it, after every `finally` it crosses on the way, so codegen runs
    /// them at the one point that knows it is leaving: the rethrow tail of that
    /// outermost `try`. A local declared before it is defined on every path to
    /// that tail; one declared inside its body is not, and is left to leak.
    ///
    /// Not built for an `async fn`: its locals move into the coroutine frame
    /// after this pass, and a list naming them would address storage that no
    /// longer exists. A `try` deeper than the scope stack is a drifted stack and
    /// is reported, not clamped.
    pub(in super::super) fn withheld_unwind_decs(
        &mut self,
        floor: usize,
        span: Span,
    ) -> Vec<HirStmt> {
        if self.in_async_body {
            return Vec::new();
        }
        let end = self.withheld_end(floor);
        let entries = self.entries_lifo(0..end);
        self.release_batch(entries, span)
    }
}
