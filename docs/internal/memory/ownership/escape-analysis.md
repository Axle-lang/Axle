# Escape analysis & stack promotion

**What.** The compiler decides, for every `new T(...)` and closure, whether the
object can live in the stack frame, in the function's arena, or must go to the
heap. The programmer writes none of this.

**Why.** A heap allocation costs a `malloc` and a `free`, and a stack slot costs
nothing. Most objects never leave the function that makes them, so they can take
the cheap tier. The tier must be safe, though: a pointer that escapes into a
longer-lived place needs a longer-lived allocation. So the analysis is
conservative, and when in doubt it keeps the heap.

**How.** The escape collector finds every position where an allocation's pointer may escape. A stack promoter moves the allocations nobody let escape onto the stack. The arena sub-pass, and the rules for what a call does with its arguments and its result, are on their own pages, linked below.

## Quick reference: which tier an allocation gets

| Allocation situation | Tier chosen |
|---|---|
| Pointer never leaves the frame | `StackAlloc` (frame pop) |
| Pointer escapes the block but not the frame, and the class is not a stdlib handle | `ArenaAlloc` (rewind at the function or loop boundary; a class with a non-trivial teardown is registered with a finalizer) |
| Pointer returned, thrown, stored into a field, or handed to `spawn` | `HeapAlloc` (owned) |
| Operand of `share`, or a stdlib handle class | `HeapAlloc` (the lowering frees it, or the value is a registry handle) |

## Where it runs

`crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/` — the
`promote_stack_allocations` pass runs after `ctor_inline` and the `escape_analyse` stamp, and before the
safety walkers.

It's a `HirVisit` (read) + `HirVisitMut` (rewrite) pair.

```
every HeapAlloc(node_id), by default
        │
        ▼
1. EscapeCollector  (read-only HirVisit)
   walks escape positions (return/throw, retaining callee, field store,
   enum payload, collection, ShareOwned, try-resources, conditional
   branch, spawn, container-read-then-escape, reassign-then-escape)
        │
   the escaped set, written as the AllocEscape stamp (escape/stamp.rs)
        ▼
2. StackPromoter  (HirVisitMut, reads the stamp only)
   stamp == Confined?  ── yes ──▶ HeapAlloc → StackAlloc (payload verbatim)
        │ no
        ▼
   stays HeapAlloc
        │
        ▼
2b. owned_stack  (between the stack rewrite and the arena sub-pass)
    container is StackAlloc AND child is a single-write owned-heap leaf?
        │ yes ──▶ child HeapAlloc → StackAlloc too;
        │         stamp HirLocal::frame_reclaims_owned_graph on the
        │         container (⟺ drop_insertion elides its StackDtor)
        │ no ──▶ child unchanged
        ▼
3. arena/ sub-pass  (a third HirVisit + HirVisitMut, over the HeapAllocs the stack pass declined)
   owned_arena plan: which inlined containers keep their owned
   children in the arena with them (same gate as owned_stack)
        │
   frame-escape fixpoint over the alloc dependency graph
   (ctor args via ctor_ownership, struct fields, array elements,
    field writes through a local receiver)
        │
   escapes only to scope-only positions (never return/throw/spawn/
   Param-or-Deref-lvalue-write/ownership-taking callee), not a stdlib
   handle class, and (if non-trivial) has a registered destructor?
        │ yes ──▶ HeapAlloc → ArenaAlloc (finalizer registered when
        │         the class's teardown is non-trivial — see [Arena promotion](arena-promotion.md);
        │         none for a planned container, whose children join it)
        │ no  ──▶ stays HeapAlloc
```

Every stage keeps the fact separate from the rewrite: `escape_analyse` stamps
`AllocEscape` on every allocation and closure in every body — including the
machine / `carried_body` ones the rewrite steps above decline to touch — so
`drop_insertion` reads one converged answer regardless of which stage actually
rewrote the node.

## The collector and the stack promoter

### 1. `EscapeCollector`

Reads the HIR. For each `HirExprKind::HeapAlloc(node_id)`, checks whether
`node_id` appears in an **escape position**:

