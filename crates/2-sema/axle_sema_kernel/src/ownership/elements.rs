//! What the **elements** of a backing owe — the second axis of the same
//! backing, so element ownership cannot drift away from the buffer's.
//!
//! # Role in the pipeline
//!
//! [`ReleaseLedger`] bounds the release of one buffer at one. It says nothing
//! about the slots that buffer holds, and a slot's pointer is a run-time value
//! no name reaches — the reason a per-slot walk was, until now, decided by a
//! set of separate proofs (one for a teardown, one for a store, one for a
//! field) that could disagree. This module states the slot fact **on the
//! backing itself**, so every reader asks the same map and an alias carries it
//! automatically: `let b = a` merges the two names onto one backing, and the
//! duty merges with them. There is no second table to synchronise.
//!
//! A producer files one of three facts:
//!
//! * [`ReleaseLedger::release_elements`] — this backing walks its live slots at
//!   its own teardown.
//! * [`ReleaseLedger::move_elements`] — every live slot moved into another
//!   backing; this backing frees its buffer only, and the destination walks.
//! * [`ElementDuty::Withheld`] — something outside the ledger releases the
//!   slots (a hand-written walk), recorded through the same door as a
//!   withheld buffer.
//!
//! # Invariants
//!
//! * **At most one `Release` is reachable per backing.** Aliasing merges duties
//!   onto one backing, and a move transfers the duty rather than copying it;
//!   two walks of one slot set are unrepresentable, not merely refused at each
//!   producer.
//! * **A move is refused when the source has another live name.** Moving slots
//!   out from under an alias would leave that alias reading storage the
//!   destination owns. The answer is [`ElementMove::SharedSource`], never a
//!   grant.
//! * **Incompatible duties never resolve silently.** A merge that would leave
//!   two answers for one slot set records an [`ElementConflict`], settles on
//!   [`ElementDuty::Withheld`] (the leak, never a second release), and reports
//!   the conflict from [`ReleaseLedger::close`].
//!
//! Language-agnostic (L0, R-09): the name `K` stays the caller's; this module
//! names no Axle type and never panics — every operation answers with a
//! verdict.

use std::hash::Hash;

use super::backing::BackingId;
use super::ledger::ReleaseLedger;

/// What the owned elements of a backing owe.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ElementDuty {
    /// No per-slot release: POD elements, or slots nothing owns.
    None,
    /// This backing walks its live slots at its own teardown.
    Release,
    /// Every live slot moved to the backing `into`; this backing frees its
    /// buffer only, and `into` walks. `into` is resolved through the backing
    /// union–find, so a later alias of the destination does not stale it.
    Moved { into: BackingId },
    /// Something outside the ledger releases the slots.
    Withheld,
}

/// The answer to a request to file the slot release of a backing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ElementClaim {
    /// Filed: this backing is the one place that walks its slots.
    Granted(BackingId),
    /// The same duty was already filed. Filing twice is the ordinary result of
    /// a second producer reading the same fact, not an error.
    Held(BackingId),
    /// An incompatible duty is already filed; the filed one stands.
    Conflict(BackingId),
    /// The backing's slots are released outside the ledger.
    Withheld(BackingId),
}

impl ElementClaim {
    /// The backing the request was about.
    pub fn backing(self) -> BackingId {
        match self {
            ElementClaim::Granted(b)
            | ElementClaim::Held(b)
            | ElementClaim::Conflict(b)
            | ElementClaim::Withheld(b) => b,
        }
    }

    /// `true` when this call filed the walk.
    pub fn is_granted(self) -> bool {
        matches!(self, ElementClaim::Granted(_))
    }
}

/// The answer to a request to move a backing's slots into another.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ElementMove {
    /// The slots now belong to `into`, which is the one backing that walks
    /// them.
    Granted { from: BackingId, into: BackingId },
    /// The move was already recorded — a producer reading the same copy loop
    /// twice.
    AlreadyMoved { from: BackingId, into: BackingId },
    /// The source has another live name: the move would leave that name
    /// reading slots the destination owns.
    SharedSource(BackingId),
    /// The source's slots are released outside the ledger.
    Withheld(BackingId),
    /// The source's slots already moved to a **different** destination.
    AlreadyMovedElsewhere { from: BackingId, into: BackingId },
    /// The destination's slots are already released, withheld, or moved: it
    /// cannot take a second owner's.
    DestinationBusy(BackingId),
    /// The source name was never declared.
    UnknownSource,
}

