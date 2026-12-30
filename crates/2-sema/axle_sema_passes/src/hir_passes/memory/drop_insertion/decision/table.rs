//! The decisions of one function, and the scope-exit question they answer.

use std::collections::BTreeMap;

use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::positions::FieldIndex;

use axle_sema_decisions::Blocker;
use axle_sema_ownership::decide::{DecisionTable, Filed, Refusal, ReleaseOwner};

use super::journal::leak_blocker;
use super::{SiteDecision, SiteOwner};
use crate::hir_passes::memory::drop_insertion::fields::decline::Decline;
use crate::hir_passes::memory::drop_insertion::ledger::scope::ExitPaths;

/// What closing a function's decisions left open.
#[derive(Debug)]
pub(in super::super) struct ClosedDecisions {
    /// The sites no producer filed a verdict for.
    pub(in super::super) missing: Vec<HirNodeId>,
    /// The sites whose verdict is a refusal, with why.
    pub(in super::super) refused: Vec<(HirNodeId, Refusal)>,
}

/// One site whose verdict releases nothing.
pub(in super::super) struct Unanswered<'a> {
    pub(in super::super) site: HirNodeId,
    /// The refusal or the declared leak.
    pub(in super::super) owner: &'a SiteOwner,
    /// The premise the journal files it under.
    pub(in super::super) blocker: Blocker,
}

/// The decision of each allocation site of a function, filed once.
#[derive(Debug, Default)]
pub(in super::super) struct SiteDecisions {
    table: DecisionTable<HirNodeId, LocalId, HirNodeId, FieldIndex>,
    /// The clause of `field_store` behind a store's declared leak, which one
    /// [`LeakReason`](axle_hir_core::verdict::LeakReason) may merge.
    causes: BTreeMap<HirNodeId, Decline>,
}

impl SiteDecisions {
    /// File `decision` for `site`; a second filing is refused.
    pub(in super::super) fn file(&mut self, site: HirNodeId, decision: SiteDecision) -> Filed {
        self.table.file(site, decision)
    }

    /// Take over what `others` decided for the sites nothing here decided.
    pub(in super::super) fn adopt_missing(&mut self, others: Self) {
        self.table.adopt_missing(others.table);
        for (site, cause) in others.causes {
            self.causes.entry(site).or_insert(cause);
        }
    }

    /// Keep why the reclaim of `site` declined.
    pub(in super::super) fn explain(&mut self, site: HirNodeId, cause: Decline) {
        self.causes.insert(site, cause);
    }

    /// The clause [`Self::explain`] kept for `site`.
    pub(in super::super) fn cause(&self, site: HirNodeId) -> Option<Decline> {
        self.causes.get(&site).copied()
    }

    /// The decision filed for `site`.
    pub(in super::super) fn get(&self, site: HirNodeId) -> Option<&SiteDecision> {
        self.table.get(&site)
    }

    /// Close against `sites`, every owned allocation of the function. Consumes
    /// the table: nothing can be filed after the floor is read.
    pub(in super::super) fn close(
        self,
        sites: impl IntoIterator<Item = HirNodeId>,
    ) -> ClosedDecisions {
        let reasons: BTreeMap<HirNodeId, Refusal> = self
            .table
            .iter()
            .filter_map(|(site, decision)| {
                let ReleaseOwner::Unproven { reason } = &decision.normal else {
                    return None;
                };
                Some((*site, *reason))
            })
            .collect();
        let closed = self.table.close(sites);
        let refused = closed
            .unproven()
            .iter()
            .filter_map(|site| reasons.get(site).map(|reason| (*site, *reason)))
            .collect();
        ClosedDecisions {
            missing: closed.acquired().to_vec(),
            refused,
        }
    }

