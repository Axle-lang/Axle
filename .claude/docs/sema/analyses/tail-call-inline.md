# `tail_call` + `inline_decision`

Two analyses producing hints for codegen.

## `analyses/tail_call.rs`

Detects whether a `return` is in tail-call position: `return callee(args)` where `callee(args)` is the function's last act (no pending cleanup, no defer). The pass only considers the canonical `Return(Some(Call(_)))` HIR shape — wrapped tail calls (e.g. `return f() + 0;`) are not normalised back into tail position.

The pass detects the sites into `program.tail_call_sites: HashSet<HirNodeId>`. A second analysis, `call_effects`, then **projects** that set onto each call node: `HirCallExpr.effect.tail_position` becomes `TailPosition::Tail`. Codegen reads the per-node field (no map lookup) and emits the LLVM `tail` qualifier on the matching call instruction — "sema decides, codegen reads" (CONV-001). See [`lowering-stamps.md`](lowering-stamps.md) for the `call_effects` projection.

LLVM can then do **tail call optimisation**: reuse the current frame instead of pushing a new one.

### Relation to TRE

This analysis is the *hint*; the HIR-side rewriter that turns terminal recursion into an explicit loop is `self_tail_call` (TRE), now implemented — see [`../transforms/tail-call-tre.md`](../transforms/tail-call-tre.md). When a function qualifies for TRE, the recursion is removed outright; for the calls TRE can't convert (non-tail, mutual, ineligible), the `tail` qualifier is all the help LLVM gets.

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
