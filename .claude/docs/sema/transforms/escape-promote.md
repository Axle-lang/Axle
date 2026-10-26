# `escape::promote_stack_allocations`

An **escape** is an allocation that is still reachable after the scope that
made it has ended: returned, stored in a longer-lived place, or handed to a task
that outlives the call. A **promotion** moves an allocation that does not escape
off the heap, to the stack or to the frame's arena. This pass decides which
`new T(...)` sites can be promoted.

It works in two steps, and the steps are separate rows of the schedule:

```text
  HeapAlloc (the default tier of new T(...))
     |
     | escape_analyse      stamps AllocEscape on every allocation, in every body
     v
  AllocEscape::Escapes / ::Confined
     |
     | escape_promote      rewrites the kind, never the stamp
     |   StackPromoter        Confined            -> StackAlloc
     |   owned_stack          leaf children of a
     |                        StackAlloc container -> StackAlloc, and the
     |                        container's destructor is elided
     |   arena                scope-only escapes  -> ArenaAlloc
     v
  the kind that codegen dispatches on
```

## Where

`crates/2-sema/axle_sema/src/hir_passes/memory/escape/`

- `collector/` holds `collect_escaped_block` and `EscapeCollector`, a read-only
  `HirVisit` walk for the heap-to-stack pass. `walk.rs` is its traversal.
- `promoter.rs` holds `StackPromoter`, the `HirVisitMut` rewrite that turns a
  confined `HeapAlloc` into a `StackAlloc`.
- `owned_stack.rs` promotes the owned children of an inlined container, and
  stamps the container for destructor elision. It is described below.
- `origin.rs` holds `OriginMap`, the alias graph that both sub-passes read.
- `seal.rs` reconciles escapes through reassigned locals, to a fixpoint.
- `stamp.rs` writes the `AllocEscape` verdict onto each node. It is the
  `escape_analyse` row.
- `handover/` writes each launch's argument handover. It is also part of
  `escape_analyse`.
- `frame_confinement.rs` writes `HirMallocArray::confinement` on each
  `malloc<T>(k)` buffer that only its own frame reaches. It is also part of
  `escape_analyse`; see below.
- `owned_util.rs` holds the destructor-class lookup and the teardown table.
- `mod.rs` orchestrates the passes. It builds the shared `OwnershipFacts`, runs
  the heap-to-stack pass, then `owned_stack`, then the arena pass. It also holds
  `peel_escape_receiver`.
- `arena/` is the second sub-pass. `arena/{mod, promote}.rs` rewrite;
  `arena/frame_escape/` decides what stays on the heap: `walker.rs` holds the
  `FrameWalker` state and its peel rules, `assign.rs` where a store ties its value,
  `visit.rs` the exhaustive descent, `collect.rs` `collect_frame_escape` with the
  container-edge fixpoint on the kernel worklist
  `axle_sema_kernel::dataflow::propagate`, and `classify.rs` the one-shot
  predicates.

The arena sub-pass rewrites only the expression **kind**, `HeapAlloc` to
`ArenaAlloc`. The node keeps its `.ty = HeapOwned<T>`, and it is never retyped to
`ArenaRef`. Codegen dispatches on the kind, not the type. The same contract holds
for `StackPromoter`.

### Owned object graph (via `ctor_inline`)

A container that owns its children (`class Pair { a:Wrap; b:Wrap }`) allocates
them inside its constructor. There the store target is `self`, so the children
look like they escape the constructor, and they stay on the heap. The pre-check
`ctor_inline` pass splices the constructor body in at the `let p = new C(...)`
site, with `self` replaced by the container local. The stores then read
`p.a = new Wrap(...)`, a store through a local receiver that this pass already
handles.

`ctor_inline` runs after `synth_dtor`, which stamps the destructor origin that
`ctor_inline` reads. It runs before `escape_promote`, because the spliced stores
must be what the escape and arena passes see. It cannot sit in the post-check
half, where `inline_trivial` lives, because a post-escape inline is invisible to
arena promotion.

The gate is narrow. Only a `let p = new C(pure args)` site is spliced, and only
when class `C`:

- is base-less and has no type parameters, and it is not a stdlib handle, and
  its destructor is synthesised, not user-written;
- has a constructor that is a straight line of `self.field = rhs`, one per
  field, covering every field and nothing else;
