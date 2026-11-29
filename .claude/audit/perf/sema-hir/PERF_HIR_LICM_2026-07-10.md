# Perf HIR — LICM

> Last review: 2026-11-29

**Lens:** perf
**Scope:** `hir_passes/loops/licm/{mod.rs, invariance.rs, load_hoist.rs, first_iteration.rs}`

---

## Established facts

**Signed arithmetic wraps by default.** Codegen reads the stamped overflow verdict through one table (`axle_codegen/src/hir_codegen/ops/overflow.rs`, the module doc and `proven`): an operation proven in range carries `nsw` (or `nuw` when unsigned), and an unproven `+` / `-` / `*` takes `PLAIN_OPERATOR`, which is `Wraps`. Only `Div`/`Mod` trap by default. The LICM hoists are sound on the wrapping default.

**Div/Mod with a literal divisor outside `{0,-1}`** are total, hence hoistable (`is_hoistable_trapping_init`, `invariance.rs:129`; the cases are fixed by `test_is_hoistable_init_accepts_literal_divisor`, `invariance.rs:575`, and `test_is_hoistable_init_rejects_zero_and_minus_one_divisors`, `invariance.rs:582`); non-literal and float divisors keep the refusal.

**Memory model of the load hoist.** `record_binding_write` (`axle_hir/src/query/local_collect.rs:284`) takes its answer from the binding-reach rule `ExprWrite::binding(WriteReach::Rebinding)` (`axle_hir/src/expr/writes.rs:75`), which ignores by design the stores *through* a binding: `obj.f = …`, `arr[i] = …`, `*p = …` never enter `mutated_locals` (an `AddrOf(Local)`, on the other hand, counts as a write). `body_writes_memory` (`invariance.rs:224`, consumed by `licm/mod.rs`) is the under-approximation that replaces the missing alias analysis: refuse any load hoist as soon as the body contains a place store, a call, a `&x`, or an allocation. Deliberately coarse — a false positive costs a missed hoist, a false negative reads a stale value. Consequence: `px[i] = …` does not benefit from the hoist; the accumulator `sum = sum + s * f(i)` (locals only) does.

---

## Status per finding

| # | Finding | State |
|---|---|---|
| P3-b | Loop header expressions: the `while` condition and the `for-of` iterable (named `ForIn` in this sheet) | **OPEN** |
| — | Invariance across a pointer store | **BLOCKED** — no alias analysis |

Chains of invariants are settled in one top-down pass (`pull_invariants` removes the hoisted local from `deps.body_decls` as the scan proceeds). The `do-while` and the C-style `for` hoist, by extending `invariance::collect` to the `init` / `update` slots (`pull_for_loop_invariants`, `licm/mod.rs:277`); locked by `test_invariant_let_is_hoisted_before_do_while` (`licm/mod.rs:1076`), `test_do_while_variant_operand_blocks_hoist` (`licm/mod.rs:1092`) and the `ForLoop` tests.

---

## What the pass already covers

**Invariant sub-expressions.** A hoistable pure-arithmetic sub-expression **buried in** a top-level statement that is still variant is extracted into its own pre-header temporary; this is locked by `test_invariant_subexpr_extracted_from_a_larger_variant_term` (`licm/mod.rs:1350`), and driven by `operands_all_external` (`invariance.rs:243`). The minting goes through `LocalMinter::for_function` — never `max(f.locals) + 1`, which would alias a `for-of` induction bound to a phi without a `HirLocal` (see the minting invariant in the `CSE_GVN` sheet). Reusing the internals of `cse` stays excluded: `replace_keys`, `fresh_local` and `make_decl` are **private to `Cse`** and hard-code the name `"_cse"` (`redundancy/cse/mod.rs`).

**Pure non-throwing calls.** A `Call` to a top-level function proven pure (`memory(none)`) and non-throwing joins the hoist of the whole `let` (`is_hoistable_call`, `invariance.rs:293`), still guarded by `body_writes_memory` — a pure call cannot move if the body writes memory that the *caller* could observe through an alias that `record_binding_write` does not see.

The prerequisite that blocked this last point is lifted, but not the way the sheet anticipated. `CallEffect` (`axle_hir/src/expr/call_effect.rs:107`) **still carries no** memory effect — none of its fields is one (`tail_position`, `preserves_caller_locals`, `site`, and the buffer, return and vector facts) — and purity remains a **per-function** fact in `HirProgram::purity : HashMap<FunctionId, PurityInfo>` (`axle_hir/src/program/hir_program.rs:179`). What changed is access: `run` now takes `&mut HirProgram` (`licm/mod.rs:94`), runs `hir_analyses::purity::run` and `may_throw::compute` itself, and takes a **snapshot** of them that it passes as `HoistFacts { purity, may_throw }`. The snapshot does not survive the pass: `run_analyses`, which runs afterwards, recomputes the official stamps on the final HIR, and that version is what codegen reads.

---

## What remains

**Loop header expressions.** `Licm::hoist` routes the `for-of` body, the C-style `for` header slots, and the `while` / `do-while` bodies through `pull_invariants` and `pull_for_loop_invariants` (`licm/mod.rs:170-202`). The `while` condition and the `for-of` iterable are outside those walks and are not hoisted. This sheet and the ledger (§6.4) call the gap `ForIn`; the HIR has no `ForIn` variant (`HirStmtKind` names `ForOf`, `ForLoop`, `While`, `DoWhile`).

**Invariance across a pointer store.** Still behind the coarse veto `body_writes_memory`, for lack of an alias analysis — a `px[i] = …` in the body forbids every load hoist, including those a provenance oracle would allow. The same missing prerequisite as F3 of the `CSE_GVN` sheet.

---

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| Loop header expressions (`while` condition, `for-of` iterable), named `ForIn` in the ledger | Not started | `hir_passes/loops/licm/mod.rs` (`hoist`, `hoist_condition_loop`): the header is outside the body walk. Ledger wording needs a fix (it names `ForIn`, which is no HIR variant) | §6.4 |
| Load hoist across a pointer store | Not started | `licm/load_hoist.rs`, behind a stamped disjointness fact (none exists yet) | §6.4 |
