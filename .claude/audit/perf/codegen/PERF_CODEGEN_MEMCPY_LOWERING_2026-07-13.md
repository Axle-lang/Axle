# Perf codegen — Lowering of aggregate copies (memcpy / memset)

> Last review: 2026-11-29

**Date:** 2026-07-13
**Lens:** perf — aggregate copies emitted as a loop of fields versus the `memcpy`/`memset` intrinsic,
the alignment passed, the exploitation of the known size

Read-only audit. Scope: `aggregates/array/{fill,init,alloc}.rs`, `aggregates/tuple.rs`, `alloc/transitions.rs`
(Share/Own), `loops/idiom.rs` (copy-range), and the intrinsic emitters `optimization/intrinsics/{memcpy,
memset}_inline.rs`. Shared threshold `MEMCPY_INLINE_MAX_BYTES` (`axle_common::limits`). Sites whose gain depends
on a bench: **(to be confirmed)**.

---

## Summary

The **buffer-fill** path is exemplary and must be preserved. `fill.rs` chooses between `emit_memset_fill`
(the `llvm.memset` intrinsic) and `emit_loop_fill` according to the byte `fill_byte` **stamped by sema** on
`ArrayRepeat` (`fill_heap_buffer_with`, `fill.rs:32`, dispatch in the same function, CONV-001 respected — codegen does not
reclassify; the stamp is `HirExprKind::ArrayRepeat { fill_byte }`, `axle_hir/src/expr/mod.rs:309`). It
**const-folds** `count * sizeof(elem)` at emission (`emit_memset_fill`, `fill.rs:46-96`) to avoid the `ptrtoint sizeof` constexpr
that pollutes the IR under `-O1`, switches to `emit_memset_inline` under `MEMCPY_INLINE_MAX_BYTES` (same function),
and passes the real element alignment (`layout::elem_alignment`, `array/layout.rs:55`, consumed in `emit_memset_fill`).
The `Share`/`Own` transitions use `memcpy` with the ABI alignment of `T` (`transitions.rs:66, 121`). The copy-range idiom
(`arr[lo..hi] = src[lo..hi]`, recognised in **sema**) descends into `memcpy` / `memcpy.inline` according to
`ArrayBulkMode` (`loops/idiom.rs`, `emit_memcpy_for_range`, `:289-292`), and the same file carries the `ArrayMove` → `memmove` path
(`lower_array_move`, `:92`). The single size oracle (`elem_size_bytes`, `array/layout.rs:29`) is locked sema ⊆ codegen by
`test_element_layout_matches_sema_storage_size_bytes` (`fill.rs:167`).

The gap sits in the **literal constructions** of tuples and structs, which stay store-per-field even when every
element is a compile-time constant — where clang/rustc emit a constant global + `memcpy`.

---

## Findings

### [S2] — All-constant tuple/struct literal: a store per field instead of a constant aggregate
**`aggregates/tuple.rs:11-27` ; `mem/struct_init.rs:12-34`**

The array is handled: `array_init` (`aggregates/array/init.rs`) folds the lowered elements through `cg.ir().const_array`
and, when every element is an LLVM constant, **returns a single constant `ArrayValue`** — zero alloca, zero store,
zero load. This is not a `private constant` global + `memcpy` but an SSA constant aggregate, which is strictly
better for common sizes; a refused fold falls back to alloca + a store per element + an aggregate `load`. The
refusal set (whether struct or vector elements are refused) is **UNVERIFIED** in this pass: the helper once named
`try_const_array` no longer exists under that name.

`aggregates/tuple.rs` has **no** fold: `tuple_init` (`tuple.rs:13`) allocates the tuple slot, then `struct_gep` +
`store` per field, then an aggregate `load`. The same for the struct literal: `struct_init` (`mem/struct_init.rs:13`)
allocates, `emit_memset_zero` (`:23`), GEP+store per field, aggregate `load`.

- **Problem.** For a large constant struct/tuple literal (lookup table, mask), the IR contains N stores.
  `sroa`/`instcombine` can re-aggregate small cases, but a large literal remains an avalanche of stores that the
  backend does not always recombine — clang materialises a `@__const` and a single `llvm.memcpy`. The case of an
  array with aggregate elements falls into the same hole, `try_const_array` not covering it.
- **Why.** N stores = N µops + I-cache pressure at initialisation; the constant-aggregate / global+memcpy form is
  O(1) instructions and vectorisable by the backend.
