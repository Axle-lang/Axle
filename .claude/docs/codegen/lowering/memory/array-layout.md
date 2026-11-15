# Array layout — the header, the literal fill and the element size

**What.** How a dynamic array is laid out in memory, how a literal becomes one, and the one size and alignment every extent of an element is a view of.

**Why.** Four lowerings must agree on an element's byte size: the allocation request, the memset and memcpy lengths, the constant-folded offset and the `align` attribute. If they derive it separately, one can disagree with the tier sema chose for the allocation, and the buffer is wrong.

**How.** `aggregates/array/layout.rs` answers the size and the alignment from sema's own storage size. `aggregates/array/heap_init.rs` and `init.rs` build literals. `alloc/array_free.rs` and the length readers use the header offsets.

## The header

```
user pointer
   │
   ▼
┌───────────────────┬───────────────────┬──────────────────────────────┐
│ capacity (i64)    │ length (i64)      │ T × capacity                 │
│ at ptr − 16       │ at ptr − 8        │ at ptr                       │
└───────────────────┴───────────────────┴──────────────────────────────┘
```

`ARRAY_CAP_OFFSET` is `-16` and `ARRAY_LEN_OFFSET` is `-8`, both in
`axle_common::limits`. The header size is `ARRAY_HEADER_SIZE`. A `T[]` value is the
user pointer, and `arr.length` reads the word at `ptr − 8`. The same offsets are
used by the free walk, the length readers and the realloc path.

A buffer can be a libc allocation (the base is `ptr − ARRAY_HEADER_SIZE`) or a
huge-tier mapping. `mem/object_header.rs` owns the accessors. Its
`dynamic_array_alloc_base` returns the libc base used by `free` and `realloc`, not
a slot of the header.

## Literal fill

A `[a, b, c]` literal reaching a `T[]` slot (`aggregates/array/heap_init.rs`)
allocates the header-bearing buffer and fills it one of two ways. The choice is
codegen's, not a stamp: the elements either fold to a constant run or they do
not.

| Elements | Fill |
|---|---|
| every element constant | the run is one `[N x T]` value, stored in a read-only global. One `@llvm.memcpy` copies it into the buffer |
| any element not constant | the slot loop: one element GEP off the user pointer and one store per slot |

The constant run is emitted through `define_content_addressed` in
`crates/3-codegen/axle_codegen_kernel/src/globals.rs`. It is `private`, `constant`
and `unnamed_addr`, and `unnamed_addr` is what lets the linker fold two equal
runs. Runs are numbered (`.arr.const.<n>`) rather than named from their contents,
so two unequal runs never share a symbol.

The fold is an optimisation, never a correctness gate. `const_array` declines an
element kind it will not fold (a pointer, an array or a vector) and a value that is
not a constant of exactly the element type (an `i32` in an `i64` run), and a composite
whose extent is not a literal at the site declines too. A declined literal falls
through to the slot loop. The fold is the default shape because a literal such as
`[0, 0, 2, 0x7d]` otherwise costs an address computation and a store per element,
in every caller of the function that builds it.

A `T[N]`-targeted literal folds further. `array/init.rs` returns the constant
array itself, so no buffer is materialised at all.

```
literal elements
   │
   ├─ all constant ──► global [N x T] ──► memcpy into the buffer
   └─ otherwise ─────► slot loop: GEP + store per element
```

`crates/3-codegen/axle_codegen/tests/const_array_literal_fill.rs` pins both shapes
on the module before the pipeline runs.

## The element size — one source

`aggregates/array/layout.rs` answers one question: how many bytes does one
element occupy? Every byte extent is a view of that answer. The allocation
request, the memset and memcpy lengths, the folded GEP offset and the `align`
attribute all come from it.

`elem_size_bytes(cg, elem)` reads sema's `HirType::storage_size_bytes`, the byte
count `alloc_routing` sized the tier with. A folded request therefore cannot
disagree with the tier chosen for it.

Codegen keeps no parallel size table, and does not classify the LLVM type. The
pointer-shaped element types (`string`, `own<T>`, `Shared<T>`, a class element)
are the one case sema leaves unsized. Sema routes each of them to the plain libc
tier, so no size-driven decision was taken for them. Their width is read off the
module's pinned data layout (`AbiLayout::abi_size`), so the extent still folds to a
literal, instead of a symbolic `ptrtoint sizeof` constant expression that survives
below `-O1`.

## The element alignment

`elem_alignment` is the element's **ABI alignment**, read off its LLVM type with
`AbiLayout::abi_alignment`. It is not derived from the size, because a composite's
alignment does not equal its size. Three `i32` fields are twelve bytes and
four-aligned. Deriving the alignment from the size would claim `align 1` for them.
`UNNAMED_ELEMENT_ALIGN` (`1`, in `axle_common::limits`) is the answer only when the
element's LLVM type cannot be named at all.

The same alignment operand reaches the allocation, the memset and every memcpy
through the buffer, so the three agree by construction.

## Guards and coverage

- `array/fill.rs` relies on `array_elem_storage_type` mapping each primitive to the
  LLVM type of its width. A size read off that type then describes the buffer the
  allocator really reserves. The end-to-end check is
  `tests/samples/compile_pass/l1d_float_array_element_width.axle`: an `f32` sized as
  an `f64` would zero half the buffer.
- The alignment operand is pinned by
  `crates/6-tools/axle_cli/tests/integration/array_element_align_ir.rs`, which
  reads `align 4` off a `Triple[]` whose element is twelve bytes. A size-derived
  view answered `align 1` there.
- An `[a, b, c]` literal carries a `debug_assert_eq!` that the stamped `[N x T]`
  length equals the element count. That guards the `[0, i]` GEP addressing.

## Reading the code

| Question | Where |
|---|---|
| The element size and alignment | `aggregates/array/layout.rs`, `elem_size_bytes`, `elem_alignment` |
| The literal fill | `aggregates/array/heap_init.rs`, `aggregates/array/init.rs` |
| The header accessors | `mem/object_header.rs` |
| The header offsets | `axle_common::limits`, `ARRAY_CAP_OFFSET`, `ARRAY_LEN_OFFSET` |

## See also

- [`length-source.md`](length-source.md) — the length the header carries and where a guard reads it
- [`lifecycle.md`](lifecycle.md) — the free walk over the same header
- [`../bulk-idioms.md`](../bulk-idioms.md) — the memset and memcpy the size feeds
- [`../../types/type-mapping.md`](../../types/type-mapping.md) — the LLVM types of the elements

## Limits / Uncabled

None recorded on this page. A pointer-shaped element is sized from the module's
data layout rather than from sema, because sema routes it to the libc tier and
records no size for it.

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| An `[a, b, c]` literal carries a `debug_assert_eq!` that the stamped `[N x T]` length equals the element count | no such assertion exists; each slot index is checked by `InBounds::from_const_bound`, which refuses with a typed internal error | stale | `crates/3-codegen/axle_codegen/src/hir_codegen/aggregates/array/heap_init.rs` (`heap_array_init`, `InBounds::from_const_bound`) |
| Codegen "does not classify the LLVM type" for the element size | `elem_size_bytes` tests the storage type with `as_pointer()` to pick the pointer-shaped path | wrong | `crates/3-codegen/axle_codegen/src/hir_codegen/aggregates/array/layout.rs` (`elem_size_bytes`) |
| The element alignment is the element's ABI alignment | `elem_alignment` also clamps it to `ALLOCATION_ALIGN`, since a buffer from `malloc` cannot back a wider claim | missing | `crates/3-codegen/axle_codegen/src/hir_codegen/aggregates/array/layout.rs` (`elem_alignment`) |
