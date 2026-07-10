# Structural transforms — dce + inline_trivial + uninit_alloc

Three post-check passes eliminating code and substituting bodies.

## `dce` — dead code elimination

`hir_passes/dce.rs` — removes:
- `let x = expr;` where `x` is never used (and `expr` is pure)
- Statements after a `return` / `throw`
- Dead branches detected by const folding (`if (false) { ... }`)

No sophisticated intra-BB DCE (e.g. dead store in `x = a; x = b;`) — left to LLVM.

## `inline_trivial` — function substitution

`hir_passes/inline_trivial/` — substitutes inline callees that are:
- **Pure**: no side-effect, no throw
- **Tiny**: ≤ 2-3 statements (heuristic)
- **Non-recursive**

The caller receives the body verbatim (parameter → argument substitution, `LocalId` renumbering).

**Skipped by LSP** ([`../pipeline/config.md`](../pipeline/config.md)) — inlining breaks the `HirNodeId → span` mapping the LSP uses for hover/goto.

## `uninit_alloc` — skip zero-fill

`hir_passes/uninit_alloc/` — when a `let arr = T[N];` is **provably overwritten** by a following fill loop, flips `uninit_ok` on `HirExprKind::ArrayRepeat`. Codegen drops the zero memset and emits plain `malloc`. The fill loop need not be the very next statement: a guarded forward scan (`fill_loop_follows`) walks the rest of the block and accepts the loop only if nothing between reads or diverts the buffer.

```axle
let arr = i32[1_000_000];        // without uninit_ok: malloc + memset 4 MB
for (i of 0..1_000_000) {
    arr[i] = compute(i);          // overwrites all
}
```

The matching is **narrow**:
- Top-level `local[idx] = expr`
- In the canonical `for (idx of 0..N)` head, or the equivalent inclusive `for (idx of 0..=N-1)` (not a while or rewritten for)
- No aliasing of `local`
- No nested conditional store

One false positive would expose uninitialised memory → check correctness before perf.

## See also

- [`overview.md`](overview.md)
- [`arithmetic-folds.md`](arithmetic-folds.md) — peephole + const_fold (pre-check)
- [`../../memory/tiers/heap.md`](../../memory/tiers/heap.md) — how codegen consumes `uninit_ok`
