# `escape::promote_stack_allocations`

The pass that decides which `new T(...)` can live on the stack.

## Where

`crates/2-sema/axle_sema/src/hir_passes/memory/escape/`
- `collector/` — `collect_escaped_block` (`EscapeCollector`, HirVisit read-only) for the heap → stack pass
- `promoter.rs` — `StackPromoter` (HirVisitMut rewrite) for the heap → stack pass
- `origin.rs` — the shared `OriginMap` alias graph both sub-passes read
- `mod.rs` — orchestration; builds the shared `OwnershipFacts`, runs the heap→stack pass then the arena sub-pass, and holds `peel_escape_receiver`
- `arena/` — second sub-pass that promotes the `HeapAlloc`s the stack pass left behind (they frame-escape, so they cannot go on the stack, but stay confined to the current frame) to `ArenaAlloc`, inside functions that already use an arena. The rewrite swaps only the expression **kind** (`HeapAlloc` → `ArenaAlloc`); the node keeps its original `.ty = HeapOwned<T>` and is **never** retyped to `ArenaRef` — codegen dispatches on `kind`, not `ty`, mirroring the `StackPromoter` contract. Because the type is unchanged, the per-iteration loop / frame-escape analysis distinguishes a promotable allocation by its **origin** (the alloc site), not by its type. Layout: `arena/{mod, escape, frame_util, promote}.rs` (`escape.rs` = the exhaustive `FrameWalker` + `collect_frame_escape`; its container-edge fixpoint rides the kernel worklist `axle_sema_kernel::dataflow::propagate`).

### Owned object graph (via `ctor_inline`)

A container that owns its children (`class Pair { a:Wrap; b:Wrap }`)
allocates them inside its constructor, where the store target is `self` —
so the children frame-escape the ctor and stay heap. The pre-check
`ctor_inline` pass (runs just before this one) splices the constructor
body in at the `let p = new C(...)` site with `self` → the container
local, so `p.a = new Wrap(...)` is a local-receiver store this pass
already handles.

`ctor_inline` runs in the pre-check half, after `synth_dtor` (it reads the
`ClassFacts::dtor` origin `synth_dtor` stamps) and before `escape_promote` (the
spliced stores must be what the escape / arena passes see). It cannot sit
post-check where `inline_trivial` lives: a post-escape inline is invisible to
arena promotion.
Its gate is tight — only a `let p = new C(pure args)` site whose class `C`:

- is a base-less, non-template, non-handle class with a **synth-only**
  destructor;
- has a ctor that is a straight line of `self.field = rhs`, one per field,
  covering every field, and nothing else;
- gives every owned-heap field an rhs `new Child(pure args)` where `Child` has
  **no destructor at all** — a leaf, since promoting a child that itself owns
  heap would leak its children once the child goes arena;
- gives every POD field a pure-leaf rhs.

The un-inlined `C::__ctor` stays in the program, so an escaping
`new C(...)` (returned / stored / thrown) still calls it.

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
  each child is stack-promoted and the container's binding is stamped
  `HirLocal::frame_reclaims_owned_graph`, so `drop_insertion` drops its
  `StackDtor` — a stack child freed by `libc::free` would corrupt the
  frame, and eliding the dtor is also what unblocks SROA on the container
  alloca (the `__dtor(&self)` call would otherwise take its address).
  Single-write is mandatory: a reassigned owned field is freed by
  `drop_insertion` before its overwrite, which must never hit a stack
  pointer. The count covers `Assign` and `Compound` stores alike. A child
  that itself owns heap, a user-dtor class, a multi-write field, or an
  escaping container keeps the heap path.

### Arena safety rails

The arena sub-pass classifies each `HeapAlloc` the stack pass left behind as
**frame escape** (crosses the function boundary — return, throw, spawn, stored
through a `Deref` / `Param` lvalue, handed to an owning callee) or **scope
escape only** (outlives a lexical block but stays in the frame). Only the
latter is rewritten to `ArenaAlloc`, so codegen emits `axle_arena_allocate` and
the function's exit `axle_arena_reset` reclaims it in bulk, with no individual
`free`. It refuses to promote, and leaves on the heap:

- a class with a user destructor — arena reset is a bulk free, per-object dtors
  do not run;
- a stdlib handle class — the LLVM value is an i64 registry handle, not a heap
  struct (same reason as `StackPromoter`);