    /// The sites whose decision is a refusal or a declared leak.
    pub(in super::super) fn unanswered(&self) -> Vec<Unanswered<'_>> {
        self.table
            .iter()
            .filter_map(|(site, decision)| {
                blocker_of(&decision.normal).map(|blocker| Unanswered {
                    site: *site,
                    owner: &decision.normal,
                    blocker,
                })
            })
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

/// The premise a verdict that releases nothing lacked, `None` for one that
/// names a releaser.
fn blocker_of(owner: &SiteOwner) -> Option<Blocker> {
    match owner {
        ReleaseOwner::Leaked { reason } => Some(leak_blocker(*reason)),
        ReleaseOwner::Unproven { .. } => Some(Blocker::NoSingleReleaser),
        ReleaseOwner::Frame
        | ReleaseOwner::FrameAfterJoin { .. }
        | ReleaseOwner::FrameFlagged { .. }
        | ReleaseOwner::Task
        | ReleaseOwner::Callee
        | ReleaseOwner::Container
        | ReleaseOwner::Field
        | ReleaseOwner::StoreReclaims
        | ReleaseOwner::HandedOn
        | ReleaseOwner::Dropped
        | ReleaseOwner::Counted
        | ReleaseOwner::TierReclaims { .. } => None,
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
        | ReleaseOwner::StoreReclaims
        | ReleaseOwner::HandedOn
        | ReleaseOwner::Dropped
        | ReleaseOwner::Counted
        | ReleaseOwner::TierReclaims { .. }
        | ReleaseOwner::Leaked { .. }
        | ReleaseOwner::Unproven { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::verdict::{DepartureKind, LeakReason};
    use axle_sema_ownership::decide::{
        decide, ConstructorRaising, Departure, DepartureReach, Departures, Escape, ReclaimingTier,
    };

    use super::*;
    use crate::hir_passes::memory::drop_insertion::decision::facts::{frame_site, tier_site};
    use crate::hir_passes::memory::drop_insertion::decision::SiteFacts;

    const FILED: HirNodeId = HirNodeId::new(1);
    const UNFILED: HirNodeId = HirNodeId::new(2);
    const REFUSED: HirNodeId = HirNodeId::new(3);
    const LEAKED: HirNodeId = HirNodeId::new(4);

    fn leaking() -> SiteFacts {
        SiteFacts {
            escape: Escape::Escapes,
            constructor: ConstructorRaising::CannotRaise,
            departures: Departures::One(Departure {
                kind: DepartureKind::Leaks {
                    reason: LeakReason::EscapeUnproven,
                },
                reach: DepartureReach::Always,
            }),
        }
    }

    fn unclaimed() -> SiteFacts {
        SiteFacts {
            escape: Escape::Escapes,
            constructor: ConstructorRaising::CannotRaise,
            departures: Departures::None,
        }
    }

    #[test]
    fn test_site_decisions_second_filing_of_a_site_is_held() {
        let mut decisions = SiteDecisions::default();
        assert_eq!(
            decisions.file(FILED, decide(&frame_site())),
            Filed::Accepted
        );
        assert_eq!(decisions.file(FILED, decide(&unclaimed())), Filed::Held);
        assert_eq!(decisions.get(FILED), Some(&decide(&frame_site())));
    }

    #[test]
    fn test_site_decisions_close_reports_a_site_nobody_filed() {
        let mut decisions = SiteDecisions::default();
        let _ = decisions.file(FILED, decide(&frame_site()));
        let closed = decisions.close([FILED, UNFILED]);
        assert_eq!(closed.missing, vec![UNFILED]);
        assert!(closed.refused.is_empty());
    }

    #[test]
    fn test_site_decisions_close_refuses_a_site_no_rule_claims() {
        let mut decisions = SiteDecisions::default();
        let _ = decisions.file(REFUSED, decide(&unclaimed()));
        let closed = decisions.close([REFUSED]);
        assert!(closed.missing.is_empty());
        assert_eq!(closed.refused, vec![(REFUSED, Refusal::NoRuleClaimed)]);
    }

    #[test]
    fn test_site_decisions_close_accepts_a_declared_leak_and_lists_it() {
        let mut decisions = SiteDecisions::default();
        let _ = decisions.file(LEAKED, decide(&leaking()));
        let _ = decisions.file(FILED, decide(&tier_site(ReclaimingTier::ArenaRewind)));
        let unanswered: Vec<HirNodeId> = decisions
            .unanswered()
            .into_iter()
            .map(|left| left.site)
            .collect();
        assert_eq!(unanswered, vec![LEAKED]);
        let closed = decisions.close([LEAKED, FILED]);
        assert!(closed.missing.is_empty());
        assert!(closed.refused.is_empty());
    }

    #[test]
    fn test_site_decisions_a_tier_that_reclaims_owes_the_scope_nothing() {
        let mut decisions = SiteDecisions::default();
        let _ = decisions.file(FILED, decide(&tier_site(ReclaimingTier::FrameSlot)));
        assert_eq!(decisions.exits_owed(FILED), None);
    }
}