impl ElementMove {
    /// `true` when this call transferred the slots.
    pub fn is_granted(self) -> bool {
        matches!(
            self,
            ElementMove::Granted { .. } | ElementMove::AlreadyMoved { .. }
        )
    }
}

/// Two duties for one slot set that cannot both be true. Recorded on the
/// backing and reported by [`ReleaseLedger::close`]; the ledger settles on
/// [`ElementDuty::Withheld`] so the ambiguity leaks rather than freeing twice.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ElementConflict {
    /// Two destinations each claim the slots.
    TwoDestinations { first: BackingId, second: BackingId },
    /// One answer walks the slots, another says they moved.
    ReleaseAndMove { into: BackingId },
}

impl<K: Eq + Hash + Clone, P, R> ReleaseLedger<K, P, R> {
    /// What the elements of `name`'s backing owe, `None` when the backing was
    /// never seen. A `Moved { into }` is resolved through the union–find, so a
    /// destination alias merged after the move still answers the live backing.
    pub fn element_duty(&self, name: &K) -> Option<ElementDuty> {
        let backing = self.backings.find(name)?;
        let duty = *self.elements.get(&backing.index())?;
        Some(self.resolve_duty(duty))
    }

    /// File that `name`'s backing walks its live slots at teardown.
    ///
    /// At most one `Release` is reachable per backing. A second producer
    /// reading the same fact gets [`ElementClaim::Held`]; a producer that
    /// disagrees gets [`ElementClaim::Conflict`] and the filed duty stands.
    pub fn release_elements(&mut self, name: K) -> ElementClaim {
        let backing = self.backings.intern(name);
        let idx = backing.index();
        match self.elements.get(&idx) {
            None | Some(ElementDuty::None) => {
                self.elements.insert(idx, ElementDuty::Release);
                ElementClaim::Granted(backing)
            }
            Some(ElementDuty::Release) => ElementClaim::Held(backing),
            Some(ElementDuty::Moved { .. }) => ElementClaim::Conflict(backing),
            Some(ElementDuty::Withheld) => ElementClaim::Withheld(backing),
        }
    }

    /// Record that `name`'s backing releases its slots outside the ledger.
    ///
    /// Sticky, like a withheld buffer: a later [`Self::release_elements`] or
    /// [`Self::move_elements`] answers `Withheld` rather than creating a
    /// second release.
    pub fn withhold_elements(&mut self, name: K) -> ElementClaim {
        let backing = self.backings.intern(name);
        let idx = backing.index();
        if self.elements.get(&idx) == Some(&ElementDuty::Withheld) {
            return ElementClaim::Held(backing);
        }
        self.elements.insert(idx, ElementDuty::Withheld);
        ElementClaim::Granted(backing)
    }

    /// Record that every live slot of `from` moved into the backing `into`.
    ///
    /// The grant transfers the walk: `from` keeps its buffer and stops walking
    /// its slots, `into` becomes the one backing that walks them. It is
    /// refused when the source has another live name — the move would leave
    /// that name reading slots the destination owns — and when either side's
    /// slots are already spoken for. Reading the same move twice answers
    /// [`ElementMove::AlreadyMoved`]; a second destination answers
    /// [`ElementMove::AlreadyMovedElsewhere`].
    pub fn move_elements(&mut self, from: &K, into: K) -> ElementMove {
        let Some(source) = self.backings.find(from) else {
            return ElementMove::UnknownSource;
        };
        if self.backings.members(source).len() > 1 {
            return ElementMove::SharedSource(source);
        }
        if let Some(settled) = self.source_duty_settles(source, &into) {
            return settled;
        }
        let destination = self.backings.intern(into);
        if destination == source || self.destination_cannot_take(destination) {
            return ElementMove::DestinationBusy(destination);
        }
        self.elements
            .insert(source.index(), ElementDuty::Moved { into: destination });
        self.elements
            .insert(destination.index(), ElementDuty::Release);
        ElementMove::Granted {
            from: source,
            into: destination,
        }
    }