- Returned from the function (return / throw payload) or a block tail
- Passed to a callee whose parameter could retain it: an `own` param, an
  unknown target (a constructor / builtin / vector / lambda / import, with
  no static `HirParameter` list), or an argument of a machine callee
  (moved into the heap coroutine frame the caller's `Future<T>` owns). The
  decision is `OwnershipFacts::holders_of` — a borrow / `mut` param
  of a known synchronous callee does not retain, **unless the callee's body
  writes it somewhere that outlives the call**. A builtin has no parameter
  list either, but its table row declares whether it keeps an argument
  (`BuiltinEffect::arguments`, an explicit `ArgumentUse::Lends` or `Keeps`
  on every row, never a default by omission), and that row is the answer
- …except an argument of a call an `await` consumes where it is made, whose
  coroutine frame the release side's door (`CallMoves::argument_holders`)
  strikes because the awaited value may name the argument. The frame then
  files no drop for it and the caller releases it, so it is stamped
  `OutlivesItsSlot`: the caller's, kept off the stack because the frame reads
  it through its address across a suspension. A future stored, returned,
  passed on or awaited later keeps the argument `Escapes`, since the frame may
  read it after the caller's release. The door is the one `drop_insertion`
  files its releases from, built over the same result tables
  (`escape::result_tables`), so the stamp and the release read one answer
- Released by a written `drop`: the allocator takes the operand's address back, so
  the allocation stays on the heap. When the operand is a place the `drop` empties
  (`HirExpr::is_emptied_by_a_drop`: `h.item`, `h.items[i]`), what ends is the object
  in that place. The holder `h` is stamped `OutlivesItsSlot`: its frame still releases
  it, and its teardown skips the null. Any other projection (`make().item`) leaves its
  place set, so its holder is `Escapes`: a leak rather than a second release
- Stored in a struct field by an assignment, or taken over by a `StructInit`.
  A literal takes a field over when the value was obtained at the literal
  (`Premises::of_field`, asked with `NoPremises`): it releases that field with
  itself. A field it only carries (a name, a read, a call result naming an
  argument) goes where the literal goes: the origin map records it as an
  origin of the literal's binding, and a literal that escapes in place
  escapes what it carries (`mark_reaching_allocs`). A struct confined to its
  frame leaves a carried object confined, so its own name releases it
- Moved into an enum payload (`EnumCtor` — owned by the enum, freed by its
  `DropEnumPayload` teardown)
- Placed in a collection (`ArrayInit`, `TupleInit`, `ArrayRepeat` value)
- Consumed by a `share x` transition (`ShareOwned` frees the
  operand's buffer, so the operand must stay heap-resident)
- Bound to a `try-resources` declaration, or a `SuperCall` argument
- Materialised as a value-position branch of any conditional form — a
  `Ternary` / `If` branch, a `Match` / `MatchType` arm body, or either
  operand of `??` (NullCoalesce) — **when that conditional escapes**. The
  arms are marked where the conditional is classified
  (`mark_reaching_allocs`, through `HirExpr::as_control_flow` /
  `for_each_branch`), all or none: a conditional confined to its frame leaves
  every arm confined, which is what the branch-owner release in
  `drop_insertion` requires
- Stored into a parameter slot (`p = new T(); return p`): the origin map does
  not track parameters, so the stored value escapes with the store
- Passed to `spawn` (crosses the task boundary; each launch argument escapes
  too — `HirSpawn::launch_args`, whichever form the launch takes: a call, a
  coroutine creation or a constructor)
- **Read out through a field / index of a container, where that value
  then escapes.** A `obj.field` / `arr[i]` read whose value reaches an
  escape position (returned, thrown, `spawn`-captured) carries the
  *container's* ownership: the container owns the field's allocation, so it
  must stay heap-resident — a stack/arena promotion would fire its
  destructor at scope exit and free the allocation the escapee still points
  at (a spawned task reading `job.dayState` after `job` was dropped). The
  shared helper `escape::peel_escape_receiver` peels the receiver; the
  stack collector (`mark_if_heap` and its reassignment classifier
  `reassign_sources`) and the arena `FrameWalker`
  (`collect_alloc_ids` / `record_escaped_slot`) all recurse into it.
- **Except a handle that pays its own count.** Each of those classifiers, and
  `OriginMap`, first asks the escaping value itself
  `HirExpr::is_counted_projection`: a strong `Shared<T>` read through a pure
  projection (`o.table`, `arr[i]`). Every place that keeps one takes a count
  of its own (`refcount_balance` at a `return`, a store and a `let` alias; the
  callee at its store of a `Consumes` parameter; a launch; a heap closure
  environment), so the container's teardown drops only its own count and the
  container stays promotable. Asked of the escaping value only: in
  `return o.table.child` the handle is the receiver of a pointer the shared
  object owns, which takes no count, and the peel goes on to `o`.
- **Laundered through a reassigned local then escaped.** The shared
  `OriginMap` (`escape/origin.rs`) records, at each `VariableDecl`, the
  alloc `HirNodeId`s a binding's init ultimately points at — peeling a
  `Cast` / `Local` / `Field` / `SafeField` / `Index` / `Deref` / `AddrOf`
  chain, or the tail of a value-position `Block`, back to the alloc node,
  and descending **every arm** of a `?:` / `match` / `??`
  (`OriginMap::origins_of_local`). A binding initialised from a conditional
  holds whichever arm ran, so it carries one origin per arm and escaping it
  escapes them all.

  A `Closure` init is
  itself an origin (its heap environment escapes exactly like a `HeapAlloc`,
  so `let f = <closure>; return f` reaches the closure node through the
  binding). It records that origin only at the `VariableDecl` (`let q = p`),
  never at a later `Assign`.

  A `VariableDecl` whose init holds no pointer
  (`let t = b.n` over a number or a truth value, `HirType::is_value_primitive`) records
  none: it reads `b`'s field without keeping `b`'s allocation, so returning `t`
  does not escape `b`.

  The stack pass builds it with `OriginVariants::HeapOnly` (only
  `HeapAlloc` is an origin at that stage); the arena pass rebuilds it with
  `OriginVariants::AllFour` (a `HeapAlloc` may already have been rewritten
  to `StackAlloc`). So a value
  reassigned into a local (`let p = new T(); q = p; return q;` or
  `q = new T(); return q;`) would otherwise slip past the walk and be
  stack/arena-promoted while its pointer escapes — a use-after-return /
  use-after-reset.

  The collector records each local-target reassignment
  (target slot + the alloc / alias it may hold) and reconciles it
  against the set of escaping local slots after the walk (`seal` in
  `escape/seal.rs`; `record_local_reassign` in both `collector/mod.rs` and
  `arena/frame_escape/walker.rs`), to a fixpoint
  that also follows alias chains (`q = p; r = q; return r`). The
  reassignment classifier peels a projection the same way the origin map
  does, so `q = c.child; return q;` records the edge on `c`'s alloc — the
  container, not the child, is what a stack promotion would free under the
  returned pointer. Conservative: a slot that does not escape leaves its
  reassigned value free to promote.

  The arena walk also seeds a slot whose **declaration** value escapes by its
  own position, not through a read of the local: an arm of a branching
  initialiser, a constructor that parks its object
  (`slots_declared_from_an_escape`, `arena/frame_escape/collect.rs`). The frame
  releases such a slot as a heap value, so a reassigned value promoted to the
  arena would be freed by that release and rewound by the reset
  (`compile_pass/memory/branch_initialised_slot_reassigned_stays_on_the_heap.axle`).
- **Stored from a loop into a slot declared outside it.** A fresh allocation
  assigned to a local from inside a loop the local outlives stays off the stack
  (one reused alloca would let the next iteration re-initialise the object the
  reader holds) — and the allocation the slot was **declared** with stays off it
  too (`keep_declaration_with_stores`, `escape/collector/mod.rs`). A reassigned
  local's release is planned from its declaration's tier, so a declaration value
  left alone on the stack beside heap- or arena-tier stores is neither reclaimed
  at the overwrite nor destroyed at scope exit: its `drop()` never runs and the
  `Shared<T>` it holds keeps its count. One tier for every value the slot holds
  lets the later stages treat them alike; the arena sub-pass then promotes the
  declaration value with its finalizer like the stores. The cost is a stack
  promotion the declaration could have had.
- **A class with a destructor stored into a reassigned local.** The same two
  tiers meet outside any loop: a frame slot is torn down once, over whatever it
  holds last, so `var g = new Guard(); g = new Guard();` would run one
  destructor of two. A value whose class runs a destructor
  (`HirProgram::destructor_classes`, synthesised field releases included) stored
  into a local keeps both the stored object and the declaration off the stack
  (`is_torn_down`, `escape/collector/mod.rs`), so each superseded object is
  released at its overwrite and the last at scope exit.
- **The store is another local.** `prev = cur` hands the slot the allocation
  `cur` was declared with, and that counts like a fresh `new` for both rules
  above: `keep_declaration_with_stores` keeps `prev`'s declaration off the stack
  when the alias's origins are allocations (`source_holds_allocation`). A call result
  that may name one of its arguments (`OwnershipFacts::arguments_named_by_result`)
  is an alias of that argument, and so is an `await` of such a call, called or
  spawned, read at the awaited type (`HirExpr::produced_by_call`). A parameter, or a call result that names none,
  carries nothing to follow and leaves the declaration promotable.

Borrowed (default) / `mut` parameters do **not** cause escape — a `new T(...)`
flowing into a borrow stays a stack candidate. What the rule turns on is
**survival**, not immutability: `self` and class parameters are written
*through* yet read off the same `OwnershipKind`, so the question is whether the
referent outlives the call, and the ownership check
`hir_checks::ownership::borrow_escape` (**E0513**) is what guarantees no
`Borrowed` / `Mutable` parameter does — it refuses a body that returns such a
binding or stores it into a field, an array element or through a pointer.
Withdraw it and a callee could hold a referent the caller's frame has already
promoted and reused.

The collector's set does not outlive the stamping: `stamp_escapes` turns each
member into `AllocEscape::Escapes` and every other allocation into `Confined`. A
set keyed on node ids would not survive the inlining that renumbers nodes, which
is why the verdict is carried on the node.

An `Escapes` allocation whose every escape is a launch the frame awaits is then
refined to `AllocEscape::EscapesToJoinedTasks` by `escape/handover/joined_tasks`,
once the launches' handovers are written: the frame owes its release after the
awaits, at its normal exits only. The collector is asked a second time with the
launch arguments read as borrows, so an allocation that also escapes for another
reason never reaches the refinement. The allocation is the whole initialiser of a
`let`, or every object arm of a `?:` / `match` / `??` initialiser of a never-rebound
`let` (the other arms `null`); the arms are promoted together or not at all. See
[`../../codegen/lowering/coroutine-await.md`](../../codegen/lowering/coroutine-await.md#the-frame-releases-after-it-awaits).

### 2. `StackPromoter`

Mutates the HIR. For each `HirExprKind::HeapAlloc` whose `AllocEscape` stamp is
`Confined`, rewrites in place to `HirExprKind::StackAlloc(...)`. The
`HirAllocation` payload is preserved verbatim — codegen dispatches on the
variant, not the type.

### 2b. `owned_stack` step

`hir_passes/memory/escape/owned_stack.rs` — runs between the heap → stack rewrite
and the arena sub-pass. An inlined owned container (`ctor_inline` spliced
its ctor at the `let` site) that the stack pass just made `StackAlloc` is
frame-confined, so its single-write owned-heap **leaf** children belong on
the stack with it — their tier follows the container's. This step rewrites
those children `HeapAlloc` → `StackAlloc` and stamps the container's
binding `HirLocal::frame_reclaims_owned_graph`, so `drop_insertion` elides its
`StackDtor` (a stack child freed by `libc::free` would corrupt the frame;
eliding the dtor also unblocks SROA on the container alloca). No fixpoint
is needed — the container being `StackAlloc` proves it doesn't escape. The
gate is atomic: promotion of every owned child ⟺ elision of the destructor.
A write counts whichever operator made it — the scan reads every writer
(`HirExpr::field_write`: assignment, compound update, `++`, an address taken),
so a field written twice by two spellings is multi-write.

The gate is `escape/owned_graph.rs`, shared with the arena twin
([`owned_arena`](../tiers/arena.md#children-of-a-spliced-container)), and one
engine answers it for both. A child qualifies when its field is written once, by a
fresh object of exactly the declared class, whose class has no teardown; the
container qualifies when every other field is a by-value primitive, because the
elided destructor would leak a string or an array it also owned. A field some body
writes outside construction anywhere in the program (a parameter, an alias, a
method) refuses the container: that store frees the child it displaces, which a
stack slot cannot take. A stdlib handle class is never a container or a child.

The arena sub-pass that follows the stack promoter is in [Arena promotion](arena-promotion.md). What a callee keeps of an argument, which decides whether a value passed to a call may be promoted, is in [Retention across a call](call-retention.md).

## Why run before checks

If escape promotion ran after the checks, the ownership walkers would see
`HeapAlloc` for allocations that in reality don't leave the frame, and couldn't
compute the right diagnostics. Running before lets the walkers see the tier
decision already.

That position is also what keeps the promotion mandatory. It is an optimisation
— skipping it costs an allocation on the heap and nothing else — but every
position before `drop_insertion` precedes a verifier, and an optional pass there
would make a diagnostic depend on the optimisation level.

**The fact is separate from the rewrite.** `escape_analyse` stamps
[`AllocEscape`] on every allocation and closure, in every body — including the
machine and `carried_body` ones the promotion declines. `drop_insertion` reads
the stamp, so who owes a release is the same answer at every level. Reading the
surviving `HeapAlloc` shape instead is what left an owned local in a machine
body with no destructor.

**A third verdict, for `new T[k]`.** The same row also stamps
[`FrameConfinement`] on each `NewArray` (`hir_passes::escape::frame_confinement`).
It is not about a `HeapAlloc`'s release but about a buffer's *placement*: a
constant-count buffer of plain scalars, bound by its `let` to a local that is
never re-bound and only indexed or measured, can only be reached from its own
frame, so `alloc_routing` may place it in an entry-block slot. The "only indexed
or measured" test is `axle_sema_facts::ownership::index_only::IndexOnlyLocals`,
read through the `lending` door (a bare local at a position `lends_arg` answers for
does not name it), while `drop_insertion`'s release plan reads the stricter `of`
door, which names every call argument: a buffer the stamp did not confine is a
heap buffer whatever it was lent to. It declines every body the rewrite
declines — a machine, a carried generic body — and it errs towards `Escapes`. The verdict is persisted with the
node (stdlib metadata schema 73): a carried generic body keeps the release that
was decided against it. See
[`../tiers/dynamic-arrays.md`](../tiers/dynamic-arrays.md) §"The frame-resident buffer".

A buffer of any other count is the arena's shape, and the same verdict bumps it
there — but only where a rewind closes every run of its declaration. Outside
every loop the function's rewind does. In a loop body it is the loop's
per-iteration rewind, which `loop_arena_scope` stamps only in the analyses
phase, after `drop_insertion` has withheld the release. So the stamp asks the
loop's question first, through the same engine and descent
(`loop_arena_scope::IterationArena` and
`loop_arena_scope::walk_iteration_scopes`), reading every
allocation that may still reach the arena (`ArenaStorage::Placeable`): a
`HeapAlloc` `escape_promote` has yet to judge counts as one. That reading refuses
every body the late one refuses, so a confined loop buffer sits in a loop that
rewinds; a refused body keeps its buffer on the heap, freed each turn. See
[`../tiers/arena.md`](../tiers/arena.md#scratch-buffers--new-tn-in-the-arena).

The exact ordering lives in `hir_passes/config.rs` — see also
[`../../sema/transforms/escape-promote.md`](../../sema/transforms/escape-promote.md).

## Downstream

Codegen sees 4 variants in the HIR and routes each via
`alloc/heap.rs::lower_alloc` (dispatching on `AllocKind`):

```
HirExprKind::HeapAlloc(...)   → AllocKind::Heap   → malloc / huge_alloc
HirExprKind::StackAlloc(...)  → AllocKind::Stack  → alloca
HirExprKind::ArenaAlloc(...)  → AllocKind::Arena  → inlined bump / axle_arena_alloc_slow
HirExprKind::SharedAlloc(...) → AllocKind::Shared → axle_shared_alloc
```

See [`../runtime/allocator-routing.md`](../runtime/allocator-routing.md).

## What a `match` hands out

A `match` in an exit value is one of its arm values. The exit therefore keeps
what the arm bodies keep, and the scrutinee only through them
(`ExitEscapeCollector::visit_arm_values`): reading a local to pick an arm hands
none of its storage out. A pattern binder is the one way an arm reaches the
scrutinee's storage, and the relation is recorded where it is stated, in the
pattern (`drop_insertion::bindings::borrow_alias`): a binder that reads the
payload in place names the scrutinee's storage, a payload binder the partial
move made the owner (`HirLocal::binder_owns_payload`) names its own. Every
reader of the exit set expands it through that relation, so a returned
read-only binder, or anything bound from one, brings the scrutinee back.

An enum whose matched payload was moved out is released at that exit with the
payloads of its other variants
(`tests/samples/compile_pass/memory/returned_match_releases_the_unmatched_payload.axle`).

The freshness of a call's result, which decides what a scope exit may release, is in [Freshness of a call's result](fresh-call-results.md).

## See also

- [`call-retention.md`](call-retention.md) — what a callee keeps of an argument it is handed
- [`fresh-call-results.md`](fresh-call-results.md) — when a call's result is the only owner of its storage
- [`arena-promotion.md`](arena-promotion.md) — the arena tier for an allocation that escapes its block but not its frame
- [`keywords.md`](keywords.md) — why `borrowed` / `mut` don't cause escape
- [`../tiers/stack.md`](../tiers/stack.md) — what the stack enables
- [`flow-lattice.md`](flow-lattice.md) — E0501-E0506 use-after-move post-escape
- [`../../sema/transforms/factory-inline.md`](../../sema/transforms/factory-inline.md) — how an allocation behind a call becomes visible to the analysis.

## Limits / Uncabled

- Promotion is decided per function. What crosses a call is read off the
  callee's retention facts ([Retention across a call](call-retention.md)), and a value passed to a callee the compiler
  cannot name is considered retained.
- Doesn't rewrite dynamic arrays (`NewArray`). Only `HeapAlloc` is rewritten,
  and `new T[n]` is its own node kind; a frame-confined constant-count
  buffer is placed by `alloc_routing` from the `FrameConfinement` stamp instead,
  and every other `NewArray` stays heap.
- Classes with a `drop()` destructor stay stack-promotable; this pass does not
  itself emit the cleanup — `hir_passes::drop_insertion` pairs the binding with
  a `HirStmtKind::StackDtor` so the destructor runs at frame pop (a direct
  `<class>::__dtor(ptr)`, no `free`). The arena sub-pass promotes a dtor-bearing
  class too, with a registered finalizer (`Finalization::FieldRelease` /
  `UserEffecting` → `axle_arena_push_finalizer(ptr, dtor)`, drained LIFO at the
  rewind); a non-trivial verdict that names no destructor function is the one
  case that stays on the heap.

| Item | State | Where it would plug in |
|---|---|---|
| Dynamic arrays (`NewArray`) | Stay heap unless frame-confined with a constant count of plain scalars. `StackPromoter` and the arena pass rewrite only `HeapAlloc`, and a dynamic array is its own node kind; a confined one takes the arena (`ArenaBump`). | The promoter's kind filter in `hir_passes/memory/escape/`, if a dynamic array ever needs an arena tier. |

[`AllocEscape`]: ../../sema/transforms/escape-promote.md
[`FrameConfinement`]: /crates/0-base/axle_hir_core/src/verdict/memory/allocation/confinement.rs
