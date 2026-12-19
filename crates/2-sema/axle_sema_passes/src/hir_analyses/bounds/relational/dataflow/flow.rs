//! The forward *must*-dataflow engine of the relational pass — the per-function
//! CFG solve ([`run_dataflow`]), its per-node transfer policy, the intersection
//! meet ([`meet_states`]) and the loop-header widening, and the entry-seeded
//! [`solve_unit`] shared by the elision
//! ([`read_solved::solve`](crate::hir_analyses::relational::dataflow::read_solved::solve))
//! and the interprocedural call-site harvest
//! ([`crate::hir_analyses::relational::fault::interproc_fault`]).
//!
//! This module owns *how* the fixpoint runs; the parent owns *what* is proven
//! and stamped. Kernel primitives (`close_over` / `forget_keys` / `tighten` /
//! `shifted_edges` / the widened forward walk) do the graph algebra; the transfer
//! here only sequences them — the sema *policy* over the language-agnostic
//! mechanism (CONV-001).

use std::collections::{HashMap, HashSet};

use axle_common::limits;

use axle_sema_kernel::dataflow::lattice::Lifted;
use axle_sema_kernel::dataflow::{
    back_edge_targets, forward_dataflow_widened, meet_all, WidenedSolve,
};
use axle_sema_kernel::relational::{
    eliminate_key, forget_keys, lower_edges, meet_pinned, shifted_edges, shifted_wrapping_edges,
    tighten_all, widen_pinned, Dbc, DiffKey, KeyClosure, MaxBound, SENTINEL_KEY,
};

use super::merge::MergePins;
use crate::hir_analyses::relational::container::grow;
use crate::hir_analyses::relational::graph::cfg::Cfg;
use crate::hir_analyses::relational::graph::cfg_types::CsEffect;
use crate::hir_analyses::relational::interproc::whole_program::Assumed;
use crate::hir_analyses::relational::invariant;
use crate::hir_analyses::relational::invariant::consume;
use crate::hir_analyses::relational::methods::MethodTable;
use crate::hir_analyses::relational::trace;

/// The must-analysis state at a node: not yet reached on any path (⊥, the
/// identity for the intersection merge), or the difference edges proven to hold
/// there.
///
/// The kernel's reachability lift over the difference-bound domain — so the
/// merge, the order and the widening are the lattice's, not this pass's. The
/// distinction it encodes is load-bearing: an unreached node is *not* a node
/// reached with contradictory facts, and only the former may be the identity of
/// the merge.
pub(crate) type NodeFacts = Lifted<Dbc>;

/// Per-node kill-key sets: the keys a node's writes drop, plus **every** field
/// term when the node contains a call / closure / concurrency barrier that
/// could mutate `self` behind the analysis, plus **every** `ContainerSize` term
/// at a call node (conservative — over-killing only keeps a check).
pub(crate) fn node_kills(scan: &Cfg) -> Vec<Vec<u32>> {
    let keys = &scan.keys;
    let field_keys = keys.field_keys();
    let cs_keys = keys.container_size_keys();
    scan.payloads()
        .iter()
        .map(|p| {
            let mut ks: Vec<u32> = p.writes.iter().flat_map(|&w| scan.kill_keys(w)).collect();
            if p.is_field_barrier {
                ks.extend(field_keys.iter().copied());
            }
            // Any call forgets every `ContainerSize` term (a container may be
            // mutated through an alias); the node's recorded `size_effects`
            // re-assert the refined per-arg ones in the transfer.
            if p.container_size_barrier {
                ks.extend(cs_keys.iter().copied());
            }
            ks.sort_unstable();
            ks.dedup();
            ks
        })
        .collect()
}

/// The intersection meet of predecessor out-states — the kernel lattice's join
/// over the reachability lift, folded across the predecessors. `Unreached` is
/// its identity, so a branch whose other arm is unreachable contributes nothing.
pub(crate) fn meet_states(outs: &[NodeFacts]) -> NodeFacts {
    meet_all(outs)
}