    /// The source's own duty may already answer the move: withheld slots stay
    /// withheld, and a recorded move is idempotent or conflicts.
    fn source_duty_settles(&self, source: BackingId, into: &K) -> Option<ElementMove> {
        let duty = self.resolve_duty(*self.elements.get(&source.index())?);
        match duty {
            ElementDuty::Withheld => Some(ElementMove::Withheld(source)),
            ElementDuty::Moved { into: already } => {
                let same_destination =
                    self.backings.find(into) == Some(self.backings.resolve(already));
                Some(if same_destination {
                    ElementMove::AlreadyMoved {
                        from: source,
                        into: already,
                    }
                } else {
                    ElementMove::AlreadyMovedElsewhere {
                        from: source,
                        into: already,
                    }
                })
            }
            ElementDuty::Release | ElementDuty::None => None,
        }
    }

    /// `true` when `destination` already owes or has surrendered its slots.
    fn destination_cannot_take(&self, destination: BackingId) -> bool {
        matches!(
            self.elements.get(&destination.index()),
            Some(ElementDuty::Withheld) | Some(ElementDuty::Moved { .. })
        )
    }

    /// `duty` with its destination resolved to the live backing.
    fn resolve_duty(&self, duty: ElementDuty) -> ElementDuty {
        match duty {
            ElementDuty::Moved { into } => ElementDuty::Moved {
                into: self.backings.resolve(into),
            },
            other => other,
        }
    }

    /// Merge the duties of a backing a union absorbed into its survivor.
    ///
    /// First answer wins where the answers agree, and an incompatibility
    /// settles on `Withheld` — the direction that leaks — while telling the
    /// caller. A `Moved` destination is resolved before comparing, so a move
    /// recorded before its destination was aliased still merges correctly.
    pub(super) fn merge_elements(&mut self, kept: usize, absorbed: usize) {
        let Some(incoming) = self.elements.remove(&absorbed) else {
            return;
        };
        let incoming = self.resolve_duty(incoming);
        let Some(existing) = self.elements.get(&kept).copied() else {
            self.elements.insert(kept, incoming);
            return;
        };
        let merged = self.merge_duties(kept, self.resolve_duty(existing), incoming);
        self.elements.insert(kept, merged);
    }

    /// The one duty two answers for one slot set resolve to. Where they
    /// disagree the result is `Withheld` — the leak — and the contradiction is
    /// recorded for [`ReleaseLedger::close`].
    fn merge_duties(
        &mut self,
        kept: usize,
        existing: ElementDuty,
        incoming: ElementDuty,
    ) -> ElementDuty {
        match (existing, incoming) {
            (ElementDuty::Withheld, _) | (_, ElementDuty::Withheld) => ElementDuty::Withheld,
            (ElementDuty::None, other) | (other, ElementDuty::None) => other,
            (ElementDuty::Release, ElementDuty::Release) => ElementDuty::Release,
            (ElementDuty::Moved { into: a }, ElementDuty::Moved { into: b }) => {
                let (a, b) = (self.backings.resolve(a), self.backings.resolve(b));
                if a == b {
                    return ElementDuty::Moved { into: a };
                }
                self.record_conflict(
                    kept,
                    ElementConflict::TwoDestinations {
                        first: a,
                        second: b,
                    },
                );
                ElementDuty::Withheld
            }
            (ElementDuty::Release, ElementDuty::Moved { into })
            | (ElementDuty::Moved { into }, ElementDuty::Release) => {
                let into = self.backings.resolve(into);
                self.record_conflict(kept, ElementConflict::ReleaseAndMove { into });
                ElementDuty::Withheld
            }
        }
    }

