# Pass scheduler — `Schedule` and entry validation

`axle_sema_kernel::pass` — ordered list execution with timing and gating.

`Schedule<U, S, C>` runs an ordered list of `PassEntry` over a unit `U`,
writing into a sink `S`, gated by a context `C`. It provides declared-order
execution, per-pass timing (via `axle_common::Profiler`), a conditional `gate`,
and an `on_ran` post-run hook (e.g. flipping an "analysis ran" bit). A pass is
identified by its `&'static str` label — the label *is* the id, so there is no
parallel enum to keep in sync.

## Entry invariant: well-ordered by construction

`Schedule::try_new` is the sole constructor and rejects a table whose `requires`
(declared predecessor labels) are unmet or whose labels collide — in every build
profile. The scheduler never re-sorts: order is authored, not inferred, so the
intermediate unit stays byte-stable.

A schedule only exists well-ordered. This invariant is maintained by:
- `requires` validation: every predecessor label must be present and must run before this pass
- label collision detection: no duplicate labels
- compiled into the type: once constructed, a `Schedule` is known good

`axle_sema` builds its checks / transforms / analyses tables on top; the
blocking-check order lives as data in `.claude/docs/sema/pipeline/overview.md`
and is run by this scheduler.

## See also

- [`../kernels.md`](../kernels.md) — the L0 kernels overview
- [`../crate-layout.md`](../crate-layout.md) — R-09 (L0 purity)
- `crates/0-base/axle_sema_kernel/src/pass/mod.rs` — implementation
