# Fixpoint engines — language-agnostic solver skeletons

`axle_sema_kernel::dataflow` — the reusable iterative solvers every analysis repeats.

**What it is.** A solver repeats a step over a graph, a set or a lattice until nothing changes. **Why it matters.** Termination is decided here once, so each analysis only states its lattice and its transfer function. **How to read it.** Pick the engine by the shape of the answer, then check the guarantees and the caller obligations in the table below before wiring a consumer.

```
what is the answer shaped as?
   │
   ├─ a set of ids closed under a rule ──▶ grow_fixpoint
   ├─ a verdict per node, on others' ────▶ worklist::descend_worklist
   ├─ a set reached along edges ─────────▶ propagate · propagate_bounded · propagate_joined
   ├─ a state per CFG node, least, fwd ──▶ solve_forward · forward_dataflow_widened
   ├─ "is every opened thing settled at every exit" ─▶ pending::solve_pending
   ├─ a set refined down from a guess ───▶ refine_greatest_fixpoint[_batch] · shrink_fixpoint · assume_verify_loop_invariants
   ├─ the same, each verdict an "all of" ─▶ conjunctive::Requirements
   ├─ a state folded round by round ─────▶ iterate_to_fixpoint · loop_cycle::settle_loop_cycle
   ├─ did a node's inputs move since its last visit ─▶ last_inputs::LastInputs
   ├─ the state a `catch` starts from ───▶ handler_entry::ProtectedBlock::handler_entry
   └─ which nodes lie on a cycle ────────▶ nodes_on_cycle
```

## Engines, guarantees and obligations

