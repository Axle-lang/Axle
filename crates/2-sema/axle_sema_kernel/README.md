# axle_sema_kernel — L0 semantic construction kernel

The low-level, **language-agnostic** mechanism on which `axle_sema`
builds. It owns the machinery a semantic phase repeats; the policy
(which passes, which order, what a lattice means) stays in `axle_sema`.

Depends only on `axle_common`. References no Axle domain type
(`HirProgram`, `HirExpr`, …) — enforced by `tools/watchdogs/check_l0_purity.sh`
(rule R-09) and `tools/watchdogs/check_layers.sh`.

## Modules

- **`pass`** — the pass scheduler. `Schedule<U, S, C>` runs an ordered
  list of `PassEntry` over a unit `U`, writing into a sink `S`, gated by
  a context `C`. It provides declared-order execution, per-pass timing
  (via `axle_common::Profiler`), conditional `gate`, and a post-run
  `on_ran` hook (e.g. flipping an "analysis ran" bit). `try_new` is the
  sole constructor and rejects a table whose `requires` are unmet or
  whose labels collide — in every build profile, without ever
  re-sorting — so a live `Schedule` is well-ordered by construction. A
  pass is identified by its `&'static str` label (the label is the id,
  so there is no parallel enum to sync).

- **`dataflow`** — least-fixpoint helpers over bare `u32` node ids, for
  the "a set that only ever grows" classifications a semantic phase
  repeats. Two entry points: `grow_fixpoint(candidates, admits)` iterates
  a whole-set membership predicate to a least fixpoint; `propagate(seeds,
  successors)` is worklist reachability over a sparse edge relation. Node
  ids are `u32` and the predicate / successor relation is a caller
  closure, so nothing here names an Axle type. Termination is structural
  (the working set is append-only and bounded by the candidates).

## Consumers

`axle_sema` uses `pass::Schedule` to drive its analyses / checks /
transforms tables; `dataflow::grow_fixpoint` for `returns_owned_string`;
and `dataflow::propagate` for `may_throw` (taint along inverse call
edges).
