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

use axle_sema_kernel::dataflow::back_edge_targets;
use axle_sema_kernel::dataflow::lattice::Lifted;
use axle_sema_kernel::relational::query_diff;

use crate::hir_analyses::relational::flow::node_kills;
use crate::hir_analyses::relational::whole_program::keys::{interface_basis, local_key};
use crate::hir_analyses::relational::whole_program::{
    call_sites_of, in_state_of, site_proves, Candidate, Round, Unit,
};
use crate::hir_analyses::relational::MAX_HOPS;

/// candidates and a handful — which decides whether the fixpoint fits its budget
/// at all.
fn consulted_pairs(unit: &Unit) -> Vec<(usize, u32, u32)> {
    let mut out = Vec::new();
    for rec in unit.scan.accesses() {
        out.push((rec.node, rec.idx_key, rec.len_key));
    }
    for cs in unit.scan.call_sites() {
        for recv_cs in cs.args.iter().filter_map(|a| a.container_size) {
            for idx in cs.args.iter().filter_map(|a| a.own) {
                if idx != recv_cs {
                    out.push((cs.node, idx, recv_cs));
                }
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// The node range a loop header's body spans: from the header to the furthest
/// node that branches back to it.
///
/// Exact for the structured CFG this builder produces — a header is pushed
/// before its body, and every node of the body is numbered after it — so a node
/// lies in the loop iff it falls in the range. Used to scope a candidate to the
/// loop that actually contains the access it would serve.
fn loop_body_range(unit: &Unit, header: usize) -> RangeInclusive<usize> {
    let last = unit.scan.preds()[header]
        .iter()
        .copied()
        .filter(|&p| p >= header)
        .max()
        .unwrap_or(header);
    header..=last
}

/// Is `bound` invalidated anywhere inside the loop `body`?
///
/// An invariant exists to survive an invalidation. A bound the loop never
/// touches is already carried by the ordinary solve — proposing it costs a full
/// round of the fixpoint and can only re-prove what is already known. On
/// `dijkstra_heap`'s `main` this is the difference between proposing against
/// every static array (`off`, `adj`, `wgt`, `dist`, never invalidated) and
/// proposing only against the container the loop's calls actually forget.
fn invalidated_in(kills: &[Vec<u32>], body: &RangeInclusive<usize>, bound: u32) -> bool {
    kills
        .iter()
        .enumerate()
        .any(|(node, ks)| body.contains(&node) && ks.contains(&bound))
}

/// Is `hi − lo ≤ 0` a **bounds** shape — the only kind this engine consumes?
///
/// Two forms qualify: an upper bound `x ≤ some length` (`lo` is a length or size
/// term), and a lower bound `0 ≤ x` (`hi` is κ0). Every other ordered pair of
/// interface terms is a relation no access can be discharged by, and proposing
/// it costs a full round of the fixpoint for nothing — on `dijkstra_heap` the
/// unrestricted square is 153 candidates against the 10 that carry the proof.
fn is_bounds_shape(unit: &Unit, hi: u32, lo: u32) -> bool {
    hi == 0 || unit.scan.keys.bound_keys().contains(&lo)
}

/// Propose the candidates worth verifying.
pub(super) fn propose(units: &[Unit], round: &Round) -> Vec<Candidate> {
    let mut out = Vec::new();
    for (u, unit) in units.iter().enumerate() {
        let Some((entry, states)) = &round.states[u] else {
            continue;
        };
        let bound_keys = unit.scan.keys.bound_keys();
        if bound_keys.is_empty() {
            continue;
        }
        let wanted = consulted_pairs(unit);
        let kills = node_kills(&unit.scan);
        for (header, is_loop) in back_edge_targets(unit.scan.preds()).iter().enumerate() {
            if !is_loop {
                continue;
            }
            let Lifted::Facts(at_header) = in_state_of(unit, states, entry, header) else {
                continue;
            };
            let body = loop_body_range(unit, header);
            let mut seen = HashSet::new();
            // A lower bound is a loop invariant too, and one kind of index cannot
            // get it any other way: the base of a scaling transfer the loop
            // itself computes. `l = 2*i + 1` bounds `l` only once `i >= 0` is
            // known, and `i` takes its value from `l` — so the premise depends on
            // its own conclusion one iteration back, which no single pass can
            // settle and only a proposed-and-verified invariant can.
            //
            // Restricted to those bases rather than every consulted index,
            // because everywhere else the lower bound already has two sources
            // (a dominating guard, or `nonneg`'s definitional proof) and a
            // candidate that re-proves what is already known still costs a full
            // round of a fixpoint whose budget is the reason it terminates —
            // proposing them broadly pushed `dijkstra_heap` past the cap, which
            // discards *every* candidate including the ones that were working.
            for (node, p) in unit.scan.payloads().iter().enumerate() {
                if !body.contains(&node) {
                    continue;
                }
                let bases = p
                    .products
                    .iter()
                    .map(|&(_, base, _, _)| base)
                    .chain(p.quotients.iter().map(|&(_, base, _)| base));
                for base in bases {
                    if base != 0
                        && invalidated_in(&kills, &body, base)
                        && seen.insert((0, base))
                        && query_diff(&at_header, 0, base, MAX_HOPS) > 0
                    {
                        out.push(Candidate::Loop {
                            unit: u,
                            header,
                            hi: 0,
                            lo: base,
                        });
                    }
                }
            }
            for &(node, hi, lo) in &wanted {
                // Consulted **inside this loop**, lost at the header, and the
                // bound is a real length/size term. A pair consulted in a sibling
                // loop is nothing this header can help; one the header already
                // proves needs no guess.
                if body.contains(&node)
                    && hi != lo
                    && bound_keys.contains(&lo)
                    && invalidated_in(&kills, &body, lo)
                    && seen.insert((hi, lo))
                    && query_diff(&at_header, hi, lo, MAX_HOPS) > 0
                {
                    out.push(Candidate::Loop {
                        unit: u,
                        header,
                        hi,
                        lo,
                    });
                }
            }
        }
    }
    for (u, unit) in units.iter().enumerate() {
        let sites = call_sites_of(units, unit.fid, unit.param_count);
        if sites.is_empty() {
            continue;
        }
        let to_canonical: HashMap<u32, u32> = interface_basis(unit)
            .into_iter()
            .map(|(c, l)| (l, c))
            .collect();
        // Every ordered pair of interface terms. Deliberately not filtered by
        // what the body indexes with: a parameter is often consumed
        // *transitively* — `heap_pop(h, size)` reads `h.get(size - 1)`, so
        // `size` is never itself an index, yet `size <= h.size()` is exactly the
        // precondition it needs. The interface is small by construction (κ0 plus
        // each parameter's value and size), so the square is affordable where a
        // square over all keys would not be.
        for (&local_hi, &hi) in &to_canonical {
            for (&local_lo, &lo) in &to_canonical {
                // Already guaranteed everywhere ⟹ `interproc_fault` grants it
                // outright and no guess is needed.
                if hi != lo
                    && is_bounds_shape(unit, local_hi, local_lo)
                    && !sites.iter().all(|s| site_proves(units, round, s, hi, lo))
                {
                    out.push(Candidate::Entry { unit: u, hi, lo });
                }
            }
        }
    }
    // A precondition assumed at entry is worth nothing at a call site inside a
    // loop unless it is **loop-carried**: the loop's own calls forget the
    // container size each iteration, and the header merge then drops a relation
    // held only across the body. So each entry candidate is also proposed as an
    // invariant at every loop of its own function that invalidates its bound.
    //
    // Derived from the entry candidates rather than from every expressible
    // interface pair — carrying what is actually assumed, not everything that
    // could be stated. On `dijkstra_heap`'s `heap_push` that is 11 relations
    // across 2 headers instead of 30 pairs across 2 headers.
    let entries: Vec<Candidate> = out
        .iter()
        .copied()
        .filter(|c| matches!(c, Candidate::Entry { .. }))
        .collect();
    for c in entries {
        let Candidate::Entry { unit, hi, lo } = c else {
            continue;
        };
        let u = &units[unit];
        let (Some(local_hi), Some(local_lo)) = (local_key(u, hi), local_key(u, lo)) else {
            continue;
        };
        if local_hi == local_lo {
            continue;
        }
        let kills = node_kills(&u.scan);
        for (header, is_loop) in back_edge_targets(u.scan.preds()).iter().enumerate() {
            if !is_loop {
                continue;
            }
            let body = loop_body_range(u, header);
            if invalidated_in(&kills, &body, local_lo) {
                out.push(Candidate::Loop {
                    unit,
                    header,
                    hi: local_hi,
                    lo: local_lo,
                });
            }
        }
    }
    out
}
