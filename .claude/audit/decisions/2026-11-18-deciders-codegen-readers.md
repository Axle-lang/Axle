# Deciders and readers in codegen — 2026-11-18

Region: `crates/3-codegen/axle_codegen/**`, `crates/3-codegen/axle_codegen_kernel/**`.
Read-only audit. The contract held against: sema decides, codegen transcribes
(CONV-001…004, 028).

`axle_codegen_kernel` imports nothing from `axle_hir` (grep: 0 hits), so it can
hold no HIR decision by construction. Every finding below is in `axle_codegen`.

## Findings

| # | decision / fact | codegen site | inputs read | who should decide | duplicate? | risk |
|---|---|---|---|---|---|---|
| 1 | release the block of a `spawn new C(..)` whose ctor raised | `hir_codegen/concurrency/thunk.rs:345` (`free_if_raised`) | `may_throw_for(ctor)` only | `hir_passes/memory/retention.rs:49` already decides it (`HirFunction::unwind_owner`); the thunk ignores it | **yes, diverges** from `alloc/heap.rs:319-325`, which also requires `unwind_owner == Allocation` | **S1** — a ctor that parked `self` (field, collection, callee) then raised: the `new` path leaks, the spawn path frees a block something still names (UAF) |
| 2 | release of the block a raising ctor abandons (`new` path) | `alloc/heap.rs:138-140` + `:319-325` | node variant (tier: Heap/Shared/Stack/Arena via `AllocKind::abandoned_block_owner`, `heap.rs:108`) × `unwind_owner` × `may_throw_for` | one stamp on the alloc node, e.g. `AbandonedRelease::{None, Free, SharedRelease}`, written by `retention` after `alloc_routing`/`escape_promote` | three-input combination in codegen; the tier half is a re-mapping of the stamped variant | S2 — correct today, but the combination is the shape that produced #1 |
| 3 | `ArrayCountCheck` for `[v; n]` (repeat) | `aggregates/array/repeat.rs:176` | `nonneg_values[count.id]` (HirNodeId side table), predicate `lo >= 0` (`read/program.rs:109`) | `hir_analyses/memory/array_count_check_downgrade.rs:84` — handles `NewArray` only, with predicate `interval_proves_nonneg(iv, SRC_RANGE)` | **yes, two predicates** for one fact | S2 — the codegen predicate is weaker than sema's; a guard dropped on a different proof than the documented one |
| 4 | drop the `count × sizeof` overflow trap | `mem/new_array.rs:103` (`proven_count_ceiling`, `read/program.rs:86`) | `nonneg_values[count.id]`, HirNodeId-keyed | a `CountBound` field on `HirNewArray`, stamped by the downgrade pass beside `runtime_check` | no, but it is a codegen-side guard discharge | S1-class if an id collides (a stale hit drops a trap); today guarded by unique ids (`method_clone.rs:187` note) — **UNSURE** for `inline_trivial` splices |
| 5 | `len_source` for a vector builtin's unchecked access | `mem/index/gep.rs:67-72` (`IndexAccess::unchecked`) | `match &receiver.kind` → `static_buf_count` of the local | `hir_analyses::len_source`, stamped on the builtin call's argument | **yes**, a second door to `len_source` (comment admits it) | S2 — check is `Elided`, so a wrong count mis-shapes the GEP only; stale-count history (static_buf_count S1) applies |
| 6 | `takes_failure_slot` (calling convention: tagged failure transport) | `read/function.rs:39-56` | linkage knob, `escapes`, native, c_export, entry, async, frame, closure_env, kind, `address_taken` — 10 inputs | a `HirFunction::fail_transport` stamp; the linkage half is a codegen option and may stay | declaration and call site share it (no divergence) | S2 — a decision living in the reading surface; sema's `may_throw`/unwind CFG cannot see it |
| 7 | `fastcc` eligibility | `optimization/attrs/call_conv.rs:34` | linkage, native, entry, kind, `address_taken` | same as #6 (one ABI stamp) | overlaps #6 (same five inputs, separate predicate) | S3 — symmetric by construction; two predicates on one input set |
| 8 | return-value attrs gate | `optimization/attrs/return_attrs.rs:47` | `returns_fresh_alloc && !may_throw` | `returns_fresh_alloc` writer could fold `may_throw` in | no | S3 |
| 9 | trait-drop: emit switch vs call | `alloc/free.rs:113-124` | `current_fn == trait_destroy_fns[trait]` | sema could stamp the dispatcher body's statement | no | S3 |
| 10 | skip a release of an inlined field | `alloc/free.rs:40,74,106` via `read/place.rs:44` | `match &expr.kind` Field → `inline_fields` | `drop_insertion` should not emit the drop at all | three copies of the same skip | S3 — a missed site frees an interior pointer (S1 if a fourth release door forgets it) |
| 11 | dispatcher-body match on `HirExprKind` inside `read/` | `read/place.rs:30,55,64,82` | node shape | variant unpackers; `is_inline_struct_element` (recursive, `:82`) is a `fn(&HirExpr)->bool` deciding the read path | — | S3 — slips `hir-fact-call-in-codegen` because `read/` is the whitelisted surface |
| 12 | write-place fallback | `mem/index/receiver.rs:141` | `_ =>` → lower + spill | sema rejects temporaries (`cannot_mutate_temporary_field`) | — | S2 — a new place-shaped variant silently writes a copy (wildcard on HIR dispatch, CONV-003) |
| 13 | per-block cached load of a local's heap pointer | `mem/index/receiver.rs:39,57` + `ctx/cache/*` (37 sites) | codegen's own alias rule ("only `addr_of` or a call reaches the alloca") | a sema alias/escape stamp on the local | no | S2 — an alias decision held in codegen state |
| 14 | `DataInit` for repeat | `aggregates/array/repeat.rs:182` | `fill_byte == Some(0) && content == Filled` | `ArrayRepeatPlan` could carry `DataInit` | no | S3 |
| 15 | refcount atomicity at stamp-less sites | `read/memory.rs:16` | `RefcountAtomicity::of_class` over `thread_local_shared_classes` | the rule is in `axle_hir` (shared door) | shares the rule, good | S3 — `None` class → `Atomic` (safe side) |
| 16 | zero-init policy | `read/class/policy.rs:38` | `requires_zero_init.get(id).unwrap_or(true)` | `hir_analyses::zero_init` | no | S3 — default keeps the `memset` (perf only) |
| 17 | branch hints | `read/program.rs:58,67` | `cold_if_arms`, `branch_predictability` (HirNodeId) | sema | no | S3 — miss = no hint |
| 18 | purity / termination absent | `read/function.rs:334,343` | `FunctionId`-keyed maps | sema | no | S3 — miss = no attribute |

