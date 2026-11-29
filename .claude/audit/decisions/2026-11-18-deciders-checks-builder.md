# Deciders scan — `hir_checks/**` and `hir_builder/**` (2026-11-18)

> Last review: 2026-11-29

Scope: one question answered by several deciders. Read-only. Sibling of
[`2026-11-17-ownership-decision-centre.md`](2026-11-17-ownership-decision-centre.md).
Severity: **S1** miscompile / UAF / double free, **S2** wrong or missing
diagnostic or leak, **S3** perf.

Rows whose fix is in the tree are removed. The open items are in the
`Limits / Uncabled` table.

---

## 1. Fact table

| # | Fact (plain words) | Deciders | Carrier | Readers | Duplicates | Risk |
|---|---|---|---|---|---|---|
| F3 | `return <float>` into an integer slot | `hir_checks/types/return_type.rs:86` and `hir_builder/ctx/diagnostics.rs:99` (call arguments) give `implicit_float_to_int_forbidden`; let, store, compound assignment and `++` / `--` reach the generic mismatch (no call to the dedicated factory at those doors, 2026-11-29 grep) | none | diag text | two diagnostics for one refusal | S2 (text). **Open**, see Limits |
| F5 | Callee consumes argument *i* | `axle_hir_facts::ownership::retention::OwnershipFacts::consumes_arg` (single) — read by `ownership/flow/transfers.rs:52`, `ownership/receiver_move.rs:212` | facts value | E0501/E0765 | none — good model | — |
| F12 | Function terminates | `axle_hir::control_flow::HirBlock::terminates` — `flow/reachable_return.rs:27` and `drop_insertion` | shared method | E0009 | none — good model | — |
| F13 | Catch covers thrown class | `ThrownChain::is_covered` / `HirProgram::catch_closure` (`exception_check.rs:23`) | by `TypeId` | E0005, codegen catch | shared | — |
| F14 | Callee charged for its `!` set at `new` | `exception_check.rs:171` (`allocation_ctor_fid` else class first ctor) | stamp on node | E0005 | flow's raise-site at `walk/expr.rs:380` reads the same stamp | — |
| F15 | `own self` receiver runs user `drop()` | `receiver_move.rs:89` reads `param.ownership.retains_argument()` + `finalization.runs_user_code()` | declared | E0788 | declaration, not a callee verdict — fine | — |

Remaining `_ =>` arms in the region, not yet classified as decider or delegate:
`exceptions/exception_check.rs:193`, `flow/bool_condition.rs:52`,
`types/range_check.rs:76`, `unsupported_features.rs:143`. (`ownership/flow/transfers.rs:347`
was not found at that line.) No ledger entry covers them; see the `Limits` table.

Setters: no check in the region stamps a field (checks return diagnostics), so
CONV-040 has no subject here. The one fact this scan named that is stamped, the
may-raise set, is written by `HirFunction::set_escapes` (`axle_hir/src/program/model/function_methods.rs:247`)
from `hir_analyses::may_throw`.

Codegen / LSP: no re-derivation of the consumption, throws or may-raise facts found (`Grep` for
`is_assignable|is_subclass_of|retains_argument|throws.` over `3-codegen`,
`5-*`, `6-tools`); the LSP reads `throws` only to render it.

---

## 2. Ranked consolidation

| Rank | Single decider | Removes | Guard |
|---|---|---|---|
| 2 | **One CFG reading for the checks**: the flow walkers walk `axle_hir_facts::cfg::descent` (loop frames, break/continue, do-while, try edges) and keep only their transfer function | F9 + F10: six hand-rolled loop/try models, the do-while header-first vs body-first split | a do-while + `break` + `catch` sample per check (E0505, closeable, E0010, E0740) |

Rank 2 is open. Loop order, test and exit come from
`axle_hir_facts::cfg::loop_parts::LoopParts`, and the jumps from
`axle_sema_kernel::dataflow::loop_jumps` (also used by the ownership and Closeable
walks). The flow walkers do not walk `cfg::descent`, and the ownership flow is
still a tree walk. Ledger: §399 and §22.4.

---

## 3. Design decisions that hold

- **A catch entry has three policies, one per lattice question.**
  `HandlerLattice::HANDLER_ENTRY` (`axle_sema_kernel/src/dataflow/handler_entry.rs`)
  names the state a handler starts from. `JoinOfRaisingSites` serves the ownership
  walk (a may-consume question). `AfterEveryRelease` serves Closeable, optimistic on
  purpose so a `close()` written after a call that may throw is not refused; `try (…)`
  is the form that covers it. `StartOfTheBlock` serves the assignment flow, the safe
  side of a must question. Moving Closeable to the raise-site join would refuse
  programs its page accepts by design.
- **A loop is a cycle.** `cfg::loop_parts::LoopParts` decides test order and exit for
  every check. `cfg::descent` models a `do … while` header-first, which loosens only
  must-questions and dominance queries.
- **A jump belongs to its own loop's body.** `LoopJumps`
  (`axle_sema_kernel/src/dataflow/loop_jumps.rs`) is the one collector read by the
  ownership, Closeable and assignment walks. A `break` or `continue` in a `for` test
  or update leaves the enclosing loop. `async_rules` keeps its own statement walk,
  because E0721 reads the whole statement, not the cycle.
- **"May raise" has one stored carrier.** `HirFunction::escapes`, written by
  `set_escapes` and read through `may_throw()`. The check window cannot read it,
  since the analysis runs after the checks, so `cfg::unwind::raises_into_a_handler`
  reads the declared `!` set. `callee_may_raise` errs toward keeping the edge: native,
  async and carried bodies answer `true`, because the stdlib's lenient `!` sets live
  there.
- **Alias tracking is one tracker with two readings.** `PlaceAliases`
  (`hir_checks/ownership/place_aliases.rs`) clears an alias only on a path that cannot
  be skipped. The field reading (`field_aliases`) takes the place every write binds
  the local to.
- **A constructor tie is refused, not ranked.** Two constructors that fit the same
  arguments give E0774 by design. The fit of one argument to one parameter, null
  layer included, is `resolution::arg_compatibility`, the one door that method
  overloads and `new` both read.
- **Open question, no sample yet.** How `drop_insertion` places the releases a `break`
  owes from a `for` update is not pinned by a sample. The rule is
  `reach_update_blocks` (`hir_passes/memory/drop_insertion/walk/block_tail.rs:140`), which runs
  after the loop frame closes (`walk/stmt.rs`).
- **The sound single deciders.** `OwnershipFacts::consumes_arg` (F5),
  `HirBlock::terminates` (F12), `ThrownChain::is_covered` (F13), the constructor stamp
  `allocation_ctor_fid` (F14) and `runs_user_code` on an `own self` receiver (F15).
  Each answers one question for every reader.

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| F3: a float→integer refusal at `let`, `=`, compound assignment and `++` / `--` gets the generic mismatch; the dedicated text is only at call arguments (`hir_builder/ctx/diagnostics.rs:99`) and at `return` (`hir_checks/types/return_type.rs:86`) | Not finished | `slot_fit::fit_to_declared_slot` (`hir_builder/expr/coerce/slot_fit.rs:67`), the one door all seven slot sites already call | §902 (staged) |
| Rank 2: the flow walkers do not walk `axle_hir_facts::cfg::descent`; the ownership flow is still a tree walk over the statements | Not finished | `cfg/descent.rs` (`descend`), which `drop_insertion::local_cfg` and `loop_bounds_hoist` already drive | §399 (`refactor.md:L1492`), §22.4 (`refactor.md:L394`) |
