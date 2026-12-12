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
use axle_hir_core::ids::FunctionId;

use axle_hir::program::{HirFunction, HirProgram};

use axle_sema_kernel::dataflow::lattice::Lifted;
use axle_sema_kernel::relational::{Dbc, DiffKey, MaxBound, StoreRows, TypeWindows};

use super::InvEdge;
use crate::hir_analyses::relational::container::grow::{node_grow_keys, GrowHelper};
use crate::hir_analyses::relational::dataflow::flow::{
    meet_states, node_kills, run_dataflow, NodeFacts, SolveEdges,
};
use crate::hir_analyses::relational::domain::field_classes::FieldClasses;
use crate::hir_analyses::relational::domain::terms::{KeyMap, Term};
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
/// places, which is the whole reason they are separated: `TermNotNamed` says
/// the body cannot speak about the edge at all, `NotCarried` says it spoke and
/// the exit did not carry it, and the caller adds the third
/// ([`Refusal::Unmodellable`](super::Refusal::Unmodellable)) when the solver
/// never ran.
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

/// The helper tables every body solve of the class-invariant tiers reads.
#[derive(Clone, Copy)]
pub(crate) struct SolveTables<'a> {
    /// The program the solved bodies belong to.
    pub(crate) program: &'a HirProgram,
    /// The capacity-setting helpers a grow call site resolves to.
    pub(crate) helpers: &'a HashMap<FunctionId, GrowHelper>,
    pub(crate) table: &'a MethodTable,
}

/// One body solved under a set of assumed edges, answering for its exits.
pub(crate) struct SolvedBody {
    scan: Cfg<'static>,
    out: Vec<NodeFacts>,
    exits: ExitStates,
}

impl SolvedBody {
    /// Solve `f` seeded with `assumed` at entry and after every barrier.
    /// `None` when the body is unmodellable or does not converge.
    pub(crate) fn of(f: &HirFunction, assumed: &[InvEdge], tables: SolveTables) -> Option<Self> {
        let (scan, out) = solve_body(f, assumed, assumed, tables)?;
        let exits = ExitStates::of(&scan, &out);
        Some(SolvedBody { scan, out, exits })
    }

    /// What every reachable exit says about `edge`.
    pub(crate) fn verdict(&mut self, edge: InvEdge) -> ExitVerdict {
        self.exits.verdict(&self.scan.keys, edge)
    }

    /// The field relations holding at every exit: none when no exit is reached.
    pub(crate) fn field_relations(&self) -> Vec<InvEdge> {
        exit_state(&self.scan, &self.out)
            .map(|exit| field_edges(&self.scan.keys, &exit, self.scan.windows()))
            .unwrap_or_default()
    }
}

/// The constructors of one class, each solved at most once.
///
/// A constructor assumes nothing at entry, so no round of the verification
/// changes what its exits prove: inference and every round read one solve.
pub(crate) struct ConstructorSolves<'a> {
    tables: SolveTables<'a>,
    solved: HashMap<FunctionId, Option<SolvedBody>>,
}

impl<'a> ConstructorSolves<'a> {
    pub(crate) fn new(tables: SolveTables<'a>) -> Self {
        ConstructorSolves {
            tables,
            solved: HashMap::new(),
        }
    }

    /// The solve of `constructor`, run on the first ask.
    pub(crate) fn of(&mut self, constructor: &HirFunction) -> Option<&mut SolvedBody> {
        let tables = self.tables;
        self.solved
            .entry(constructor.id)
            .or_insert_with(|| SolvedBody::of(constructor, &[], tables))
            .as_mut()
    }
}

/// The reachable exit states of one solved body, laid out once for every edge
/// asked of them.
struct ExitStates {
    exits: Vec<StoreRows>,
}

impl ExitStates {
    fn of(scan: &Cfg, out: &[NodeFacts]) -> Self {
        let exits = scan
            .exits()
            .iter()
            .filter_map(|&exit| match &out[exit] {
                Lifted::Facts(d) => Some(StoreRows::of(d, limits::REL_MAX_HOPS)),
                Lifted::Unreached => None,
            })
            .collect();
        ExitStates { exits }
    }

    /// What every reachable exit says about `edge`.
    fn verdict(&mut self, keys: &KeyMap, edge: InvEdge) -> ExitVerdict {
        let (hi, lo, c) = edge;
        let (Some(hk), Some(lk)) = (keys.get(hi), keys.get(lo)) else {
            return ExitVerdict::TermNotNamed;
        };
        let worst = self
            .exits
            .iter_mut()
            .map(|exit| exit.diff(hk, lk))
            .filter(|&proven| proven > c)
            .max();
        match worst {
            Some(proven) => ExitVerdict::NotCarried { proven },
            None => ExitVerdict::Held,
        }
    }
}

/// Run the field-term must-dataflow over a (cloned) function body, entry-seeded
/// with `entry_edges` and re-injecting `reinject_edges` after each barrier.
/// Returns the scan (for its keymap) + per-node out-states, or `None` when the
/// body is unmodellable / non-convergent.
fn solve_body(
    f: &HirFunction,
    entry_edges: &[InvEdge],
    reinject_edges: &[InvEdge],
    tables: SolveTables,
) -> Option<(Cfg<'static>, Vec<NodeFacts>)> {
    let mut body = f.body.clone();
    let mut scan = Cfg::new_build(None, f.receiver_param());
    scan.set_field_classes(FieldClasses::of(tables.program, f));
    scan.walk(&mut body);
    if scan.bailed() {
        return None;
    }
    // Intern the entry / reinject terms so their keys exist even if the body
    // never mentions the field.
    let entry = build_dbc(&mut scan.keys, entry_edges);
    let reinject = keyed(&mut scan.keys, reinject_edges);
    let grow_keys = node_grow_keys(&mut scan, tables.helpers, tables.table);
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
fn exit_state(scan: &Cfg, out: &[NodeFacts]) -> Option<Dbc> {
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
/// `mask == cap - 1` via the constructor argument `n` — is captured too.
///
/// Only finite bounds are kept, and only those the type `windows` do not
/// already imply: a relation that holds at every node whatever the body does is
/// no invariant of the class. Verification then gates each.
fn field_edges(keys: &KeyMap, d: &Dbc, windows: &TypeWindows<Term>) -> Vec<InvEdge> {
    let terms = keys.field_terms();
    let mut rows = StoreRows::of(d, limits::REL_MAX_HOPS);
    let mut edges = Vec::new();
    for &hi in &terms {
        for &lo in &terms {
            if hi == lo {
                continue;
            }
            let (Some(hk), Some(lk)) = (keys.get(hi), keys.get(lo)) else {
                continue;
            };
            let c = rows.diff(hk, lk);
            if c != axle_interval::POS_INF && !windows.implies(hi, lo, c) {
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
/// Build a `Dbc` from term-edges, interning terms into `keys`. Two edges over
/// the same [`DiffKey`] (a tight bound and its widened `<=` twin) keep the
/// tighter.
fn build_dbc(keys: &mut KeyMap, edges: &[InvEdge]) -> Dbc {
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
fn keyed(keys: &mut KeyMap, edges: &[InvEdge]) -> Vec<(DiffKey, MaxBound)> {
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

#[cfg(test)]
#[path = "invariant_solve_tests.rs"]
mod tests;
