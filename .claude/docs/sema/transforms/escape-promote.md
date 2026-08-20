# `escape::promote_stack_allocations`

The pass that decides which `new T(...)` can live on the stack.

## Where

`crates/2-sema/axle_sema/src/hir_passes/escape/`
- `collector/` — `collect_escaped_block` (`EscapeCollector`, HirVisit read-only) for the heap → stack pass
- `promoter.rs` — `StackPromoter` (HirVisitMut rewrite) for the heap → stack pass
- `origin.rs` — the shared `OriginMap` alias graph both sub-passes read
- `mod.rs` — orchestration; builds the shared `OwnershipFacts`, runs the heap→stack pass then the arena sub-pass, and holds `peel_escape_receiver`
- `arena/` — second sub-pass that promotes the `HeapAlloc`s the stack pass left behind (they frame-escape, so they cannot go on the stack, but stay confined to the current frame) to `ArenaAlloc`, inside functions that already use an arena. The rewrite swaps only the expression **kind** (`HeapAlloc` → `ArenaAlloc`); the node keeps its original `.ty = HeapOwned<T>` and is **never** retyped to `ArenaRef` — codegen dispatches on `kind`, not `ty`, mirroring the `StackPromoter` contract. Because the type is unchanged, the per-iteration loop / frame-escape analysis distinguishes a promotable allocation by its **origin** (the alloc site), not by its type. Layout: `arena/{mod, escape, frame_util, promote}.rs` (`escape.rs` = the exhaustive `FrameWalker` + `collect_frame_escape`; its container-edge fixpoint rides the kernel worklist `axle_sema_kernel::dataflow::propagate`).

### An allocation behind a call (via `factory_inline`)

This pass is intra-procedural, so `let a = make(i)` is opaque to it: the
allocation lives in `make`, where being returned *is* an escape, and it stays
`HeapAlloc` with a `malloc` / `free` per call.

The pre-check `factory_inline` pass (runs just before `ctor_inline`) splices the
returned allocation into the binding, so `let a = make(i)` becomes
`let a = new Node(i)` — a site this pass already decides. What the caller then
gets is its **own** verdict: a scope-local binding promotes, and one whose value
is stored into a surviving buffer stays on the heap, exactly as if the user had
written the allocation there. Measured: 362 ms → 3 ms at `-O1` on twenty million
iterations. See [`factory-inline.md`](factory-inline.md).

### Owned object graph (via `ctor_inline`)

A container that owns its children (`class Pair { a:Wrap; b:Wrap }`) allocates them inside its constructor with `self` as the store target. The children frame-escape the ctor and stay heap.

The pre-check `ctor_inline` pass (runs just before) splices the constructor body into the `let p = new C(...)` site with `self` → the container local. So `p.a = new Wrap(...)` becomes a local-receiver store, which this pass already handles.

**The child's tier follows the container's.** A container that owns its
children carries a synth destructor, so the arena sub-pass never promotes
the *container* (it skips `classes_with_dtor`): the container is either
`StackAlloc` (non-escaping) or `HeapAlloc` (escaping) — never arena. Its
owned children must therefore match: **stack** with a stack container,
**heap** with an escaping one. The `owned_stack` step (between the stack
pass and the arena sub-pass) implements this:

- For each inlined container the stack pass just made `StackAlloc`, it
  rewrites the container's single-write owned-heap **leaf** children
  `HeapAlloc` → `StackAlloc` (their tier follows the stack-promoted container).
  No fixpoint is needed: the container being `StackAlloc` is itself the
  proof it doesn't escape, and a child can only escape by a pointer-field
  read that `peel_escape_receiver` routes back to the container — which
  would then not be `StackAlloc`.
- **Atomic gate ⟺ dtor elision**: the container qualifies only if *every*
  owned-heap field is single-write with a leaf `HeapAlloc`. When it does,
  each child is stack-promoted and the container is recorded in
  `HirProgram::dtor_elided_containers`, so `drop_insertion` drops its
  `StackDtor` — a stack child freed by `libc::free` would corrupt the
  frame, and eliding the dtor is also what unblocks SROA on the container
  alloca (the `__dtor(&self)` call would otherwise take its address).
  Single-write is mandatory: a reassigned owned field is freed by
  `field_reclaim` before its overwrite, which must never hit a stack
  pointer. A child that itself owns heap, a user-dtor class, a
  multi-write field, or an escaping container keeps the heap path.

## When

Pre-check, after `ctor_inline` (which runs after `factory_inline`, which runs
after `array_idioms`), before safety walkers.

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
