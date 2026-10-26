//! The dataflow plumbing the class-invariant tiers share: solving one method's
//! body under a set of assumed edges, reading the relations that hold at its
//! exits, and translating between the analysis's edge form and the kernel's
//! difference-bound constraints.
//!
//! Split from [`invariant`](super::invariant) so the orchestration there — which classes are
//! derived, which inherit, which gates withdraw an edge — reads as policy, and
//! the mechanism it stands on reads separately.

use std::collections::HashMap;

use axle_common::limits;
use axle_hir::HirFunction;

use axle_sema_kernel::dataflow::lattice::Lifted;
use axle_sema_kernel::interval;
use axle_sema_kernel::relational::{query_diff, Dbc, DiffKey, MaxBound};

use super::InvEdge;
use crate::hir_analyses::relational::container::grow::{node_grow_keys, GrowHelper};
use crate::hir_analyses::relational::dataflow::flow::{
    meet_states, node_kills, run_dataflow, NodeFacts, SolveEdges,
};
use crate::hir_analyses::relational::domain::terms::KeyMap;
use crate::hir_analyses::relational::graph::cfg::Cfg;
use crate::hir_analyses::relational::methods::MethodTable;

/// The widest strict slack (`hi − lo ≤ c`, `c < 0`) a constructor may prove and
/// still earn a widened `hi ≤ lo` twin (see [`field_edges`]): a gap at or past
/// this magnitude is a saturated bound, not a relation a later grow step
/// consumes, so no twin is materialised for it.
const WIDENABLE_STRICT_SLACK_MAX: i128 = 1 << 40;

/// Why a body did not re-establish a candidate — the answer, not the fact that
/// there was none.
///
/// The three are three different problems and send a reader to three different
/// places, which is the whole reason they are separated: `TermNotNamed` says the
/// body cannot speak about the edge at all, `NotCarried` says it spoke and the
/// exit did not carry it, and the caller adds the third
/// ([`Refusal::Unmodellable`]) when the solver never ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExitVerdict {
    /// Every reachable exit carries the edge.
    Held,
    /// This body interns neither term, so it states nothing about the edge —
    /// distinct from stating something weaker.
    TermNotNamed,
    /// The solver ran and the exit state does not carry the edge, with the
    /// tightest bound it *did* prove at the worst exit. That number is the
    /// datum: `c + 1` is one missing unit, `i128::MAX` is no relation at all.
    NotCarried { proven: i128 },
}

/// What every reachable exit of the solved body says about `edge`.
pub(crate) fn edge_at_exits(scan: &Cfg, out: &[NodeFacts], edge: InvEdge) -> ExitVerdict {
    let (hi, lo, c) = edge;
    let (Some(hk), Some(lk)) = (scan.keys.get(hi), scan.keys.get(lo)) else {
        return ExitVerdict::TermNotNamed;
    };
    let mut worst: Option<i128> = None;
    for &e in scan.exits() {
        if let Lifted::Facts(d) = &out[e] {
            let proven = query_diff(d, hk, lk, limits::REL_MAX_HOPS);
            if proven > c && worst.is_none_or(|w| proven > w) {
                worst = Some(proven);
            }
        }
    }
    match worst {
        Some(proven) => ExitVerdict::NotCarried { proven },
        None => ExitVerdict::Held,
    }
}