- a value flowing out of a conditional / `If` branch — the result-of-conditional
  flow is not tracked, so it escapes conservatively to frame;
- a value visible in a lambda body — the cross-frame closure path is not
  modelled, so any such value is treated as escaping past the function.

`arena/escape.rs` holds the `FrameWalker` + `collect_frame_escape`;
`arena/promote.rs` the `ArenaPromoter` rewrite.

## Two passes, because they answer two things

`escape_analyse` writes the **fact**; `escape_promote` acts on it.

| Row | Tier | Answers |
|---|---|---|
| `escape_analyse` | `Lower` | does this allocation outlive its scope? Stamps `AllocEscape` on every `HeapAlloc` and every `Closure`, in **every** body. Also stamps each launch's argument handover (`hir_passes::escape::handover`) — what a task keeps alive past its scope, which `drop_insertion` reads beside the verdict. The unconsumed-result release is `thread_result_release`'s, in the analyses phase, where the target's ownership proof is stamped. |
| `escape_promote` | `Lower` | should a confined one live on the stack instead? Rewrites the kind. |

Written as one pass, the rewrite *was* the fact: a surviving `HeapAlloc` meant
"escaped" only where the promotion had run, and meant nothing where it had not.
`drop_insertion` had to guess, and both guesses are wrong — registering a
scope-exit release for every survivor double-frees eleven samples, registering
none leaks thirteen. The promotion declines two whole function classes, so this
was not hypothetical: an **`async` body** (it suspends by returning, and a stack
slot dies at every suspend while the value lives on in the frame) and a
**`carried_body`** stdlib generic (its drop statements were placed against the
un-promoted shape at stdlib build time). The analysis covers both.

### Why the promotion is still `Lower`

Not because anything reads its output as a fact — nothing does any more — but
because of **where it sits**. It must precede `drop_insertion`, which plans
cleanups against the final shape, and every position before `drop_insertion`
also precedes a verifier. `check_order`'s first tier rule refuses an optional
pass there, and rightly: a rewrite the verifiers read would make a diagnostic
depend on the optimisation level. `ctor_inline` and `factory_inline` sit in the
same stretch and carry the same verdict for the same reason.

## When

Pre-check, after `ctor_inline` (which runs after `array_idioms`), before safety walkers.

## Algorithm

Callee argument retention is resolved through the shared
`axle_hir_facts::ownership::retention::OwnershipFacts` (built once per program):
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
- Materialised as a value-position branch of any conditional form — either branch of a `Ternary` / `If`, any `Match` arm body, either operand of `??` (routed through `HirExpr::for_each_branch`)
- `spawn` argument (auto-promoted shared)
- Field or index read whose value escapes (`obj.field`, `arr[i]`) — `peel_escape_receiver`
  peels to the container, which escapes instead (the container owns the field's
  allocation; a stack/arena promotion would free it before the escapee — the UAF
  guard for a class-typed field read across a `spawn` boundary). A by-value
  scalar read does not peel — a copied scalar cannot alias the container's storage.
  The peel applies in every position a value is classified, the reassignment
  `q = obj.field` included: the recorded edge is the container's, so an
  escaping `q` keeps `obj` heap-resident.

Borrowed (default) / `mut` parameters do **not** cause escape.

Collects a `HashSet<HirNodeId>` of escaped allocs, which `EscapeStamper` then
writes onto the nodes as `AllocEscape::Escapes` / `AllocEscape::Confined`. The
set never leaves the pass — a set keyed on node ids does not survive the
inlining and instantiation that renumber what they copy, which is why the
verdict rides the node like `CtorDisposition` beside it.

### Phase 2: StackPromoter (a `Lower` pass, by position)
Mutates the HIR. For each `HeapAlloc` the stamp calls `Confined`, rewrites to
`StackAlloc`. The `HirAllocation` payload — the stamp included — is preserved
verbatim, so the verdict is still readable after the rewrite.

## Limits

- Function-local (no inter-procedural)
- Not for `MallocArray` (dynamic arrays always heap)
- Sound but conservative

## See also

- [`../../memory/ownership/escape-analysis.md`](../../memory/ownership/escape-analysis.md) — concept
- [`../../memory/tiers/stack.md`](../../memory/tiers/stack.md)
- [`slot-class.md`](slot-class.md)
