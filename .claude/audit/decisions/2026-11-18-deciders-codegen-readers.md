# Deciders and readers in codegen — 2026-11-18

> Last review: 2026-11-29

Region: `crates/3-codegen/axle_codegen/**`, `crates/3-codegen/axle_codegen_kernel/**`.
Read-only audit. The contract held against: sema decides, codegen transcribes
(CONV-001…004, 028).

`axle_codegen_kernel` imports nothing from `axle_hir` (grep: 0 hits), so it can
hold no HIR decision by construction. Every finding below is in `axle_codegen`.

## Findings still open

Rows 1–14 of the original table are closed: each codegen read was replaced by a sema stamp that
codegen now reads. The rows that remain are the deliberate no-change decisions.

| # | decision / fact | codegen site | inputs read | why it stays | risk |
|---|---|---|---|---|---|
| 15 | refcount atomicity at stamp-less sites | `read/memory.rs:16` | `RefcountAtomicity::of_class` over `thread_local_shared_classes` | the rule is in `axle_hir` (shared door); codegen applies it | `None` class → `Atomic` (safe side) |
| 16 | zero-init policy | `read/class/policy.rs:38` | `requires_zero_init.get(id).unwrap_or(true)` | default keeps the `memset` | perf only |
| 17 | branch hints | `read/program.rs:58,67` | `cold_if_arms`, `branch_predictability` (HirNodeId) | a miss means no hint | perf only |
| 18 | purity / termination absent | `read/function.rs:317,326` | `FunctionId`-keyed maps | a miss means no attribute | perf only |

### Defaults that choose (direction)

| site | default | conservative toward |
|---|---|---|
| `read/local.rs:23` `slot_class` | `Alloca` | correct shape; costs SSA |
| `alloc/abandoned.rs:41` `owed` (`unwind_owner` absent) | no release | leak, never UAF |
| `read/class/policy.rs:23,38` | keep header / keep memset | correctness |
| `read/program.rs:90,110` | absent ⇒ keep guard | correctness, but a *present* wrong entry is unchecked |
| `read/function.rs:265` `may_throw_for` | native/unknown ⇒ throws | correctness (keeps the poll) |

Rows 15–18 and the defaults run the safe direction: a miss costs performance or a missing
optimisation, never correctness. No change is planned for them.
