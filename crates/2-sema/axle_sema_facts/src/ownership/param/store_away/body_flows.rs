//! What one body does with the values its parameters may be, recorded by a single
//! walk and resolved once the walk has seen every binding.
//!
//! A store met before the binding it reads (`bx.data = ys;` above `ys = xs;` in a
//! loop) names a slot whose content is not known yet. So the walk records every
//! value by the [`Slot`]s it may be read from, and [`BodyFlows::settle`] closes the
//! bindings over each other before it reads any store: the body is walked once
//! whatever the order its bindings come in.

use std::collections::{BTreeSet, HashMap};

use axle_hir_core::ids::{FunctionId, LocalId, ParamId};

use axle_hir::expr::Binding;

use super::Keep;

/// A frame slot a value can be parked in on its way to the store.
///
/// A [`LocalId`] and a [`ParamId`] index disjoint spaces; a map keyed on the
/// raw integer would answer about local 3 what was proven about parameter 3.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Slot {
    /// A `let` binding of the callee.
    Local(LocalId),
    /// A parameter, which its own slot holds until the callee writes over it
    /// (`ys = xs;`).
    Param(ParamId),
}

impl Slot {
    /// The slot `binding` names.
    pub(super) fn of(binding: Binding) -> Self {
        match binding {
            Binding::Local(local) => Slot::Local(local),
            Binding::Param(param) => Slot::Param(param),
        }
    }
}

/// One forwarding edge: a parameter of *this* body reaching a callee's.
///
/// Named, not a `(FunctionId, usize, u32)`, whose two parameter positions in
/// different functions would be told apart only by order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Forward {
    /// The body the argument reaches.
    pub(super) callee: FunctionId,
    /// Which of the callee's parameters it lands on.
    pub(super) callee_param: usize,
    /// The parameter of this body that was handed over.
    pub(super) ours: ParamId,
}

/// Where a recorded value goes.
#[derive(Debug, Clone, Copy)]
enum Destination {
    /// A slot of the frame, which may hold it from then on.
    Bound(Slot),
    /// Storage that outlives the call, at this rung.
    Kept(Keep),
    /// A parameter of a callee this body can name.
    Handed {
        callee: FunctionId,
        callee_param: usize,
    },
}

/// One value on the move.
#[derive(Debug)]
struct Flow {
    /// The slots it may be read from.
    sources: Vec<Slot>,
    destination: Destination,
}

/// Every value of one body that may be a parameter, with where it goes.
#[derive(Debug, Default)]
pub(super) struct BodyFlows {
    flows: Vec<Flow>,
}

impl BodyFlows {
    pub(super) fn bind(&mut self, slot: Slot, sources: Vec<Slot>) {
        self.record(sources, Destination::Bound(slot));
    }

    pub(super) fn keep(&mut self, sources: Vec<Slot>, keep: Keep) {
        self.record(sources, Destination::Kept(keep));
    }

    pub(super) fn hand(&mut self, sources: Vec<Slot>, callee: FunctionId, callee_param: usize) {
        self.record(
            sources,
            Destination::Handed {
                callee,
                callee_param,
            },
        );
    }

    /// A value read from no slot is no parameter, whatever happens to it.
    fn record(&mut self, sources: Vec<Slot>, destination: Destination) {
        if !sources.is_empty() {
            self.flows.push(Flow {
                sources,
                destination,
            });
        }
    }

    /// Read every flow under the complete bindings: `stored` rises to what this
    /// body keeps of each parameter, and the hand-overs come back as edges.
    ///
    /// The rung is **joined**, not assigned: a parameter parked as a co-owned
    /// `Shared` and as an owned buffer is consumed, and the second store must not
    /// lower what the first proved.
    pub(super) fn settle(&self, stored: &mut [Keep]) -> Vec<Forward> {
        let aliases = Aliases::of(&self.flows);
        let mut forwards = Vec::new();
        for flow in &self.flows {
            match flow.destination {
                Destination::Bound(_) => {}
                Destination::Kept(keep) => {
                    for param in aliases.params_in(&flow.sources) {
                        // Unreachable out of range (`stored` has one row per
                        // parameter), and checked because a dropped rung reads as
                        // "not kept", the double-free direction.
                        if let Some(rung) = stored.get_mut(param.index()) {
                            *rung = rung.join(keep);
                        }
                    }
                }
                Destination::Handed {
                    callee,
                    callee_param,
                } => {
                    let handed = aliases.params_in(&flow.sources).into_iter();
                    forwards.extend(handed.map(|ours| Forward {
                        callee,
                        callee_param,
                        ours,
                    }));
                }
            }
        }
        forwards
    }
}