/// The merge at a node, with each incoming state paired with the predecessor it
/// arrived from, and the co-inductive assumption applied to the **back edges
/// only**.
///
/// That asymmetry is the whole proof technique. A loop invariant is assumed to
/// hold when control comes *round the loop*, while the entry path stays an
/// independent reading — so the header's in-state proves the invariant exactly
/// when the entry path establishes it (the base case) and the body preserves it
/// (the inductive step, checked separately at the back edge). Assume it on both
/// edges instead and the base case restates itself, proving nothing.
pub(crate) fn meet_at(
    node: usize,
    incoming: &[(usize, &NodeFacts)],
    assume_back: &[(DiffKey, MaxBound)],
    idx_keys: &[u32],
    bound_keys: &[u32],
) -> NodeFacts {
    // `pred >= node` is the back edge in a structurally forward-numbered CFG —
    // the same test the widening points are derived from. Only a back edge
    // carrying an assumption needs a state of its own.
    let assumed: Vec<Option<NodeFacts>> = incoming
        .iter()
        .map(|&(pred, st)| match st {
            Lifted::Facts(d) if pred >= node && !assume_back.is_empty() => {
                let mut d = d.clone();
                tighten_all(&mut d, assume_back);
                Some(Lifted::Facts(d))
            }
            _ => None,
        })
        .collect();
    let states: Vec<&NodeFacts> = incoming
        .iter()
        .zip(&assumed)
        .map(|(&(_, st), own)| own.as_ref().unwrap_or(st))
        .collect();
    meet_states_closing(&states, idx_keys, bound_keys)
}

/// The meet at a **real merge** (≥ 2 reached predecessors — a loop header or an
/// if-join), pinning the index↔bound subgraph before the join. An `idx − bound`
/// relation held only *transitively* (via κ0, a counter chain, or the container
/// bridge) is not a stored edge, so the sparse per-edge join drops it; querying
/// each `idx − bound` pair transitively and storing it as an explicit edge
/// first materialises it so it survives the merge — the loop-carried `idx <
/// len` / `size ≤ recv.size()` invariant the sift loop and the `if set else
/// add` join need. `bound` ranges over every length flavour (`Len` / `FieldLen`
/// / `ContainerSize` …), so a plain-array counter and a container size are
/// recovered alike.
///
/// Confined to `outs.len() > 1` and to the narrow `idx × bound` product, so a
/// single-predecessor node and a bound-free function pay nothing (it degrades
/// to [`meet_states`]).
pub(crate) fn meet_states_closing(
    outs: &[&NodeFacts],
    idx_keys: &[u32],
    bound_keys: &[u32],
) -> NodeFacts {
    // The pin-then-meet mechanism is the kernel's ([`meet_pinned`]); which rectangle
    // is worth materialising is this pass's. The kernel relaxes once per `bound` key
    // and reads every index off that row, cheaper than a per-pair query loop.
    meet_pinned(outs, idx_keys, bound_keys, limits::REL_MAX_HOPS)
}

/// The edge lists one [`run_dataflow`] injects besides the CFG's own — all
/// empty by default.
#[derive(Clone, Copy, Default)]
pub(crate) struct SolveEdges<'a> {
    /// Re-added at every barrier node after its field kills — the
    /// assume-guarantee step (a `mut self` call is *assumed* to preserve the
    /// invariant). Empty for elision, so a barrier there simply drops the fields.
    pub(crate) reinject: &'a [(DiffKey, MaxBound)],
    /// The proven-non-negative locals, injected at every node.
    pub(crate) nonneg: &'a [(DiffKey, MaxBound)],
    /// Per CFG node, edges **assumed on the back edges into that node**. A loop
    /// header's assumption is a guess the caller separately verifies the body
    /// re-establishes; assuming an unverified one is an unproven bound, so only
    /// [`crate::hir_analyses::relational::interproc::whole_program`] may fill this.
    /// Applying it to the back edges alone leaves the loop's entry path an
    /// independent reading, which is what keeps the base case from restating
    /// itself.
    pub(crate) assume_at: &'a [Vec<(DiffKey, MaxBound)>],
    /// Per CFG node, edges a **callee summary** establishes at a call node,
    /// re-asserted after the call's kills exactly as the size-effects are.
    pub(crate) summary_at: &'a [Vec<(DiffKey, MaxBound)>],
}

