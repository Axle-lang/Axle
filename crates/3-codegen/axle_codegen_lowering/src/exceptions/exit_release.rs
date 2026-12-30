//! The exit release: what an exception leaving the frame owes after the `try`
//! that could have handled it kept it back.
//!
//! A raising site inside a `try` releases, on its own edge, only the owned
//! locals the `try` body declared — the handler reads everything declared before
//! it. When no handler takes the exception it crosses every `finally` and leaves
//! the frame, and the locals declared before the `try` are then owed a release
//! that must come **after** those `finally` bodies, which may read them. The
//! same holds one `try` at a time: a local declared between two nested `try`s
//! is read by the inner one's handlers and by nothing further out, so it is
//! owed when the exception leaves the inner `try`. Sema stamps one level per
//! enclosing `try` on the site (`UnwindReplay::withheld`); this module carries
//! them from the site to each point that knows a `try` is being left. A site
//! whose floor is the frame's start has nothing withheld and registers nothing:
//! its selector is the one that owes nothing.
//!
//! Entry: a site routing into a `try` scope registers its levels and writes the
//! returned selector beside the exception. Exit: each rethrow tail reads the
//! selector and replays, for the site it names, the level of the `try` it
//! leaves.
//!
//! The selector is `0` for an exception owing nothing, the site's id otherwise,
//! so a stale value can never name a list: every route into a scope writes it
//! (`PendingException` carries it).

use axle_common::IntKind;

use axle_hir::expr::WithheldLevel;
use axle_hir::stmt::HirStmt;

use axle_codegen_llvm_kernel::ir::Int;
use axle_codegen_llvm_kernel::regions::{TagSwitch, TagSwitchLabels};

use crate::ctx::{ExitRelease, ExitReleaseId};
use crate::error::CodegenError;
use crate::labels;
use crate::ProgramCodegen;

/// The width of the selector slot and of its constants.
pub(super) const EXIT_RELEASE_SELECTOR_KIND: IntKind = IntKind::U32;

/// The selector of an exception that owes nothing when it leaves the frame.
const OWES_NOTHING: u32 = 0;

/// What one registered site owes at the `try` being left.
pub(super) struct OwedAtTry {
    /// The selector value that names the site.
    id: ExitReleaseId,
    /// The statements owed, in the order they run.
    cleanups: Vec<HirStmt>,
}

impl OwedAtTry {
    /// What the sites in `releases` owe at the `try` now being left. Each
    /// site's level is taken off it, so what `releases` still holds is owed
    /// further out.
    pub(super) fn leaving_try(releases: &mut [ExitRelease]) -> Vec<OwedAtTry> {
        releases
            .iter_mut()
            .map(|release| OwedAtTry {
                id: release.id,
                cleanups: release.leave_try(),
            })
            .filter(|owed| !owed.cleanups.is_empty())
            .collect()
    }

    /// Lower this site's cleanups in order, stopping at the first that leaves
    /// the block.
    fn lower(&self, cg: &mut ProgramCodegen<'_, '_>) -> Result<(), CodegenError> {
        cg.emit_call_site_unwind_cleanups(&self.cleanups)
    }
}

impl<'ctx> ProgramCodegen<'ctx, '_> {
    /// The selector of an exception that owes nothing when it leaves the frame.
    pub(super) fn owes_nothing_selector(&self) -> Int<'ctx> {
        self.selector_naming(OWES_NOTHING)
    }

    fn selector_naming(&self, value: u32) -> Int<'ctx> {
        self.ir()
            .const_of_kind(EXIT_RELEASE_SELECTOR_KIND, i128::from(value))
    }

    /// Register `withheld` as what the site now routing into the innermost `try`
    /// scope owes as its exception leaves each open `try`, and return the
    /// selector to store beside the exception. Levels that are all empty owe
    /// nothing.
    pub(super) fn register_exit_release(
        &mut self,
        withheld: &[WithheldLevel],
    ) -> Result<Int<'ctx>, CodegenError> {
        let owed = self.state.scopes.record_withheld_releases(withheld)?;
        Ok(match owed {
            Some(id) => self.selector_naming(id.selector()),
            None => self.owes_nothing_selector(),
        })
    }

    /// Replay the cleanups of the registered site `selector` names, then rejoin.
    ///
    /// The block is left positioned on the join, ready for the propagation that
    /// hands the exception to the caller. With nothing registered there is
    /// nothing to branch on and no block is opened.
    pub(super) fn emit_exit_release(
        &mut self,
        selector: Int<'ctx>,
        releases: &[OwedAtTry],
    ) -> Result<(), CodegenError> {
        if releases.is_empty() {
            return Ok(());
        }
        let mut switch = TagSwitch::open(
            &self.ir(),
            selector,
            TagSwitchLabels {
                case: labels::LL_TRY_EXIT_RELEASE_SITE,
                cont: labels::LL_TRY_EXIT_RELEASE_JOIN,
            },
        )?;
        for release in releases {
            let site = release.id.selector();
            switch.arm_named(
                &self.ir(),
                self.selector_naming(site),
                &labels::ll_try_exit_release_site(site),
            )?;
            release.lower(self)?;
        }
        // A selector naming no site owes nothing, so the default is the join.
        let join = switch.cont();
        switch.close(&self.ir(), join)?;
        Ok(())
    }
}