/// The parameters each frame slot may hold; the commonest way a parameter
/// reaches a field unspelled at the store.
struct Aliases {
    held: HashMap<Slot, BTreeSet<ParamId>>,
}

impl Aliases {
    /// Close the bindings over each other.
    ///
    /// **No round cap, deliberately**: a cap would stop at a table *smaller* than
    /// the truth, a retention never learned and then released twice. The table only
    /// gains entries, so the body's bindings bound the rounds.
    fn of(flows: &[Flow]) -> Self {
        let mut aliases = Self {
            held: HashMap::new(),
        };
        let mut grew = true;
        while grew {
            grew = false;
            for flow in flows {
                if let Destination::Bound(slot) = flow.destination {
                    grew |= aliases.extend(slot, &flow.sources);
                }
            }
        }
        aliases
    }

    /// Add to `slot` every parameter `sources` may carry, and say whether the
    /// table grew.
    fn extend(&mut self, slot: Slot, sources: &[Slot]) -> bool {
        let carried = self.params_in(sources);
        if carried.is_empty() {
            return false;
        }
        let known = self.held.entry(slot).or_default();
        let before = known.len();
        known.extend(carried);
        known.len() > before
    }

    /// The parameters a value read from any of `sources` may be.
    fn params_in(&self, sources: &[Slot]) -> BTreeSet<ParamId> {
        let mut params = BTreeSet::new();
        for source in sources {
            if let Slot::Param(id) = source {
                params.insert(*id);
            }
            if let Some(held) = self.held.get(source) {
                params.extend(held);
            }
        }
        params
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const XS: Slot = Slot::Param(ParamId::new(1));
    const YS: Slot = Slot::Local(LocalId::new(0));
    const ZS: Slot = Slot::Local(LocalId::new(1));
    const PARAMS: usize = 2;

    fn settled(flows: &BodyFlows) -> (Vec<Keep>, Vec<Forward>) {
        let mut stored = vec![Keep::Nothing; PARAMS];
        let forwards = flows.settle(&mut stored);
        (stored, forwards)
    }

    /// `bx.data = zs; zs = ys; ys = xs;` in a loop: each line reads a slot only a
    /// later one fills, and the store still keeps `xs`.
    #[test]
    fn test_settle_reads_a_store_met_before_the_bindings_it_goes_through() {
        let mut flows = BodyFlows::default();
        flows.keep(vec![ZS], Keep::Sole);
        flows.bind(ZS, vec![YS]);
        flows.bind(YS, vec![XS]);

        assert_eq!(settled(&flows).0, vec![Keep::Nothing, Keep::Sole]);
    }

    /// `ys = zs; zs = ys;` hold nothing but each other: no parameter appears out of
    /// the cycle, and the closure ends.
    #[test]
    fn test_settle_a_cycle_of_locals_holds_no_parameter() {
        let mut flows = BodyFlows::default();
        flows.bind(YS, vec![ZS]);
        flows.bind(ZS, vec![YS]);
        flows.keep(vec![YS], Keep::Sole);

        assert_eq!(settled(&flows).0, vec![Keep::Nothing; PARAMS]);
    }

    /// A parameter kept twice is read at the strongest rung either store proves,
    /// whichever comes last.
    #[test]
    fn test_settle_joins_the_rungs_of_two_stores() {
        let mut flows = BodyFlows::default();
        flows.keep(vec![XS], Keep::Sole);
        flows.keep(vec![XS], Keep::Retained);

        assert_eq!(settled(&flows).0, vec![Keep::Nothing, Keep::Sole]);
    }

    /// A parameter slot written over holds both what the caller passed and what the
    /// body put there.
    #[test]
    fn test_settle_a_rewritten_parameter_slot_keeps_both_values() {
        const SELF: Slot = Slot::Param(ParamId::new(0));
        let mut flows = BodyFlows::default();
        flows.bind(XS, vec![SELF]);
        flows.keep(vec![XS], Keep::Retained);

        assert_eq!(settled(&flows).0, vec![Keep::Retained; PARAMS]);
    }

    /// An argument is one edge per parameter it may be, at the callee position it
    /// lands on, and keeps nothing by itself.
    #[test]
    fn test_settle_hands_over_every_parameter_an_argument_may_be() {
        const CALLEE: FunctionId = FunctionId::new(7);
        const POSITION: usize = 3;
        let mut flows = BodyFlows::default();
        flows.hand(vec![YS], CALLEE, POSITION);
        flows.bind(YS, vec![XS]);

        let (stored, forwards) = settled(&flows);
        let expected = Forward {
            callee: CALLEE,
            callee_param: POSITION,
            ours: ParamId::new(1),
        };
        assert_eq!(stored, vec![Keep::Nothing; PARAMS]);
        assert_eq!(forwards, vec![expected]);
    }
}
