# Allocator routing — tier picked by HIR variant

Every allocation, regardless of tier, goes through one of the four
`HirExprKind::*Alloc` variants. Sema decides the tier; codegen
transcribes.

## The four HIR variants

```rust
// crates/axle_hir/src/expr/...
HirExprKind::StackAlloc(_)   // entry-block alloca
HirExprKind::ArenaAlloc(_)   // axle_arena_allocate
HirExprKind::SharedAlloc(_)  // axle_shared_alloc (refcount header)
HirExprKind::HeapAlloc(_)    // malloc / huge_alloc
```

The variant alone tells codegen the tier — there is no separate
`SlotClass` enum carrying the tier (see
[`../../sema/transforms/slot-class.md`](../../sema/transforms/slot-class.md):
`SlotClass` describes binding storage SSA-vs-alloca, **not** the
allocator tier).

## Codegen dispatch

`hir_codegen/alloc/` dispatches on the variant:

| HIR variant | Lowering site | Runtime symbol |
|---|---|---|
| `StackAlloc` | `alloc/stack.rs` | `alloca` in entry block + `@llvm.lifetime.{start,end}` |
| `ArenaAlloc` | `alloc/arena_inline.rs` | inlined fast-path against `@axle_arena_cursor` / `@axle_arena_chunk_*`, slow-path `axle_arena_allocate` |
| `SharedAlloc` | `alloc/shared.rs` | `axle_shared_alloc` (returns payload ptr; 16 B header is runtime-internal) |
| `HeapAlloc` | `alloc/heap.rs` | `malloc` for small allocations; `__axle_runtime_huge_alloc` when the static size ≥ 2 MiB |

All four share a common tail:

1. Allocate storage
2. `emit_memset_zero` (skipped when sema's
   [`hir_passes::uninit_alloc`](../../sema/transforms/overview.md) flipped
   the `uninit_ok` flag because the following loop overwrites every
   element)
3. `invoke_ctor` (user-defined constructor or default)

## Per-variant detail

### Stack

```
alloca [T x 1] in entry-block
  → emit_lifetime_start at declaration site
  → emit_lifetime_end at scope exit
```

Allocas always live in the entry block (not intermediate blocks) so
`mem2reg` can promote them to registers.

### Arena

```
inline fast-path:
   cursor = load @axle_arena_cursor
   if cursor + size <= load @axle_arena_chunk_end:
       store cursor + size → @axle_arena_cursor
       return @axle_arena_chunk_base + cursor
   else:
       tail-call axle_arena_allocate(size)   ; slow path
```

Reset is implicit at the enclosing function's return — see
[`../tiers/arena.md`](../tiers/arena.md).

### Shared

```
axle_shared_alloc(sizeof T)
  → 16 B header (strong=1, size=sizeof T) written by the runtime
  → returned ptr points at the payload, not the header
  → matching free is axle_shared_free(ptr); size recovered from
    the header so the call site doesn't have to remember it
```

See [`../tiers/shared-refcount.md`](../tiers/shared-refcount.md).

### Heap

```
build_malloc(sizeof T)
  → if static_size ≥ 2 MiB : __axle_runtime_huge_alloc
  → else                   : malloc
```

## Sema → codegen contract

Sema's [`hir_passes::escape`](../../sema/transforms/escape-promote.md)
pass picks the tier by rewriting the `HirExprKind` variant
(`HeapAlloc` → `StackAlloc` when the value doesn't escape;
`StackAlloc` → `ArenaAlloc` for non-trivial dtors inside a `fn` body
that uses an arena). Codegen never re-derives the decision — it reads
the variant and emits the matching allocation site.

The orthogonal binding-storage axis (does the **binding** live as an
SSA value or as an entry-block alloca?) is decided by
[`hir_passes::slot_class`](../../sema/transforms/slot-class.md) and
stored on `HirParameter.slot_class` / `HirLocal.slot_class`.

## Centralisation

- All runtime calls go through `runtime/call_builder.rs::RuntimeCall`
  with idempotent declaration via
  `ProgramCodegen::declare_runtime_fn`.
- ABI names come from `axle_common::abi::symbol::*` — never
  hand-typed string literals on the codegen side.

## See also

- [`../tiers/overview.md`](../tiers/overview.md) — the 4 tiers
- [`../../codegen/lowering/memory.md`](../../codegen/lowering/memory.md) — codegen detail
- [`destructors.md`](destructors.md) — defer / drop elaboration at cleanup
- [`abi-attributes.md`](abi-attributes.md) — sister pattern: sema decides `nonnull` / `noundef` / `noalias`, codegen stamps
