//! Candidate proposal — a **cost** filter, never a soundness one.
//!
//! Everything proposed here is verified in full by the fixpoint. What proposal
//! decides is only *what is worth trying* — and since a round re-solves the whole
//! program, that count is what decides whether the fixpoint fits its budget at
//! all.
//!
//! The two kinds are filtered differently, because they are consumed
//! differently:
//!
//! - A **loop invariant** serves a specific access, so it is proposed from the
//!   `(index, bound)` pairs the body actually consults, scoped to the loop that
//!   contains that access. Every index key against every bound key at every
//!   header would be dozens of candidates on a real function, nearly all
//!   useless.
//! - An **entry precondition** is consumed *transitively*: `heap_pop(h, size)`
//!   reads `h.get(n)` where `n = size - 1`, so `size` never appears as an index
//!   directly, yet the precondition it needs is exactly `size <= h.size()`. It is
//!   therefore proposed from the index and bound key sets restricted to terms a
//!   caller can name — which the interface restriction already keeps to roughly
//!   the parameter count squared.
//!
//! Neither may require the relation to be *already provable*: in a genuine
//! mutual cycle nothing proves it until the callee's summary lets the caller's
//! invariant close, so demanding a proof up front makes the cycle unproposable.

use std::collections::{HashMap, HashSet};
use std::ops::RangeInclusive;

use axle_common::limits;

use axle_sema_kernel::dataflow::lattice::Lifted;
use axle_sema_kernel::relational::{self, SENTINEL_KEY};

use super::candidate::Candidate;
use super::fixpoint::Round;
use super::sites::CallSites;
use super::unit::{Unit, UnitSolution};
use crate::hir_analyses::relational::dataflow::flow;

/// An `(index, bound)` pair a unit consults at one node — the only pairs a loop
/// invariant can serve.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct ConsultedPair {
    node: usize,
    index: u32,
    bound: u32,
}

/// An entry candidate read out of the candidate list, so the list can grow
/// while it is walked.
#[derive(Clone, Copy)]
struct EntryPrecondition {
    unit: usize,
    hi: u32,
    lo: u32,
}

/// A loop's body as a node range, with what each node of its unit kills.
///
/// The range is exact for the structured CFG the builder produces: a header is
/// pushed before its body, and every node of the body is numbered after it, so
/// a node lies in the loop iff it falls in the range.
struct LoopScope<'k> {
    nodes: RangeInclusive<usize>,
    kills: &'k [Vec<u32>],
}

impl LoopScope<'_> {
    fn contains(&self, node: usize) -> bool {
        self.nodes.contains(&node)
    }

    /// Whether `bound` is invalidated anywhere inside the loop.
    ///
    /// An invariant exists to survive an invalidation. A bound the loop never
    /// touches is already carried by the ordinary solve — proposing it costs a
    /// full round of the fixpoint and can only re-prove what is already known.
    fn invalidates(&self, bound: u32) -> bool {
        self.kills
            .iter()
            .enumerate()
            .any(|(node, killed)| self.contains(node) && killed.contains(&bound))
    }
}

