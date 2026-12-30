//! The last reading: what every storage a body makes has become at each point
//! of the finished body.
//!
//! The ledger bounds the releases a walk *files*. The body is rewritten after
//! the walk closed it (a callee inlined, a release upgraded, a machine cut), and
//! nothing there knows of the ledger. This engine reads the result: it is told
//! what the body does, in order, and answers whether a storage is released
//! twice, or never.
//!
//! It starts from what the body *makes*, never from what somebody decided about
//! it: an engine that read the decisions would repeat their mistakes.
//!
//! # Which way it errs
//!
//! Towards saying nothing. A name that may hold several storages releases none
//! of them for certain, and paths that disagree prove nothing. What it does say
//! holds on every path that reaches the point.
//!
//! Entry: the effects of a body, one node of its flow graph at a time. Exit: a
//! [`ReleaseCheck`] per release, an [`EndCheck`] per storage.

mod standing;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

pub use standing::{EndCheck, ReleaseCheck, Standing};

/// What names hold and what storages became, at one point of a body.
///
/// `N` is a name, `S` the place in the body that makes a storage. A place met
/// again on the next turn of a loop makes the storage anew.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FinalReleases<N, S> {
    /// What each name may hold; a name that holds nothing followed is absent.
    held: BTreeMap<N, Holding<S>>,
    /// What each storage a path has made may have become.
    standings: BTreeMap<S, Standing>,
    reach: PointReach,
}

/// What one name may hold.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Holding<S> {
    storages: BTreeSet<S>,
    otherwise: Otherwise,
}

/// Whether a name may also hold something this engine does not follow: `null`, a
/// value another path gave it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Otherwise {
    Never,
    Possible,
}

impl<S: Ord + Clone> Holding<S> {
    fn exactly(site: S) -> Self {
        Self {
            storages: BTreeSet::from([site]),
            otherwise: Otherwise::Never,
        }
    }

    /// The one storage held on every path, when there is one.
    fn only(&self) -> Option<&S> {
        match (self.otherwise, self.storages.len()) {
            (Otherwise::Never, 1) => self.storages.first(),
            (Otherwise::Never | Otherwise::Possible, _) => None,
        }
    }

    /// What a name holds when one path says `self` and the other `other`.
    fn join(&self, other: Option<&Self>) -> Self {
        let Some(other) = other else {
            return Self {
                storages: self.storages.clone(),
                otherwise: Otherwise::Possible,
            };
        };
        Self {
            storages: self.storages.union(&other.storages).cloned().collect(),
            otherwise: match (self.otherwise, other.otherwise) {
                (Otherwise::Never, Otherwise::Never) => Otherwise::Never,
                (Otherwise::Possible, _) | (_, Otherwise::Possible) => Otherwise::Possible,
            },
        }
    }
}

/// Whether any path reaches a point.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PointReach {
    Unreached,
    Reached,
}

impl<N: Ord + Clone, S: Ord + Clone> FinalReleases<N, S> {
    /// The state of a point no path reaches: joining it changes nothing.
    pub fn unreached() -> Self {
        Self {
            held: BTreeMap::new(),
            standings: BTreeMap::new(),
            reach: PointReach::Unreached,
        }
    }

    /// The state a body is entered with: nothing is made yet.
    pub fn at_entry() -> Self {
        Self {
            reach: PointReach::Reached,
            ..Self::unreached()
        }
    }

    /// Whether any path reaches the point.
    pub fn is_reached(&self) -> bool {
        self.reach == PointReach::Reached
    }

    /// `name` now holds what `site` makes. Answers what is left of the storage
    /// `site` made on an earlier turn.
    pub fn make(&mut self, name: N, site: S) -> EndCheck {
        self.held.insert(name, Holding::exactly(site.clone()));
        self.standings
            .insert(site, Standing::OWED)
            .map_or(EndCheck::Settled, Standing::at_end)
    }

    /// `name` now holds what `of` holds.
    pub fn copy(&mut self, name: N, of: &N) {
        match self.held.get(of).cloned() {
            Some(holding) => {
                self.held.insert(name, holding);
            }
            None => self.clear(&name),
        }
    }

    /// `name` holds nothing this engine follows.
    pub fn clear(&mut self, name: &N) {
        self.held.remove(name);
    }

    /// What `name` holds is released. `None` when it holds nothing followed.
    #[must_use = "a second release is the double free this engine exists to see"]
    pub fn release(&mut self, name: &N) -> Option<ReleaseCheck> {
        let certain = self.held.get(name)?.only();
        let check = certain.map_or(ReleaseCheck::Unproven, |site| {
            self.standing(site).on_release()
        });
        self.settle(name, Standing::RELEASED);
        Some(check)
    }

    /// What `name` holds is somebody else's from here on.
    pub fn hand_over(&mut self, name: &N) {
        self.settle(name, Standing::HANDED_OVER);
    }

    /// What each storage is left as if the body ends here.
    pub fn at_end(&self) -> impl Iterator<Item = (&S, EndCheck)> {
        self.standings
            .iter()
            .map(|(site, standing)| (site, standing.at_end()))
    }

    /// The state of a point both sides lead to.
    #[must_use]
    pub fn join(&self, other: &Self) -> Self {
        match (self.reach, other.reach) {
            (PointReach::Unreached, _) => return other.clone(),
            (_, PointReach::Unreached) => return self.clone(),
            (PointReach::Reached, PointReach::Reached) => {}
        }
        let mut joined = self.clone();
        for (name, holding) in &mut joined.held {
            *holding = holding.join(other.held.get(name));
        }
        for (name, holding) in &other.held {
            if !self.held.contains_key(name) {
                joined.held.insert(name.clone(), holding.join(None));
            }
        }
        for site in self.standings.keys().chain(other.standings.keys()) {
            let standing = self.standing(site).join(other.standing(site));
            joined.standings.insert(site.clone(), standing);
        }
        joined
    }

    /// Whether `other` allows everything `self` does.
    pub fn is_within(&self, other: &Self) -> bool {
        self.join(other) == *other
    }

    fn standing(&self, site: &S) -> Standing {
        self.standings
            .get(site)
            .copied()
            .unwrap_or(Standing::UNMADE)
    }

    /// Move what `name` holds to `outcome`: for certain when it holds one storage
    /// on every path, as a possibility for each it may hold otherwise.
    fn settle(&mut self, name: &N, outcome: Standing) {
        let Some(holding) = self.held.get(name).cloned() else {
            return;
        };
        if let Some(site) = holding.only() {
            self.standings.insert(site.clone(), outcome);
            return;
        }
        for site in holding.storages {
            let after = self.standing(&site).join(outcome);
            self.standings.insert(site, after);
        }
    }
}
