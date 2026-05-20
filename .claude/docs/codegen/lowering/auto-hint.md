# Auto-hint — vectorize / unroll heuristics

`hir_codegen/loops/auto_hint/` — auto-decides `!llvm.loop.vectorize.enable` / `!llvm.loop.unroll.count` based on loop shape.

## Sub-modules

```
auto_hint/
├── mod.rs              — orchestrator
├── nested.rs           — heuristics for nested loops
├── strided.rs          — affine strided patterns
├── random_access.rs    — bodies with non-monotone index
└── small_unroll.rs     — for (i of 0..N) with N const ≤ 16
```

## Heuristics

### Nested loops (`nested.rs`)

Inner loop in a nest gets `vectorize.enable=true`; outer gets `unroll.disable` (otherwise unrolling expands the nest and blows up code size).

### Strided affine (`strided.rs`)

Loop with `i = i + k` induction (k > 1) gets `vectorize.enable=true` + `unroll.count` proportional to `8 / k` (limit code size).

### Random access (`random_access.rs`)

Body with non-monotone index (e.g. `arr[hash(i)]`) gets `unroll.disable` — no unroll benefit, and the vectorizer would fail on scattered loads anyway.

### Small unroll (`small_unroll.rs`)

`for (i of 0..N)` with constant `N` ≤ 16 gets `unroll.count = N` (full unroll). The body becomes loop-free, maximum inlining / const-prop opportunities.

## Loop shape input

Each `auto_hint` sub-module performs its own classification on the
HIR shape at the moment it emits IR — there is no precomputed
`LoopShape` enum on the HIR. The sema side
([`../../sema/analyses/shape.md`](../../sema/analyses/shape.md)) only
stamps the `has_outer_continue` boolean on `HirForOfStmt` /
`HirForInStmt`; that bit controls the BB layout of the lowered loop
(`loops/range.rs`), not the auto-hint metadata. Re-classifying inside
codegen keeps the hint decision colocated with the IR shape it
annotates.

## User overrides

User-written `@vectorize(width)` / `@unroll(factor)` annotations take **precedence** over auto_hint. If the user has decided, we don't override.

## See also

- [`loops.md`](loops.md) — where auto_hint is called
- [`../../sema/analyses/shape.md`](../../sema/analyses/shape.md) — loop_shape analysis
- [`../optimization/metadata.md`](../optimization/metadata.md) — !llvm.loop metadata attachment