| Engine | Solves | Kernel guarantees | Caller must guarantee | Consumers |
|---|---|---|---|---|
| `grow_fixpoint` | least fixpoint of a membership predicate | at most `candidates.len()` productive rounds, whatever the predicate | `admits` monotone, so the result does not depend on order | `effects::termination`, `relational::dataflow::nonneg` |
| `propagate` / `propagate_bounded` | reachability over an edge relation | each node enqueued once, `O(nodes + edges)`; no budget to exhaust | the successor relation names ids of the universe (`propagate` does not filter them; `propagate_bounded` drops them) | widely used across sema passes and lowering walks; `propagate_bounded`: `memory::escape::seal`, `memory::caller_reach`, `hir_passes::reach::reached` |
| `propagate_joined` | reachability carrying a joined label | a node is re-expanded only when its label strictly moves, and at most `ExpansionCap` times: past it the answer is an `Unsettled` refusal, which carries the over-approximation (every reached node takes the join of every label produced) a may-analysis takes explicitly | `join` is the least upper bound of its arguments | `effects::may_throw`, `axle_sema_facts::call::graph::param_index`, `axle_sema_facts::ownership::param::store_away`, `axle_sema_facts::call::writes` |
| `worklist::descend_worklist` | greatest verdict per node, each resting on others | a node is asked once, then only when a value it reads fell: `nodes + height · edges` questions; a taller lattice is `Capped` | `reads` over-declares: a read left out keeps a node higher than it should be; the question is monotone | `drop_insertion::program::returns_fresh` |
| `solve_forward` | least fixpoint of a forward problem over a `BuiltCfg` | converges within `nodes + height · edges + 1` re-evaluations, or reports `Capped` / `NonMonotone` | `init` is ⊥; `meet` and `transfer` monotone; `lattice_height` honest | `drop_insertion::reclaim::local_flow`, `drop_insertion::walk::walker`, `hir_checks::ownership::final_exit` |
| `pending::solve_pending` | the obligations a point may still owe, over a `BuiltCfg`: every normal exit checked, an obligation opened while open recorded | solved on `solve_forward` over the set of what is open, so no number of obligations is refused; a refusal is a value (`NotConverged`, `NonMonotone`, `MissingExitState`), never a truncated answer; an exit that unwinds is not checked | `ObligationEffect::{opened, settled, exit_kind}` honest; the caller refuses the control flow its graph does not model (the descent wires a `try` handler from the try's entry only) | `hir_passes::memory::escape::handover::joined_tasks` |
| `forward_dataflow_widened` | forward solve with delayed widening at loop headers | terminates by `max_iters` per stretch; settles a loop before reading the code after it; re-evaluates only nodes whose inputs moved | `meet`, `transfer`, `widen` pure; `widen` over-approximates the join and has finite height | `bounds::relational::dataflow::flow` |
| `loop_cycle::settle_loop_cycle` | a loop header's state walked to its fixpoint | the cap is a `TurnBound` argued from the lattice height and the loop size; an unsettled walk is a `#[must_use] CycleVerdict::Unsettled` that hands the untouched entry back | the ascent steps given to `TurnBound::for_ascent` are an honest bound; `step` is monotone | `hir_checks::ownership::flow`, `hir_checks::ownership::place_aliases`, `hir_checks::ownership::closeable_check` |
| `iterate_to_fixpoint` | fold of one state under a step function | at most `max_iters` rounds; `Fixpoint::trusted` returns the state only when converged | the consumer decides what an unconverged run means | `arithmetic::nonneg_params::tours`, `bounds::range::loop_exec`, `bounds::relational::fault::fault_lower` (`inline_locals`), `dispatch::inline_trivial`, `redundancy::dce`, `drop_insertion` producer summaries |
| `last_inputs::LastInputs` | which nodes of a repeated sweep to visit again | `moved` answers the inputs once and `None` until they change; a visit made before the sweep counts (`after`) | the inputs hold everything the visit reads: one left out keeps a stale answer | `arithmetic::nonneg_params::tours`, `shared::return_summary` |
| `refine_greatest_fixpoint[_batch]` | largest self-consistent subset of candidates | candidate set shrinks monotonically; bounded by the candidate count | the `check` predicate is sound for the set it keeps | `bounds::relational::invariant` (batch), `drop_insertion::elements::owned_array_producers` (batch), `bounds::relational::container::positivity` |
| `shrink_fixpoint` | the same subset, kept as a set of the caller's ids: the dual of `grow_fixpoint` | each pass but the last drops a member; the last confirms every survivor | `survives` monotone | `memory::returns_owned_string` |
| `conjunctive::Requirements` | largest self-consistent subset when a candidate holds iff everything it needs holds | one propagation from the refuted nodes, `O(nodes + edges)`; a need outside the universe refutes its node | every need of a node is posted: an omitted edge lets a node hold unchecked | `hir_passes::nullability` (`body_reading`, `param_nullability`) |
| `assume_verify_loop_invariants` | greatest fixpoint: assume at header, verify at back edge | at most `n + 1` solves; the active set strictly shrinks | `solve` returns `n` verdicts and is monotone in the assumed set | `bounds::relational::interproc::whole_program::fixpoint` |
| `handler_entry` | the state a `catch` starts from, under the lattice's one policy | answers from the observation the policy reads, or refuses with `Unobserved`; never substitutes another policy | the lattice states `HANDLER_ENTRY` once and the walker hands over what it observed | `hir_checks::ownership::flow` (`JoinOfRaisingSites`), `hir_checks::ownership::closeable_check` (`AfterEveryRelease`), `hir_checks::flow::assignment_flow` (`StartOfTheBlock`, through `MustAssigned`) |
| `nodes_on_cycle` | nodes lying on a directed cycle | one iterative DFS per node, `O(V · (V + E))` | the caller keeps indices in range (an out-of-range index is followed nowhere) | `hir_analyses::shared::call_graph::recursive_functions` |

## `grow_fixpoint` — least fixpoint of membership

Least fixpoint of a monotone whole-set membership predicate. The working set is
append-only and bounded by the candidates, so it runs at most `candidates.len()`
productive rounds regardless of the predicate. Termination is *structural*.

Consumers: `returns_owned_string`, `termination`, and `relational::dataflow::nonneg`'s local
non-negativity — a local joins once every one of its definitions is proven `≥ 0`
under the set built so far plus itself, the self-hypothesis that admits a
counter's own increment.

## `propagate` — worklist reachability

Worklist reachability over a sparse edge relation; each node enqueued once,
`O(nodes + edges)`.

Four consumers show the shape: `upsert_idiom::slot_preserving`'s disturbance taint along inverse
call edges, `field_inline::gate`'s `reaches`, asking whether an inlined child
leads back to its host over the `(class, field) -> child` edges,
`relational::graph::extract`'s self-alias closure over `let s = r` bindings, and
`relational::graph::cfg`'s `index_keys`, carrying a counter's bound across
binding↔binding equalities (each equality being two edges, since it is
symmetric).

All of them are the same shape — a fact established at a few nodes, inherited by
everything that feeds them — which is why none owns the walk. None reads a
budget either: the walk enqueues each node once and cannot be truncated, so
there is no unconverged answer for a consumer to distrust.

A walk whose nodes carry a **label**, not just membership, uses the labelled
sibling `propagate_joined`, which joins every label that reaches a node.

It is the engine behind `may_throw`, which labels each node with the set of
exception classes that can escape it (`ErrorMask`, joined by union), and behind
`axle_sema_facts::ownership::param::store_away`, whose nodes are
`(function, parameter)` pairs, whose edges are argument forwardings, and whose
labels are the retention a parameter inherits, and behind
`axle_sema_facts::call::writes`, which labels each function with what a call to
it may write in its caller's memory (`CalleeWrites`, a three-height lattice
joined by `CalleeWrites::join`).