impl Unit<'_> {
    /// The pairs the unit's own accesses and call sites consult.
    fn consulted_pairs(&self) -> Vec<ConsultedPair> {
        let accesses = self.scan.accesses().iter().map(|access| ConsultedPair {
            node: access.node,
            index: access.idx_key,
            bound: access.len_key,
        });
        let calls = self.scan.call_sites().iter().flat_map(|site| {
            let sizes = site.args.iter().filter_map(|arg| arg.container_size);
            sizes.flat_map(move |size| {
                site.args
                    .iter()
                    .filter_map(|arg| arg.own)
                    .filter(move |&index| index != size)
                    .map(move |index| ConsultedPair {
                        node: site.node,
                        index,
                        bound: size,
                    })
            })
        });
        let mut pairs: Vec<ConsultedPair> = accesses.chain(calls).collect();
        pairs.sort_unstable();
        pairs.dedup();
        pairs
    }

    /// The loop `header` opens: from the header to the furthest node that
    /// branches back to it.
    fn loop_scope<'k>(&self, header: usize, kills: &'k [Vec<u32>]) -> LoopScope<'k> {
        let last = self.scan.preds()[header]
            .iter()
            .copied()
            .filter(|&pred| pred >= header)
            .max()
            .unwrap_or(header);
        LoopScope {
            nodes: header..=last,
            kills,
        }
    }

    /// Whether `hi − lo ≤ 0` is a **bounds** shape — the only kind this engine
    /// consumes.
    ///
    /// Two forms qualify: an upper bound `x ≤ some length` (`lo` is a length or
    /// size term), and a lower bound `0 ≤ x` (`hi` is κ0). Every other ordered
    /// pair of interface terms is a relation no access can be discharged by, and
    /// the unrestricted square is far larger than the handful that carry a proof.
    fn is_bounds_shape(&self, hi: u32, lo: u32) -> bool {
        hi == SENTINEL_KEY || self.scan.keys.bound_keys().contains(&lo)
    }

    /// The bases of the scaling transfers the loop computes (`l = 2*i + 1`,
    /// `l = i / 2`).
    fn scaling_bases_in(&self, scope: &LoopScope<'_>) -> Vec<u32> {
        self.scan
            .payloads()
            .iter()
            .enumerate()
            .filter(|(node, _)| scope.contains(*node))
            .flat_map(|(_, payload)| {
                let products = payload.products.iter().map(|product| product.base);
                let quotients = payload.quotients.iter().map(|quotient| quotient.base);
                products.chain(quotients)
            })
            .collect()
    }
}

impl Round {
    /// The candidates worth verifying, in three passes: the loop invariants each
    /// unit's own accesses need, the entry preconditions its callers might
    /// establish, and each entry precondition carried into the loops that lose it.
    pub(super) fn propose(&self, units: &[Unit]) -> Vec<Candidate> {
        let mut proposal = Proposal::default();
        for (index, unit) in units.iter().enumerate() {
            if let Some(solution) = self.solution(index) {
                proposal.add_loop_invariants(index, unit, solution);
            }
        }
        for index in 0..units.len() {
            proposal.add_entry_preconditions(index, units, self);
        }
        proposal.carry_entries_into_loops(units);
        proposal.candidates
    }
}

/// The candidates one proposal collects, in the order its passes add them.
#[derive(Default)]
struct Proposal {
    candidates: Vec<Candidate>,
}

impl Proposal {
    /// The loop invariants a unit's own accesses need: a pair consulted inside a
    /// loop, lost at its header, over a bound the loop invalidates.
    fn add_loop_invariants(&mut self, index: usize, unit: &Unit, solution: &UnitSolution) {
        let bound_keys = unit.scan.keys.bound_keys();
        if bound_keys.is_empty() {
            return;
        }
        let consulted = unit.consulted_pairs();
        let kills = flow::node_kills(&unit.scan);
        for header in unit.loop_headers() {
            let Lifted::Facts(at_header) = solution.state_entering(unit, header) else {
                continue;
            };
            let unproven = |hi: u32, lo: u32| {
                relational::query_diff(&at_header, hi, lo, limits::REL_MAX_HOPS) > 0
            };
            let scope = unit.loop_scope(header, &kills);
            let mut seen = HashSet::new();

            // A lower bound is a loop invariant too, and one kind of index cannot
            // get it otherwise: the base of a scaling transfer the loop computes
            // (`l = 2*i + 1` bounds `l` only once `i >= 0`, and `i` takes its value
            // from `l`), a premise depending on its own conclusion one iteration
            // back. Everywhere else the lower bound already has a dominating guard
            // or `nonneg`'s definitional proof.
            for base in unit.scaling_bases_in(&scope) {
                let wanted = base != SENTINEL_KEY && scope.invalidates(base);
                if wanted && seen.insert((SENTINEL_KEY, base)) && unproven(SENTINEL_KEY, base) {
                    self.candidates.push(Candidate::Loop {
                        unit: index,
                        header,
                        hi: SENTINEL_KEY,
                        lo: base,
                    });
                }
            }

            // A pair consulted in a sibling loop is nothing this header can help;
            // one the header already proves needs no guess.
            for pair in &consulted {
                let wanted = scope.contains(pair.node)
                    && pair.index != pair.bound
                    && bound_keys.contains(&pair.bound)
                    && scope.invalidates(pair.bound);
                if wanted
                    && seen.insert((pair.index, pair.bound))
                    && unproven(pair.index, pair.bound)
                {
                    self.candidates.push(Candidate::Loop {
                        unit: index,
                        header,
                        hi: pair.index,
                        lo: pair.bound,
                    });
                }
            }
        }
    }