### Defaults that choose (direction)

| site | default | conservative toward |
|---|---|---|
| `read/local.rs:22` `slot_class` | `Alloca` | correct shape; costs SSA |
| `read/function.rs:283` `unwind_owner` absent | no release | leak, never UAF |
| `thunk.rs:345` | release whenever may_throw | **UAF side** — the wrong way (#1) |
| `read/class/policy.rs:22,38` | keep header / keep memset | correctness |
| `read/program.rs:90,110` | absent ⇒ keep guard | correctness, but a *present* wrong entry is unchecked |
| `read/function.rs:266` `may_throw_for` | native/unknown ⇒ throws | correctness (keeps the poll) |

## What to move into sema, ranked

1. **#1 + #2 — one abandoned-block verdict on the allocation node.** Stamp
   `HirExpr::{HeapAlloc,SharedAlloc}.abandoned_release` (total enum: `Leak`,
   `Free`, `SharedRelease`) in `retention`, after `alloc_routing`; `spawn`'s
   `ConstructorLaunch` and `heap::call_ctor` both read it. Guard: an IR test
   over a ctor that stores `self` into a global list then throws, launched
   both by `new` and by `spawn new` — no `free` on the raised edge in either;
   plus a corpus sample under `alloc_balanced`. Seen red today on the spawn half.
2. **#4 — `CountBound` on `HirNewArray`.** Written by
   `array_count_check_downgrade` beside `runtime_check`; removes the last
   HirNodeId read that discharges a trap. Guard: IR test counting
   `umul.with.overflow` on a bounded `new T[n]`, and the existing count tests.
3. **#3 — extend the downgrade pass to `ArrayRepeat`** and delete
   `read::program::count_is_nonneg`. Guard: IR test on `[0; n]` with `n`
   proven / unproven; the two predicates collapse to sema's.
4. **#5 — stamp `len_source` on vector-builtin buffer arguments** in
   `hir_analyses::len_source`. Guard: an IR test on a re-bound buffer passed to
   `load`.
5. **#12 — replace `receiver.rs:141` `_ =>` with named arms** and an internal
   error for non-place shapes. Guard: compile-time exhaustiveness.
6. **#6/#7 — one ABI stamp** (`HirFunction::call_abi`) from which both
   failure transport and `fastcc` are read; the linkage option stays in codegen.
7. **#10 — drop_insertion stops emitting releases of inlined fields**; the
   three skips become an internal error.

## Lint coverage

| rule | catches | slips |
|---|---|---|
| `kind-match-outside-dispatcher` | `match &x.kind` outside the whitelist | everything in `read/place.rs` and `mem/index/{gep,receiver}.rs` (whitelisted), including the deciding `gep.rs:68` |
| `hir-fact-call-in-codegen` / `hir-read-outside-reading-surface` | a fact helper declared/called outside `read/` | a **multi-stamp combination inside `read/`** (#6), and a combination at the call site of two individually-legal reads (#1, #2, #3, #8, #14) |
| `emit-state-mirror` | maps mirroring `HirLocal` fields | the load caches (#13) — not a mirror, but a codegen-held alias decision |
| none | — | HirNodeId-keyed side-table reads that discharge a guard (#3, #4) |

## Status

| # | verdict |
|---|---|
| 1 | done — the spawn thunk reads the verdict the `new` path reads |
| 2 | done — `hir_analyses::abandoned_release` stamps `AbandonedBlockRelease` on the allocation's `UnwindEdge` from the tier and `unwind_owner`; `heap::lower_alloc` and the spawn thunk read it, `read::function::allocation_releases_abandoned_block` and `AllocKind::abandoned_block_owner` are gone. Guard: `abandoned_release` unit tests, the `heap` / `concurrency` IR tests over a stamped edge (red with the stamp ignored), the `exceptions/` and `concurrency/` corpus under `alloc_balanced` |
| 3, 4 | done — `ArrayCountProof`, `CountCeiling`, lint `node-keyed-proof-table-in-codegen` |
| 5 | done — `CallEffect::buffer_len` |
| 6 | done — `HirFunction::failure_record` |
| 7 | done — `hir_analyses::call_convention` stamps `HirFunction::call_convention`; `is_fastcc_eligible` reads it beside the linkage. The codegen predicate had no `c_export` edge: an `extern "C" fn` with a body was defined `fastcc` in a whole-program build (an S1 the table missed). Guard: `call_convention` unit tests, `extern_export_convention_ir` over `ffi/extern_export_keeps_the_c_convention.axle` (red before) |
| 12 | done — the receiver resolution names every variant |
| 8 | done — `hir_analyses::abi::return_pointer_claim` (a mandatory row after `trait_box_synth`) stamps `HirFunction::return_pointer_claim` from `return_nullability.admits_nonnull_attr(effective_return_type) && !may_throw()`; `return_attrs::plan` reads it. The table's `noalias` half is gone (`noalias` is gated on freshness alone). Probe over the compile_pass corpus: the old codegen-side combination and the stamp agree on every function. Guard: the unit tests of the row (type-driven halves moved here), the `return_attrs` plan tests over a stamped claim, the `emission` end-to-end tests (red when the stamp is not read) |
| 9 | done — `HirFunction::trait_release_body` (`TraitReleaseBody::Dispatcher`) is stamped by `shared_trait_destroy` on the function it synthesises, and `lower_drop_trait_object` reads it off the current function; the statement stays one `DropTraitObject`, no field on a size-pinned node. Guard: `test_only_the_shared_functions_are_stamped_dispatchers` (red with the stamp withheld), the hand-built dispatcher tests in `free_tests` / `trait_drop_tests` (red without it), the `trait` sample slice |
| 10 | done — `field_inline` folds the teardown with the layout: every `Free`, `DropOwnedObject` and `DropTraitObject` over an inlined field (`HirStmtKind::released_object`) becomes an empty block, and the three codegen skips are one `read::place::refuse_inlined_release`, an internal error. `drop_insertion` runs before the set exists, so the fold is where the decision can be stamped. Guard: `field_inline::fold` unit tests over the three shapes and a front-end `Pair` / `Loose` pair (red with the deletion off), `free_tests` for the refusal |
| 11 | done — `hir_analyses::layout::field_receiver` (a mandatory row beside `access_bytes`) stamps `HirFieldExpr::receiver_storage` (`FieldReceiverStorage`, `#[serde(skip)]`, one byte in the payload's padding: `HirExpr` stays 144) post-order, so a chain is answered one level at a time; `mem::field` reads it and `read::place::is_inline_struct_element` is gone. Probe over the compile_pass corpus: the old recursion and the stamp agree on every field read (606 in-place nodes in 52 files at `-O2`, none differing). Guard: `test_field_receiver_struct_element_chain_is_stamped_in_place`, `test_field_read_of_an_inline_struct_element_is_addressed_in_place` (both red with the stamp withheld) |
| 13 | done — `call_effects` stamps `CallerBuffers` through `CallEffect::set_caller_buffers` on the boxed `CallSiteFacts` (an inline byte widened `HirExpr` to 160; only a `Stay` allocates): `Stay` for a non-preserving, non-throwing resolved `Function` / `Method` whose `CalleeWrites` is at most `ScalarStores`. A non-preserving `Stay` call drops the value caches and keeps the buffer pointers (`invalidate_loads_through_buffer`); `MayMove` drops all. The by-address `mut` struct, the closure and the task cases each raise the summary to `Anything` (a store into a struct receiver is `Unbounded`, an indirect call is an unresolved site, a launch is `TaskRuntime`), and a task over a borrowed buffer is E0509. Probe over the compile_pass corpus at `-O2`: 1930 calls in 245 files keep their buffer pointers, every one with a summary at most `ScalarStores`; at `-O0` the summary row does not run and nothing moves. Guard: `test_caller_buffers_follows_the_stamped_write_summary`, `test_call_that_moves_no_buffer_keeps_the_cached_buffer_pointer` (both red with the stamp withheld) |
| 14 | done — `ArrayRepeat.data_init` (`DataInit`, not serialised, one byte in the variant's padding) is stamped by `alloc_routing` beside `fill_byte`; the headered path hands it to `mem::new_array` and the `zero_fill && Filled` combination is gone. Probe over the compile_pass corpus: the stamp equals the old combination on all 295 `ArrayRepeat` nodes. Guard: the router tests (`data_init` from the fill, from `uninit_ok`) and `test_headered_array_repeat_zeroes_the_block_only_when_sema_stamped_it_zeroed` (a zeroed stamp over a non-zero fill still clears the block: red against the old derivation) |
| 15 | no change — the rule is `axle_hir`'s (`RefcountAtomicity::of_class`) and codegen applies it; a missing class answers `Atomic`, the safe side |
| 16–18 | no change — each default runs the safe direction (the `memset` kept, no branch hint, no purity or termination attribute): a miss costs performance, never correctness |
| defaults | no change — every row of *Defaults that choose* now runs the safe direction; the thunk row was #1, and an unstamped allocation edge is `Withheld` (#2) |