/// The edges that hold at every node of one solve, whatever the node does: each
/// is a truth of a term's type, re-asserted after every transfer because a kill
/// of the term would otherwise drop it.
///
/// | Edge | Why it holds everywhere |
/// |---|---|
/// | `κ0 − ContainerSize ≤ 0` | a container's logical size is never negative |
/// | `κ0 − Len ≤ 0` | an array's element count is never negative |
/// | `lo ≤ term ≤ hi` | the term's machine window ([`TypeWindows`](axle_sema_kernel::relational::TypeWindows)): its integer type, a length's header, a size accessor's return width |
///
/// The size floor lets `size == 0` at a fresh `new C()` compose with a proven
/// `recv.size() ≥ k`. The length floor lets a counter that starts at zero agree
/// with an array's length on the loop entry path, so the relation survives the
/// header merge. The windows are what bound an index by a *constant*, without
/// which no product escapes overflow, and what let a self-step `x = x + c` prove
/// it cannot wrap, so the shift keeps the floor of `x`.
struct StandingFacts {
    edges: Vec<(DiffKey, MaxBound)>,
}

impl StandingFacts {
    fn of(scan: &Cfg) -> Self {
        let size_floors = scan
            .keys
            .container_size_keys()
            .into_iter()
            .map(at_least_zero);
        let length_floors = scan.keys.array_length_keys().into_iter().map(at_least_zero);
        let windows = scan.windows().edges(scan.keys.table());
        StandingFacts {
            edges: size_floors.chain(length_floors).chain(windows).collect(),
        }
    }
}

/// `key ≥ 0`, as the edge `κ0 − key ≤ 0`.
fn at_least_zero(key: u32) -> (DiffKey, MaxBound) {
    (DiffKey::new(SENTINEL_KEY, key), MaxBound { limit: 0 })
}

/// The per-node transfer of one solve: the analysis policy, sequencing the
/// kernel's graph algebra.
///
/// # The order, and why
///
/// 1. **Read what the node re-asserts**, off the state as it arrives: the
///    post-grow capacity, a shifted counter's bounds, and what a call keeps of a
///    `ContainerSize`. The kills of step 2 would drop them.
/// 2. **Project, then kill.** Each rebound key is eliminated *before* its kill:
///    a bound held only through its old value (`parent ≤ i ≤ len`) becomes a
///    direct edge (`parent ≤ len`), where a plain forget would sever the chain.
/// 3. **Assume.** A barrier node gets the class invariant back (a `mut self`
///    call is assumed to preserve it), then the node's own guard. A guard that
///    contradicts the state describes no execution, so the node is unreached:
///    carried as facts, its too-tight bounds would reach the next merge.
/// 4. **Standing facts, then the field closure.** The floors come first so a
///    `size ≤ κ0 ≤ cs` chain is pinned as the explicit `size − cs` edge that
///    survives the next merge. The proven non-negative locals follow: they hold
///    at every node, whatever a counter's own increment killed.
/// 5. **Derived bounds**, each only where the state now proves its premise: a
///    masked index, a quotient, a product, a selection, a clamp.
/// 6. **Re-assert** what step 1 read, and what a callee summary guarantees at
///    its exits, instantiated onto the actuals.
struct Transfer<'a> {
    scan: &'a Cfg<'a>,
    kills: &'a [Vec<u32>],
    grow_keys: &'a [Vec<grow::GrowFact>],
    all_keys: Vec<u32>,
    edges: SolveEdges<'a>,
    standing: StandingFacts,
    /// Closes the field terms (plus κ0, for `cap >= 1`-style bounds), so a
    /// field-to-field relation held only transitively survives the sparse
    /// merge. Over no key for a function that names no field.
    field_closure: KeyClosure<'a>,
}