`propagate` returns only the set, so a label-carrying consumer cannot ride it.

`propagate_traced` (consumed by `machine_clone::plan`) is the same walk with its trace kept: `Entry::Seed`, or
`Entry::From(node)` for the node whose expansion first yielded this one. The
walk is breadth-first, so the trace is a shortest road back to a seed.

The result is a **set**, and that is the eligibility test a consumer must pass
to ride it. A walk whose *order* is read cannot delegate here, however plainly
its body looks like a reachability search: the trait-closure walks in
`hir_builder` resolve a method against the first contract the walk reaches, so
the order is the answer rather than a way of reaching it (see
[the traits page](../../sema/typing/traits-and-generics/traits.md)).

## `solve_forward` — general fixpoint over a CFG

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
a node ("was this slot uniquely owned when control reached the store").

That merge is `arriving_at(cfg, plan, out, node)`, not a recomputation at the
call site, because the two drift on a case that is not exotic: a body whose
first construct is a loop puts the header at the entry, and the latch then gives
that header a predecessor.

A caller reading "no predecessors" as "this is the entry" drops the entry facts
exactly there. `BuiltCfg::seeds` is the graph's own answer to which nodes
control enters at, and `arriving_at` is where it is applied.

### The bottom of a domain is a decision, not a name

`ForwardPlan::init` seeds every node and MUST be the lattice ⊥, because the
ascent check (`prev ⊑ next`, run in every build profile) is what turns the
budget into a bound. Seeding above ⊥ makes the first transfer *descend*, and the
solver reports `NonMonotone` — correctly, and about the seed rather than about
the domain.

`drop_insertion::reclaim::local_flow` is the worked example. Its three slot
states order as `Unique ⊑ Bottom ⊑ Aliased` — by **how much each forbids**, not
by their names — so ⊥ is `Unique`, the only state that admits a reclaim, and
climbing means losing the right to reclaim.

Its merge is the `max` of that order, and its transfer sets each touched slot to
a constant, so both are monotone and the solve converges within
`nodes + 2·slots · edges + 1` re-evaluations.

## `descend_worklist` — a verdict that rests on other verdicts

"What does this function hand its caller" depends on what the functions it calls hand
back. Asked of every function at every round, a chain of calls costs one round per link:

```text
 a() ──returns──► b() ──returns──► c() ──returns──► h.field

 every round         a b c │ a b c │ a b c      each link waits for the next round
 descend_worklist    a b c │   b   │ a          c fell: ask b.  b fell: ask a.
```

The caller states what each node **reads** and the value it **assumes** of it. The engine
turns the relation around once, asks every node once, then asks a node again only when a
value it reads fell. A value never goes back up, so each one falls at most `height` times.

**Why it descends.** A function that returns its own result reads its own verdict. From the
bottom it waits for itself; from the top it keeps what was assumed unless another of its
paths contradicts it. The caller owes the argument that the assumption is sound, and states
it where it rides the engine.

A read left out leaves a node **higher** than it should be, which is an unfounded proof.
Naming one too many costs a question. A `Capped` descent still holds assumptions, so a
proof reads nothing of it.

## `nodes_on_cycle` — recursion detector

Which nodes lie on a directed cycle (a recursion / feedback-loop test); one
iterative DFS per node. Consumer: `recursive_functions`, which excludes every
function on a call cycle from the "always inline" stamp.

**It answers about nodes, not edges**, and the two differ. In `1 ↔ 2`, `3 ↔ 4`
plus a bridge `2 → 3`, every node is on a cycle while the bridge is on none.

A consumer that must decide *which edge* to cut therefore cannot read this set
as the answer: `field_inline::gate::drop_cycles` asks, per candidate edge,
whether the child reaches the host (`propagate`), and removes one edge at a time
— breaking a cycle leaves its remaining edges legitimate, and dropping them all
costs an allocation each for nothing.

