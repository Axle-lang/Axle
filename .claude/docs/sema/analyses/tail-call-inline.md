# `tail_call` + `inline_decision`

Two analyses producing hints for codegen.

## `analyses/tail_call.rs`

Detects whether a `return` is in tail-call position: `return callee(args)` where `callee(args)` is the function's last act (no pending cleanup, no defer). The pass only considers the canonical `Return(Some(Call(_)))` HIR shape — wrapped tail calls (e.g. `return f() + 0;`) are not normalised back into tail position.

Stored as a set of `HirNodeId`s on `program.tail_call_sites: HashSet<HirNodeId>` (no per-call boolean on `HirCallExpr`). Codegen consults `cg.hir.tail_call_sites.contains(&expr_id)` at every call site and emits the LLVM `tail` attribute on the matching call instruction.

LLVM can then do **tail call optimisation**: reuse the current frame instead of pushing a new one. Important for terminal recursion (iterative Fibonacci, etc.) which would otherwise stack-overflow.

### Limits

- The HIR-side rewriter transforming terminal recursion into a loop isn't written yet (tracked in [`.claude/roadmap/remaining.md`](../../../roadmap/remaining.md) Phase 3). Today it's just the LLVM `tail` attribute; LLVM does the rest if the IR allows.

## `analyses/inline_decision.rs`

Decides whether a function should be inlined at its call sites. A
three-tier rule (`decide`):
- `Always` — trivial shapes (single-return-leaf, thin wrapper,
  branch-then-return).
- `Hint` — bodies with ≤ `INLINE_HINT_STMT_THRESHOLD` top-level
  statements that don't qualify for `Always`, **or** any function the
  source marked `inline fn` (the keyword escalates the hint to ≥ `Hint`).
- `None` — anything larger, plus `is_native` / `is_async` functions.

Stored on `HirFunction.inline_hint: InlineHint`. Codegen attaches `alwaysinline` / `inlinehint` / (nothing) on the LLVM declaration.

```rust
pub enum InlineHint {
    None,    // nothing: LLVM's cost model decides (default)
    Hint,    // inlinehint attribute
    Always,  // alwaysinline attribute
}
```

## Why sema decides rather than LLVM alone

LLVM has its own inliner and inline-hint heuristics, but its decisions are IR-based (LoC, callee complexity). Sema computes the hint at HIR level — recognising the trivial Axle-specific shapes (single-return-leaf, thin wrapper, branch-then-return; e.g. trivial stdlib ctors) — so codegen stamps `alwaysinline` / `inlinehint` without re-deriving the shape.

## See also

- [`effects.md`](effects.md) — may_throw + purity (consumed by inline_decision)
- [`../transforms/structural.md`](../transforms/structural.md) — `inline_trivial` transform (different: body substitution, not attribute)
- [`../../codegen/optimization/attrs-fn.md`](../../codegen/optimization/attrs-fn.md) — attr emission
