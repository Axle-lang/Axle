//! The exit release: what an exception leaving the frame owes after the `try`
//! that could have handled it kept it back.
//!
//! A raising site inside a `try` releases, on its own edge, only the owned
//! locals the `try` body declared — the handler reads everything declared before
//! it. When no handler takes the exception it crosses every `finally` and leaves
//! the frame, and the locals declared before the `try` are then owed a release
//! that must come **after** those `finally` bodies, which may read them. Sema
//! stamps that list on the site (`UnwindReplay::withheld`); this module carries
//! it from the site to the one point that knows the exception is leaving. A
//! site whose floor is the frame's start has nothing withheld and registers
//! nothing: its selector is the one that owes nothing.
//!
//! Entry: a site routing into a `try` scope registers its list and writes the
//! returned selector beside the exception. Exit: the rethrow tail that has no
//! scope left reads the selector and replays the list of the site it names.
//!
//! The selector is `0` for an exception owing nothing, the site's id otherwise,
//! so a stale value can never name a list: every route into a scope writes it
//! (`PendingException` carries it).

use axle_common::IntKind;
use axle_hir::HirStmt;

use axle_codegen_kernel::ir::Int;
use axle_codegen_kernel::regions::{TagSwitch, TagSwitchLabels};

use crate::error::CodegenError;
use crate::hir_codegen::ctx::ExitRelease;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

use super::post_call_check::emit_call_site_unwind_cleanups;

/// The width of the selector slot and of its constants.
pub(super) const EXIT_RELEASE_SELECTOR_KIND: IntKind = IntKind::U32;

/// The selector of an exception that owes nothing when it leaves the frame.
const OWES_NOTHING: u32 = 0;

/// Lowering sits here, not beside the type in `ctx`: it is the replay half of the
/// protocol this module owns, and `ctx` holds state without emitting IR.
impl ExitRelease {
    /// Lower this site's cleanups in order, stopping at the first that leaves
    /// the block.
    fn lower(&self, cg: &mut ProgramCodegen<'_, '_>) -> Result<(), CodegenError> {
        emit_call_site_unwind_cleanups(cg, &self.cleanups)
    }
}

impl<'ctx> ProgramCodegen<'ctx, '_> {
    fn selector_naming(&self, value: u32) -> Int<'ctx> {
        self.ir()
            .const_of_kind(EXIT_RELEASE_SELECTOR_KIND, i128::from(value))
    }

    /// The selector of an exception that owes nothing when it leaves the frame.
    pub(super) fn owes_nothing_selector(&self) -> Int<'ctx> {
        self.selector_naming(OWES_NOTHING)
    }

    /// Register `cleanups` as what the site now routing into the innermost `try`
    /// scope owes if its exception leaves the frame, and return the selector to
    /// store beside the exception. An empty list owes nothing.
    pub(super) fn register_exit_release(
        &mut self,
        cleanups: &[HirStmt],
    ) -> Result<Int<'ctx>, CodegenError> {
        let owed = self.state.scopes.register_exit_release(cleanups)?;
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
        releases: &[ExitRelease],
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
