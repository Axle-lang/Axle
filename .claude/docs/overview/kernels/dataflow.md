# Fixpoint engines — language-agnostic solver skeletons

`axle_sema_kernel::dataflow` — the reusable iterative solvers every analysis repeats.

| Engine | Direction | Terminates by | Argument | Outcome |
|---|---|---|---|---|
| `grow_fixpoint` | forward | bounded working set | membership predicate | `Vec<u32>` (all members) |
| `propagate` | backward | sparse traversal | successor relation | reachability set |
| `worklist` | forward | iteration cap | transfer + lattice | state + convergence flag |
| `iterate_to_fixpoint` | forward | iteration cap or fixpoint | step function | (state, round count, converged?) |
| `forward_dataflow` | forward | height + 1 rounds | CFG (built via `graph::build`, edges added by `add_edge`) + meet + transfer | final state |
| `forward_dataflow_converged` | forward | height + 1 rounds | CFG + meet + transfer | (state, converged?) |
| `forward_dataflow_widened` | forward | iteration cap | CFG + meet + transfer + widening | final state |
| `refine_greatest_fixpoint` | backward | bounded candidate set | check predicate | refined candidates |
| `refine_greatest_fixpoint_batch` | backward | bounded candidate set | check predicate | refined candidates (batched) |
| `assume_verify_loop_invariants` | forward | iteration cap | candidate + verify | surviving candidates |

## `grow_fixpoint` — least fixpoint of membership

Least fixpoint of a monotone whole-set membership predicate. The working set is
append-only and bounded by the candidates, so it runs at most `candidates.len()`
productive rounds regardless of the predicate. Termination is *structural*.

Consumer: `returns_owned_string`.

## `propagate` — worklist reachability

Worklist reachability over a sparse edge relation; each node enqueued once,
`O(nodes + edges)`. Consumer: `may_throw` taint along inverse call edges.

## `worklist` — general fixpoint

The general fixpoint: re-evaluates only the nodes a change can reach, and
returns an **outcome** rather than a bare result. A round-based solver
recomputes every node each round whether or not anything it reads moved; a
worklist re-queues a node only when one of its inputs changed.

The outcome is load-bearing — the solver carries a proved iteration bound, and a
run that hits the cap returns "not converged" instead of a partial answer that
reads like a converged one. A consumer that treats an unconverged lattice as a
proof is exactly how an elision gets emitted on a fact nothing established.

## `nodes_on_cycle` — recursion detector

Which nodes lie on a directed cycle (a recursion / feedback-loop test);
iterative DFS per node. Consumer: the "always inline" stamp excluding
recursive definitions.

## `iterate_to_fixpoint` — bounded monotone fold

A bounded monotone fixpoint over an arbitrary lattice `S: PartialEq`, folding
`step` until a round leaves the state unchanged or the cap elapses. Returns the
state, the round count, and whether it converged. Hitting the cap is sound — the
caller receives the last widening, never a half-updated state.

## Forward dataflow family

### `forward_dataflow` — base solve

A forward dataflow fixpoint over an explicit CFG given by predecessor adjacency:

```
forward_dataflow(preds, entry, init, meet, transfer, max_iters)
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
terminates.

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
- `crates/0-base/axle_sema_kernel/src/dataflow/mod.rs` — implementation
