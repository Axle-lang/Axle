//! What the solves proved at each call node, folded over every visit.
//!
//! One call node is reached by more than one path of the CFG when it sits in
//! a `for` update: the update runs on the latch and on every `continue`, each
//! with its own state. A fault discharged, a width witness or an interface
//! fact proven on one visit says nothing about the others, and the consumer
//! acts on the node, so on all of them: the guard falls for every path, the
//! callee assumes the fact at entry from every path. A node therefore keeps a
//! verdict only when every visit proved it, the rule the access elision keeps
//! too (`Cfg::begin_stamp`).
//!
//! A verdict is never filed under the shared synthetic id
//! ([`HirNodeId::names_one_node`]): it would answer for every node no minter
//! issued at once.
//!
//! Entry: one record per reached visit, from each unit's read. Exit: the three
//! tables `run` publishes.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::HirNodeId;

use axle_sema_kernel::relational::{intersect, Dbc};

use super::interface_facts::InterfaceFacts;

/// Whether a visit discharged the call's fault.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum FaultProof {
    /// `0 <= i < ContainerSize(recv)` holds here.
    Discharged,
    /// It does not, or not provably.
    Kept,
}

/// Whether a discharged visit's index came through a width-gated narrowing,
/// so its truncation keeps the value.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum IndexWidth {
    /// The narrowing is proven value-preserving here.
    Fits,
    /// Not proven, or no narrowing.
    Unproven,
}

/// One reached visit of a call node.
pub(crate) struct CallVisit {
    pub(crate) node: HirNodeId,
    pub(crate) fault: FaultProof,
    pub(crate) width: IndexWidth,
    /// What this visit's state proves about the actuals.
    pub(crate) facts: Dbc,
}

/// Every visit's verdicts, per call node.
#[derive(Default)]
pub(crate) struct CallSiteVerdicts {
    discharged: HashSet<HirNodeId>,
    kept: HashSet<HirNodeId>,
    fits: HashSet<HirNodeId>,
    unfit: HashSet<HirNodeId>,
    facts: HashMap<HirNodeId, Vec<Dbc>>,
}

impl CallSiteVerdicts {
    /// File one visit. A visit under the shared synthetic id is dropped, so
    /// none of its verdicts can reach another node.
    pub(crate) fn record(&mut self, visit: CallVisit) {
        if !visit.node.names_one_node() {
            return;
        }
        match visit.fault {
            FaultProof::Discharged => self.discharged.insert(visit.node),
            FaultProof::Kept => self.kept.insert(visit.node),
        };
        match (visit.fault, visit.width) {
            (FaultProof::Discharged, IndexWidth::Fits) => self.fits.insert(visit.node),
            (FaultProof::Discharged, IndexWidth::Unproven) | (FaultProof::Kept, _) => {
                self.unfit.insert(visit.node)
            }
        };
        self.facts.entry(visit.node).or_default().push(visit.facts);
    }

    /// Fold another unit's visits in.
    pub(crate) fn absorb(&mut self, other: CallSiteVerdicts) {
        self.discharged.extend(other.discharged);
        self.kept.extend(other.kept);
        self.fits.extend(other.fits);
        self.unfit.extend(other.unfit);
        for (node, facts) in other.facts {
            self.facts.entry(node).or_default().extend(facts);
        }
    }

    /// The call nodes whose every visit discharged the fault.
    pub(crate) fn discharged(&self) -> HashSet<HirNodeId> {
        self.discharged.difference(&self.kept).copied().collect()
    }

    /// The discharged call nodes whose every visit proved the narrowing fits.
    pub(crate) fn width_fit(&self) -> HashSet<HirNodeId> {
        let discharged = self.discharged();
        self.fits
            .difference(&self.unfit)
            .filter(|node| discharged.contains(node))
            .copied()
            .collect()
    }

    /// Per call node, the relations every visit proves: the meet of the
    /// visits' stores, a node left out when they share none.
    pub(crate) fn interface_facts(self) -> InterfaceFacts {
        self.facts
            .into_iter()
            .map(|(node, visits)| (node, intersect(&visits)))
            .filter(|(_, facts)| !facts.is_empty())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use axle_sema_kernel::relational::{tighten, DiffKey};

    use super::*;

    const CALL: HirNodeId = HirNodeId::new(7);

    fn store(bound: i128) -> Dbc {
        let mut d = Dbc::new();
        tighten(&mut d, DiffKey::new(1, 2), bound);
        d
    }

    fn visit(node: HirNodeId, fault: FaultProof, width: IndexWidth, facts: Dbc) -> CallVisit {
        CallVisit {
            node,
            fault,
            width,
            facts,
        }
    }

    /// A node discharged on one visit and kept on another keeps its guard.
    /// Reddens when one visit's proof is enough: the guard then fell on the
    /// path that proved nothing.
    #[test]
    fn test_call_site_verdicts_one_unproven_visit_keeps_the_guard() {
        let mut v = CallSiteVerdicts::default();
        v.record(visit(
            CALL,
            FaultProof::Discharged,
            IndexWidth::Fits,
            store(0),
        ));
        v.record(visit(
            CALL,
            FaultProof::Kept,
            IndexWidth::Unproven,
            store(0),
        ));
        assert!(v.discharged().is_empty());
        assert!(v.width_fit().is_empty());
    }

    /// Every visit discharged and fitted: the node keeps both verdicts.
    #[test]
    fn test_call_site_verdicts_every_visit_proven_discharges() {
        let mut v = CallSiteVerdicts::default();
        v.record(visit(
            CALL,
            FaultProof::Discharged,
            IndexWidth::Fits,
            store(0),
        ));
        v.record(visit(
            CALL,
            FaultProof::Discharged,
            IndexWidth::Fits,
            store(-1),
        ));
        assert_eq!(v.discharged(), HashSet::from([CALL]));
        assert_eq!(v.width_fit(), HashSet::from([CALL]));
    }

    /// The interface facts are what every visit proves: the looser bound, and
    /// nothing when one visit proves none. Reddens when a later visit's store
    /// overwrites an earlier one's.
    #[test]
    fn test_call_site_verdicts_interface_facts_are_the_meet_of_the_visits() {
        let mut v = CallSiteVerdicts::default();
        v.record(visit(
            CALL,
            FaultProof::Kept,
            IndexWidth::Unproven,
            store(-3),
        ));
        v.record(visit(
            CALL,
            FaultProof::Kept,
            IndexWidth::Unproven,
            store(0),
        ));
        let facts = v.interface_facts();
        assert_eq!(facts[&CALL].get(&DiffKey::new(1, 2)).limit, 0);

        let mut silent = CallSiteVerdicts::default();
        silent.record(visit(
            CALL,
            FaultProof::Kept,
            IndexWidth::Unproven,
            store(-3),
        ));
        silent.record(visit(
            CALL,
            FaultProof::Kept,
            IndexWidth::Unproven,
            Dbc::new(),
        ));
        assert!(silent.interface_facts().is_empty());
    }

    /// Nothing is filed under the shared synthetic id.
    #[test]
    fn test_call_site_verdicts_synthetic_id_files_nothing() {
        let mut v = CallSiteVerdicts::default();
        let synthetic = HirNodeId::SYNTHETIC;
        v.record(visit(
            synthetic,
            FaultProof::Discharged,
            IndexWidth::Fits,
            store(0),
        ));
        assert!(v.discharged().is_empty());
        assert!(v.interface_facts().is_empty());
    }
}
