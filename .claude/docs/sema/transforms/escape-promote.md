# `escape::promote_stack_allocations`

The pass that decides which `new T(...)` can live on the stack.

## Where

`crates/axle_sema/src/hir_passes/escape/`
- `collector.rs` — `EscapeCollector` (HirVisit read-only) for the heap → stack pass
- `promoter.rs` — `StackPromoter` (HirVisitMut rewrite) for the heap → stack pass
- `mod.rs` — orchestration; runs the heap→stack pass then the arena sub-pass
- `arena/` — second sub-pass that promotes post-stack-promotion allocations from `StackAlloc` to `ArenaAlloc` inside functions that already use an arena. Layout: `arena/{mod, escape, promote}.rs`.

## When

Pre-check, after `array_idioms`, before safety walkers.

## Algorithm

### Phase 1: EscapeCollector
Reads the HIR. For each `HirExprKind::HeapAlloc(node_id)`, checks if in an escape position:
- Return (return / throw)
- Argument of a retaining callee (`own` param, `Shared<T>` arg, unknown)
- Stored in struct field
- Moved into an enum payload (`EnumCtor` — owned by the enum, freed by its teardown)
- Pushed to a collection (`ArrayInit`, `TupleInit`)
- Bound to try-resources
- Materialised as `Ternary` / `If` branch
- `spawn` argument (auto-promoted shared)
- Field or index read whose value escapes (`obj.field`, `arr[i]`) — `peel_escape_receiver`
  peels to the container, which escapes instead (the container owns the field's
  allocation; a stack/arena promotion would free it before the escapee — the UAF
  guard for a class-typed field read across a `spawn` boundary)

Borrowed (default) / `mut` parameters do **not** cause escape.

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
