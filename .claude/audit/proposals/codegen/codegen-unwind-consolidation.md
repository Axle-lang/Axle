# `axle_codegen` consolidation — leftover of the unwind chain

> **VIABLE, reduced** — the teardown order is data that `return` and `throw` share
> (`hir_codegen/ctx/cleanup/steps.rs`, the `STEPS` table), and `stmt/break_continue.rs`
> (`unwind_to_loop_edge`) emits the same steps in the same order. What remains: a copied FFI-string
> release helper, a dead state on the sema side, the ownership probe of a parameter-array alias,
> and the mechanical guard that would stop the loop from drifting away from the list.

> Last review: 2026-11-29

## Context

The aim is to remove **silent divergences in the memory zone** — the class of defect that survives
linters and produces a double-free or a leak months later — and to turn the documented invariants into
machine guarantees: one ordered cleanup path, one helper per resource, locked by watchdogs.

The ordered list exists for **function** exits. The **loop** exit does not consume it: its floors are
those of the loop and it must first run its `finally` blocks, then calls the same emitters by hand. The
comment of `steps.rs` asks that a step added to the list also be added to `unwind_to_loop_edge` at the
same position — an obligation that nothing verifies.

---

## Step 1 — Low-level helpers, strictly identical IR

1. **`emit_string_free(cg, ptr)`.** The pattern
   `RuntimeCall::new(cg, symbol::STRING_FREE).arg_ptr(ptr).build(LL_FFI_STR_FREE_CALL)`
   is copied in several sites: `stmt/cleanup.rs` (`lower_string_free`), `ctx/cleanup_chain.rs`
   (`free_owned_ffi_slot`), `alloc/array_free.rs` (`emit_free_string_slot`), `stmt/drop_enum.rs`,
   `concurrency/discard.rs`. One single helper, consumed by all of them.
2. **Remove the dead `DiagnosticToggle` state.** The enum, the field `PipelineConfig::diagnostics`, the
   write in `for_lsp` and the associated test (`crates/2-sema/axle_sema/src/hir_passes/pipeline.rs`) have
   **no reader** — only writes.

→ **Identical IR**: all `compile_pass` / `compile_fail` unchanged.

---

## Step 2 — The loop consumes the list

`unwind_to_loop_edge` emits `emit_finallies_above_depth`, `emit_cleanups_above_depth`,
`emit_owned_ffi_string_frees_above_depth`, `emit_caught_exception_frees_above_depth`, then
`emit_arena_scope_exit`, with the floors of the `LoopContext`. Make `steps::emit` take floors
(`Bound ∈ { All, AboveSnapshot(LoopUnwindSnapshot) }`, the snapshot already carried by `LoopContext`:
`cleanup_depth` / `ffi_string_depth` / `caught_exception_depth` / `arena_mark`) so that the three exits
read the same table, and a step added later cannot be forgotten on the loop side.

**Fixture + IR test**: `synchronized(m) { let s = <ffiString>; if c { break; } }` and a `--emit=llvm`
test under `crates/6-tools/axle_cli/tests/integration/`, asserting the order `mutex-unlock` then
`STRING_FREE`, modelled on `bool_store_width_ir.rs`. It must be red when `unwind_to_loop_edge` reorders
its calls.

---

## Step 3 — Ownership probe: a non-`own` alias of a parameter array

Write a probe fixture `let a : T[] = param;` and observe the verdict of the ownership checker
(`crates/2-sema/axle_sema/src/hir_checks/ownership/flow/`, E0504):

- **Rejected** ⇒ covered upstream: freeze it with a new `compile_fail` sample under `tests/samples/compile_fail/ownership/` (no `alias_param_array.axle` exists in the tree)
  (header `// EXPECT_ERROR: E0504`, beside `own_from_borrow.axle` and `edge_own_arg_from_borrowed.axle`,
  which lock the neighbouring cases).
- **Accepted** ⇒ cross-boundary double-free / use-after-free: remove the cleanup of the parameter alias in
  `hir_passes/memory/drop_insertion/` (parameters are never registered — the origin must be treated as
  non-collapsible / non-owned) and freeze it with a `compile_pass/`.

---

## New watchdogs — `tools/watchdogs/check_*.sh`

Each gate arrives with its reject fixture **and** its accept fixture under
`tools/watchdogs/fixtures/<gate>/`, wired into `tools/watchdogs/test_watchdogs.sh`; the pattern is written
against the **formatted** shape of what it forbids (a long chain that rustfmt splits over three lines
escapes a single-line grep). Listed in CONVENTIONS.md §11.

- `check_single_unwind_chain.sh`: forbids any direct call to `emit_cleanups_above_depth` /
  `emit_owned_ffi_string_frees_above_depth` / `emit_finallies_above_depth` **outside** the module that
  holds the list (after step 2) → forces the passage through it.
- `check_refcount_release_single.sh`: forbids the pattern `icmp eq …, 1` + `SHARED_FREE` **outside**
  `alloc/refcount/dec.rs::emit_refcount_dec_with_drop`, which is today the producer of the last-drop
  diamond (`alloc/array_free.rs` delegates to it).

Reuse `tools/watchdogs/lib/test_boundary.sh` to exclude the `#[cfg(test)]` modules.

---

## Key files

| Zone | Files |
|---|---|
| List (step 2) | `hir_codegen/ctx/cleanup/steps.rs`, `stmt/break_continue.rs`, `ctx/emit_state.rs` (`LoopContext`), `ctx/scope_stacks.rs` |
| Helpers (step 1) | `hir_codegen/stmt/{cleanup,drop_enum}.rs`, `alloc/array_free.rs`, `ctx/cleanup_chain.rs`, `concurrency/discard.rs` |
| Sema (step 1.2) | `crates/2-sema/axle_sema/src/hir_passes/pipeline.rs` |
| Tests | `crates/6-tools/axle_cli/tests/integration/` (✦), ownership fixture (step 3) |
| CI | `tools/watchdogs/check_*.sh` (2 ✦) + fixtures + `test_watchdogs.sh`, CONVENTIONS.md §11 |

---

## Verification (at each step)

```bash
cargo build --workspace
cargo build -p axle_stdlib -p axle_runtime
cargo test --workspace
cargo test -p axle_cli --test integration
cargo clippy --workspace -- -D warnings
cargo fmt --check
for s in tools/watchdogs/check_*.sh; do bash "$s"; done
bash tools/watchdogs/test_watchdogs.sh
```

- **Pure refactor (step 1)**: prove the IR identical via `--emit=llvm` + substring on `synchronized` +
  `return`, and on an owned local `String`.
- **Step 2**: the order test `mutex → ffi` in the IR of the loop exit must be red when the order of the
  calls changes.
- **Step 3**: write the fixture, observe the verdict, decide doc-vs-fix.

## Order and deliverability

Steps 1 → 3, from the safest to the most structuring. Each one is deliverable and testable on its own;
the work can stop after any of them.