`drop_cycles`'s unit tests pin both divergences.

## `iterate_to_fixpoint` — bounded monotone fold

A bounded monotone fixpoint over an arbitrary lattice `S: PartialEq`, folding
`step` until a round leaves the state unchanged or the cap elapses.

It returns a `Fixpoint` carrying the state, the round count and whether it
converged; the state is read through `trusted()` for a proof, or `widened()` for
a monotone walk that keeps a cap-exhausted widening.

Hitting the cap leaves a truncated ascent, never a half-updated state: it
over-approximates only for a step that widens upward, so a **must**-analysis
treats non-convergence as a refusal.

**Every consumer must decide what an unconverged run means to it**, and say so
where it rides the engine; reading the state as a proof without that decision is
the failure mode the flag exists to prevent. Three `axle_sema` consumers whose
state is not a lattice value but a *growth counter* all answer "the run stopped
short of an optimisation, never short of a correct result":

| Consumer | State | Cap | An exhausted cap means |
|---|---|---|---|
| `nonneg_params::run` (`arithmetic/nonneg_params/tours.rs`) | `(marks, summaries)` — the two fact-table sizes | `MAX_SEED_TOURS` tours | Seeding stopped one call hop short. Every seed applied is still proven (growth is monotone, a seed is applied only on proof); the divisions not reached keep their signed lowering and their guards. |
| `relational::fault::fault_lower`'s `inline_locals` (`bounds/relational/fault/fault_lower/write.rs`) | substitution rounds run | one per binding, plus one | The expression keeps its unsubstituted `Local`s, which the discharge reads exactly as it reads a binding never recorded — a term it cannot resolve, so the retarget declines. |
| `inline_trivial::inline_to_fixpoint` (`hir_passes/dispatch/inline_trivial/mod.rs`) | rounds that substituted something | `max_rounds` | Each substitution is a semantics-preserving rewrite on its own, so a call site stays un-open-coded: a folded shape is lost, never a wrong program. |

A consumer whose state is a lattice value answers the same question in its own
terms, and a **may**-analysis must not read `widened()`: its join climbs toward
"consumed" or "aliased", so a truncated ascent holds less than the program
reaches and a later use is accepted. The three ownership loop walks ride
`loop_cycle` instead.

## `loop_cycle` — a loop header's fixpoint, refused as a value

`settle_loop_cycle(entry, TurnBound, step)` runs `iterate_to_fixpoint` and answers
a `#[must_use]` `CycleVerdict`: `Settled(state)` for a fixpoint, or
`Unsettled { entry, last, turns }`, which hands the untouched entry back and
names the truncated last state only so a refusal can be built from it. There is
no way to read the last state as an answer.

`TurnBound::for_ascent(steps)` is the cap: the caller states how many strict
steps its header state can climb (a lattice height times the size of the loop),
and the door adds the confirming turn, saturating. A bound is an argument, not a
guess, so a settled walk never meets it and an `Unsettled` means the argument was
wrong.

