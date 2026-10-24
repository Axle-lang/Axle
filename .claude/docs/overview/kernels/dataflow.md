# Fixpoint engines — language-agnostic solver skeletons

`axle_sema_kernel::dataflow` — the reusable iterative solvers every analysis repeats.

**What it is.** A solver repeats a step over a graph until nothing changes. **Why it matters.** Termination is decided here once, so each analysis only states its lattice and its transfer function. **How to choose.** Pick the engine from the table by the shape of your question: a set, a reachability walk, a forward state, or a candidate refinement.

| Engine | Direction | Terminates by | Argument | Outcome |
|---|---|---|---|---|
| `grow_fixpoint` | forward | bounded working set | membership predicate | `HashSet<u32>` (all members) |
| `propagate` | backward | sparse traversal | successor relation | reachability set |
| `solve_forward` (`worklist`) | forward | proved budget `nodes·(h+1)+1` | `BuiltCfg` + `ForwardPlan` | `Solved` — fixpoint / truncated / non-monotone |
| `iterate_to_fixpoint` | forward | iteration cap or fixpoint | step function | (state, round count, converged?) |
| `forward_dataflow` | forward | height + 1 rounds | predecessor lists of a `graph::cfg::CfgGraph` (`push`, back edges by `add_edge`) + meet + transfer | final state |
| `forward_dataflow_converged` | forward | height + 1 rounds | CFG + meet + transfer | (state, converged?) |
| `forward_dataflow_widened` | forward | iteration cap | a `WidenedSolve` (CFG + entry/init states + widening nodes and delay + meet + widen + transfer) | final state |
| `refine_greatest_fixpoint` | backward | bounded candidate set | check predicate | refined candidates |
| `refine_greatest_fixpoint_batch` | backward | bounded candidate set | check predicate | refined candidates (batched) |
| `assume_verify_loop_invariants` | forward | iteration cap | candidate + verify | surviving candidates |

## `grow_fixpoint` — least fixpoint of membership

Least fixpoint of a monotone whole-set membership predicate. The working set is
append-only and bounded by the candidates, so it runs at most `candidates.len()`
productive rounds regardless of the predicate. Termination is *structural*.

Consumers: `returns_owned_string`, and `relational::dataflow::nonneg`'s local
non-negativity — a local joins once every one of its definitions is proven `≥ 0`
under the set built so far plus itself, the self-hypothesis that admits a
counter's own increment.

## `propagate` — worklist reachability

Worklist reachability over a sparse edge relation; each node enqueued once,
`O(nodes + edges)`. Consumers: `upsert_idiom::slot_preserving`'s disturbance
taint along inverse call edges, `field_inline::gate`'s `reaches`, asking whether an inlined child leads back to
its host over the `(class, field) -> child` edges, `relational::graph::extract`'s
self-alias closure over `let s = r` bindings, and `relational::graph::cfg`'s
`index_keys`, carrying a counter's bound across binding↔binding equalities
(each equality being two edges, since it is symmetric).

All of them are the same shape — a fact established at a few nodes, inherited by
everything that feeds them — which is why none owns the walk. None reads a
budget either: the walk enqueues each node once and cannot be truncated, so
there is no unconverged answer for a consumer to distrust.

A walk whose nodes carry a **label**, not just membership, uses the labelled
sibling `propagate_joined`, which joins every label that reaches a node. It is
the engine behind `may_throw`, which labels each taint with the kind of edge it
came along, and behind `axle_hir_facts::ownership::param::store_away`, whose
nodes are `(function, parameter)` pairs, whose edges are argument forwardings,
and whose labels are the retention a parameter inherits. `propagate` returns
only the set, so a label-carrying consumer cannot ride it.

The result is a **set**, and that is the eligibility test a consumer must pass
to ride it. A walk whose *order* is read cannot delegate here, however plainly
its body looks like a reachability search: the trait-closure walks in
`hir_builder` resolve a method against the first contract the walk reaches, so
the order is the answer rather than a way of reaching it (see
[the traits page](../../sema/typing/traits-and-generics/traits.md)).

## `worklist` — general fixpoint

The general fixpoint: re-evaluates only the nodes a change can reach, and
returns an **outcome** rather than a bare result. A round-based solver
recomputes every node each round whether or not anything it reads moved; a
worklist re-queues a node only when one of its inputs changed.