impl Transfer<'_> {
    fn apply(&self, node: usize, incoming: NodeFacts) -> NodeFacts {
        let Lifted::Facts(mut d) = incoming else {
            return Lifted::Unreached;
        };
        let payload = &self.scan.payloads()[node];
        let reasserted = self.edges_the_node_reasserts(node, &d);

        for &rebound in &payload.projects {
            eliminate_key(&mut d, rebound);
        }
        forget_keys(&mut d, &self.kills[node]);

        if payload.is_field_barrier {
            tighten_all(&mut d, self.edges.reinject);
        }
        tighten_all(&mut d, &payload.assume);
        if !payload.assume.is_empty() && d.is_unsatisfiable(limits::REL_MAX_HOPS) {
            return Lifted::Unreached;
        }

        tighten_all(&mut d, &self.standing.edges);
        self.field_closure.close(&mut d);
        tighten_all(&mut d, self.edges.nonneg);

        consume::close_masks(&mut d, &payload.masks);
        consume::close_quotients(&mut d, &payload.quotients);
        consume::close_products(&mut d, &payload.products);
        consume::close_selections(&mut d, &payload.selections);
        consume::close_clamps(&mut d, &payload.clamps);

        tighten_all(&mut d, &reasserted);
        if let Some(summary) = self.edges.summary_at.get(node) {
            tighten_all(&mut d, summary);
        }
        Lifted::Facts(d)
    }

    /// Step 1: the edges `node` re-asserts after its kills, read off `d`.
    ///
    /// An append shifts a size term by `+k`. A call that does not shrink the
    /// container keeps only its lower edges: `x ≤ size` survives, since `size`
    /// only grew.
    fn edges_the_node_reasserts(&self, node: usize, d: &Dbc) -> Vec<(DiffKey, MaxBound)> {
        let payload = &self.scan.payloads()[node];
        let mut edges = match self.grow_keys[node].is_empty() {
            true => Vec::new(),
            false => grow::grow_edges(d, &self.grow_keys[node], &self.all_keys),
        };
        for shift in &payload.shifts {
            edges.extend(shifted_wrapping_edges(
                d,
                shift.key,
                shift.step,
                shift.kind,
                limits::REL_MAX_HOPS,
            ));
        }
        for &(size, effect) in &payload.size_effects {
            edges.extend(match effect {
                CsEffect::Shift(by) => shifted_edges(d, size, by),
                CsEffect::KeepLo => lower_edges(d, size),
            });
        }
        edges
    }
}

/// The forward must-dataflow to convergence, entry-seeded with `entry` (empty
/// for elision; a class's candidate invariant for verification). Returns the
/// per-node out-states, or `None` on non-convergence (nothing is trusted).
///
/// The kernel's [`forward_dataflow_widened`] owns the forward walk, the round
/// iteration and the convergence flag; this supplies the transfer, the merge
/// and the widening.
///
/// **Merge.** The `idx − bound` relations are pinned at every real merge, a
/// loop header and an if-join alike: both hold `idx < len` only transitively
/// (see [`meet_states_closing`]).
///
/// **Widening.** The first `REL_WIDEN_DELAY_BASE` rounds are the plain join
/// fixpoint, so a precise loop settles untouched. Past them a still-loosening
/// bound widens to ⊤ at the headers: loosening only, so the must-analysis stays
/// sound. The delay is a constant, because convergence tracks loop nesting and
/// not function length.
pub(crate) fn run_dataflow(
    scan: &Cfg,
    entry: &Dbc,
    kills: &[Vec<u32>],
    grow_keys: &[Vec<grow::GrowFact>],
    edges: SolveEdges,
) -> Option<Vec<NodeFacts>> {
    let preds = scan.preds();
    let mut field_keys = scan.keys.field_keys();
    if !field_keys.is_empty() {
        field_keys.push(0);
    }
    let transfer = Transfer {
        scan,
        kills,
        grow_keys,
        all_keys: scan.keys.all_keys(),
        edges,
        standing: StandingFacts::of(scan),
        field_closure: KeyClosure::over(&field_keys, limits::REL_MAX_HOPS),
    };
    let pins = MergePins::of(scan);
    let assumed_at = |node: usize| edges.assume_at.get(node).map(Vec::as_slice).unwrap_or(&[]);
    let widen_delay = limits::REL_WIDEN_DELAY_BASE;
    let widen_at = back_edge_targets(preds);
    let fp = forward_dataflow_widened(WidenedSolve {
        preds,
        entry: Lifted::Facts(entry.clone()),
        init: Lifted::Unreached,
        widen_at: &widen_at,
        widen_delay,
        meet: |node: usize, incoming: &[(usize, &NodeFacts)]| {
            meet_at(node, incoming, assumed_at(node), &pins.index, &pins.bound)
        },
        widen: |node: usize, prev: &NodeFacts, cand: &NodeFacts| {
            widen_states(prev, cand, assumed_at(node))
        },
        transfer: |node: usize, incoming: NodeFacts| transfer.apply(node, incoming),
        max_iters: widen_delay + limits::REL_MAX_SOLVE_ROUNDS,
    });
    trace::solve_shape(
        preds.len(),
        transfer.all_keys.len(),
        fp.iterations,
        trace::SolveOutcome::of(fp.converged),
    );
    fp.trusted()
}

