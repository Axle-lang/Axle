# Memory lowering — `HirAllocBuilder` + GEPs + lifetime intrinsics

`hir_codegen/alloc/` + `hir_codegen/mem/` — all memory goes through here.

## `HirAllocBuilder`

Single funnel for the 4 allocation variants. Conceptual view in [`../../memory/runtime/allocator-routing.md`](../../memory/runtime/allocator-routing.md).

```rust
match alloc_kind {
    AllocKind::Heap   => HeapAllocBuilder.emit(),    // malloc / huge_alloc
    AllocKind::Stack  => StackAllocBuilder.emit(),   // alloca entry-block
    AllocKind::Arena  => ArenaAllocBuilder.emit(),   // inline bump (alloc/arena_inline.rs)
                                                     // → axle_arena_alloc_slow on chunk-exhaustion
    AllocKind::Shared => SharedAllocBuilder.emit(),  // axle_shared_alloc
}
```

Common tail: zero-init (unless `uninit_ok`) + `invoke_ctor`.

## Field GEP — `mem/field.rs`

For `obj.field`:
```llvm
%gep = getelementptr inbounds %ClassType, ptr %obj, i32 0, i32 <field_idx>
%val = load <type>, ptr %gep, align <N>
```

`field_idx` comes from the offset in `HirTypeDef::Class.fields`. `align` computed via LLVM datalayout.

### Safe field `obj?.field`

```llvm
%cmp = icmp ne ptr %obj, null
br i1 %cmp, label %safe.load, label %safe.null

safe.load:
  %val = load ...
  br label %safe.merge

safe.null:
  %val.null = <default>
  br label %safe.merge

safe.merge:
  %result = phi [ %val, %safe.load ], [ %val.null, %safe.null ]
```

## Index GEP — `mem/index.rs`

For `arr[i]`:
```llvm
%gep = getelementptr inbounds %ElemType, ptr %arr, i64 %i
%val = load <type>, ptr %gep, align <N>
```

For dynamic arrays (`T[]`), a header carries size + len. The layout
helpers live under `hir_codegen/aggregates/array/` (not a separate
`mem/array_storage.rs`).

## Dynamic-array layout

```
[ i64 capacity | i64 length ] [ T x capacity ]
                              ^ ptr returned to user
```

Codegen GEPs with negative offset to access the header (`arr.length`).

## Lifetime intrinsics

For `StackAlloc`s, emits `@llvm.lifetime.start` at the function's
entry block (after the alloca) and `@llvm.lifetime.end` immediately
before every function-exit terminator. Granularity is
**function-scope** today — lexical-scope emission (which would let
LLVM stack-color disjoint bindings) is queued.

See [`../optimization/lifetime-fn.md`](../optimization/lifetime-fn.md).

## Null-pointer treatment

Axle treats the null address as **invalid**. Every dereference path
either goes through a sema-emitted null check or has been proven
non-null upstream by `nullable-narrowing` and the
`nonnull_md::pointer_is_nonnull` predicate. Codegen inherits LLVM's
default policy: address `0` is undefined behaviour and the optimiser
is free to assume `nonnull` pointers stay non-null.

Consequence: we never set the function attribute
`"null-pointer-is-valid"="true"`. A null deref miscompiles by
design — the compiler relies on sema's null discipline to rule out
the case before it reaches codegen.

## See also

- [`../../memory/runtime/allocator-routing.md`](../../memory/runtime/allocator-routing.md)
- [`../../memory/tiers/heap.md`](../../memory/tiers/heap.md)
- [`exceptions.md`](exceptions.md) — cleanup on exception
