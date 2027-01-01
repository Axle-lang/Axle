# `escape::promote_stack_allocations`

**What.** Decides which `new T(...)` sites can be promoted off the heap.

**Why.** A promoted object costs no heap allocation. Two words carry the page:

- **Escape**: an allocation still reachable after its scope ended (returned, stored
  in a longer-lived place, or handed to a task that outlives the call).
- **Promotion**: moving a non-escaping allocation to the stack or the frame's arena.

**How to read it.** The two schedule rows below, then each verdict.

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
     |   arena                scope-only escapes  -> ArenaAlloc; leaf
     |                        children of a spliced container (owned_arena)
     |                        go with it, and it registers no finalizer
     v
  the kind that codegen dispatches on
```

## Where

`crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/`

- `collector/` holds `collect_escaped_block` and `EscapeCollector`, a read-only
  `HirVisit` walk for the heap-to-stack pass. `walk.rs` is its traversal.
- `promoter.rs` holds `StackPromoter`, the `HirVisitMut` rewrite that turns a
  confined `HeapAlloc` into a `StackAlloc`.
- `owned_graph.rs` holds the plan both owned-child steps share: the scan of the
  inlined containers of a tier and the one gate a container must pass, answered
  as a `Result` that names the refusal.
- `owned_stack.rs` promotes the owned children of an inlined container, and
  stamps the container for destructor elision. It is described below.
- `owned_arena.rs` plans the same for a container the arena takes.
  `overwritten_fields.rs` is the whole-program guard of the gate both steps share.
  See below.
- `origin.rs` holds `OriginMap`, the alias graph that both sub-passes read.
- `seal.rs` reconciles escapes through reassigned locals, to a fixpoint.
- `stamp.rs` writes the `AllocEscape` verdict onto each node. It is the
  `escape_analyse` row.
- `handover/` writes each launch's argument handover. It is also part of
  `escape_analyse`.
- `frame_confinement.rs` writes `HirNewArray::confinement` on each
  `new T[k]` buffer that only its own frame reaches. It is also part of
  `escape_analyse`; see below.
- `owned_util.rs` holds `ClassTeardowns`, the per-class teardown table every tier
  decision reads.
- `one_tier.rs` keeps the values of one reassigned slot in one tier.
- `escaping_allocations.rs` is the read-only escape walk `ctor_inline` asks before it
  splices.
- `mod.rs` orchestrates the passes. It builds the shared `OwnershipFacts`, runs
  the heap-to-stack pass, then `owned_stack`, then the arena pass.
- `arena/` is the second sub-pass. `arena/{mod, promote}.rs` rewrite;
  `arena/frame_escape/` decides what stays on the heap: `walker.rs` holds the
  `FrameWalker` state and its peel rules, `assign.rs` where a store ties its value,
  `visit.rs` the exhaustive descent, `collect.rs` `collect_frame_escape` with the
  container-edge fixpoint on the kernel worklist
  `axle_sema_kernel::dataflow::propagate`, and `route.rs` the `EscapeRoute`
  each refusal files.

The arena sub-pass rewrites only the expression **kind**, `HeapAlloc` to
`ArenaAlloc`. The node keeps its `.ty = HeapOwned<T>`, and it is never retyped to
`ArenaRef`. Codegen dispatches on the kind, not the type. The same contract holds
for `StackPromoter`.

The rewrite carries the whole site over: the arguments, the unwind edge, the
resolved constructor (`ctor_fid`) and the constructor disposition (`ctor`). A
site `ctor_inline` spliced reaches the arena as `InlinedAtSite` with its
arguments already emptied, and codegen's arena lowering reads the disposition
rather than calling the constructor again.

### Owned object graph (via `ctor_inline`)

A container that owns its children (`class Pair { a:Wrap; b:Wrap }`) allocates
them inside its constructor. There the store target is `self`, so the children
look like they escape the constructor, and they stay on the heap. The pre-check
`ctor_inline` pass splices the constructor body in at the `let p = new C(...)`
site, with `self` replaced by the container local. The stores then read
`p.a = new Wrap(...)`, a store through a local receiver that this pass already
handles.

`ctor_inline` runs after `synth_destructors`, which stamps the destructor origin that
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
- gives every plain-data field a pure-leaf rhs;
- has at least one field;
- has a constructor that `HirFunction::may_be_spliced_into_call_site` admits: a
  body a pass may rewrite, which the author did not keep out of line
  (`@inline(never)`, `@heat(cold)`, a `branch_outline` split).

The un-inlined `C::__ctor` stays in the program, so an escaping `new C(...)`
(returned, stored or thrown) still calls it. A site the gate refuses keeps
`CtorDisposition::Invoked`, so codegen emits the call; a spliced site is stamped
`CtorDisposition::InlinedAtSite`.

A constructor that declares what it throws is spliced only into a container that does
not escape.

The question is asked of the bodies before the splice, through
`escape::escaping_allocations`. That is the escape walk, read-only, so `escape_analyse`
still finds every allocation unproven. It is asked only when some eligible constructor
raises.

A non-escaping container is a named local. When a spliced store raises, its scope
release and the unwind edge free what was written, over a block the allocation zeroed.
A raising constructor never has `ctor_inits_all`.

An escaping container has no scope release. A splice would leak its block and the
children already stored. So it keeps the call, which frees what it built and the block
it abandoned.

A node id no minter issued cannot carry a verdict, and counts as escaping.

**The child's tier follows the container's.** `owned_stack` runs between the
stack pass and the arena pass:

- For each inlined container that the stack pass just made `StackAlloc`, it
  rewrites the container's single-write owned-heap **leaf** children from
  `HeapAlloc` to `StackAlloc`. No fixpoint is needed: a container that is
  `StackAlloc` has already been shown not to escape, and a child can only escape
  through a read that `OwnershipFacts::container_kept_by` routes back to the container.
- **The gate is atomic, and it is tied to destructor elision.** The container
  qualifies only if *every* owned-heap field is single-write and holds a leaf
  `HeapAlloc`.

  The gate is the one `owned_graph` holds for the arena twin too. It refuses the
  container in these cases:

  - a field written outside construction anywhere in the program (through a
    parameter, an alias or a method);
  - a stdlib handle class;
  - a teardown that is more than the synthesised field release.

  When the gate passes, each child is promoted. The container's binding is stamped
  `HirLocal::frame_reclaims_owned_graph`, and `drop_insertion` then drops the
  container's `StackDtor`.

  A stack child freed by `libc::free` would corrupt the frame. Eliding the destructor
  also lets LLVM dissolve the container.
- A write counts as a store whether it is an assignment, a compound
  assignment, an increment or an address taken (`HirExpr::field_write`). A
  reassigned owned field is freed by `drop_insertion` before its overwrite, and
  that free must never touch a stack pointer. A child that owns heap, a class with
  its own user destructor, a multi-write field, or an escaping container all keep
  the heap path.
- The child must be a fresh object of exactly the declared class, and the
  container may hold nothing else a destructor would release: every other field
  is a by-value primitive (`HirTypeDef::owned_children_of_plain_owner`). A string
  or array field would be leaked by the elided destructor.

**The arena twin.** `owned_arena` runs once per body inside the arena pass, after
`owned_stack` and before the frame-escape fixpoint, on the same gate
(`owned_graph`). A container it admits is promoted with `finalizer = None` and
its children go to the arena with it, all or nothing:

- the walker (`frame_escape/assign.rs`) ties an owned object stored through an
  admitted container's local to it with `add_local_dep`, where every other
  receiver frame-escapes it, so the children escape exactly when the container
  does;
- `ArenaPromoter` drops the registration only for a synthesised `FieldRelease`
  teardown on an admitted spliced site, so a `UserEffecting` class keeps its
  `drop()`;
- the verdict is stamped on the container's binding: `ArenaPromoter` reads it where
  it meets the binding's declaration, so two sites that share a node id (a spliced
  or synthesised node) never share a verdict. A refused container keeps its
  finalizer;
- the gate that refuses a container whose class a program-wide scan
  (`overwritten_fields.rs`) shows written outside a construction is the stack
  twin's too: a store through a parameter or an alias frees the child it displaces,
  which neither an arena block nor a stack slot can take.

A container built by a constructor call is not planned: the stores sit inside
the constructor, and its children stay heap with the destructor registered.
[`../../memory/tiers/arena.md`](../../memory/tiers/arena.md#children-of-a-spliced-container)
holds the conditions in one table.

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
`UserEffecting`. Bodies that are native shims, machines or carried stdlib
generics are not rewritten at all. The arena pass only visits rewritable bodies.

## Two passes, because they answer two things

`escape_analyse` writes the **fact**. `escape_promote` acts on it.

**Row.** `escape_analyse`

- **Tier.** `Lower`
- **Answers.** Does this allocation outlive its scope? It stamps `AllocEscape`
  on every `HeapAlloc` and every `Closure`, in **every** body, including the
  bodies the promotion declines. It also stamps each launch's argument handover
  (`hir_passes::escape::handover`), which says what a task keeps alive past its
  scope, and each `new T[k]` buffer's `FrameConfinement`
  (`hir_passes::escape::frame_confinement`), which says whether the frame alone
  reaches it. The release of an unconsumed task result is
  `thread_result_release`'s, in the analyses phase.

**Row.** `escape_promote`

- **Tier.** `Lower`
- **Answers.** Should a confined allocation live on the stack, or in the arena
  instead? It rewrites the kind.

Read as one pass, the rewrite would itself be the fact. A surviving `HeapAlloc`
would then mean "escaped" only when the promotion had run, and "unknown" when it
had not. `drop_insertion` would have to guess, and both guesses are wrong. A
scope-exit release registered for every survivor double-frees the values that
escape, and no release registered leaks the values that do not.

The promotion itself declines three kinds of body: a native shim, a
machine (it suspends by returning, so a stack slot would die at every suspend while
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
`axle_sema_facts::ownership::retention::OwnershipFacts`, built once per program.
It has two entry points that matter here:

- `holders_of` answers for a call argument, joined over the bodies of a trait
  slot, and the escape walkers read it whole. A machine callee retains
  **every** argument, because the arguments move into a heap coroutine frame;
  `lends_arg` is the stricter projection a frame-bounded placement trusts, and a
  stdlib build's trait slots never lend. The stack walk alone asks one more
  question, of a call an `await` consumes where it is made: whether the release
  side's door (`CallMoves::argument_holders`) strikes the frame, which leaves
  the argument with its caller, frame-owned and off the stack
  ([escape analysis](../../memory/ownership/escape-analysis.md)).
- `allocation_ctor_args` answers for the value arguments of a
  `new Class(...)` allocation. A constructor has no static call target, so the
  site's resolved constructor (`HirExpr::allocation_ctor_fid`) is the subject:
  each argument is read at that `FunctionId`, the implicit `self` skipped.

### Phase 1: escape collection (`collect_escaped_block`)

The collector reads the HIR. For each `HeapAlloc`, it checks whether the
allocation sits in an escape position:

- a return, a throw, or a block's tail expression that is not a name from outside it;
- an argument of a callee that retains it: an `own` parameter, a `Shared<T>`
  argument, an unresolved target, or any argument of a machine callee;
- a struct field, or an enum payload (`EnumCtor`), which the enum's teardown then
  owns;
- an element of a collection (`ArrayInit`, `TupleInit`, or the value of an
  `ArrayRepeat`);
- a `try`-resources binding;
- a value-position branch of a conditional form **whose own value escapes**.
  That covers either branch of a ternary or `if`, any `match` arm body, and
  either operand of `??`, reached through `HirExpr::as_control_flow` and
  `for_each_branch` when the conditional is classified.

  A conditional that stays in its frame leaves its arms confined, and that is what
  lets `drop_insertion` release them. For example, `let n = c ? new A() : new A(); return n.v;`.

  The arms are tied all-or-nothing. The value is whichever arm ran, so one escaping
  position escapes every arm.

  The same holds through a binding. `OriginMap` gives a local initialised from a
  conditional one origin per arm, and a reassignment from a conditional records one edge
  per arm. So `return n`, `h.f = n`, `keep(n)` over an `own` parameter, and a later
  `return` of a reassigned slot each escape all arms;
- a value stored into a parameter slot. A parameter is not tracked through the
  origin map, so what it is handed may leave through the parameter itself
  (`p = new A(); return p`);
- a `spawn` argument, and any other launch argument, since a task outlives the
  statement that launched it;
- a field or index read whose value escapes. Here `OwnershipFacts::container_kept_by`
  steps back to the container. The container owns the field's allocation, and promoting
  it would free the allocation under the value that escaped. A read that
  yields only numbers (a scalar, an `enum` without a payload, a struct of plain
  data) does not peel, because a copy names nothing of the container. The peel
  applies in every position the value is classified in,
  including a reassignment such as `q = obj.field`. The escape edge is then the
  container's;
- a slot's declaration, when the slot is reassigned from a loop it outlives or
  from an object with a destructor and the value stored is an allocation, fresh
  or held by another local (`prev = cur`). A reassigned slot keeps every value it
  holds in one tier, because the release differs per tier. A call result that may
  name one of its arguments (`OwnershipFacts::arguments_named_by_result`) counts as
  an alias of that argument; any other call result carries nothing to follow here, and
  `escape/one_tier.rs` keeps the objects made beside it on the heap. A call behind an
  inline `catch` is one too: the block's own name is followed to what it holds. So is an
  object the block of an arm makes and names, and one named before it is stored there
  (`let mine = new Node(2); held = mine;`).
  `await spawn f(x)` is such a call result (`HirExpr::produced_by_call`): the task
  has ended, so what it returns names `x` as `f(x)` would.

A borrowed or `mut` parameter does not cause an escape. The exception is a
callee whose body parks the parameter somewhere that outlives the call. That
case is decided by the retention facts, not by the parameter's declared
convention.

The collector builds a `HashSet<HirNodeId>` of escaped allocations, and
`EscapeStamper` writes the verdict onto each node as `AllocEscape::Escapes` or
`AllocEscape::Confined`. The set does not leave the pass. A set keyed on node ids
would not survive the inlining and instantiation that renumber the nodes they
copy, which is why the verdict rides on the node itself.

Three more verdicts refine those two. **None of them is stack-promotable.**

| `AllocEscape` | Meaning | Who releases |
|---|---|---|
| `Unproven` | the default, nothing has answered | nobody is asked: the mandatory row answers every site |
| `Escapes` | a reference survives the scope | whoever it escaped to |
| `Confined` | dies with its scope; may be promoted | this scope |
| `OutlivesItsSlot` | dies with its frame, but a frame slot cannot hold it | the frame |
| `SharesAHeapSlot` | shares a name or a choice with an object made elsewhere | the frame, as a heap object |
| `EscapesToJoinedTasks` | survives only through tasks the frame awaits on every path | the frame, after the awaits |

`EscapesToJoinedTasks` is written by `escape/handover/joined_tasks`, after the handovers it
reads. Its release is owed at normal exits only, and a monitor on it is never private to its
frame.

Guard: the unit tests of `hir_passes/memory/escape/tests.rs`.

### Phase 2: StackPromoter (a `Lower` pass, by position)

`StackPromoter` mutates the HIR. For each `HeapAlloc` whose stamp is `Confined`,
it rewrites the kind to `StackAlloc`. A stdlib handle class is skipped, because
its value is a registry handle and not a struct. The `HirAllocation` payload,
including the stamp, is carried over unchanged, so the verdict stays readable
after the rewrite. The pass visits the rewritable bodies.

It also puts the environment of a confined closure in the frame, when every handle the closure
captured lasts as long as the frame
([escape-analysis.md](../../memory/ownership/escape-analysis.md#a-closure-and-the-handles-it-captured)).

## Limits

The limits are listed in the Limits / Uncabled section at the end of this page.

## See also

- [`../../memory/ownership/escape-analysis.md`](../../memory/ownership/escape-analysis.md): the concept
- [`../../memory/tiers/stack.md`](../../memory/tiers/stack.md): the stack tier
- [`slot-class.md`](slot-class.md): the storage class that follows the promotion
- [`factory-inline.md`](factory-inline.md) — the row that turns a factory call into an allocation this pass can judge.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Inter-procedural promotion | Not implemented: the analysis is function-local. A value passed to a callee is judged by the callee's retention facts, not by what the callee does with it | `OwnershipFacts` in `axle_sema_facts/src/ownership/retention.rs` |
| Dynamic arrays (`NewArray`) | Not promoted by this pass. Only `HeapAlloc` is rewritten; a frame-confined constant-count buffer of plain scalars is placed by `alloc_routing` from the `FrameConfinement` stamp, and any other dynamic array stays on the heap | `StackPromoter` and the arena pass in `hir_passes/memory/escape/` |
