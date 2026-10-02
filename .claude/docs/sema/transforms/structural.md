# Structural transforms — dce + inline_trivial + uninit_alloc

Three post-check passes eliminating code and substituting bodies.

## `dce` — dead code elimination

`hir_passes/redundancy/dce.rs` — removes:
- `let x = expr;` where `x` is never used (and `expr` is pure)
- Statements after a `return` / `throw`
- Dead branches detected by const folding (`if (false) { ... }`)

No sophisticated intra-BB DCE (e.g. dead store in `x = a; x = b;`) — left to LLVM.

## `inline_trivial` — function substitution

`hir_passes/dispatch/inline_trivial/` replaces a call with its callee's return
expression, the parameters substituted by the arguments and every node
re-numbered from the program's allocator, when:

- the callee's whole body is one `return <e>`, and `e` is either
  - a **pure arithmetic leaf** (`HirExpr::is_pure_arith_leaf`) — no memory
    access at all; or
  - a **struct of reads**: a struct literal whose every field is a field or
    element read, or arithmetic over them (`is_read_only_expr`), of a struct
    that owns nothing (`is_inert_value_ty`). Opened at the call site the reads
    run where the call did, after the same arguments, so a bounds guard traps
    at the same point; and a value with no teardown needs none of the releases
    a call result is given. A **scalar** read keeps its call: the relational
    and conditional-fault analyses model an accessor such as `size()` or
    `get(i)` at the call (entry facts, the get/set bridge), and a field read
    in its place is a value they do not know. An accessor returning a
    `string`, an object or a `Shared<T>` keeps its call too;
- every argument is a pure arithmetic leaf, so duplicating it changes nothing;
- the target is a `Function`, or a `Method` whose body the class's method
  table names (`HirProgram::resolve_call_fid`) — method calls are direct, so
  the body that runs is the one opened. `self` reads the receiver argument.

What it buys is what LLVM's inliner cannot: the later sema passes see the
substituted body. `const_fold_cleanup` folds what substitution exposes, and
`loop_bounds_hoist` sees an accessor's reads (`table.at(position)`) as the
loop's own, so one precheck covers them instead of a guard per call
(`functions/inline_method_struct_read.axle`).

**Skipped by LSP** ([`../pipeline/config.md`](../pipeline/config.md)) — inlining breaks the `HirNodeId → span` mapping the LSP uses for hover/goto.

## `uninit_alloc` — skip zero-fill

`hir_passes/memory/uninit_alloc/` — when a `let arr = T[N];` is **provably overwritten** by a following fill loop, flips `uninit_ok` on `HirExprKind::ArrayRepeat`. Codegen drops the zero memset and emits plain `malloc`. The fill loop need not be the very next statement: a guarded forward scan (`fill_loop_follows`) walks the rest of the block and accepts the loop only if nothing between reads or diverts the buffer.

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