- gives every owned-heap field a `new Child(pure args)` rhs, where `Child` has
  **no destructor at all**. A child that itself owns heap would leak its own
  children once it is promoted off the heap;
- gives every plain-data field a pure-leaf rhs.

The un-inlined `C::__ctor` stays in the program, so an escaping `new C(...)`
(returned, stored or thrown) still calls it.

**The child's tier follows the container's.** `owned_stack` runs between the
stack pass and the arena pass:

- For each inlined container that the stack pass just made `StackAlloc`, it
  rewrites the container's single-write owned-heap **leaf** children from
  `HeapAlloc` to `StackAlloc`. No fixpoint is needed: a container that is
  `StackAlloc` has already been shown not to escape, and a child can only escape
  through a read that `peel_escape_receiver` routes back to the container.
- **The gate is atomic, and it is tied to destructor elision.** The container
  qualifies only if *every* owned-heap field is single-write and holds a leaf
  `HeapAlloc`. When it does, each child is promoted, and the container's binding
  is stamped `HirLocal::frame_reclaims_owned_graph`. `drop_insertion` then drops
  the container's `StackDtor`. A stack child freed by `libc::free` would corrupt
  the frame, and eliding the destructor also lets LLVM dissolve the container.
- A write counts as a store whether it is an assignment or a compound
  assignment. A reassigned owned field is freed by `drop_insertion` before its
  overwrite, and that free must never touch a stack pointer. A child that owns
  heap, a class with its own user destructor, a multi-write field, or an escaping
  container all keep the heap path.

### Arena safety rails

The arena sub-pass classifies each `HeapAlloc` that the stack pass left behind:

- **Frame escape.** The value crosses the function boundary. It is returned,
  thrown, spawned, stored through a `Deref` or a `Param` lvalue, or handed to a
  callee that owns it. Such a value stays on the heap.
- **Scope escape only.** The value outlives a lexical block but stays in the
  frame. Only this kind is rewritten to `ArenaAlloc`. Codegen then emits
  `axle_arena_allocate`, and the function's exit `axle_arena_reset` reclaims it
  in bulk.

The arena pass leaves these on the heap:

- a stdlib handle class. Its LLVM value is a registry handle, not a heap struct,
  for the same reason `StackPromoter` skips it;
- a value flowing out of a conditional branch. The flow of a conditional result
  is not tracked, so such a value is treated as escaping to the frame;
- a value visible in a lambda body. The closure path across frames is not
  modelled, so such a value is treated as escaping past the function;
- a class whose teardown is non-trivial but names no destructor function. Nothing
  would run its release.

A class with a destructor is **not** refused. It is promoted with a finalizer,
which the arena runs at rewind, when its teardown is `FieldRelease` or
`UserEffecting`. Bodies that are native shims, `async` or carried stdlib
generics are not rewritten at all. The arena pass only visits rewritable bodies.

## Two passes, because they answer two things

`escape_analyse` writes the **fact**. `escape_promote` acts on it.

| Row | Tier | Answers |
|---|---|---|
| `escape_analyse` | `Lower` | Does this allocation outlive its scope? It stamps `AllocEscape` on every `HeapAlloc` and every `Closure`, in **every** body, including the bodies the promotion declines. It also stamps each launch's argument handover (`hir_passes::escape::handover`), which says what a task keeps alive past its scope, and each `malloc<T>(k)` buffer's `FrameConfinement` (`hir_passes::escape::frame_confinement`), which says whether the frame alone reaches it. The release of an unconsumed task result is `thread_result_release`'s, in the analyses phase. |
| `escape_promote` | `Lower` | Should a confined allocation live on the stack, or in the arena instead? It rewrites the kind. |

Read as one pass, the rewrite would itself be the fact. A surviving `HeapAlloc`
would then mean "escaped" only when the promotion had run, and "unknown" when it
had not. `drop_insertion` would have to guess, and both guesses are wrong. A
scope-exit release registered for every survivor double-frees the values that
escape, and no release registered leaks the values that do not.

The promotion itself declines three kinds of body: a native shim, an `async`
body (it suspends by returning, so a stack slot would die at every suspend while
the value lives on in the frame), and a `carried_body` stdlib generic (its drop
statements were placed against the un-promoted shape when the stdlib was built).
`is_rewritable_body` names these three refusals. The escape *stamp* still covers
all three.

### Why the promotion is still `Lower`