- **Fix.** Extend the `array_init` fold to `tuple_init` and `struct_init`, through the kernel's
  `StructRepr::const_fields` (`axle_codegen_kernel/src/builder/repr_kinds.rs:254`), which `expr/range_value.rs` and
  `expr/fn_value.rs` already use. If the array fold refuses aggregate elements (UNVERIFIED), those are the same
  gap. No new sema fact: the constness can be decided on the LLVM values already lowered, as `array_init` does.
- **Ref.** `array/init.rs` (`array_init`, the correct pattern); `aggregates/tuple.rs:13` (`tuple_init`),
  `mem/struct_init.rs:13` (`struct_init`) (the open sites).

### [S4] — Struct copy by value: already an aggregate load/store, not a field loop
**`assignment/assign.rs:79` ; `mem/struct_init.rs` (`struct_init`)**

An assignment `a = b` where `b` is a struct by value ends in **one single** `cg.store_with(addr, reconciled, target_ty, …)`
(`assign.rs:79`), i.e. a flat `store %T` carrying its TBAA tag. The RHS arrives as one
single aggregate SSA value — the aggregate `load` at the end of `struct_init` for a literal, a `load` of a local
otherwise. The emitted form is therefore `load %T` + `store %T`, not a GEP/store loop.

- **Finding.** No gap on the *copy*: this is already the form that the backend lowers to `memcpy` when it is worth
  it. The store-per-field survives only at the **construction** of the literal (covered by [S2] above), and SROA is
  what must scalarise the aggregate `load`/`store` when that is preferable.
- **Ref.** `assignment/assign.rs:79`, `mem/struct_init.rs` (`struct_init`).

### [S3] — Share/Own `memcpy` alignment capped at the type's alignment
**`alloc/transitions.rs:64-66, 120-121`**

The transitions pass `align` = natural alignment of the type `T` for both source **and** destination. A
ref-counted heap slot or an over-aligned alloca could offer a higher alignment (allowing the backend to widen the
copy into vector stores), which is not communicated.

- **Problem.** `memcpy align 4` on a buffer really aligned to 16 prevents widening into 128-bit stores. A marginal
  gain outside large `T`.
- **Fix.** Propagate the real alignment of the allocation (known at the allocation site) rather than the ABI
  alignment of the type. **(to be confirmed)**: the gap exists for the heap tiers.
- **Ref.** `alloc/transitions.rs:64-66` (the comment at `:63-64` says both pointers carry `T`'s ABI alignment; the
  2026-07-13 comment that invoked "the allocators over-align" no longer exists), `:120-121`.

---

## Prioritised synthesis

| # | Severity | Site | Finding | Fix | Sema fact |
|---|---|---|---|---|---|
| 1 | S2 (L for large literals) | `aggregates/tuple.rs:13`, `mem/struct_init.rs:13` | all-constant tuple/struct literal in N stores | extend the `array_init` fold to `StructRepr::const_fields` | none (constness read on LLVM values) |
| 2 | S3 (M) | `alloc/transitions.rs:64-66,120-121` | memcpy align = type align, not the alloca's | propagate the real align | alloc align (known) |
| 3 | S4 (—) | `assignment/assign.rs:79` | struct copy = aggregate `load`/`store` | nothing (no gap) | — |

**Verdict.** The **fill** subsystem (memset/memcpy driven by the byte sema stamps, size constant-folded, inline
threshold) is a model of the contract "sema decides, codegen reads" — do not touch it; and the all-constant array
literal has joined the right side (`array_init` folds to an SSA constant aggregate). The residual loss is
[S2] restricted to **tuples and structs**, plus any aggregate-element array the fold refuses (UNVERIFIED):
materialised by an avalanche of stores, costly on large tables, and the correct pattern is already written just
beside it. The remaining alignment refinement (S3) has a marginal gain.

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| All-constant tuple and struct literals are stored field by field (no constant aggregate, no global + `memcpy`) | Not started | `crates/3-codegen/axle_codegen/src/hir_codegen/aggregates/tuple.rs`, `crates/3-codegen/axle_codegen/src/hir_codegen/mem/struct_init.rs` | §6.5 |
| `memcpy` alignment in Share/Own is the type's, not the allocation's | Not started | `crates/3-codegen/axle_codegen/src/hir_codegen/alloc/transitions.rs` | §5.2 (adjacent: the promised alignment of the allocator) |
