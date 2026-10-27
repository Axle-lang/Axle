//! Whether a class's instances may be held by several owning places.
//!
//! Carried by [`crate::ClassFacts`]; written by `axle_sema`'s `object_sharing`
//! analysis from the stores it finds into owning places, read by whatever
//! decides how an instance of the class is released.

use serde::{Deserialize, Serialize};

use crate::ids::{FunctionId, HirNodeId, TypeId};

/// What releasing an instance of a class exactly once requires.
///
/// The default is [`ClassSharing::Sole`], which is the answer of a class no
/// analysis visited and therefore today's behaviour: one owner releases. The
/// mistake it protects against is the opposite one — a counted representation
/// forced on a class nothing aliases costs a header and a count on every
/// instance. What it opens is a double release for a class that *is* aliased
/// and was never analysed, which is why the reader of this fact is scheduled
/// after the analysis and a verdict is only trusted from a program the
/// analysis ran on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ClassSharing {
    /// Every store into an owning place hands over an object nobody else
    /// holds. The owner's release is the only release.
    #[default]
    Sole,
    /// Some store gives an instance a second holder. The last release must free
    /// it, so the class is represented like a `Shared<T>`.
    Counted,
    /// An instance needs several holders, and the class cannot carry a count —
    /// its layout is frozen into the embedded stdlib, or a `dyn` slot has no
    /// counted release. The program keeps today's behaviour for it, which leaks
    /// rather than corrupts, and the analysis says why.
    Unrepresentable,
}

/// What a site shows about a class's sharing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum SharingWitnessKind {
    /// An object read out of a field was stored into another owning place.
    FieldStore,
    /// An object read out of an array element was stored into another owning
    /// place; two slots of one array count as two places.
    ElementStore,
    /// A call result stored into an owning place that the callee is not proven
    /// to hand over.
    UnprovenCallResult,
    /// A value stored into an owning place that nothing shows to be handed
    /// over: a borrowed binding, a parameter that is not `own`.
    UnprovenValue,
    /// The class's representation is fixed outside this compilation unit.
    FrozenLayout,
    /// The class is held through a `dyn Trait` slot, which has no counted
    /// release.
    TraitObjectSlot,
}

/// Where in the program a sharing fact was found.
///
/// Ordered by site and then by what it shows, so a report built from a sorted
/// list of them is byte-stable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SharingSite {
    /// The function holding the site; `None` for a fact about a class alone.
    pub function: Option<FunctionId>,
    /// The expression of the site, when there is one.
    pub node: Option<HirNodeId>,
    /// What the site shows.
    pub kind: SharingWitnessKind,
    /// The class of the object the site stores. It differs from the class a
    /// [`SharingWitness`] explains when both belong to one family — a derived
    /// object stored where its base is held.
    pub stored: TypeId,
}

/// A site that decided the sharing of `class`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SharingWitness {
    /// The class whose verdict the site explains: every member of a family
    /// carries the sites of the whole family.
    pub class: TypeId,
    /// The site.
    pub site: SharingSite,
}

impl ClassSharing {
    /// The spelling a report prints.
    pub fn label(self) -> &'static str {
        match self {
            ClassSharing::Sole => "sole",
            ClassSharing::Counted => "counted",
            ClassSharing::Unrepresentable => "unrepresentable",
        }
    }

    /// `true` when instances of the class carry a count.
    pub fn is_counted(self) -> bool {
        matches!(self, ClassSharing::Counted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_class_sharing_default_is_sole() {
        assert_eq!(ClassSharing::default(), ClassSharing::Sole);
        assert!(!ClassSharing::default().is_counted());
    }

    #[test]
    fn test_every_verdict_has_its_own_label() {
        let labels = [
            ClassSharing::Sole.label(),
            ClassSharing::Counted.label(),
            ClassSharing::Unrepresentable.label(),
        ];
        assert_eq!(labels, ["sole", "counted", "unrepresentable"]);
    }

    #[test]
    fn test_only_counted_is_counted() {
        assert!(ClassSharing::Counted.is_counted());
        assert!(!ClassSharing::Unrepresentable.is_counted());
    }

    #[test]
    fn test_witnesses_sort_by_class_then_site() {
        let site = |function: u32, kind: SharingWitnessKind| SharingSite {
            function: Some(FunctionId::new(function)),
            node: Some(HirNodeId(function)),
            kind,
            stored: TypeId::new(1),
        };
        let first = SharingWitness {
            class: TypeId::new(1),
            site: site(9, SharingWitnessKind::ElementStore),
        };
        let second = SharingWitness {
            class: TypeId::new(2),
            site: site(1, SharingWitnessKind::FieldStore),
        };
        let mut witnesses = [second, first];
        witnesses.sort();
        assert_eq!(witnesses, [first, second]);
    }
}