    /// The entry preconditions of the unit at `index`: every ordered pair of
    /// interface terms in a bounds shape that some call site does not already
    /// prove.
    ///
    /// Unfiltered by what the body indexes with: a parameter is often consumed
    /// *transitively* — `heap_pop(h, size)` reads `h.get(size - 1)`, so `size` is
    /// never an index yet `size <= h.size()` is the precondition it needs. Small
    /// by construction, so the square is affordable. A pair every site already
    /// proves is granted outright and needs no guess.
    fn add_entry_preconditions(&mut self, index: usize, units: &[Unit], round: &Round) {
        let unit = &units[index];
        let sites = CallSites::of(units, unit);
        if sites.is_empty() {
            return;
        }
        let to_canonical: HashMap<u32, u32> = unit
            .interface_basis()
            .into_iter()
            .map(|key| (key.local, key.canonical))
            .collect();
        for (&local_hi, &hi) in &to_canonical {
            for (&local_lo, &lo) in &to_canonical {
                let worth_guessing = hi != lo
                    && unit.is_bounds_shape(local_hi, local_lo)
                    && !sites.all_prove(units, round, hi, lo);
                if worth_guessing {
                    self.candidates.push(Candidate::Entry {
                        unit: index,
                        hi,
                        lo,
                    });
                }
            }
        }
    }

    /// Re-proposes each entry precondition as an invariant at every loop of its
    /// own function that invalidates its bound.
    ///
    /// A precondition assumed at entry is worth nothing at a call site inside a
    /// loop unless it is **loop-carried**: the loop's own calls forget the
    /// container size each iteration and the header merge drops a relation held
    /// only across the body. Derived from the entry candidates rather than from
    /// every expressible interface pair — carrying what is actually assumed, not
    /// everything that could be stated.
    fn carry_entries_into_loops(&mut self, units: &[Unit]) {
        // Read out first: carrying an entry appends loop candidates to the list
        // being walked.
        let entries: Vec<EntryPrecondition> = self
            .candidates
            .iter()
            .filter_map(|candidate| match *candidate {
                Candidate::Entry { unit, hi, lo } => Some(EntryPrecondition { unit, hi, lo }),
                Candidate::Loop { .. } => None,
            })
            .collect();
        for entry in entries {
            self.carry_entry(units, entry);
        }
    }

    fn carry_entry(&mut self, units: &[Unit], entry: EntryPrecondition) {
        let EntryPrecondition {
            unit: index,
            hi,
            lo,
        } = entry;
        let unit = &units[index];
        let (Some(local_hi), Some(local_lo)) = (unit.local_key(hi), unit.local_key(lo)) else {
            return;
        };
        if local_hi == local_lo {
            return;
        }
        let kills = flow::node_kills(&unit.scan);
        for header in unit.loop_headers() {
            if unit.loop_scope(header, &kills).invalidates(local_lo) {
                self.candidates.push(Candidate::Loop {
                    unit: index,
                    header,
                    hi: local_hi,
                    lo: local_lo,
                });
            }
        }
    }
}