/// Run the field-term must-dataflow over a (cloned) function body, entry-seeded
/// with `entry_edges` and re-injecting `reinject_edges` after each barrier.
/// Returns the scan (for its keymap) + per-node out-states, or `None` when the
/// body is unmodellable / non-convergent.
pub(crate) fn solve_body(
    f: &HirFunction,
    entry_edges: &[InvEdge],
    reinject_edges: &[InvEdge],
    helpers: &HashMap<axle_hir::FunctionId, GrowHelper>,
    table: &MethodTable,
) -> Option<(Cfg<'static>, Vec<NodeFacts>)> {
    let mut body = f.body.clone();
    let mut scan = Cfg::new_build(None, f.receiver_param());
    scan.walk(&mut body);
    if scan.bailed() {
        return None;
    }
    // Intern the entry / reinject terms so their keys exist even if the body
    // never mentions the field.
    let entry = build_dbc(&mut scan.keys, entry_edges);
    let reinject = keyed(&mut scan.keys, reinject_edges);
    let grow_keys = node_grow_keys(&mut scan, helpers, table);
    let kills = node_kills(&scan);
    let edges = SolveEdges {
        reinject: &reinject,
        ..SolveEdges::default()
    };
    let out = run_dataflow(&scan, &entry, &kills, &grow_keys, edges)?;
    Some((scan, out))
}
/// The state holding at every constructor / method exit — the meet of the exit
/// nodes' out-states. `None` when there are no reachable exits.
pub(crate) fn exit_state(scan: &Cfg, out: &[NodeFacts]) -> Option<Dbc> {
    let states: Vec<NodeFacts> = scan.exits().iter().map(|&e| out[e].clone()).collect();
    if states.is_empty() {
        return None;
    }
    match meet_states(&states) {
        Lifted::Facts(d) => Some(d),
        Lifted::Unreached => None,
    }
}
/// The candidate class invariant: for every ordered pair of field terms, the
/// tightest bound the constructor's exit state proves between them. Queried
/// (not read off stored edges) so a *transitive* field-to-field relation —
/// `mask == cap - 1` via the constructor argument `n` — is captured too. Only
/// finite bounds are kept; verification then gates each.
pub(crate) fn field_edges(keys: &KeyMap, d: &Dbc) -> Vec<InvEdge> {
    let terms = keys.field_terms();
    let mut edges = Vec::new();
    for &hi in &terms {
        for &lo in &terms {
            if hi == lo {
                continue;
            }
            let (Some(hk), Some(lk)) = (keys.get(hi), keys.get(lo)) else {
                continue;
            };
            let c = query_diff(d, hk, lk, limits::REL_MAX_HOPS);
            if c != interval::POS_INF {
                edges.push((hi, lo, c));
                // Widening candidate `hi <= lo` (c = 0): the *tight* `hi <= lo + c`
                // (c < 0) is a strict slack the constructor proves between two fields
                // (`len` below `cap` by the initial capacity) that a later grow step
                // consumes — `add` leaves only the loose `len <= cap`, which is the
                // bound the class invariant holds across the grow. The loosest `<=`
                // survives verification; magnitude-guarded so a saturated bound adds nothing.
                if (-WIDENABLE_STRICT_SLACK_MAX..0).contains(&c) {
                    edges.push((hi, lo, 0));
                }
            }
        }
    }
    edges
}
/// Build a `Dbc` from term-edges, interning terms into `keys`. Two edges over the
/// same `DiffKey` (a tight bound and its widened `<=` twin) keep the tighter.
pub(crate) fn build_dbc(keys: &mut KeyMap, edges: &[InvEdge]) -> Dbc {
    let mut d = Dbc::new();
    for &(hi, lo, c) in edges {
        if let (Some(a), Some(b)) = (keys.intern(hi), keys.intern(lo)) {
            let dk = DiffKey::new(a, b);
            let cur = d.get(&dk).limit;
            d.set(dk, MaxBound { limit: cur.min(c) });
        }
    }
    d
}
/// Resolve term-edges to keyed edges, interning terms into `keys`.
pub(crate) fn keyed(keys: &mut KeyMap, edges: &[InvEdge]) -> Vec<(DiffKey, MaxBound)> {
    edges
        .iter()
        .filter_map(|&(hi, lo, c)| {
            Some((
                DiffKey::new(keys.intern(hi)?, keys.intern(lo)?),
                MaxBound { limit: c },
            ))
        })
        .collect()
}
