# axle_sema_kernel — L0 semantic construction kernel

The low-level, **language-agnostic** mechanism on which `axle_sema`
builds. It owns the machinery a semantic phase repeats; the policy
(which passes, which order, what a lattice means) stays in `axle_sema`.

Depends only on `axle_common`. References no Axle domain type
(`HirProgram`, `HirExpr`, …) — enforced by `tools/watchdogs/check_l0_purity.sh`
(rule R-09) and `tools/watchdogs/check_layers.sh`.

## The membership rule

**Mechanism a static analysis repeats, expressed without naming a language.**
Abstract domains, fixpoint engines, the graphs a flow-sensitive walker runs
over, the scheduler that drives them, the justification an engine reports beside
its answer. What you would reach for to build a linter, a verifier or an
abstract interpreter — never to produce code.

The rule is written here because R-09 alone does not decide membership.
`check_l0_purity.sh` asks "does it name an Axle type", and a great deal that
answers *no* still does not belong: a record-layout solver names none and proves
nothing about a program either — it computes a target's arithmetic, so it lives
with the other target arithmetic in `axle_common::layout`, beside
`strength_reduce` and `target`.

The other half of the pairing is `axle_hir_facts`: this crate holds mechanism
that names no program, that one holds facts derived *from* a program. Neither
holds a pass.

## Modules

- **`pass`** — the pass schedulers, sharing one ordering walk
  (`order::check_order`). A pass is identified by its `&'static str`
  label (the label is the id, so there is no parallel enum to sync), and
  `try_new` is the sole constructor of both schedulers, so a live one is
  well-ordered by construction — in every build profile, without ever
  re-sorting.

  `Schedule<U, S, C>` runs an ordered list of `PassEntry` over a unit
  `U`, writing into a sink `S`, gated by a context `C`: declared-order
  execution, per-pass timing (via `axle_common::Profiler`), conditional
  `gate`, and a post-run `on_ran` hook (e.g. flipping an "analysis ran"
  bit). It is the phase-level driver, for passes whose results only
  accumulate.

  `Pipeline<U, S, C, Inv>` is the program-level driver, for passes that
  **rewrite** the unit — and it is the one that invalidates. A pass
  implements `ScheduledPass`, whose two methods are both required: it
  declares what it destroys (`invalidates`) and reports whether it
  destroyed anything (`Changed::Yes` / `Changed::No`). The driver, not
  the pass, applies the caller-supplied `ApplyInvalidation` after every
  changed run, so a stale fact cannot survive a rewrite because someone
  forgot a call. `Changed` leans one way on purpose: a `Yes` that
  changed nothing costs one recomputation, a `No` that changed something
  is a miscompile. `run_to_fixpoint` repeats the table until a round
  rewrites nothing and refuses with `NotConverged` rather than looping,
  and both entry points return a `PipelineReport` (runs and changes per
  pass) beside the profiler samples.

  Ordering carries three edge kinds: `requires` (positive), `provides`
  (the labels a wrapper entry re-exports from the sub-schedule it drives,
  so a dependency can cross a phase boundary) and `forbids` — the
  negative precondition, "this pass must run *before* that one, because
  that one erases the shape it matches on".

- **`dataflow`** — the fixpoint engines and the `Lattice` interface they
  compose with. Upward, from "nothing proven": `grow_fixpoint(candidates,
  admits)` iterates a whole-set membership predicate to a least fixpoint,
  `propagate(seeds, successors)` is worklist reachability over a sparse
  edge relation, `iterate_to_fixpoint` folds an arbitrary lattice under a
  caller step and a hard cap, and `forward_dataflow_widened` solves a
  per-node state over a CFG with delayed widening (terminating by
  construction). Downward, for facts that are mutually inductive with no
  base case a least fixpoint could bootstrap: `gfp` refines a candidate
  set to its largest self-consistent subset, and `loop_invariant` applies
  the same guess-and-verify around a loop. `lattice` holds `Lattice`,
  `MapLattice` (canonical-⊤, deterministic iteration) and `Lifted` (the
  ⊥-lift that models reachability).