The promotion is an optimisation, but its position makes it mandatory. It must
run before `drop_insertion`, which plans cleanups against the final shape. Every
position before `drop_insertion` also precedes a verifier. The first tier rule of
`check_order` refuses an optional pass in that stretch, because a rewrite the
verifiers read would make a diagnostic depend on the optimisation level.
`ctor_inline` and `factory_inline` sit in the same stretch, for the same reason.

## When

Pre-check, after `ctor_inline`. In the schedule, `ctor_inline` itself runs after
`array_idioms`. The promotion comes before the safety walkers.

## Algorithm

Whether a callee keeps an argument is answered by the shared
`axle_hir_facts::ownership::retention::OwnershipFacts`, built once per program.
It has two entry points that matter here:

- `retains_arg_async` answers for a call argument. An `async` callee retains
  **every** argument, because the arguments move into a heap coroutine frame.
- `allocation_ctor_args` answers for the value arguments of a
  `new Class(...)` allocation. A constructor has no static call target, so the
  site's resolved constructor (`HirExpr::allocation_ctor_fid`) is the subject:
  each argument is read at that `FunctionId`, the implicit `self` skipped.

### Phase 1: escape collection (`collect_escaped_block`)

The collector reads the HIR. For each `HeapAlloc`, it checks whether the
allocation sits in an escape position:

- a return, a throw, or a block's tail expression;
- an argument of a callee that retains it: an `own` parameter, a `Shared<T>`
  argument, an unresolved target, or any argument of an `async` callee;
- a struct field, or an enum payload (`EnumCtor`), which the enum's teardown then
  owns;
- an element of a collection (`ArrayInit`, `TupleInit`, or the value of an
  `ArrayRepeat`);
- a `try`-resources binding;
- a value-position branch of a conditional form. That covers either branch of a
  ternary or `if`, any `match` arm body, and either operand of `??`. The branches
  are reached through `HirExpr::as_control_flow` and `for_each_branch`;
- a `spawn` argument, and any other launch argument, since a task outlives the
  statement that launched it;
- a field or index read whose value escapes. Here `peel_escape_receiver` steps
  back to the container. The container owns the field's allocation, and promoting
  it would free the allocation under the value that escaped. A by-value scalar
  read does not peel, because a copied scalar cannot alias the container's
  storage. The peel applies in every position the value is classified in,
  including a reassignment such as `q = obj.field`. The escape edge is then the
  container's.

A borrowed or `mut` parameter does not cause an escape. The exception is a
callee whose body parks the parameter somewhere that outlives the call. That
case is decided by the retention facts, not by the parameter's declared
convention.

The collector builds a `HashSet<HirNodeId>` of escaped allocations, and
`EscapeStamper` writes the verdict onto each node as `AllocEscape::Escapes` or
`AllocEscape::Confined`. The set does not leave the pass. A set keyed on node ids
would not survive the inlining and instantiation that renumber the nodes they
copy, which is why the verdict rides on the node itself.

### Phase 2: StackPromoter (a `Lower` pass, by position)

`StackPromoter` mutates the HIR. For each `HeapAlloc` whose stamp is `Confined`,
it rewrites the kind to `StackAlloc`. A stdlib handle class is skipped, because
its value is a registry handle and not a struct. The `HirAllocation` payload,
including the stamp, is carried over unchanged, so the verdict stays readable
after the rewrite. The pass visits the rewritable bodies and every lambda.

## Limits

The limits are listed in the Limits / Uncabled section at the end of this page.

## See also

- [`../../memory/ownership/escape-analysis.md`](../../memory/ownership/escape-analysis.md): the concept
- [`../../memory/tiers/stack.md`](../../memory/tiers/stack.md): the stack tier
- [`slot-class.md`](slot-class.md): the storage class that follows the promotion

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Inter-procedural promotion | Not implemented: the analysis is function-local. A value passed to a callee is judged by the callee's retention facts, not by what the callee does with it | `OwnershipFacts` in `axle_hir_facts/src/ownership/retention.rs` |
| Dynamic arrays (`MallocArray`) | Not promoted by this pass. Only `HeapAlloc` is rewritten; a frame-confined constant-count buffer of plain scalars is placed by `alloc_routing` from the `FrameConfinement` stamp, and any other dynamic array stays on the heap | `StackPromoter` and the arena pass in `hir_passes/memory/escape/` |
