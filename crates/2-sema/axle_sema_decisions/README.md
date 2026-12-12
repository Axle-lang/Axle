# axle_sema_decisions

The decision journal: what each pass of sema concluded at a site, and what it
refused.

| | |
|---|---|
| **Layer** | L2 — analysis |
| **Depends on** | `axle_common` (the journal mechanism), `axle_hir_core` (ids, `Reason`) |
| **Written by** | `axle_sema_passes` |
| **Read by** | `axle_cli` (the `--emit` reports and the decision checks), `axle_mcp` (`axle_why`, `axle_trace`) |

## What a decision is

A stamped fact says what holds. It does not say why an optimisation did not
apply: a default left in place reads the same as a pass that never looked.

A `Decision` answers that. It names the pass, the function, the node, and:

| Field | Holds |
|---|---|
| `subject` | the axis that was asked (`Subject`), a closed enumeration |
| `outcome` | `Applied(Reason)`, or `Declined(Blocker)` naming the premise the pass lacked |
| `detail` | the obligation as it was posed |

`Blocker::what_would_unblock` says what would supply the missing premise.

## Recording

```
pass ──► record(|| Decision { … })
              │
              ├── a recorder is live on this thread ──► the closure runs, the decision is logged
              └── nobody listens ─────────────────────► the closure never runs
```

`recorder()` opens the log for the current thread and returns it as a guard;
`recording()` asks whether one is open.

## Why it is not in the vocabulary

The journal belongs to a compilation run, not to the program. It is not a
field of `HirProgram`, and no type of `axle_hir_core` or `axle_hir` names it.

`tools/watchdogs/check_layers.sh` holds both edges.

## The enumerations stay honest

Two passes of `axle_internal_lint` refuse a `Subject` or a `Blocker` variant
that no pass of sema produces:
`crates/7-dev/axle_internal_lint/src/passes/subject_has_a_producer.rs` and
`crates/7-dev/axle_internal_lint/src/passes/blocker_has_a_producer.rs`.

Design: [`docs/internal/sema/analyses/decision-journal.md`](/docs/internal/sema/analyses/decision-journal.md).
