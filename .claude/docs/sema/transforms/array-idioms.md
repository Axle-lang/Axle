# Array idioms — fill → memset, copy → memcpy

`transforms/array_idioms.rs` — recognises canonical fill / copy loops and rewrites them as `HirStmtKind::ArrayFill` / `ArrayCopy`. Codegen lowers them to `@llvm.memset` / `@llvm.memcpy`.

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

If `value` isn't byte-replicable (e.g. `arr : i32[N]` with `value = 42`), no memset — codegen emits a classical splat loop.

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
- No aliasing (checked by sema with a simple `is_same_buffer` text-level analysis).

## See also

- [`overview.md`](overview.md)
- [`../../codegen/lowering/loops.md`](../../codegen/lowering/loops.md) — how codegen lowers these patterns
- [`structural.md`](structural.md) — `uninit_alloc` skips the zero-fill before an ArrayFill
