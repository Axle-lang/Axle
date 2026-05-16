# `escape::promote_stack_allocations`

The pass that decides which `new T(...)` can live on the stack.

## Where

`crates/axle_sema/src/hir_builder/transforms/escape/`
- `collector.rs` — `EscapeCollector` (HirVisit read-only)
- `promoter.rs` — `StackPromoter` (HirVisitMut rewrite)
- `mod.rs` — orchestration

## When

Pre-check, after `array_idioms`, before safety walkers.

## Algorithm

### Phase 1: EscapeCollector
Reads the HIR. For each `HirExprKind::HeapAlloc(node_id)`, checks if in an escape position:
- Return (return / throw)
- Argument of a retaining callee (`own<T>`, `shared<T>`, unknown)
- Stored in struct field
- Pushed to a collection (`ArrayInit`, `TupleInit`)
- Bound to try-resources
- Materialised as `Ternary` / `If` branch
- `spawn` argument (auto-promoted shared)

`borrowed` / `mut<T>` parameters do **not** cause escape.

Collects a `HashSet<HirNodeId>` of escaped allocs.

### Phase 2: StackPromoter
Mutates the HIR. For each `HeapAlloc` **not** escaped, rewrites to `StackAlloc`. `HirAllocation` payload preserved verbatim.

## Limits

- Function-local (no inter-procedural)
- Not for `MallocArray` (dynamic arrays always heap)
- Sound but conservative

## See also

- [`../../memory/ownership/escape-analysis.md`](../../memory/ownership/escape-analysis.md) — concept
- [`../../memory/tiers/stack.md`](../../memory/tiers/stack.md)
- [`slot-class.md`](slot-class.md)
