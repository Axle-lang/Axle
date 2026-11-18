//! The walker's door to the site decisions: state what the producers proved
//! about the allocation a binding is initialised with, file the verdict, and
//! read back which exits release it.
//!
//! Entry: the declaration of the binding, before anything is registered for it.
//! Exit: the site has one filed decision; a second filing of the same site is an
//! internal error carrying the allocation's span.

use axle_diagnostics::Span;
use axle_hir::{AllocEscape, HirExpr, HirExprKind, HirNodeId, LocalId};
use axle_sema_kernel::ownership::decide::{decide, DepartureKind, Filed};

use super::walker::Walker;
use crate::error::SemanticError;
use crate::hir_passes::memory::drop_insertion::bindings::drop_flags::FlagIntent;
use crate::hir_passes::memory::drop_insertion::decision::facts::{counted_site, frame_site};
use crate::hir_passes::memory::drop_insertion::decision::heap_site::{Handover, HeapSite};
use crate::hir_passes::memory::drop_insertion::decision::SiteFacts;
use crate::hir_passes::memory::drop_insertion::ledger::scope::ExitPaths;

/// The pass a broken-invariant diagnostic names.
const PASS_NAME: &str = "drop_insertion";

impl Walker<'_> {
    /// What the producers proved about the heap allocation `site` that
    /// initialises `binding`.
    pub(in super::super) fn heap_site(
        &self,
        site: HirNodeId,
        escape: AllocEscape,
        binding: LocalId,
        flag: FlagIntent,
    ) -> HeapSite {
        HeapSite {
            site,
            escape,
            handover: self.handover_of(binding, flag),
            kind: self
                .departure_kinds
                .sole(binding)
                .unwrap_or(DepartureKind::HandedOn),
        }
    }

    /// File the decision `facts` earn for `site`.
    pub(in super::super) fn file_site_decision(
        &mut self,
        site: HirNodeId,
        facts: &SiteFacts,
        span: Span,
    ) {
        let filed = self.decisions.file(site, decide(facts));
        match filed {
            Filed::Accepted => {}
            Filed::Held => self.errors.push(SemanticError::lowering_invariant_broken(
                PASS_NAME,
                "this allocation site was decided twice",
                span,
            )),
        }
    }

    /// File the decision of a value the frame owns: a stack object, or what a
    /// branch of confined objects yields. `init` is the declaration's
    /// initialiser, seen through the widening casts that name the same storage.
    pub(in super::super) fn file_frame_site(&mut self, init: Option<&HirExpr>, span: Span) {
        let Some(init) = init else {
            return;
        };
        self.file_site_decision(init.peel_casts().id, &frame_site(), span);
    }

    /// File the decision of a counted object: a `share new` initialiser is
    /// released by the last drop of its count.
    pub(in super::super) fn file_counted_site(&mut self, init: Option<&HirExpr>, span: Span) {
        let Some(init) = init else {
            return;
        };
        let init = init.peel_casts();
        if matches!(init.kind, HirExprKind::SharedAlloc(_)) {
            self.file_site_decision(init.id, &counted_site(), span);
        }
    }

    /// The exits that release the value the site `site` allocates, per the
    /// decision filed for it.
    pub(in super::super) fn exits_owed_at(&self, site: HirNodeId) -> Option<ExitPaths> {
        self.decisions.exits_owed(site)
    }

    /// On which paths `binding`'s value leaves, as the producers proved it: a
    /// flag minted for it means some paths only, a departure watch means at a
    /// statement of its block, and neither means every path.
    fn handover_of(&self, binding: LocalId, flag: FlagIntent) -> Handover {
        match flag {
            FlagIntent::Mint(owner) => Handover::Conditional { flag: owner },
            FlagIntent::NoFlag | FlagIntent::Withhold(_) | FlagIntent::Join { .. } => {
                match self.departing.contains(binding) {
                    true => Handover::LaterInBlock,
                    false => Handover::Always,
                }
            }
        }
    }
}