| Consumer | Steps argued from | An `Unsettled` means |
|---|---|---|
| ownership flow, `walk_loop_fixpoint` | binding-state height, consuming sites, dependency edges (`State::loop_ascent_steps`) | a typed internal error at the loop; the state falls back to the entry |
| `place_aliases`, `AliasWalk::walk_turns` | nodes × (places held or named + the writes' two steps) (`Bindings::ascent_steps`); the may-reading is a growing set of places per local, so a rotation settles | entry bindings with the turns' places added and every written local ambiguous, plus an internal error where the check has a sink |
| Closeable `loops.rs` | one step per owed resource plus one | every owed resource is reported unreleased (the lattice's top): a valid program can be refused, a leak cannot be accepted |

## `handler_entry` — where a handler starts

A `catch` is entered from somewhere inside the block it protects, and a forward
walk picks one state to start it from. The right state depends on the question
the lattice asks, so it is a property of the lattice, stated once as
`HandlerLattice::HANDLER_ENTRY`, and every check walking that lattice builds the
entry through `ProtectedBlock::handler_entry` instead of deciding at its `try`.

| Policy | Lattice | The handler starts from | Leans toward |
|---|---|---|---|
| `JoinOfRaisingSites` | ownership `State` (*may* a binding be spent?) | the merge of the states at the block's raising sites; the state before the block when none can raise | refusing, as far as the raise-site predicate does |
| `StartOfTheBlock` | `MustAssigned` (E0010, E0740 / E0777) | the state before the block: a raise can precede any assignment | refusing |
| `AfterEveryRelease` | Closeable `Path` | the state before the block with every release it writes applied | accepting: a `close()` after a call that may throw is not a leak on the handler's path; `try (…)` covers that case |

The walker hands over what it observes (`raising_sites`, `after_every_release`)
and the door reads only what the policy needs. A policy whose observation is
missing is refused as `Unobserved`, a value: a lattice moved to another policy
without its walker recording the new input fails loudly rather than starting the
handler from the wrong state.

A check that knows its lattice's policy calls the door named for it instead:
`ProtectedBlock::start_of_the_block`, `after_every_release` or
`join_of_raising_sites`. Each takes exactly the observation its policy reads and
cannot refuse; a `const` assertion on `HANDLER_ENTRY` makes calling it for a
lattice with another policy a compile error, so the three checks hold no
`expect` on a refusal.

## `forward_dataflow_widened` — round-based forward solve

A forward dataflow fixpoint over an explicit CFG given by predecessor adjacency,
with a caller-supplied widening at loop headers so a lattice of unbounded height
still terminates. It returns a `Fixpoint` whose `converged` flag a must-analysis
reads through `trusted()`: a capped run is a truncated ascent, never a result.

```
forward_dataflow_widened(WidenedSolve { preds, entry, init, widen_at, widen_delay, meet, widen, transfer, max_iters })
  │
  ├─ preds: predecessor lists (CFG shape; `BuiltCfg::preds()` is the usual source)
  ├─ entry: in-state at a node with no predecessors
  ├─ init: round-zero state of every node (the lattice ⊥)
  ├─ widen_at / widen_delay: where widening applies, and after how many rounds of a stretch
  ├─ meet: branch merge, told which predecessor each state came from
  ├─ transfer: per-node state transform
  └─ max_iters: round cap of a stretch
```

**A loop settles before the code after it is read.** The nodes are cut wherever no
back edge crosses, and each stretch is swept until it stops moving:

```
 node      0     1 ─▶ 2 ─▶ 3     4     5 ─▶ 6     7
                 ▲─────────┘           ▲────┘
 stretch  [0]   [1  ·  2  · 3]  [4]   [5  · 6]   [7]
```

A counter that climbs until it is widened would otherwise carry everything after
its loop through every round, to states nobody keeps. The widening delay and the
cap are counted per stretch, so a loop reached late has the whole delay to
converge.

| Rule | Why it holds |
|---|---|
| states update in place (Gauss–Seidel) | a fact crosses a straight line in one round |
| a node none of whose predecessors changed is skipped | `meet`, `transfer` and `widen` must be pure |
| a widening point is always recomputed once widening is on | its result also reads its own previous value |
| `meet` borrows the predecessor states, `transfer` takes its in-state by value | nothing is copied to be read |

A **new** consumer should reach for `solve_forward` instead: it
re-evaluates only what a change reached, its budget is a proved bound rather
than a caller-chosen round count, and its outcome type refuses a truncated
ascent instead of returning it behind a flag.

## `refine_greatest_fixpoint` and `assume_verify_loop_invariants` — downward drivers

The dual direction: refine a *candidate* set down to its largest
self-consistent subset, dropping any candidate whose own check fails under the
others (`dataflow/gfp.rs`). Consumers: the relational class-invariant verify
(`refine_greatest_fixpoint_batch`) and the positivity tier.

`assume_verify_loop_invariants` (`dataflow/loop_invariant.rs`) is the same
greatest-fixpoint shape around a loop: assume the candidate at the header, verify
it at the back edge, drop what does not survive. Consumer: the relational
whole-program tier.

These engines exist for facts that are mutually inductive with no base case, which
a least fixpoint from "nothing proven" can never bootstrap.

### `conjunctive::Requirements` — when the verdict is a conjunction

The round drivers ask every candidate again each round, because the verdict is
opaque to them. When a candidate holds exactly when **all** the candidates it
needs hold, the dependencies are edges the caller can post.

The greatest fixpoint is then the complement of what the refuted nodes reach
along the *needed-by* edges (`dataflow/conjunctive.rs`):

```
 refuted ──needed by──▶ falls ──needed by──▶ falls      everything else holds
```

| Case | Answer |
|---|---|
| a cycle nothing refutes | stands whole: mutually backed facts are kept |
| a need outside the universe | refutes the node: nobody can establish it |
| a refutation or an edge on an unknown node | changes nothing |

`KeyedRequirements` is the same system over nodes named by key, for the common
case of a verdict per local: which locals hold only proven launch handles
(`launch_result/awaited.rs`), which never hold an environment
(`closure_capture.rs`).

Guard: the exhaustive comparison against `refine_greatest_fixpoint` over every
four-node system, in the module's tests.

## Soundness responsibility split

The kernel owns *termination* (structural — bounded working sets, hard iteration
caps) and the *algebra*; the **consumer** owns *soundness* (monotonicity of its
transfer functions, choosing the right widening thresholds, mapping HIR onto the
domain).

A non-monotone consumer still terminates; it merely converges to an order-dependent
result. The kernel states this contract explicitly in every interface.

## Where the code is

- `crates/2-sema/axle_sema_kernel/src/dataflow/mod.rs` — `grow_fixpoint`, `propagate`, `iterate_to_fixpoint`, `nodes_on_cycle`.
- `crates/2-sema/axle_sema_kernel/src/dataflow/worklist/` — `solve_forward` (`forward.rs`), `FixpointSpec` / `Solved` (`spec.rs`), `propagate_bounded` / `propagate_joined` (`sets.rs`), `descend_worklist` (`descend.rs`).
- `crates/2-sema/axle_sema_kernel/src/dataflow/loop_cycle.rs` — `settle_loop_cycle`, `TurnBound`, `CycleVerdict`, `Unsettled`.
- `crates/2-sema/axle_sema_kernel/src/dataflow/forward/` — `forward_dataflow_widened` (`widened.rs`) and the building blocks the forward solvers share (`meet_all`, `in_state_from`, `EdgeKind`, in `arrival.rs`).
- `crates/2-sema/axle_sema_kernel/src/dataflow/last_inputs.rs` — `LastInputs`.
- `crates/2-sema/axle_sema_kernel/src/dataflow/gfp.rs` and `dataflow/loop_invariant.rs` — the downward drivers.
- `crates/2-sema/axle_sema_kernel/src/dataflow/handler_entry.rs` — `HandlerEntry`, `HandlerLattice`, `ProtectedBlock`.
- `crates/2-sema/axle_sema_kernel/src/dataflow/pending/` — `solve_pending` (`obligations.rs`), the pending-obligation solve.
- `crates/2-sema/axle_sema_kernel/src/dataflow/conjunctive.rs` — `Requirements`, `KeyedRequirements`.
- `crates/2-sema/axle_sema_kernel/src/dataflow/lattice.rs` — the `Lattice` trait, `MapLattice`, `Lifted`: the seam that binds a domain to the solvers.
- `crates/2-sema/axle_sema_kernel/src/dataflow/must_assigned.rs` — `MustAssigned`, the assigned-on-every-path lattice (`hir_checks` flow checks).
- `crates/2-sema/axle_sema_kernel/src/dataflow/loop_jumps.rs` — `LoopJumps`, the states at every `break` and `continue` of the enclosing loops.
- `crates/2-sema/axle_sema_kernel/src/dataflow/transitive.rs` — `accumulate_transitive`, a weight summed over what a node reaches.

Guard: `crates/2-sema/axle_sema_kernel/src/dataflow/tests.rs`, `worklist/tests.rs` and `pending/tests.rs`.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `forward_dataflow_widened` | Built and tested; the only sema reader is `hir_analyses::bounds::relational::dataflow::flow`. New forward analyses are directed to `solve_forward`. | `solve_forward` in `crates/2-sema/axle_sema_kernel/src/dataflow/worklist/forward.rs`, once that one caller is ported. |
| A linear SCC decomposition for `nodes_on_cycle` on very large, dense graphs | Not built. The current search is one DFS per node. | A second strategy beside `nodes_on_cycle` in `crates/2-sema/axle_sema_kernel/src/dataflow/mod.rs`, chosen by the caller. |

## See also

- [`../kernels.md`](../kernels.md) — the kernels overview
- [`graph.md`](graph.md) — the `BuiltCfg` these solvers read
- [`domains.md`](domains.md) — the `interval` and `relational` domains that ride these engines
- [`induction.md`](induction.md) — the index algebra a loop consumer builds on the same kernel
- [`pass-scheduler.md`](pass-scheduler.md) — the driver a pass body that uses these engines runs under
- [`../../sema/analyses/value-range.md`](../../sema/analyses/value-range.md) — range analysis example
- [`../../memory/ownership/flow-lattice.md`](../../memory/ownership/flow-lattice.md) — ownership flow example
