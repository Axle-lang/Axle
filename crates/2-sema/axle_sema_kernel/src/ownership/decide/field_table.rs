//! One verdict per field a holder owes a release of, a second filing refused,
//! and the floor as a value.
//!
//! The site table ([`super::DecisionTable`]) is keyed by an allocation or a
//! store; a field's payload has neither. A raising constructor owes the
//! fields it wrote, a destructor the fields it holds, and a field the plan
//! proves owned but nothing releases is a leak that must be declared, not
//! left as a trace someone may or may not print. This table is where those
//! verdicts are filed, so the audit lists them beside the site decisions.

use std::collections::BTreeMap;

use super::release::LeakReason;
use super::table::Filed;
use crate::ownership::close::Closed;

/// Where a field's release is owed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FieldScope<F> {
    /// The raising path of constructor `F`, for a field it wrote.
    Constructor(F),
    /// The holder's teardown, for the value the field holds last.
    Teardown,
}

/// One field of one holder, in one scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FieldSite<C, F, N> {
    /// The class that holds the field.
    pub holder: C,
    /// The field.
    pub field: N,
    /// Where its release is owed.
    pub scope: FieldScope<F>,
}

/// Who releases one field's payload in one scope.
#[must_use]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FieldOwner {
    /// A release is filed in the scope.
    Released,
    /// Declared to be left unreleased, never silently.
    Leaked {
        /// Why the payload is not released.
        reason: LeakReason,
    },
}

/// The field verdicts of one scope set, keyed by [`FieldSite`].
#[derive(Debug, Clone)]
pub struct FieldDecisions<C: Ord, F: Ord, N: Ord> {
    decisions: BTreeMap<FieldSite<C, F, N>, FieldOwner>,
}

impl<C: Ord, F: Ord, N: Ord> Default for FieldDecisions<C, F, N> {
    fn default() -> Self {
        FieldDecisions {
            decisions: BTreeMap::new(),
        }
    }
}

impl<C: Ord + Clone, F: Ord + Clone, N: Ord + Clone> FieldDecisions<C, F, N> {
    /// An empty table.
    pub fn new() -> Self {
        Self::default()
    }

    /// File `owner` for `site`. A second filing leaves the first untouched.
    pub fn file(&mut self, site: FieldSite<C, F, N>, owner: FieldOwner) -> Filed {
        match self.decisions.contains_key(&site) {
            true => Filed::Held,
            false => {
                self.decisions.insert(site, owner);
                Filed::Accepted
            }
        }
    }

    /// The verdict filed for `site`, if any.
    pub fn get(&self, site: &FieldSite<C, F, N>) -> Option<FieldOwner> {
        self.decisions.get(site).copied()
    }

    /// Every site whose verdict is a declared leak, in site order.
    pub fn declared_leaks(&self) -> impl Iterator<Item = (&FieldSite<C, F, N>, FieldOwner)> {
        self.decisions
            .iter()
            .filter(|(_, owner)| matches!(owner, FieldOwner::Leaked { .. }))
            .map(|(site, owner)| (site, *owner))
    }

    /// Close against the sites a release is owed for: `acquired()` lists those
    /// with no verdict filed. A field verdict has no refusal, so `unproven()`
    /// is always empty.
    pub fn close(
        &self,
        owed: impl IntoIterator<Item = FieldSite<C, F, N>>,
    ) -> Closed<FieldSite<C, F, N>> {
        let missing = owed
            .into_iter()
            .filter(|site| !self.decisions.contains_key(site))
            .collect();
        Closed::from_parts(missing, Vec::new())
    }
}
