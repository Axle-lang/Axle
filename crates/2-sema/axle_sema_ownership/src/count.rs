//! Whether a name of a counted object gives a count back.
//!
//! ```text
//!  how the name got its count ─┐
//!  was its pair dropped? ──────┼─► CountFacts::settle ─► CountVerdict
//!  did a transition take it? ──┘        │
//!                                       └─► CountRefusal: the facts contradict each other
//! ```
//!
//! [`ReleaseLedger`](super::ReleaseLedger) bounds one storage at one release. A count is the
//! other discipline: each name that took one gives one back, however many name the object. So
//! nothing is claimed here; the two halves of the pair are compared instead.
//!
//! Entry: the caller states what it saw of one name. Exit: a verdict, or a refusal that is a
//! value. Every combination of facts has an answer, and a refusal gives nothing back.
//!
//! Language-agnostic (R-09): the name is a caller generic.

use std::collections::BTreeMap;

/// How a name got the count it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountOrigin {
    /// The value arrived with one: it was made here, or a call handed it over. A name that
    /// starts empty is here too, since each store into it brings one.
    CameWithTheValue,
    /// One was raised ahead of the name, which reads an object somebody else holds.
    RaisedForTheName,
    /// None was raised: reading the object a second time would run a call twice.
    NotRaised,
}

/// Whether the raise and the return of a name still stand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountPair {
    /// Both are written.
    Standing,
    /// Both were dropped: the object is held by its source for the whole life of the name.
    Dropped,
}

/// Who else takes the count of a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountTaker {
    /// Nobody: it is the name's to give back.
    Nobody,
    /// A transition out of the counted form consumed it.
    Transition,
}

/// What is known of one name of a counted object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CountFacts {
    pub origin: CountOrigin,
    pub pair: CountPair,
    pub taker: CountTaker,
}

/// What a name owes when its scope ends.
#[must_use = "a verdict nobody reads is a count nobody gives back"]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountVerdict {
    /// One count, at every exit.
    GivesBack,
    /// Nothing.
    OwesNothing,
    /// The facts contradict each other, so nothing is given back.
    Refused(CountRefusal),
}

/// Two facts about one name that cannot both hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountRefusal {
    /// The pair was dropped, but the count came with the value: nobody would give it back.
    DroppedWithoutARaise,
    /// A transition consumes a count the name never took: it would be somebody else's.
    ConsumedWithoutACount,
    /// The name was settled twice, with two answers.
    SettledTwice,
}

impl CountFacts {
    /// What these facts leave the name to give back.
    pub fn settle(self) -> CountVerdict {
        use CountOrigin::{CameWithTheValue, NotRaised, RaisedForTheName};

        match (self.taker, self.pair, self.origin) {
            (CountTaker::Nobody, CountPair::Standing, CameWithTheValue | RaisedForTheName) => {
                CountVerdict::GivesBack
            }
            (CountTaker::Nobody, CountPair::Standing, NotRaised)
            | (CountTaker::Nobody, CountPair::Dropped, RaisedForTheName | NotRaised)
            | (CountTaker::Transition, CountPair::Standing, CameWithTheValue | RaisedForTheName) => {
                CountVerdict::OwesNothing
            }
            (CountTaker::Nobody, CountPair::Dropped, CameWithTheValue) => {
                CountVerdict::Refused(CountRefusal::DroppedWithoutARaise)
            }
            (CountTaker::Transition, CountPair::Standing, NotRaised)
            | (CountTaker::Transition, CountPair::Dropped, _) => {
                CountVerdict::Refused(CountRefusal::ConsumedWithoutACount)
            }
        }
    }
}

/// The verdict of each counted name of one body.
#[derive(Debug, Clone)]
pub struct CountTable<N: Ord> {
    verdicts: BTreeMap<N, CountVerdict>,
}

impl<N: Ord> Default for CountTable<N> {
    fn default() -> Self {
        CountTable {
            verdicts: BTreeMap::new(),
        }
    }
}

/// What a body left open about its counts.
#[must_use = "a name with no verdict, or a refused one, is a count nobody settled"]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CountResidue<N> {
    /// The names nobody settled.
    pub missing: Vec<N>,
    /// The names whose facts contradict each other.
    pub refused: Vec<(N, CountRefusal)>,
}

impl<N: Ord + Clone> CountTable<N> {
    /// Settle `name` from `facts`.
    ///
    /// A body that is copied, as an exit copies a `finally`, settles its names once per copy:
    /// the same answer again is accepted. Another answer is refused, and stays so.
    pub fn settle(&mut self, name: N, facts: CountFacts) -> CountVerdict {
        let answer = facts.settle();
        let settled = self.verdicts.entry(name).or_insert(answer);
        if *settled != answer {
            *settled = CountVerdict::Refused(CountRefusal::SettledTwice);
        }
        *settled
    }

    /// Close against `names`, every counted name the body declares.
    pub fn close(self, names: impl IntoIterator<Item = N>) -> CountResidue<N> {
        let names = names.into_iter();
        let missing = names.filter(|name| !self.verdicts.contains_key(name));
        let missing = missing.collect();
        let refused = self
            .verdicts
            .into_iter()
            .filter_map(|(name, verdict)| match verdict {
                CountVerdict::Refused(why) => Some((name, why)),
                CountVerdict::GivesBack | CountVerdict::OwesNothing => None,
            });
        CountResidue {
            missing,
            refused: refused.collect(),
        }
    }
}

#[cfg(test)]
#[path = "count_tests.rs"]
mod tests;
