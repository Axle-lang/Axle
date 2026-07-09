# `escape::promote_stack_allocations`

The pass that decides which `new T(...)` can live on the stack.

## Where

`crates/axle_sema/src/hir_passes/escape/`
- `collector.rs` — `collect_escaped_block` (`EscapeCollector`, HirVisit read-only) for the heap → stack pass
- `promoter.rs` — `StackPromoter` (HirVisitMut rewrite) for the heap → stack pass
- `origin.rs` — the shared `OriginMap` alias graph both sub-passes read
- `mod.rs` — orchestration; builds the shared `OwnershipFacts`, runs the heap→stack pass then the arena sub-pass, and holds `peel_escape_receiver`
- `arena/` — second sub-pass that promotes the `HeapAlloc`s the stack pass left behind (they frame-escape, so they cannot go on the stack, but stay confined to the current frame) to `ArenaAlloc`, inside functions that already use an arena. The rewrite swaps only the expression **kind** (`HeapAlloc` → `ArenaAlloc`); the node keeps its original `.ty = HeapOwned<T>` and is **never** retyped to `ArenaRef` — codegen dispatches on `kind`, not `ty`, mirroring the `StackPromoter` contract. Because the type is unchanged, the per-iteration loop / frame-escape analysis distinguishes a promotable allocation by its **origin** (the alloc site), not by its type. Layout: `arena/{mod, escape, frame_util, promote, container_record}.rs` (`escape.rs` = the exhaustive `FrameWalker` + `collect_frame_escape`; its container-edge fixpoint rides the kernel worklist `axle_sema_kernel::dataflow::propagate`).

### Owned object graph (via `ctor_inline`)

A container that owns its children (`class Pair { a:Wrap; b:Wrap }`)
allocates them inside its constructor, where the store target is `self` —
so the children frame-escape the ctor and stay heap. The pre-check
`ctor_inline` pass (runs just before this one) splices the constructor
body in at the `let p = new C(...)` site with `self` → the container
local, so `p.a = new Wrap(...)` is a local-receiver store this pass
already handles. Two additions here close the loop:

- **Guard lift** (`escape.rs`, `owned_field_promotable`): a
  `HeapOwned<class>` store into a field is normally force-escaped (the
  container's synth dtor would `libc::free` it). The lift ties the child
  to the container instead — but only for an **inlined synth-only-dtor
  container** whose field is **single-assignment** (a reassigned field
  would have its prior arena value freed by `field_reclaim`).
- **Atomic elision record** (`container_record.rs`): after promotion, a
  container whose *every* owned-heap child became `ArenaAlloc` is recorded
  in `HirProgram::arena_container_bindings`, and `drop_insertion` elides
  its `StackDtor`. Promotion of every child ⟺ elision of the destructor is
  one fact — no `libc::free` reaches an arena child. A child that itself
  owns heap, a user-dtor class, or an escaping container keeps the heap path.

## When

Pre-check, after `ctor_inline` (which runs after `array_idioms`), before safety walkers.

Two whole function classes are skipped: an **`async` body** (it suspends by returning — a stack/arena promotion would die at every suspend while the value lives on in the frame) and a **`carried_body`** stdlib generic (its drop statements were placed against the un-promoted shape at stdlib build time; promoting here would desync that cleanup).

## Algorithm

Callee argument retention is resolved through the shared
`hir_shared::ownership_facts::OwnershipFacts` (built once per program):
`retains_arg_async` for call arguments — an `async` callee retains
**every** argument — and `ctor_retains_arg` for a `new Class(...)`
allocation's value arguments (it carries no static call target).

### Phase 1: escape collection (`collect_escaped_block`)
Reads the HIR. For each `HirExprKind::HeapAlloc(node_id)`, checks if in an escape position:
- Return (return / throw / block tail expression)
- Argument of a retaining callee (`own` param, `Shared<T>` arg, unknown target, or ANY argument of an `async` callee)
- Stored in struct field
- Moved into an enum payload (`EnumCtor` — owned by the enum, freed by its teardown)
- Pushed to a collection (`ArrayInit`, `TupleInit`)
- Bound to try-resources
- Materialised as a value-position branch of any conditional form — either branch of a `Ternary` / `If`, any `Match` arm body, either operand of `??` (routed through `HirExpr::for_each_conditional_branch`)
- `spawn` argument (auto-promoted shared)
- Field or index read whose value escapes (`obj.field`, `arr[i]`) — `peel_escape_receiver`
  peels to the container, which escapes instead (the container owns the field's
  allocation; a stack/arena promotion would free it before the escapee — the UAF
  guard for a class-typed field read across a `spawn` boundary). A by-value
  scalar read does not peel — a copied scalar cannot alias the container's storage.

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