- **`graph`** — the structures a flow-sensitive analysis runs over:
  `cfg::CfgGraph` (the predecessor accumulator), `structured::StructuredCfg`
  (the loop-frame / `break`-`continue` / exit discipline of lowering
  structured source into it), and `dominators` (the immediate-dominator
  tree derived from it).

- **`interval`** — the integer interval domain. `Interval` is `[lo, hi]`
  over `i128` with ∓∞ sentinels and an explicit ⊥, plus the join / meet /
  widening lattice and the monotone arithmetic transfers. All arithmetic
  saturates to the sentinels rather than wrapping: an abstract bound that
  overflows is "unbounded on that side", which is sound.

- **`relational`** — the difference-bound domain: the between-variables
  layer `interval` cannot express. `Dbc` is a sparse set of constraints
  `hi − lo ≤ c` over opaque `u32` keys, never eagerly closed; the
  transitive answer is computed lazily by a hop-capped Bellman–Ford
  (`query_diff` for one pair, `relax_from` for a whole row at once).
  Beside it: the zone transfers that move a state along a program
  (`tighten` / `forget_keys` / `eliminate_key` / `shifted_edges` /
  `lower_edges` / `pin_pairs` / `scale_bound`), the interprocedural
  summarize / rename / instantiate trio, and `KeyIntern` — the term →
  key table with a reserved sentinel, a hard cap and deterministic
  iteration.

- **`bounds`** — the proof obligation an indexed access poses:
  `0 ≤ index < bound` (`Obligation`), discharged by `discharge` from the
  `interval` **and** `relational` stores at once, over one shared key
  space. Both halves reduce to a single primitive, `diff_ub` — the
  tightest bound on `hi − lo`, the *minimum* of what the two stores say —
  so a term bounded above by one and below by the other is bounded here,
  which neither domain concludes alone. Key `SENTINEL_KEY` is the
  constant zero, which is what lets a three-term index (`base + shift`)
  be answered by splitting the sum, and a plain non-negativity proof be
  carried as the ordinary interval `[0, +∞)` rather than a boolean
  consulted beside the query.

- **`ownership`** — the exactly-once release discipline. `Backings`
  collapses every name that reaches one piece of storage onto a single
  `BackingId`, and `ReleaseLedger` files at most one release against
  each, carrying the plan its allocation determined. A second filing is
  **refused** (`Claim::Held`) rather than created, and storage released
  outside the ledger is withheld from filing whichever order the two
  facts are discovered in — so a double free stops being a defect a
  producer must remember to avoid and becomes a state the structure
  cannot hold.

- **`provenance`** — `Why` and `Proven`, the justification an engine
  reports beside its answer, so a caller can tell an exhausted hop
  budget from a fact nothing bounds from a store that contradicts
  itself. Three refusals a bare `false` collapses into one, and the
  distinction is the difference between "raise the budget" and "this
  cannot be proven".

- **`scope`** — the lexically-scoped shadowing key→value stack
  (`ScopeStack`): push/pop a nested frame, inner bindings shadow outer,
  clear-across-all-frames on invalidation — the discipline a
  flow-sensitive walker repeats for every scoped fact.

- **`error`** — `KernelError`, the one refusal every engine returns, so
  a caller composing several of them propagates with `?` instead of
  reconciling three error types. Carries the message table and the
  recommended numeric defaults.

## Consumers

`axle_sema` uses `pass::Schedule` to drive its analyses / checks /
transforms tables; `dataflow::grow_fixpoint` for `returns_owned_string`;
`dataflow::propagate` for `may_throw` (taint along inverse call edges);
`interval` under `hir_analyses::range`; and `graph` + `relational` +
`bounds` under `hir_analyses::relational`, whose per-function CFG solve
and whole-program greatest fixpoint are policy over exactly these parts.
