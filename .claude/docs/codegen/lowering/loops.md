# Loop lowering — `HirLoopBuilder` + idiom recognition + metadata

`hir_codegen/loops/` — unified lowering for `while` / `do-while` / `for`. The three share `HirLoopBuilder` keyed on `LoopShape`.

## Architecture

```
loops/
├── mod.rs            — HirLoopBuilder + while / do-while lowering
├── range.rs          — for-of-range specialised
├── idiom.rs          — memset/memcpy recognition
├── metadata.rs       — attach !llvm.loop at latch
└── auto_hint/        — see auto-hint.md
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

## Idiom recognition

`loops/idiom.rs` catches `for (i of 0..N) { dst[i] = byte; }` patterns (byte-replicable fill) and lowers directly to `@llvm.memset.p0.i*`. For patterns already rewritten by sema ([`../../sema/transforms/array-idioms.md`](../../sema/transforms/array-idioms.md)), codegen lowers them directly.

## Per-loop metadata

Each loop variant carries an `Option<VectorizeHint>`:
- User-written: `@vectorize(width)` / `@unroll(factor)`
- Heuristic: `auto_hint` fills in the absence

The hint translates to `!llvm.loop.vectorize.enable` / `!llvm.loop.unroll.count` / `!llvm.loop.unroll.disable` at the latch via `metadata::attach_loop_metadata`. **Attached at the latch branch**, never at the body.

## See also

- [`auto-hint.md`](auto-hint.md) — heuristics
- [`control-flow.md`](control-flow.md)
- [`../../sema/transforms/array-idioms.md`](../../sema/transforms/array-idioms.md)
- [`../../sema/analyses/shape.md`](../../sema/analyses/shape.md) — loop_shape