The outcome is load-bearing — the solver carries a proved iteration bound, and a
run that hits the cap returns "not converged" instead of a partial answer that
reads like a converged one. A consumer that treats an unconverged lattice as a
proof is exactly how an elision gets emitted on a fact nothing established.
`Solved::trusted` hands the state back for `Converged` and for nothing else, so
the unsafe reading is not expressible rather than merely discouraged.

The loop, as `solve_forward` runs it:

```
seed: every node queued, state = ⊥
   │
   ▼
pop node n ── budget spent ──▶ Capped { state, rounds, budget }
   │ budget left
   ▼
in  = arriving(n)        merge of predecessor out-states (+ entry if seeded)
out = transfer(n, in)    widened at a loop header once widen_delay has passed
   │
   ├─ prev ⋢ next ─────────▶ NonMonotone { node, round }
   ├─ next == prev ────────▶ nothing enqueued
   └─ next ⊐ prev ─────────▶ store next, enqueue the successors of n
   │
   ▼ queue empty
Converged { state, rounds }
```

### `arriving_at` — the in-state, asked through the solve's own merge

A forward solve returns out-states; most must-analyses read the state *entering*
a node ("was this slot uniquely owned when control reached the store"). That
merge is `arriving_at(cfg, plan, out, node)`, not a recomputation at the call
site, because the two drift on a case that is not exotic: a body whose first
construct is a loop puts the header at the entry, and the latch then gives that
header a predecessor. A caller reading "no predecessors" as "this is the entry"
drops the entry facts exactly there. `BuiltCfg::seeds` is the graph's own answer
to which nodes control enters at, and `arriving_at` is where it is applied.

### The bottom of a domain is a decision, not a name

`ForwardPlan::init` seeds every node and MUST be the lattice ⊥, because the
ascent check (`prev ⊑ next`, run in every build profile) is what turns the
budget into a bound. Seeding above ⊥ makes the first transfer *descend*, and the
solver reports `NonMonotone` — correctly, and about the seed rather than about
the domain.

`drop_insertion::reclaim::local_flow` is the worked example. Its three slot states order
as `Unique ⊑ Bottom ⊑ Aliased` — by **how much each forbids**, not by their
names — so ⊥ is `Unique`, the only state that admits a reclaim, and climbing
means losing the right to reclaim. Its merge is the `max` of that order, and its
transfer sets each touched slot to a constant, so both are monotone and the
solve converges within `nodes · (2·slots + 1) + 1` re-evaluations.

## `nodes_on_cycle` — recursion detector

Which nodes lie on a directed cycle (a recursion / feedback-loop test);
iterative DFS per node. Consumer: the "always inline" stamp excluding
recursive definitions.

**It answers about nodes, not edges**, and the two differ. In `1 ↔ 2`, `3 ↔ 4`
plus a bridge `2 → 3`, every node is on a cycle while the bridge is on none. A
consumer that must decide *which edge* to cut therefore cannot read this set as
the answer: `field_inline::gate::drop_cycles` asks, per candidate edge, whether
the child reaches the host (`propagate`), and removes one edge at a time —
breaking a cycle leaves its remaining edges legitimate, and dropping them all
costs an allocation each for nothing. `drop_cycles`'s unit tests pin both
divergences.

## `iterate_to_fixpoint` — bounded monotone fold

A bounded monotone fixpoint over an arbitrary lattice `S: PartialEq`, folding
`step` until a round leaves the state unchanged or the cap elapses. Returns the
state, the round count, and whether it converged. Hitting the cap is sound — the
caller receives the last widening, never a half-updated state.

**Every consumer must decide what an unconverged run means to it**, and say so
where it rides the engine; reading the state as a proof without that decision is
the failure mode the flag exists to prevent. The two `axle_sema` consumers whose
state is not a lattice value but a *growth counter* both answer "the run stopped
short of an optimisation, never short of a correct result":

| Consumer | State | Cap | An exhausted cap means |
|---|---|---|---|
| `nonneg_params::run` | `(marks, summaries)` — the two fact-table sizes | 8 tours | Seeding stopped one call hop short. Every seed applied is still proven (growth is monotone, a seed is applied only on proof); the divisions not reached keep their signed lowering and their guards. |
| `relational::fault::fault_lower`'s `inline_locals` | substitution rounds run | one per binding, plus one | The expression keeps its unsubstituted `Local`s, which the discharge reads exactly as it reads a binding never recorded — a term it cannot resolve, so the retarget declines. |

