# Loop lowering — `HirLoopBuilder` + idiom recognition + metadata

`hir_codegen/loops/` — unified lowering for `while` / `do-while` / `for`. The three share `HirLoopBuilder` keyed on `LoopShape`.

## Architecture

```
loops/
├── mod.rs            — HirLoopBuilder + while / do-while lowering
├── range.rs          — for-of-range specialised (zext / sext from
│                       HirIndexExpr.idx_signedness)
├── idiom.rs          — ArrayFill / ArrayCopy emission (memset / memcpy)
└── metadata.rs       — attach !llvm.loop at latch
```

There is no `lowering.rs` file — `HirLoopBuilder` lives in `mod.rs`.

## `HirLoopBuilder`

Common pattern:
1. Create header / body / exit BBs
2. Emit the `cond` at header
3. Emit the body via `stmt::dispatcher`
4. Emit the latch branch (back-edge to header)
5. Attach `!llvm.loop` metadata at latch
6. Position at exit for continuation

## Idiom emission

`loops/idiom.rs` lowers `HirStmtKind::ArrayFill` and `HirStmtKind::ArrayCopy`
to `@llvm.memset` / `@llvm.memcpy`. Sema's `hir_passes::array_idioms`
recognised the source-level pattern and pre-stamped both the
extracted memset byte (`HirArrayFillStmt.fill_byte`) and the lowering
shape (`HirArrayCopyStmt.lower_mode: ArrayBulkMode`). Codegen reads
the variant and emits — no shape inspection at lowering time.

`ArrayBulkMode::Inline { bytes }` routes through `@llvm.memcpy.inline`
for small constant byte counts ; `RuntimeIntrinsic` falls back to
`@llvm.memcpy`. The cutoff lives in `axle_common::limits::MEMCPY_INLINE_MAX_BYTES`.

## Per-loop metadata

`HirForOfStmt` / `HirForInStmt` carry a sema-stamped
`LoopUnrollDirective` (`@vectorize` / `@unroll` user annotation
combined with the heuristic detectors `hir_analyses::loop_unroll` runs :
small-trip + nested, non-affine indexed read, strided scatter). The
directive translates to `!llvm.loop.vectorize.enable` /
`!llvm.loop.unroll.count` / `!llvm.loop.unroll.disable` at the latch
via `metadata::attach_loop_metadata`. **Attached at the latch branch**,
never at the body.

## See also

- [`control-flow.md`](control-flow.md)
- [`memory.md`](memory.md) — `ArrayBulkMode` + `HirIndexExpr.idx_signedness`
- [`../../sema/transforms/array-idioms.md`](../../sema/transforms/array-idioms.md)
- [`../../sema/analyses/shape.md`](../../sema/analyses/shape.md) — `loop_shape`
- [`../../sema/analyses/lowering-stamps.md`](../../sema/analyses/lowering-stamps.md) — `loop_unroll`, `index_signedness`, …
