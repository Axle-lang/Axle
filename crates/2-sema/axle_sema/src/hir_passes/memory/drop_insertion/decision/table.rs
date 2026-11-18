//! The decisions of one function, and the scope-exit question they answer.

use axle_hir::{HirNodeId, LocalId};
use axle_sema_kernel::ownership::decide::{DecisionTable, Filed, ReleaseOwner};

use super::{SiteDecision, SiteOwner};
use crate::hir_passes::memory::drop_insertion::ledger::scope::ExitPaths;

/// The decision of each allocation site of a function, filed once.
#[derive(Debug, Default)]
pub(in super::super) struct SiteDecisions {
    table: DecisionTable<HirNodeId, LocalId, HirNodeId>,
}

impl SiteDecisions {
    /// File `decision` for `site`; a second filing is refused.
    pub(in super::super) fn file(&mut self, site: HirNodeId, decision: SiteDecision) -> Filed {
        self.table.file(site, decision)
    }

    /// The decision filed for `site`.
    pub(in super::super) fn get(&self, site: HirNodeId) -> Option<&SiteDecision> {
        self.table.get(&site)
    }

    /// The sites whose decision is a refusal.
    pub(in super::super) fn unproven(&self) -> Vec<HirNodeId> {
        self.table
            .iter()
            .filter(|(_, decision)| decision.is_unproven())
            .map(|(site, _)| *site)
            .collect()
    }

    /// The sites declared to be left unreleased.
    pub(in super::super) fn leaked(&self) -> Vec<HirNodeId> {
        self.table
            .iter()
            .filter(|(_, decision)| matches!(decision.normal, ReleaseOwner::Leaked { .. }))
            .map(|(site, _)| *site)
            .collect()
    }

    /// The exits that release `site`'s value at its scope, `None` when the scope
    /// owes it nothing: its flag, its new holder or a count releases it, or
    /// nothing was decided.
    pub(in super::super) fn exits_owed(&self, site: HirNodeId) -> Option<ExitPaths> {
        self.get(site)
            .and_then(|decision| exits_owed_by(&decision.normal))
    }
}

/// The exits the scope runs for a value `owner` owes the release of.
///
/// A flagged value is not among them: the flag settles it, because the flag is a
/// local the walk mints only after the declaration.
pub(in super::super) fn exits_owed_by(owner: &SiteOwner) -> Option<ExitPaths> {
    match owner {
        ReleaseOwner::Frame => Some(ExitPaths::EveryExit),
        ReleaseOwner::FrameAfterJoin { .. } => Some(ExitPaths::NormalExitsOnly),
        ReleaseOwner::FrameFlagged { .. }
        | ReleaseOwner::Task
        | ReleaseOwner::Callee
        | ReleaseOwner::Container
        | ReleaseOwner::Field
        | ReleaseOwner::HandedOn
        | ReleaseOwner::Counted
        | ReleaseOwner::Leaked { .. }
        | ReleaseOwner::Unproven { .. } => None,
    }
}