/// The widening of two must-states at a loop header — the kernel lattice's own:
/// first reach takes the new value, otherwise the difference-bound environments
/// widen key-wise (a loosening bound jumps to ⊤), which is the termination
/// operator bounding the ascending chain a counter shift would climb forever.
///
/// The node's **assumed** edges are then re-asserted, because widening would
/// otherwise throw them away and never give them back. A key-wise widen compares
/// against the previous round and drops anything absent there — and a
/// co-inductive assumption is by construction absent from the round before it was
/// injected, so the very fact the header exists to carry is the first casualty.
///
/// Sound: an assumed edge is a candidate the whole-program fixpoint separately
/// discharges (base case *and* inductive step) under the same set that put it
/// here; if that discharge fails the candidate is dropped and this never runs for
/// it. Terminating: the re-asserted bound is the constant the candidate states,
/// so it cannot drift — every other key still widens normally.
fn widen_states(prev: &NodeFacts, cand: &NodeFacts, assumed: &[(DiffKey, MaxBound)]) -> NodeFacts {
    widen_pinned(prev, cand, assumed)
}

/// The inputs one per-function solve needs. Grouped because the whole-program
/// fixpoint re-runs it every round with only `assumed` changing, and a
/// six-positional call would invite transposing the edge lists.
pub(crate) struct SolveInputs<'a, 'b> {
    pub(crate) scan: &'a mut Cfg<'b>,
    pub(crate) nonneg: &'a HashSet<axle_hir_core::ids::LocalId>,
    pub(crate) inv: &'a [invariant::InvEdge],
    pub(crate) helpers: &'a HashMap<axle_hir_core::ids::FunctionId, grow::GrowHelper>,
    pub(crate) table: &'a MethodTable,
    pub(crate) assumed: &'a Assumed,
}

/// Solve one function to convergence under `assumed`, returning its entry seed
/// and per-node out-states (the `//!` names the two consumers). `None` on
/// non-convergence — nothing is trusted.
pub(crate) fn solve_unit(i: SolveInputs) -> Option<(Dbc, Vec<NodeFacts>)> {
    let SolveInputs {
        scan,
        nonneg,
        inv,
        helpers,
        table,
        assumed,
    } = i;
    let inv_edges = consume::invariant_edges(&mut scan.keys, inv);
    let grow_keys = grow::node_grow_keys(scan, helpers, table);
    let nonneg_edges = consume::nonneg_edges(&scan.keys, nonneg);
    // Seed the entry with the class invariant, the nonneg witnesses, and any
    // verified interprocedural precondition. Tighten, not overwrite: two seeds
    // for the same `DiffKey` (the tight `mask <= cap - 1` and the widened
    // `mask <= cap`) must keep the tighter whatever order they arrive in.
    let mut entry = Dbc::new();
    tighten_all(&mut entry, &inv_edges);
    tighten_all(&mut entry, &nonneg_edges);
    tighten_all(&mut entry, &assumed.entry);
    let kills = node_kills(scan);
    let edges = SolveEdges {
        reinject: &inv_edges,
        nonneg: &nonneg_edges,
        assume_at: &assumed.headers,
        summary_at: &assumed.summaries,
    };
    let out = run_dataflow(scan, &entry, &kills, &grow_keys, edges)?;
    Some((entry, out))
}
