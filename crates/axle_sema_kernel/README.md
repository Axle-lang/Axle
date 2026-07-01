# axle_sema_kernel — L0 semantic construction kernel

The low-level, **language-agnostic** mechanism on which `axle_sema`
builds. It owns the machinery a semantic phase repeats; the policy
(which passes, which order, what a lattice means) stays in `axle_sema`.

Depends only on `axle_common`. References no Axle domain type
(`HirProgram`, `HirExpr`, …) — enforced by `tools/check_l0_purity.sh`
(rule R-09) and `tools/check_layers.sh`.

## Modules

- **`pass`** — the pass scheduler. `Schedule<U, S, C>` runs an ordered
  list of `PassEntry` over a unit `U`, writing into a sink `S`, gated by
  a context `C`. It provides declared-order execution, per-pass timing
  (via `axle_common::Profiler`), conditional `gate`, a post-run `on_ran`
  hook (e.g. flipping an "analysis ran" bit), and `validate_order` — a
  debug tripwire that checks each pass's `requires` appear earlier
  without ever re-sorting. A pass is identified by its `&'static str`
  label (the label is the id, so there is no parallel enum to sync).

- **`dataflow`** *(added in a later step)* — a monotone fixpoint engine:
  a generic `Lattice` / `Transfer` / `solve` over a graph (CFG or call
  graph), returning the stable per-node states plus convergence metrics.

## Consumers

`axle_sema` uses `pass::Schedule` to drive its analyses / checks /
transforms tables, and `dataflow::solve` for its genuine monotone
fixpoints (`may_throw`, `returns_owned_string`, ownership flow).
