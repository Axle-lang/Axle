# Escape analysis & stack promotion

**What.** For every `new T(...)` and closure, the compiler decides whether the object can live in the stack frame, in the function's arena, or must go to the heap. The programmer writes none of this.

**Why.** A heap allocation costs a `malloc` and a `free`; a stack slot costs nothing. A pointer that escapes into a longer-lived place needs a longer-lived allocation, so the analysis is conservative: in doubt it keeps the heap.

**How to read it.** A collector finds every position where a pointer may escape and stamps the verdict on the node. A promoter rewrites what stayed confined. Start from the question below.

| Question | Section |
|---|---|
| Which tier does this allocation get? | [Quick reference](#quick-reference-which-tier-an-allocation-gets) |
| What makes an allocation escape? | [Escape positions](#the-escape-positions-the-collector-marks) |
| Why is an alias, a reassigned local or a loop holding it on the heap? | [Aliases and reassigned locals](#aliases-reassigned-locals-and-loops) |
| What are the verdicts on the node? | [The `AllocEscape` stamp](#the-allocescape-stamp) |
| Children of a stack object | [`owned_stack`](#owned_stack-the-children-of-a-stack-container) |
| Arrays (`new T[n]`) | [Frame confinement](#frame-confinement-where-a-new-tn-buffer-lives) |
| The arena step | [`arena-promotion.md`](arena-promotion.md) |
| What a callee keeps; what a call's result owns | [`call-retention.md`](call-retention.md), [`fresh-call-results.md`](fresh-call-results.md) |

## Quick reference: which tier an allocation gets

| Allocation situation | Tier chosen |
|---|---|
| Pointer never leaves the frame | `StackAlloc` (frame pop) |
| Leaves its block but not the frame, class not a stdlib handle | `ArenaAlloc` (rewind at function or loop boundary) |
| Returned, thrown, stored into a field, or handed to `spawn` | `HeapAlloc` (owned) |
| Operand of `share`, or a stdlib handle class | `HeapAlloc` (the lowering frees it, or the value is a registry handle) |

An arena site of a class with a non-trivial teardown registers a finalizer.

## In the code

All paths are under `crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/`.

| Step or question | File | Entry point |
|---|---|---|
| The two passes | `mod.rs` | `stamp_escapes`, `promote_stack_allocations` |
| Collect escape positions | `collector/` (`mod.rs`, `walk.rs`, `entry.rs`, `reassign.rs`) | `collect_escaped_block` |
| Write the verdict | `stamp.rs` | `EscapeStamper` |
| Alias map | `origin.rs` | `OriginMap` |
| Reassignment fixpoint | `seal.rs` | `seal` |
| Heap to stack rewrite | `promoter.rs` | `StackPromoter` |
| Children of a stack container | `owned_stack.rs`, gate `owned_graph.rs` | |
| Launch arguments | `handover/` | `stamp_handovers`, `joined_tasks` |
| `new T[k]` confinement | `frame_confinement.rs` | `stamp_frame_confinement` |

## Where it runs

Two rows of `hir_passes/transforms_schedule/pre_check.rs`, after `factory_inline` and `ctor_inline` and before the safety walkers:

| Row | Mandatory? | Does |
|---|---|---|
| `escape_analyse` (`stamp_escapes`) | yes, at every level | stamps `AllocEscape`, launch handovers and `new T[k]` confinement |
| `escape_promote` (`promote_stack_allocations`) | the optimisation | stack rewrite, `owned_stack`, then the arena step |

```text
 every HeapAlloc(node_id)
        │
        ▼
 1  EscapeCollector   read-only HirVisit over the escape positions
        │  escaped sets
        ▼
    EscapeStamper     AllocEscape on every allocation and closure
        │             (every body, machine and carried ones included)
        ▼
 2  StackPromoter     Confined ?  yes ──► HeapAlloc becomes StackAlloc
        │                          no ──► stays HeapAlloc
        ▼
 2b owned_stack       owned leaf children of a stack container join it
        │
        ▼
 3  arena sub-pass    what the stack declined and stays in the frame
                      becomes ArenaAlloc          (arena-promotion.md)
```

**The fact is separate from the rewrite.** `drop_insertion` reads the stamp, so who owes a release is the same answer at every optimisation level. Reading the surviving `HeapAlloc` shape instead would leave an owned local of a machine body with no destructor.

## Why promotion runs before the checks

- The ownership walkers see the tier decision already, so they can compute the right diagnostics.
- Skipping the promotion costs a heap allocation and nothing else, but every position before `drop_insertion` precedes a verifier. An optional pass there would make a diagnostic depend on the optimisation level.

The exact ordering lives in `hir_passes/transforms_schedule/`; see [`../../sema/transforms/escape-promote.md`](../../sema/transforms/escape-promote.md).

## The `AllocEscape` stamp

The verdict lives on the allocation node (and on a `Closure`), not in a set keyed by node id: inlining renumbers nodes.

| Verdict | Meaning | Who releases |
|---|---|---|
| `Unproven` | default: nothing answered | none left behind by the mandatory pass |
| `Escapes` | a reference survives the scope | whoever it escaped to |
| `Confined` | dies with its scope; may be promoted | this scope |
| `OutlivesItsSlot` | dies with its frame, but a frame slot cannot hold it | the frame; may still move to the arena |
| `EscapesToJoinedTasks` | survives only through launches the frame awaits on every path | the frame, after the awaits, at normal exits only |
| `SharesAHeapSlot` | shares a name or choice with an object made elsewhere | the frame, with the heap's release; stays heap |

`OutlivesItsSlot` covers three situations: a later iteration or value still reads the object after a stack slot would be reused; a destructor at an overwrite that one frame teardown cannot honour; an awaited call's coroutine frame reads it by address while its caller keeps it.

### `EscapesToJoinedTasks`

`escape/handover/joined_tasks` refines an `Escapes` allocation whose every escape is a launch the frame awaits.

- The collector is asked a second time with the launch arguments read as borrows, so an allocation that also escapes otherwise never reaches the refinement.
- The allocation is the whole initialiser of a `let`, or every object arm of a `?:` / `match` / `??` initialiser of a never-rebound `let` (other arms `null`); the arms are promoted together or not at all.
- It is never a frame slot, and a monitor on it is never private.

See [`coroutine-await.md`](../../codegen/lowering/coroutine-await.md#the-frame-releases-after-it-awaits).

## The escape positions the collector marks

`EscapeCollector` checks, for each `HirExprKind::HeapAlloc`, whether its node id appears in an escape position.

| Position | Note |
|---|---|
| Returned or thrown, or a block tail | a tail that names a local from outside the block is not one: the name goes on past it (`HirBlock::yields_a_name_from_outside`) |
| Passed to a callee that could keep it | see [below](#an-argument-handed-to-a-call) |
| Released by a written `drop` | see [below](#a-written-drop) |
| Stored in a struct field by assignment, or taken over by a `StructInit` | see [below](#a-field-of-a-struct-literal) |
| Moved into an enum payload (`EnumCtor`) | freed by the enum's `DropEnumPayload` teardown |
| Placed in a collection (`ArrayInit`, `TupleInit`, `ArrayRepeat` value) | |
| Operand of `share x` (`ShareOwned`) | the transition frees the buffer |
| Bound to a `try-resources` declaration | |
| Kept by the constructor a `new` or a `super(…)` runs | an argument it only reads stays confined ([`transitions.md`](transitions.md#super-gives-and-lends-like-new)) |
| A value-position arm of a conditional that escapes | see [below](#arms-of-a-conditional) |
| Stored into a parameter slot (`p = new T(); return p`) | the origin map does not track parameters |
| Passed to `spawn` | each launch argument escapes (`HirSpawn::launch_args`): a call, a coroutine creation or a constructor |
| Read out through a field or index of a container that then escapes | see [Aliases](#aliases-reassigned-locals-and-loops) |

### An argument handed to a call

The decision is `OwnershipFacts::holders_of`. The argument escapes when:

- the parameter is `own`;
- the target is unknown (constructor, builtin, vector, lambda, import: no static `HirParameter` list);
- it is an argument of a machine callee, moved into the coroutine frame the caller's `Future<T>` owns;
- a borrow / `mut` parameter of a known synchronous callee **is written somewhere that outlives the call**. Otherwise it does not retain.

A builtin has no parameter list, but its table row declares what it does: `BuiltinEffect::arguments` is an explicit `ArgumentUse::Lends` or `Keeps` on every row, never a default by omission.

**Exception: an argument of a call an `await` consumes where it is made.** The release side's door (`CallMoves::argument_holders`) strikes the coroutine frame because the awaited value may name the argument. The frame then files no drop and the caller releases it, so it is stamped `OutlivesItsSlot`: the caller's, kept off the stack because the frame reads it through its address across a suspension.

A future that is stored, returned, passed on or awaited later keeps the argument `Escapes`, since the frame may read it after the caller's release. The door is the one `drop_insertion` files its releases from, built over the same `escape::result_tables`, so stamp and release read one answer.

### A closure, and the handles it captured

A closure given to a call escapes unless the callee only lends it (`OwnershipFacts::lends_arg`).
One that stays in the frame keeps its environment there, on a second condition: that environment
has no teardown, so it takes no count of the `Shared<T>` it captured. Each must therefore be held
until the frame ends (`LastingBindings` in `escape/promoter.rs`).

```text
 closure stays in the frame?
   ├─ no ───────────────────────────────► heap, counts what it captured
   └─ yes: every captured handle lasts?
        ├─ yes ─────────────────────────► stack, borrows the count of the name
        └─ no ──────────────────────────► heap, counts what it captured
```

| The captured name | Lasts |
|---|---|
| a parameter, or a `let` of the body's own list, never assigned again | yes |
| one assigned again or lent by `mut`, on any path | no: the store releases what the closure reads |
| one declared in an inner block | no: a closure stored outside outlives it |

A captured number is copied and asks nothing. The refusal is journalled as
`CapturedHandleEndsEarlier`.

### A written `drop`

The allocator takes the operand's address back, so the allocation stays on the heap.

| Operand | Holder stamped | Why |
|---|---|---|
| a place the `drop` empties (`HirExpr::is_emptied_by_a_drop`: `h.item`, `h.items[i]`) | `OutlivesItsSlot` | its frame still releases it; teardown skips the null |
| any other projection (`make().item`) | `Escapes` | the place stays set: a leak rather than a second release |

### A field of a struct literal

A literal takes a field over when the value was obtained at the literal (`Premises::of_field`, asked with `NoPremises`): it releases that field with itself. A field it only **carries** (a name, a read, a call result naming an argument) goes where the literal goes.

The origin map records a carried value as an origin of the literal's binding, so a literal that escapes in place escapes what it carries (`mark_reaching_allocs`). A struct confined to its frame leaves a carried object confined, and its own name releases it.

### Arms of a conditional

A `Ternary` / `If` branch, a `Match` / `MatchType` arm body or either operand of `??` escapes **when the conditional escapes**. The arms are marked where the conditional is classified (`mark_reaching_allocs`, through `HirExpr::as_control_flow` / `for_each_branch`), all or none: a conditional confined to its frame leaves every arm confined, which the branch-owner release in `drop_insertion` requires.

### Borrowed and `mut` parameters do not escape

A `new T(...)` flowing into a borrow stays a stack candidate. What matters is **survival**, not immutability: `self` and class parameters are written through yet read off the same `OwnershipKind`.

The guarantee that no `Borrowed` / `Mutable` referent outlives the call is the ownership check `hir_checks::ownership::borrow_escape` (**E0513**): it refuses a body that returns such a binding or stores it into a field, an element or through a pointer. Without it a callee could hold a referent the caller's frame has already promoted and reused.

## Aliases, reassigned locals and loops

### A read out of a container keeps the container

An `obj.field` / `arr[i]` value that is returned, thrown or captured by `spawn` carries the **container's** ownership. A promoted container would run its destructor at scope exit and free what the escapee points at (a spawned task reading `job.dayState` after `job` was dropped).

`OwnershipFacts::container_kept_by` answers which container that is. The stack collector (`mark_if_heap`, `reassign_sources`) and the arena `FrameWalker` (`collect_alloc_ids`, `record_escaped_slot`) read it.

What the read **yields** decides, not how its type is spelled:

| Read that leaves | Yields | Container |
|---|---|---|
| `return b.count;` | a number | stays in the frame |
| `return b.fault;`, an `enum` without a payload | a number | stays in the frame |
| `return b.at;`, a struct of numbers | a copy | stays in the frame |
| `return b.label;`, a struct holding a `string` | the address of a buffer `b` frees | leaves with it |
| `return b.child;` | the address of an object `b` frees | leaves with it |

**Except a handle that pays its own count.** Each classifier, and `OriginMap`, first asks `HirExpr::is_counted_projection`: a strong `Shared<T>` read through a pure projection. Every place that keeps one takes its own count (`refcount_balance` at a `return`, store and `let` alias; the callee at its store of a `Consumes` parameter; a launch; a heap closure environment), so the container stays promotable.

Asked of the escaping value only: in `return o.table.child` the handle is the receiver of a pointer the shared object owns, which takes no count, so the peel goes on to `o`.

### `OriginMap`: what a binding ultimately points at

`escape/origin.rs` records, at each `VariableDecl`, the allocation ids its init points at.

- It peels `Cast` / `Local` / `Field` / `SafeField` / `Index` / `Deref` / `AddrOf` chains and value-position block tails.
- It descends **every arm** of `?:` / `match` / `??` (`origins_of_local`), so escaping such a binding escapes all arms.
- A `Closure` init is an origin (its heap environment escapes like a `HeapAlloc`). It is recorded at `VariableDecl` only, never at a later `Assign`.
- An init holding no pointer (`let t = b.n`, `OwnershipFacts::names_no_storage`) records nothing: returning `t` does not escape `b`.
- The stack pass builds it with `OriginVariants::HeapOnly`; the arena pass with `AllFour`, since a `HeapAlloc` may already be `StackAlloc`.

### Laundering through a reassigned local

`let p = new T(); q = p; return q;` must not promote. The collector records each local-target reassignment (`record_local_reassign`, in `collector/reassign.rs` and `arena/frame_escape/walker.rs`), and `seal` reconciles it with the escaping slots to a fixpoint, following alias chains (`q = p; r = q; return r`).

The classifier peels projections like the origin map, so `q = c.child; return q;` records the edge on `c`'s allocation: the container, not the child, is what a stack promotion would free. A slot that does not escape leaves its reassigned value free to promote.

The arena walk also seeds a slot whose **declaration** value escapes by its own position (an arm of a branching initialiser, a constructor that parks its object; `slots_declared_from_an_escape`, `arena/frame_escape/collect.rs`). Guard: `tests/samples/compile_pass/memory/branch_initialised_slot_reassigned_stays_on_the_heap.axle`.

### When every value of a slot must be on one tier

A reassigned local's release is planned from its declaration's tier, so these cases keep **both** the stored object and the declaration off the stack:

| Case | Why | Where |
|---|---|---|
| a fresh allocation assigned from inside a loop the local outlives | one reused alloca would re-initialise the object the reader holds | `keep_declaration_with_stores`, `collector/reassign.rs` |
| a value whose class runs a destructor, stored into a local, even outside a loop | a frame slot is torn down once, over its last value | `is_torn_down`, via `HirProgram::destructor_classes` |

- With a stack declaration beside heap stores, the declaration value would never be reclaimed: its `drop()` never runs and its `Shared<T>` keeps its count. The cost is one stack promotion lost; the arena sub-pass can still promote the declaration.
- `prev = cur` counts like a fresh `new`: `prev`'s declaration stays off the stack when `cur`'s origins are allocations (`source_holds_allocation`).
- A call result that may name an argument (`OwnershipFacts::arguments_named_by_result`) is an alias of it, and so is an `await` of such a call (`HirExpr::produced_by_call`, read at the awaited type).
- A parameter, or a result that names none, carries nothing to follow and leaves the declaration promotable.

The rewrite keeps the `HirAllocation` payload verbatim: codegen dispatches on the variant, not the type.

## `owned_stack`: the children of a stack container

`owned_stack.rs` runs between the stack rewrite and the arena step. An inlined owned container that the stack pass made `StackAlloc` is frame-confined, so its single-write owned-heap **leaf** children join it on the stack.

The step rewrites those children and stamps the container's binding `HirLocal::frame_reclaims_owned_graph`, so `drop_insertion` elides its `StackDtor`. A stack child freed by `libc::free` would corrupt the frame, and the elision also lets SROA dissolve the container alloca. **Promotion of every owned child and elision of the destructor are atomic.**

The gate is `owned_graph.rs`, shared with the arena twin ([`owned_arena`](../tiers/arena.md#children-of-a-spliced-container)):

| Side | Qualifies when |
|---|---|
| child | its field is written once, by a fresh object of exactly the declared class, whose class has no teardown |
| container | every other field is a by-value primitive (the elided destructor would leak a string or an array) |
| program | no body writes that field outside construction (parameter, alias, method), since that store would free a stack child |
| never | a stdlib handle class, as container or child |

A write counts whichever operator made it (`HirExpr::field_write`: assignment, compound update, `++`, address taken).

## Frame confinement: where a `new T[n]` buffer lives

`StackPromoter` rewrites only `HeapAlloc`; a `new T[n]` is its own node. The `escape_analyse` row stamps [`FrameConfinement`] on each `NewArray` (`frame_confinement.rs`).

A buffer is confined when its `let` binds a local that is never re-bound and only indexed, measured or **lent** (`IndexOnlyLocals::lending`, which treats a position `lends_arg` answers for as not naming it). `drop_insertion` reads the stricter `of` door, which names every call argument: an unconfined buffer is a heap buffer whatever it was lent to. The pass declines a machine, a carried generic body and launch-declared buffers, and errs towards `Escapes`. The verdict is persisted with the node.

`alloc_routing` reads the stamp to place the buffer; the arena shape takes `ArenaBump`.

| Confined buffer | Placement | Condition |
|---|---|---|
| constant count, plain scalars | entry-block slot (`lives_in_frame`) | |
| otherwise | the frame's arena (`lives_in_arena`) | a rewind must close every run of the declaration |

- Outside every loop, the function's rewind closes it.
- In a loop body it is the loop's per-iteration rewind, stamped by `loop_arena_scope` in the analyses phase, after `drop_insertion` has withheld the release. So the stamp asks that question first, through the same engine (`IterationArena`, `walk_iteration_scopes`), counting every allocation that may still reach the arena (`ArenaStorage::Placeable`).
- That reading refuses every body the late one refuses; a refused body keeps its buffer on the heap, freed each turn.

See [`dynamic-arrays.md`](../tiers/dynamic-arrays.md) and [scratch buffers](../tiers/arena.md#scratch-buffers--new-tn-in-the-arena).

## What the codegen sees

`alloc/heap.rs::lower_alloc` routes on `AllocKind` ([`allocator-routing.md`](../runtime/allocator-routing.md)):

| HIR variant | Kind | Emitted |
|---|---|---|
| `HirExprKind::HeapAlloc` | `AllocKind::Heap` | `malloc` / huge alloc |
| `HirExprKind::StackAlloc` | `AllocKind::Stack` | `alloca` |
| `HirExprKind::ArenaAlloc` | `AllocKind::Arena` | inlined bump / `axle_arena_alloc_slow` |
| `HirExprKind::SharedAlloc` | `AllocKind::Shared` | `axle_shared_alloc` |

## What a `match` hands out at an exit

A `match` in an exit value is one of its arm values. The exit keeps what the arm bodies keep, and the scrutinee only through them (`ExitEscapeCollector::visit_arm_values`): reading a local to pick an arm hands none of its storage out.

A pattern binder is the one way an arm reaches the scrutinee's storage (`drop_insertion::bindings::borrow_alias`):

| Binder | Names |
|---|---|
| reads the payload in place | the scrutinee's storage |
| the partial move made it the owner (`HirLocal::binder_owns_payload`) | its own |

Every reader of the exit set expands it through that relation, so a returned read-only binder brings the scrutinee back. An enum whose matched payload was moved out is released at that exit with the payloads of its other variants. Guard: `tests/samples/compile_pass/memory/returned_match_releases_the_unmatched_payload.axle`.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Per function only | Promotion is decided per function; what crosses a call is read off the callee's retention facts, and an unnameable callee counts as retaining | [`call-retention.md`](call-retention.md) |
| Dynamic arrays | Not rewritten by the promoter; only a confined buffer leaves the heap | the kind filter in `promoter.rs` |
| Destructors | A class with `drop()` stays stack-promotable; `drop_insertion` pairs it with `HirStmtKind::StackDtor` (direct `<class>::__dtor(ptr)`, no `free`) | |
| Arena with teardown | Registered with `axle_arena_push_finalizer`, drained LIFO at the rewind; a non-trivial verdict naming no destructor stays heap | [`arena-promotion.md`](arena-promotion.md) |

## See also

- [`call-retention.md`](call-retention.md) — what a callee keeps of an argument
- [`fresh-call-results.md`](fresh-call-results.md) — when a call's result is the only owner of its storage
- [`arena-promotion.md`](arena-promotion.md) — the arena tier for what leaves its block but not its frame
- [`keywords.md`](keywords.md) — why `borrowed` / `mut` do not cause escape
- [`../tiers/stack.md`](../tiers/stack.md) — what the stack enables
- [`flow-lattice.md`](flow-lattice.md) — E0501 to E0506, use after move
- [`../../sema/transforms/factory-inline.md`](../../sema/transforms/factory-inline.md) — how an allocation behind a call becomes visible

[`FrameConfinement`]: /crates/0-base/axle_hir_core/src/verdict/memory/allocation/confinement.rs