## Forward dataflow family

### `forward_dataflow` — base solve

A forward dataflow fixpoint over an explicit CFG given by predecessor adjacency:

```
forward_dataflow(ForwardSolve { preds, entry, init, meet, transfer, max_iters })
  │
  ├─ preds: predecessor lists (CFG shape)
  ├─ entry: in-state at the entry block
  ├─ init: per-block state initializer (ℤ, ⊤, …)
  ├─ meet: branch merge (⊓)
  ├─ transfer: per-node state transform
  └─ max_iters: convergence cap
```

Built on `iterate_to_fixpoint` with chaotic (Jacobi) round iteration so the
result is independent of node numbering. The caller supplies the CFG shape, the
entry in-state, the branch `meet`, and the per-node `transfer`; the kernel owns
the solve. A monotone lattice of height `h` converges within `h + 1` rounds.

### `forward_dataflow_converged` / `forward_dataflow_widened`

The same solve with convergence flag surfaced, and the variant that applies a
caller-supplied widening at loop headers so a lattice of unbounded height still
terminates. The widened variant takes one `WidenedSolve` struct, so no call site
spells nine positional arguments; it sweeps in place (Gauss–Seidel), lends the
predecessor states to `meet` rather than copying them, hands `transfer` its
in-state by value, and skips a node none of whose predecessors changed since it
was last evaluated — exact because `meet`, `transfer` and `widen` must be pure; a
widening point is always recomputed once widening is on, since its result also
reads its own previous value. A **new** consumer should reach for `solve_forward` instead: it
re-evaluates only what a change reached, its budget is a proved bound rather
than a caller-chosen round count, and its outcome type refuses a truncated
ascent instead of returning it behind a flag.

## `refine_greatest_fixpoint` — candidate refinement

The dual direction: refine a *candidate* set down to its largest
self-consistent subset, dropping any candidate whose own check fails under the
others. Consumers: the relational class-invariant verify and the positivity
tier.

## `assume_verify_loop_invariants` — guess-and-verify

Guess-and-verify around a loop: assume the candidate at the header, verify it
at the back edge, drop what does not survive. Consumer: the relational
whole-program tier.

## Soundness responsibility split

The kernel owns *termination* (structural — bounded working sets, hard iteration
caps) and the *algebra*; the **consumer** owns *soundness* (monotonicity of its
transfer functions, choosing the right widening thresholds, mapping HIR onto the
domain).

A non-monotone consumer still terminates; it merely converges to an order-dependent
result. The kernel states this contract explicitly in every interface.

## See also

- [`../kernels.md`](../kernels.md) — the L0 kernels overview
- [`domains.md`](domains.md) — the `interval` and `relational` domains that ride these engines
- [`../../sema/analyses/value-range.md`](../../sema/analyses/value-range.md) — range analysis example
- [`../../memory/ownership/flow-lattice.md`](../../memory/ownership/flow-lattice.md) — ownership flow example
- `crates/2-sema/axle_sema_kernel/src/dataflow/` — implementation (`mod.rs` the set-growth and bounded engines, `forward.rs` the forward solves)

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `forward_dataflow`, `forward_dataflow_converged`, `forward_dataflow_widened` | Only `forward_dataflow_widened` has a reader, `hir_analyses::bounds::relational::dataflow::flow` in sema; the other two are built and tested with no reader outside the kernel. New forward analyses are directed to `solve_forward`. | `solve_forward` in `crates/2-sema/axle_sema_kernel/src/dataflow/worklist/forward.rs`, once that one caller is ported. |
| `worklist::grow_worklist` | Built and tested; no reader in `axle_sema` or `axle_codegen`. `propagate_bounded` and `propagate_joined` are its two siblings. | An analysis that grows a set whose dependency edges are handed to the engine. |
| A linear SCC decomposition for `nodes_on_cycle` on very large, dense graphs | Not built. The current search is one DFS per node. | A second strategy beside `nodes_on_cycle` in `crates/2-sema/axle_sema_kernel/src/dataflow/mod.rs`, chosen by the caller. |
