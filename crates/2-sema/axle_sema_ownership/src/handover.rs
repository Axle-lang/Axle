//! Whether every caller hands a parameter a value it owned alone — a verdict
//! over the call graph, not over one body.
//!
//! A callee cannot tell from its own body whether what it received was the
//! caller's alone: the caller may still hold a second name for something the
//! value reaches. Only the call sites know, and only all of them together
//! decide: one caller that cannot be proven is enough to refuse the slot,
//! because the callee's body is emitted once for every caller.
//!
//! The consumer names each slot (a parameter of one function), says what every
//! call site hands it ([`Handed`]), and marks the slots reachable from a site it
//! cannot see ([`CallerHandovers::reach_opaquely`]): an indirect call, a value
//! taken of the function, a build that is not this one. [`CallerHandovers::solve`]
//! answers every slot.
//!
//! # Which way it errs
//!
//! Towards refusing. A slot is proven only by evidence: no call site at all, an
//! opaque entry, one refused site, or a forwarding from a slot that is not
//! itself proven all refuse. A refusal costs a leak; a wrong proof costs a
//! second release of storage a caller still reaches.
//!
//! No call site is evidence only from a consumer that lists them all
//! ([`CallerHandovers::list_every_site`]): nothing calls the function.
//!
//! # Forwarding
//!
//! A caller may hand on a parameter it received itself
//! ([`Handed::Forwarded`]): the site is then as good as that parameter's own
//! verdict. The verdict is a **least** fixpoint, so a cycle of forwardings
//! with no proven entry — recursion that only ever relays — stays refused.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

/// What one call site hands a slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handed<S> {
    /// A value the caller owned alone and gives up at the call.
    Unique,
    /// The caller's own parameter `S`, given up at the call: as good as that
    /// slot's verdict.
    Forwarded(S),
    /// Anything the caller could not prove.
    Unproven,
}

/// Why a slot is not proven.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoverRefusal {
    /// No call site was recorded: nothing in this program vouches for it.
    NoCallSite,
    /// A site the consumer cannot see may reach the slot.
    OpaqueEntry,
    /// A recorded site handed a value it could not prove it owned alone.
    SiteUnproven,
    /// A site forwards a parameter whose own verdict is a refusal.
    ForwardedUnproven,
}

/// One slot's answer.
#[must_use = "a refused handover is the reason a callee keeps its leak; dropping it grants nothing"]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoverVerdict {
    /// Every call site hands the slot a value it owned alone.
    Unique,
    /// The slot is not proven, and why.
    Refused(HandoverRefusal),
}

impl HandoverVerdict {
    /// `true` for [`HandoverVerdict::Unique`].
    pub fn is_unique(self) -> bool {
        matches!(self, HandoverVerdict::Unique)
    }
}

/// The call sites of every slot, recorded before the solve.
#[derive(Debug, Clone)]
pub struct CallerHandovers<S> {
    sites: HashMap<S, Vec<Handed<S>>>,
    opaque: HashSet<S>,
}

impl<S> Default for CallerHandovers<S> {
    fn default() -> Self {
        CallerHandovers {
            sites: HashMap::new(),
            opaque: HashSet::new(),
        }
    }
}

impl<S: Copy + Eq + Hash> CallerHandovers<S> {
    /// Record what one call site hands `slot`.
    pub fn record(&mut self, slot: S, handed: Handed<S>) {
        self.sites.entry(slot).or_default().push(handed);
    }

    /// Every call site of `slot` is recorded, before or after this: with none, no run
    /// fills the slot, and nothing it is handed can be shared.
    pub fn list_every_site(&mut self, slot: S) {
        self.sites.entry(slot).or_default();
    }

    /// Mark `slot` reachable from a site the consumer cannot see.
    pub fn reach_opaquely(&mut self, slot: S) {
        self.opaque.insert(slot);
    }

    /// Answer every slot: the least fixpoint of "not opaque, its sites recorded or
    /// known to be none, and every one unique or forwarding a proven slot".
    #[must_use]
    pub fn solve(self) -> UniqueHandovers<S> {
        let mut proven: HashSet<S> = HashSet::new();
        loop {
            let grown: Vec<S> = self
                .sites
                .iter()
                .filter(|(slot, _)| !proven.contains(*slot) && !self.opaque.contains(*slot))
                .filter(|(_, sites)| sites.iter().all(|site| Self::holds(*site, &proven)))
                .map(|(slot, _)| *slot)
                .collect();
            if grown.is_empty() {
                break;
            }
            proven.extend(grown);
        }
        let verdicts = self
            .sites
            .iter()
            .map(|(slot, sites)| (*slot, self.verdict_of(*slot, sites, &proven)))
            .chain(
                self.opaque
                    .iter()
                    .filter(|slot| !self.sites.contains_key(*slot))
                    .map(|slot| {
                        (
                            *slot,
                            HandoverVerdict::Refused(HandoverRefusal::OpaqueEntry),
                        )
                    }),
            )
            .collect();
        UniqueHandovers { verdicts }
    }

    fn holds(site: Handed<S>, proven: &HashSet<S>) -> bool {
        match site {
            Handed::Unique => true,
            Handed::Forwarded(from) => proven.contains(&from),
            Handed::Unproven => false,
        }
    }