    fn record_conflict(&mut self, backing: usize, conflict: ElementConflict) {
        self.element_conflicts.entry(backing).or_insert(conflict);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Ledger = ReleaseLedger<&'static str, (), &'static str>;

    /// The duty of `name`, or `None` when nothing was filed.
    fn duty(l: &Ledger, name: &'static str) -> Option<ElementDuty> {
        l.element_duty(&name)
    }

    #[test]
    fn test_a_slot_release_is_filed_once() {
        let mut l = Ledger::new();
        l.declare("a");
        assert!(l.release_elements("a").is_granted());
        assert!(matches!(l.release_elements("a"), ElementClaim::Held(_)));
        assert_eq!(duty(&l, "a"), Some(ElementDuty::Release));
    }

    #[test]
    fn test_an_alias_carries_the_slot_duty_with_it() {
        let mut l = Ledger::new();
        l.declare("a");
        l.release_elements("a");
        let _ = l.alias("b", "a");
        assert_eq!(
            duty(&l, "b"),
            Some(ElementDuty::Release),
            "a second name on the buffer owes the same walk"
        );
        assert!(
            matches!(l.release_elements("b"), ElementClaim::Held(_)),
            "the merged backing is walked once, whichever name asks"
        );
    }

    #[test]
    fn test_closing_reports_a_slot_conflict() {
        // `x` says it walks its slots, `y` says they moved to `z`; merging the
        // two names makes both true of one buffer — a producer bug. The ledger
        // settles on Withheld so the slots leak rather than being freed twice.
        let mut l = Ledger::new();
        l.declare("x");
        l.release_elements("x");
        l.declare("y");
        assert!(l.move_elements(&"y", "z").is_granted());
        let _ = l.alias("x", "y");
        assert_eq!(duty(&l, "x"), Some(ElementDuty::Withheld));
        let closed = l.close();
        assert_eq!(closed.element_conflicts().len(), 1);
        let (name, conflict) = &closed.element_conflicts()[0];
        assert_eq!(
            *name, "y",
            "the merged backing is named by its canonical owner's first name"
        );
        assert!(matches!(conflict, ElementConflict::ReleaseAndMove { .. }));
    }

    #[test]
    fn test_a_move_transfers_the_walk_to_the_destination() {
        let mut l = Ledger::new();
        l.declare("src");
        l.declare("dst");
        assert!(l.release_elements("src").is_granted());
        assert_eq!(
            l.move_elements(&"src", "dst"),
            ElementMove::Granted {
                from: l.backing_of(&"src").unwrap(),
                into: l.backing_of(&"dst").unwrap(),
            }
        );
        assert_eq!(
            duty(&l, "src"),
            Some(ElementDuty::Moved {
                into: l.backing_of(&"dst").unwrap(),
            })
        );
        assert_eq!(duty(&l, "dst"), Some(ElementDuty::Release));
        assert!(
            matches!(l.release_elements("dst"), ElementClaim::Held(_)),
            "the moved slots are walked once, by the destination"
        );
    }

    #[test]
    fn test_a_move_from_a_source_with_another_name_is_refused() {
        let mut l = Ledger::new();
        l.declare("src");
        let _ = l.alias("alias", "src");
        assert_eq!(
            l.move_elements(&"src", "dst"),
            ElementMove::SharedSource(l.backing_of(&"src").unwrap()),
            "moving the slots out from under `alias` would leave it reading them"
        );
    }

    #[test]
    fn test_a_move_into_a_withheld_destination_is_refused() {
        let mut l = Ledger::new();
        l.declare("src");
        l.declare("dst");
        l.withhold_elements("dst");
        assert_eq!(
            l.move_elements(&"src", "dst"),
            ElementMove::DestinationBusy(l.backing_of(&"dst").unwrap())
        );
    }

    #[test]
    fn test_a_withheld_slot_duty_is_sticky() {
        let mut l = Ledger::new();
        l.declare("a");
        l.withhold_elements("a");
        assert!(matches!(l.release_elements("a"), ElementClaim::Withheld(_)));
        assert!(matches!(
            l.move_elements(&"a", "b"),
            ElementMove::Withheld(_)
        ));
    }

    #[test]
    fn test_an_unknown_move_source_is_answered_not_interned() {
        let mut l = Ledger::new();
        assert_eq!(l.move_elements(&"ghost", "dst"), ElementMove::UnknownSource);
        assert_eq!(l.backing_of(&"ghost"), None);
    }
}
