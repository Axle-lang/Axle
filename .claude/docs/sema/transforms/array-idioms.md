# Array idioms — fill → memset, copy → memcpy

`hir_passes/array_idioms/` (`mod.rs` + `alias.rs` + `calloc_elision.rs`) — recognises canonical fill / copy loops and rewrites them as `HirStmtKind::ArrayFill` / `ArrayCopy`. Codegen lowers them to `@llvm.memset` / `@llvm.memcpy`.

## Fill pattern

```axle
for (i of 0..N) {
    arr[i] = value;
}
```
→ `HirStmtKind::ArrayFill { dst: arr, value: value, count: N }`

Codegen emits:
```llvm
call void @llvm.memset.p0.i64(ptr arr, i8 byte, i64 N * sizeof(T), i1 false)
```

**Conditions**:
- `value` must be **byte-replicable** for the element type (e.g. `0`, or a pattern that repeats cleanly across the bytes of `T`).
- `N` can be constant or dynamic.
- No aliasing of `arr` in the body.
- No nested conditional store.

If `value` isn't byte-replicable (e.g. `arr : i32[N]` with `value = 42`), no memset — the loop stays a `ForOf`, which `auto_vectorize` may later splat-vectorise, and which `uninit_alloc` can still recognise as an exhaustive fill.

### Reconciling the fill with the allocation

`let a = T[N]` lowers to `calloc`, which zeroes every byte, and the fill
that follows writes every byte again. One of the two is redundant, and
which one depends on the fill byte (`calloc_elision::reconcile`):

- a **zero** fill repeats what the calloc did → the `ArrayFill` is dropped;
- a **non-zero exhaustive** fill overwrites all of it → `uninit_ok` is
  flipped and codegen mallocs raw memory instead.

The two cases are mutually exclusive by their fill byte. The flip needs
three guards: the cover must be exhaustive (`0..count`, or `0..=count-1`)
— a partial fill would leave raw heap bytes readable; the byte must be
non-zero; and the buffer must still route to a tier `drop_insertion` frees
(`array_repeat_freed_when_uninit`), since a stack buffer registers no free
and flipping it would malloc something nobody releases.

## Copy pattern

```axle
for (i of 0..N) {
    dst[i] = src[i];
}
```
→ `HirStmtKind::ArrayCopy { dst, src, count: N }`

Codegen emits:
```llvm
call void @llvm.memcpy.p0.p0.i64(ptr dst, ptr src, i64 N * sizeof(T), i1 false)
```

**Conditions**:
- `dst` and `src` are arrays / pointers of the same type.
- **No aliasing.** `@llvm.memcpy` is undefined behaviour on overlapping
  operands, and an array value is a pointer — so `let b = a; for i {
  b[i] = a[i] }` would memcpy a buffer onto itself. `array_idioms`
  builds a per-function buffer-provenance `AliasMap` (`alias.rs`) and
  only emits `ArrayCopy` when both receivers are bare locals proven to
  root at **distinct fresh allocations** (`ArrayRepeat` / `MallocArray`
  / `ArrayInit`, neither reassigned). The reassignment set is seeded by a
  `visit_expr` walk that flags every `lvalue_write_target`, not just a
  top-level `Expression(Assign)` statement — so a sub-expression assignment
  (`foo(a = other)`, `let z = (a = other)`), a `Compound` assign, or an
  `IncDec` rebind also collapses the local's origin to `Unknown`. A
  statement-only scan would let such a sub-expression rebind keep a stale
  `Fresh` origin and admit an overlapping `@llvm.memcpy`. When distinctness
  is not provable the loop is left as a plain element copy (always correct).
  Codegen additionally rejects the same-SSA-pointer `arr[i] = arr[i]` case.

## See also

- [`overview.md`](overview.md)
- [`../../codegen/lowering/loops.md`](../../codegen/lowering/loops.md) — how codegen lowers these patterns
- [`structural.md`](structural.md) — `uninit_alloc` skips the zero-fill before an ArrayFill
