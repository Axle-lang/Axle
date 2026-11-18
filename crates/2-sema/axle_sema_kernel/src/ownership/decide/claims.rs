//! Field-teardown claims, compared in both directions.
//!
//! A destructor is built from a claim ("this class tears down this field") and
//! a later analysis proves which fields are solely held. Checking only that
//! every claim is proven lets a field the analysis would release, and no
//! destructor tears down, pass unseen; the check is therefore both ways.

use std::collections::BTreeSet;

/// One class's claim on one field's payload.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct FieldClaim<C, N> {
    /// The class that owns the field.
    pub class: C,
    /// The field.
    pub field: N,
}

/// A set of field claims.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldClaims<C: Ord, N: Ord> {
    claims: BTreeSet<FieldClaim<C, N>>,
}

/// What comparing two sets of claims found.
#[must_use = "an inconsistent pair of solves is a double free or a leak"]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldClaimCheck<C, N> {
    /// Claimed by the destructor, not proven solely held: it would free
    /// storage another holder keeps.
    pub claimed_not_sole: Vec<FieldClaim<C, N>>,
    /// Proven solely held and released, not torn down by the destructor: the
    /// release has no owner.
    pub sole_not_torn_down: Vec<FieldClaim<C, N>>,
}

impl<C, N> FieldClaimCheck<C, N> {
    /// `true` when the two sets agree.
    pub fn is_consistent(&self) -> bool {
        self.claimed_not_sole.is_empty() && self.sole_not_torn_down.is_empty()
    }
}

impl<C: Ord + Clone, N: Ord + Clone> FieldClaims<C, N> {
    /// No claims.
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a claim; a repeat is the same claim.
    pub fn claim_field(&mut self, class: C, field: N) {
        self.claims.insert(FieldClaim { class, field });
    }

    /// `true` when `class` claims `field`.
    pub fn holds(&self, class: &C, field: &N) -> bool {
        self.claims.contains(&FieldClaim {
            class: class.clone(),
            field: field.clone(),
        })
    }

    /// Compare these claims (the destructor's) against `proven` (the final
    /// solve's released fields).
    pub fn verify(&self, proven: &FieldClaims<C, N>) -> FieldClaimCheck<C, N> {
        FieldClaimCheck {
            claimed_not_sole: self.claims.difference(&proven.claims).cloned().collect(),
            sole_not_torn_down: proven.claims.difference(&self.claims).cloned().collect(),
        }
    }
}

impl<C: Ord, N: Ord> Default for FieldClaims<C, N> {
    fn default() -> Self {
        FieldClaims {
            claims: BTreeSet::new(),
        }
    }
}