    fn verdict_of(&self, slot: S, sites: &[Handed<S>], proven: &HashSet<S>) -> HandoverVerdict {
        if proven.contains(&slot) {
            return HandoverVerdict::Unique;
        }
        if self.opaque.contains(&slot) {
            return HandoverVerdict::Refused(HandoverRefusal::OpaqueEntry);
        }
        let refusal = match sites.iter().any(|site| matches!(site, Handed::Unproven)) {
            true => HandoverRefusal::SiteUnproven,
            false => HandoverRefusal::ForwardedUnproven,
        };
        HandoverVerdict::Refused(refusal)
    }
}

/// The solved verdicts. Total: a slot nothing recorded answers
/// [`HandoverRefusal::NoCallSite`].
#[derive(Debug, Clone)]
pub struct UniqueHandovers<S> {
    verdicts: HashMap<S, HandoverVerdict>,
}

impl<S> Default for UniqueHandovers<S> {
    fn default() -> Self {
        UniqueHandovers {
            verdicts: HashMap::new(),
        }
    }
}

impl<S: Copy + Eq + Hash> UniqueHandovers<S> {
    /// The verdict for `slot`.
    pub fn verdict(&self, slot: S) -> HandoverVerdict {
        self.verdicts
            .get(&slot)
            .copied()
            .unwrap_or(HandoverVerdict::Refused(HandoverRefusal::NoCallSite))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CALLEE: u32 = 1;
    const RELAY: u32 = 2;

    #[test]
    fn test_handover_every_site_unique_is_proven() {
        let mut h = CallerHandovers::default();
        h.record(CALLEE, Handed::Unique);
        h.record(CALLEE, Handed::Unique);
        assert_eq!(h.solve().verdict(CALLEE), HandoverVerdict::Unique);
    }

    #[test]
    fn test_handover_one_unproven_site_refuses_the_slot() {
        let mut h = CallerHandovers::default();
        h.record(CALLEE, Handed::Unique);
        h.record(CALLEE, Handed::Unproven);
        assert_eq!(
            h.solve().verdict(CALLEE),
            HandoverVerdict::Refused(HandoverRefusal::SiteUnproven)
        );
    }

    #[test]
    fn test_handover_slot_without_site_is_refused() {
        let h: CallerHandovers<u32> = CallerHandovers::default();
        assert_eq!(
            h.solve().verdict(CALLEE),
            HandoverVerdict::Refused(HandoverRefusal::NoCallSite)
        );
    }

    #[test]
    fn test_handover_listed_slot_nothing_calls_is_proven() {
        let mut h = CallerHandovers::default();
        h.list_every_site(CALLEE);
        assert_eq!(h.solve().verdict(CALLEE), HandoverVerdict::Unique);
    }

    /// The order of the two calls says nothing, and a listed site still counts.
    #[test]
    fn test_handover_listed_slot_is_judged_by_its_sites() {
        for listed_first in [true, false] {
            let mut h = CallerHandovers::default();
            if listed_first {
                h.list_every_site(CALLEE);
            }
            h.record(CALLEE, Handed::Unproven);
            h.list_every_site(CALLEE);
            assert_eq!(
                h.solve().verdict(CALLEE),
                HandoverVerdict::Refused(HandoverRefusal::SiteUnproven)
            );
        }
    }

    #[test]
    fn test_handover_opaque_entry_refuses_a_listed_slot() {
        let mut h = CallerHandovers::default();
        h.list_every_site(CALLEE);
        h.reach_opaquely(CALLEE);
        assert_eq!(
            h.solve().verdict(CALLEE),
            HandoverVerdict::Refused(HandoverRefusal::OpaqueEntry)
        );
    }

    #[test]
    fn test_handover_forwarding_a_listed_slot_nothing_calls_is_proven() {
        let mut h = CallerHandovers::default();
        h.list_every_site(RELAY);
        h.record(CALLEE, Handed::Forwarded(RELAY));
        assert_eq!(h.solve().verdict(CALLEE), HandoverVerdict::Unique);
    }

    #[test]
    fn test_handover_opaque_entry_refuses_even_unique_sites() {
        let mut h = CallerHandovers::default();
        h.record(CALLEE, Handed::Unique);
        h.reach_opaquely(CALLEE);
        assert_eq!(
            h.solve().verdict(CALLEE),
            HandoverVerdict::Refused(HandoverRefusal::OpaqueEntry)
        );
    }

    #[test]
    fn test_handover_forwarding_a_proven_slot_is_proven() {
        let mut h = CallerHandovers::default();
        h.record(RELAY, Handed::Unique);
        h.record(CALLEE, Handed::Forwarded(RELAY));
        let solved = h.solve();
        assert_eq!(solved.verdict(CALLEE), HandoverVerdict::Unique);
        assert_eq!(solved.verdict(RELAY), HandoverVerdict::Unique);
    }

    #[test]
    fn test_handover_forwarding_cycle_without_entry_is_refused() {
        let mut h = CallerHandovers::default();
        h.record(CALLEE, Handed::Forwarded(RELAY));
        h.record(RELAY, Handed::Forwarded(CALLEE));
        assert_eq!(
            h.solve().verdict(CALLEE),
            HandoverVerdict::Refused(HandoverRefusal::ForwardedUnproven)
        );
    }
}
