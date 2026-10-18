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
    back_edge_targets, forward_dataflow_widened, in_state as kernel_in_state, meet_all,
};
use axle_sema_kernel::relational::{
    close_over, eliminate_key, forget_keys, lower_edges, meet_pinned, shifted_edges,
    shifted_wrapping_edges, tighten, tighten_all, widen_pinned, Dbc, DiffKey, MaxBound,
};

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
            let mut ks: Vec<u32> = p.writes.iter().flat_map(|&w| keys.kill_keys(w)).collect();
            if p.is_field_barrier {
                ks.extend(field_keys.iter().copied());
            }
            // Any call forgets every `ContainerSize` term (a container may be
            // mutated through an alias); the node's recorded `size_effects`
            // re-assert the refined per-arg ones in the transfer.
            if p.cs_barrier {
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
/// each `idx − bound` pair transitively and storing it as an explicit edge first
/// materialises it so it survives the merge — the loop-carried `idx < len` / `size
/// ≤ recv.size()` invariant the sift loop and the `if set else add` join need.
/// `bound` ranges over every length flavour (`Len` / `FieldLen` / `ContainerSize`
/// …), so a plain-array counter and a container size are recovered alike. Confined
/// to `outs.len() > 1` and to the narrow `idx × bound` product, so a
/// single-predecessor node and a bound-free function pay nothing (it degrades to
/// [`meet_states`]).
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

/// The forward must-dataflow to convergence, entry-seeded with `entry` (empty
/// for elision; a class's candidate invariant for verification). Returns the
/// per-node out-states, or `None` on non-convergence (nothing is trusted).
pub(crate) fn run_dataflow(
    scan: &Cfg,
    entry: &Dbc,
    kills: &[Vec<u32>],
    grow_keys: &[Vec<grow::GrowFact>],
    edges: SolveEdges,
) -> Option<Vec<NodeFacts>> {
    let SolveEdges {
        reinject,
        nonneg,
        assume_at,
        summary_at,
    } = edges;
    let preds = scan.preds();
    let n = preds.len();
    let payloads = scan.payloads();
    let all_keys = scan.keys.all_keys();
    // The field terms (plus κ0) whose subgraph closes after each transfer, so a
    // field-to-field relation held only *transitively* (via a constructor argument a
    // later rebind drops) survives the sparse merge. Empty for a no-self-field function.
    let mut field_keys = scan.keys.field_keys();
    if !field_keys.is_empty() {
        field_keys.push(0); // κ0, for `cap >= 1`-style bounds
    }
    // A container's logical size is non-negative: the floor `κ0 − ContainerSize(recv) ≤ 0`,
    // re-injected at every node so a `size == 0` at a fresh `new C()` and a proven
    // `recv.size() ≥ k` compose `size ≤ recv.size()` at the query.
    let cs_keys = scan.keys.container_size_keys();
    let caps = scan.cs_caps();
    let cs_floor: Vec<(DiffKey, MaxBound)> = cs_keys
        .iter()
        .map(|&csk| (DiffKey { hi: 0, lo: csk }, MaxBound(0)))
        // The matching **ceiling**: a container reports its size through an accessor of
        // a fixed width, so the size cannot exceed that width's greatest value. Injected
        // with the floor — a type-level truth holding at every node — and it is what
        // gives an index a bound by a *constant*, without which no product escapes overflow.
        .chain(
            cs_keys
                .iter()
                .filter_map(|&csk| Some((DiffKey { hi: csk, lo: 0 }, MaxBound(*caps.get(&csk)?)))),
        )
        .collect();
    // An array's element count is never negative. Re-injected at every node like
    // the size floor, it lets a counter that starts at zero and is bounded by an
    // array's length after each checked access agree with that length on the loop
    // entry path too, so the relation survives the header merge.
    let len_floor: Vec<(DiffKey, MaxBound)> = scan
        .keys
        .array_length_keys()
        .into_iter()
        .map(|k| (DiffKey { hi: 0, lo: k }, MaxBound(0)))
        .collect();
    // The length / size upper-bound terms an index is proven `< bound` against, and
    // the counter-carried index bindings pinned opposite them at each merge (see
    // [`meet_states_closing`]). Covers every length flavour, not just container sizes,
    // so a plain-array sift counter recovers too. Empty for a bound-free function.
    let bound_keys = scan.keys.bound_keys();
    let idx_keys: Vec<u32> = if bound_keys.is_empty() {
        Vec::new()
    } else {
        scan.index_keys()
    };
    // The per-node transfer — the analysis policy. The kernel
    // [`forward_dataflow_widened`] owns the forward walk, the branch meet
    // ([`meet_states`]), the round iteration, and the convergence flag; a
    // must-analysis trusts the result only when it converged.
    let transfer = |node: usize, incoming: NodeFacts| -> NodeFacts {
        let Lifted::Facts(mut d) = incoming else {
            return Lifted::Unreached;
        };
        // Grow / shift transfers read the PRE-kill state; their edges are
        // re-asserted after the kill.
        let grown = if grow_keys[node].is_empty() {
            Vec::new()
        } else {
            grow::grow_edges(&d, &grow_keys[node], &all_keys)
        };
        let shifted: Vec<(DiffKey, MaxBound)> = payloads[node]
            .shifts
            .iter()
            .flat_map(|s| shifted_wrapping_edges(&d, s.key, s.step, s.kind, limits::REL_MAX_HOPS))
            .collect();
        // The refined `ContainerSize` edges a call re-asserts after the wholesale
        // forget: an append shifts the size term by `+k`; a non-shrinking call
        // keeps only its lower edges (`x ≤ size` survives — `size` only grew).
        let cs_reassert: Vec<(DiffKey, MaxBound)> = payloads[node]
            .size_effects
            .iter()
            .flat_map(|&(cs_key, eff)| match eff {
                CsEffect::Shift(k) => shifted_edges(&d, cs_key, k),
                CsEffect::KeepLo => lower_edges(&d, cs_key),
            })
            .collect();
        // Eliminate (project out) each rebound key *before* its kill, composing a
        // bound held only transitively through its old value (`parent ≤ i ≤ len`)
        // into a direct edge (`parent ≤ len`). Plain `forget` would sever the
        // chain; elimination is exact for one variable and only adds true edges.
        for &pk in &payloads[node].projects {
            eliminate_key(&mut d, pk);
        }
        forget_keys(&mut d, &kills[node]);
        if payloads[node].is_field_barrier {
            tighten_all(&mut d, reinject);
        }
        tighten_all(&mut d, &payloads[node].assume);
        // A guard contradicting the state describes no execution: carrying it as
        // facts would let the contradiction's too-tight bounds reach the next merge.
        if !payloads[node].assume.is_empty() && d.is_unsatisfiable(limits::REL_MAX_HOPS) {
            return Lifted::Unreached;
        }
        // The container-size floor `cs ≥ 0`, injected before the close-over so a
        // `size ≤ κ0 ≤ cs` chain is pinned as the explicit `size − cs` edge that
        // survives the next merge.
        tighten_all(&mut d, &cs_floor);
        tighten_all(&mut d, &len_floor);
        close_over(&mut d, &field_keys, limits::REL_MAX_HOPS);
        // Proven-nonneg locals hold at every node (robust to a counter's own
        // increment kill); inject them so a capacity guard composes to `cap ≥ 1`.
        tighten_all(&mut d, nonneg);
        // Bound a masked index `slot = X & self.field` — only where the state
        // now proves the field non-negative.
        consume::close_masks(&mut d, &payloads[node].masks);
        // Bound a quotient `target = (base + off) / k` into `[0, base + off]` —
        // only where the state now proves the dividend non-negative (a guard
        // `i >= 1` for `parent = (i - 1) / 2`).
        consume::close_quotients(&mut d, &payloads[node].quotients);
        // Bound a product `target = base * k + c` from below (`target >= base + c
        // >= 0`) — only where the state now proves the base non-negative *and*
        // small enough that the product cannot wrap (the sift-child `l = 2*i+1`).
        consume::close_products(&mut d, &payloads[node].products);
        consume::close_selections(&mut d, &payloads[node].selections);
        // Re-assert post-grow capacity (`t < cap'`), shifted counter bounds
        // (`x + c` in place of `x`), and the refined `ContainerSize` edges.
        for &(dk, mb) in grown.iter().chain(&shifted).chain(&cs_reassert) {
            tighten(&mut d, dk, mb.0);
        }
        // What the callee guarantees at its exits, instantiated onto the actuals
        // — after the kills, like every other post-call re-assertion.
        if let Some(edges) = summary_at.get(node) {
            tighten_all(&mut d, edges);
        }
        Lifted::Facts(d)
    };
    // Delayed widening: the first `REL_WIDEN_DELAY_BASE` rounds are the plain join
    // fixpoint, so a precise loop settles untouched; past it a still-loosening bound
    // widens to ⊤ at the headers — loosening only, so the must-analysis stays sound.
    // The delay is a constant: convergence tracks loop nesting, not function length.
    let widen_delay = limits::REL_WIDEN_DELAY_BASE;
    let max_iters = widen_delay + limits::REL_MAX_SOLVE_ROUNDS;
    let widen_at = back_edge_targets(preds);
    let fp = forward_dataflow_widened(
        preds,
        Lifted::Facts(entry.clone()),
        Lifted::Unreached,
        &widen_at,
        widen_delay,
        // Pin the `idx − bound` relations at every real merge (loop header AND
        // if-join both hold `idx < len` / `size < recv.size()` only transitively):
        // the targeted materialisation in [`meet_states_closing`] is cheap enough
        // to run at each.
        |node: usize, incoming: &[(usize, &NodeFacts)]| {
            let assume_back = assume_at.get(node).map(Vec::as_slice).unwrap_or(&[]);
            meet_at(node, incoming, assume_back, &idx_keys, &bound_keys)
        },
        |node: usize, prev: &NodeFacts, cand: &NodeFacts| {
            widen_states(
                prev,
                cand,
                assume_at.get(node).map(Vec::as_slice).unwrap_or(&[]),
            )
        },
        transfer,
        max_iters,
    );
    trace::solve_shape(n, all_keys.len(), fp.iterations, fp.converged);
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

/// The in-state at `node` (facts entering it, before its own transfer): the
/// meet of predecessor out-states, or the entry seed for a no-predecessor node.
pub(crate) fn in_state(scan: &Cfg, out: &[NodeFacts], entry: &Dbc, node: usize) -> NodeFacts {
    kernel_in_state(scan.preds(), out, &Lifted::Facts(entry.clone()), node)
}

/// The inputs one per-function solve needs. Grouped because the whole-program
/// fixpoint re-runs it every round with only `assumed` changing, and a
/// six-positional call would invite transposing the edge lists.
pub(crate) struct SolveInputs<'a, 'b> {
    pub(crate) scan: &'a mut Cfg<'b>,
    pub(crate) nonneg: &'a HashSet<axle_hir::LocalId>,
    pub(crate) inv: &'a [invariant::InvEdge],
    pub(crate) helpers: &'a HashMap<axle_hir::FunctionId, grow::GrowHelper>,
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
