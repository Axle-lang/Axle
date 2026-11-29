# Review of exceptions / unwind / async teardown — `codegen` + `sema`

> **Campaign**: 19 June 2026. **Still open, verified against the tree on 9 August 2026.**
> **Severity**: correctness (memory safety on the error path) — high.
> No active bug was proven: this report **maps the load-bearing invariants** and what verifies them.

> Last review: 2026-11-29

The model is unchanged: polling, not `invoke`/`landingpad`. A `throw` writes
`(ptr, class_id)` into thread-locals and raises a flag; every user call is followed by a
poll `axle_has_exception`, unless the callee is proven `nounwind`.

The second invariant has gained its guards since the campaign: the unwind cleanups are
stamped per call site (the `unwind_cleanups` field, `crates/0-base/axle_hir/src/expr/call_effect.rs:189`,
carried on the node by `drop_insertion` itself — `hir_passes/memory/drop_insertion/driver.rs`:
`unwind_stamps` at `:65`, the `stamp_node_unwind_cleanups` call at `:91`), and the corpus
has the sample that observes them at run time
(`compile_pass/exceptions/l3d_unwind_cleanup_releases_owned_local.axle`). What remains is
the known fragility of the table keyed by `HirNodeId` — an entry does not follow a cloned
subtree — recorded in the live ledger (`.claude/roadmap/reference.md`). `async_lowering` is
the only consumer that guards against it explicitly, by re-keying its snapshots across the
cloned subtrees with an assertion (`hir_passes/concurrency/async_lowering/`).

---

## Invariant A — "every call that may throw is followed by a poll"

It is the most insidious, because its violation is **silent**: if `may_throw` produces a
false negative, codegen does not insert the poll, and the exception raised by that call is
never collected — the `catch` does not run, with no diagnostic whatsoever.

The polarity is the heart of the problem: an absent or `false` `may_throw` verdict **drops**
the poll. The analysis must therefore be conservative by construction — unknown target,
indirect call, trait dispatch, unannotated `native fn`, function not yet reached by the
fixed point: any doubt is `true`. The live ledger carries the finding in its actionable form
(`.claude/roadmap/reference.md:338`, `CONTRACT_EFFECTS_MAY_THROW` F3): it is necessary to
**assert that `may_throw` has run** before codegen, otherwise an analysis that did not run
reads exactly like an analysis that concluded "does not throw".

What is still missing is the other form in which the fixed point can lose the edge: a throw
that **really crosses** a trait dispatch and lands in a `catch`.
`compile_pass/oop/trait_dispatch_throwing_impl_keeps_poll.axle` pins the survival of the poll
above a vtable one of whose implementers throws, but its header itself says that the receiver
that runs never throws.

> **Re-verified on 14 September 2026.** Invariant C has gone: the coroutine teardown that
> releases only the `string` fields is open in the live ledger (`roadmap/bugs.md` §0.0), with
> the test shape this report brought. On invariant A, the actionable half is done —
> `assert_analyses_ran` asserts `may_throw` — and two clauses survive: the call that runs the
> assertion is `#[cfg(debug_assertions)]` only (`assert_invariants`,
> `crates/2-sema/axle_sema/src/hir_builder/pipeline/clean_program.rs`), `may_throw_for` still
> answers `false` for an unplayed analysis, and no `compile_pass` sample makes a `throw` cross
> a trait dispatch into a `catch`.

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| `may_throw_for` answers `false` for a function the analysis did not reach, so the poll is dropped (the assertion covers the program-wide bit, not this per-function answer) | Not finished | `HirProgram::may_throw_for`, `crates/0-base/axle_hir/src/program/query/queries.rs` | CONTRACT_EFFECTS_MAY_THROW F3 (`reference.md`) |
| A `throw` that crosses a trait dispatch into a `catch` has no `compile_pass` sample | Not started | `tests/samples/compile_pass/oop/` | CONTRACT_EFFECTS_MAY_THROW F3 (`reference.md`) |
| Coroutine teardown releases only the `string` fields | Not finished | the async teardown (`async_lowering`, frame drops) | bugs.md §0.0 |
