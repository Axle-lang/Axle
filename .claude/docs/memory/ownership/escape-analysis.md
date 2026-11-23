# Escape analysis & stack promotion

**What.** The compiler decides, for every `new T(...)` and closure, whether the
object can live in the stack frame, in the function's arena, or must go to the
heap. The programmer writes none of this.

**Why.** A heap allocation costs a `malloc` and a `free`, and a stack slot costs
nothing. Most objects never leave the function that makes them, so they can take
the cheap tier. The tier must be safe, though: a pointer that escapes into a
longer-lived place needs a longer-lived allocation. So the analysis is
conservative, and when in doubt it keeps the heap.

**How.** Three sub-passes run over the HIR. An **escape collector** finds every
position where an allocation's pointer may escape. A **stack promoter** moves the
allocations nobody let escape onto the stack. An **arena sub-pass** moves the
allocations that escape the block but not the frame onto the function's arena.

## Quick reference: which tier an allocation gets

| Allocation situation | Tier chosen |
|---|---|
| Pointer never leaves the frame | `StackAlloc` (frame pop) |
| Pointer escapes the block but not the frame, and the class is not a stdlib handle | `ArenaAlloc` (rewind at the function or loop boundary; a class with a non-trivial teardown is registered with a finalizer) |
| Pointer returned, thrown, stored into a field, or handed to `spawn` | `HeapAlloc` (owned) |
| Operand of `share`, or a stdlib handle class | `HeapAlloc` (the lowering frees it, or the value is a registry handle) |

## Where it runs

`crates/2-sema/axle_sema/src/hir_passes/memory/escape/` — the
`promote_stack_allocations` pass runs after `lower_declarations` and before the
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
        │         the class's teardown is non-trivial — see below;
        │         none for a planned container, whose children join it)
        │ no  ──▶ stays HeapAlloc
```

Every stage keeps the fact separate from the rewrite: `escape_analyse` stamps
`AllocEscape` on every allocation and closure in every body — including the
`async` / `carried_body` ones the rewrite steps above decline to touch — so
`drop_insertion` reads one converged answer regardless of which stage actually
rewrote the node.

## Three sub-passes

### 1. `EscapeCollector`

Reads the HIR. For each `HirExprKind::HeapAlloc(node_id)`, checks whether
`node_id` appears in an **escape position**:

- Returned from the function (return / throw payload) or a block tail
- Passed to a callee whose parameter could retain it: an `own` param, an
  unknown target (a constructor / builtin / vector / lambda / import, with
  no static `HirParameter` list), or an argument of an `async` callee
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
- Stored in a struct field by an assignment, or taken over by a `StructInit`.
  A literal takes a field over when the value was obtained at the literal
  (`field_value_is_fresh`, asked with `NoTemps`): it releases that field with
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
  escapes them all. A `Closure` init is
  itself an origin (its heap environment escapes exactly like a `HeapAlloc`,
  so `let f = <closure>; return f` reaches the closure node through the
  binding). It records that origin only at the `VariableDecl` (`let q = p`),
  never at a later `Assign`. A `VariableDecl` whose init holds no pointer
  (`let t = b.n` over a number or a truth value, `HirType::holds_no_pointer`) records
  none: it reads `b`'s field without keeping `b`'s allocation, so returning `t`
  does not escape `b`. The stack pass builds it with `OriginVariants::HeapOnly` (only
  `HeapAlloc` is an origin at that stage); the arena pass rebuilds it with
  `OriginVariants::AllFour` (a `HeapAlloc` may already have been rewritten
  to `StackAlloc`). So a value
  reassigned into a local (`let p = new T(); q = p; return q;` or
  `q = new T(); return q;`) would otherwise slip past the walk and be
  stack/arena-promoted while its pointer escapes — a use-after-return /
  use-after-reset. The collector records each local-target reassignment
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
  holds last, so `let mut g = new Guard(); g = new Guard();` would run one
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
  is an alias of that argument, and so is an `await` of such a call, read at the
  awaited type (`HirExpr::produced_by_call`). A parameter, or a call result that names none,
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
[`../../codegen/lowering/concurrency.md`](../../codegen/lowering/concurrency.md#the-frame-releases-after-it-awaits).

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

### 3. `arena/` sub-pass

`hir_passes/memory/escape/arena/{mod, promote}.rs` and `arena/frame_escape/` —
a third sub-pass runs after the heap → stack rewrite. It promotes the
`HeapAlloc`s the stack pass declined — a value that escapes its block but
stays confined to the frame — to `ArenaAlloc` (bulk-reclaimed by the
function's exit reset). It walks every non-async, non-native, non-carried
body (`arena/mod.rs`); a body with no arena-eligible allocation simply
yields nothing.

`ArenaPromoter` (`arena/promote.rs`) keeps three shapes on the
heap and takes the rest, in this order:

```
HeapAlloc(node_id, ty), not already frame-escaped by the fixpoint below
        │
   node_id in the frame-escaped set?         ── yes ──▶ stay HeapAlloc
        │ no                                             (caller may read
        ▼                                                 after the reset)
   ty is a stdlib handle class?               ── yes ──▶ stay HeapAlloc
        │ no                                             (value is an i64
        ▼                                                 registry handle,
   teardowns.finalization_of(ty):                         not a real struct)
     Trivial            → finalizer = None
     FieldRelease on the  → finalizer = None  (its children share its tier)
     binding of a planned
     container
     FieldRelease /      → teardown.get(ty).dtor:
     UserEffecting          Some(f) → finalizer = Some(f)
                             None   → stay HeapAlloc  (the fact calls the
                                       class non-trivial but names no
                                       destructor — an internal disagreement,
                                       so nothing would run the release)
        │
        ▼
   HeapAlloc → ArenaAlloc { finalizer, .. }
```

So the promoter does **not** refuse every class with a destructor: a
`FieldRelease` or `UserEffecting` class is promoted with a registered
finalizer — see
[`../tiers/arena.md`](../tiers/arena.md#destructors-on-rewind--a-registration-not-a-walk)
for what the finalizer registration and the rewind-time drain do.
Only a class whose non-trivial verdict names no destructor function, a
frame-escaping allocation, or a stdlib handle class stays on the heap.

Constructor arguments follow the constructor's own ownership. A
`new Foo(new Bar())` whose `Foo` constructor takes its parameter by
`borrow` / `mut` does not make the `Bar` escape: `place_ctor_arg`
(`arena/frame_escape/walker.rs`) asks `OwnershipFacts::allocation_ctor_args`
(`axle_hir_facts::ownership::retention`). A retained argument, an `own`
parameter the constructor stores in a field, is marked frame-escaping. Any
other argument is tied to its container instead.

A retained argument escapes with **everything it carries**. An enum value or a
struct literal built at the call stores its operands
(`HirExpr::aggregate_flow`, `AggregateFlow::Stores`), and the walk that collects
the allocations a value reaches descends into them. So
`new Other(Slot::Full(new Node(..)))` and
`new Holder(Pair { s: Slot::Full(new Node(..)), k: 2 })` keep the `Node` on the
heap, where the kept object's destructor frees it. Tied to the container
instead, the `Node` would join the arena beside a stack-promoted object, and
the destructor would hand an arena block to `libc::free`.

The stack walk (`mark_reaching_allocs`) reads the same door, so a struct
literal and an enum value that leave take their operands along in both passes.

`FrameWalker` (`arena/frame_escape/`) decides which allocations must stay
heap-resident (`collect_frame_escape`). A field/index store
`recv.field = value` normally ties `value`'s lifecycle to the receiver
alloc's escape status (the fixpoint). The **exception** is a
`HeapOwned<class>` object value (`is_heap_owned_object`): the container's
synthesised destructor reclaims that field with `libc::free`, and an arena
pointer cannot be individually freed — so such a value is force-marked
frame-escaping (`mark_frame`) and stays a real heap allocation (mirror of
the `ShareOwned` case). Two shapes do not reach this arm. The owned children
of a *non-escaping* inlined container were already promoted to `StackAlloc` by
the `owned_stack` step above. The children of a container the `owned_arena`
plan admitted are tied to its local with `add_local_dep` instead: that
container registers no destructor, so nothing frees them, and they escape
exactly when it does. A child that reaches the arm therefore belongs to a
container that escaped, was built by a call, or failed the gate, and correctly
stays heap.

An **element** store into an owned `T[]` takes the same tie. The array's
teardown walks its live slots and frees each one (`FreeArray` with a
`DtorThenFree` cleanup), so an object placed there is force-marked heap just as
a `HeapOwned` field value is. That is what bounds the per-slot free to heap
classes: a stack-promoted or arena-resident object would be freed by
`libc::free` through a pointer the allocator never handed out.

### The declared convention is not the whole answer

A parameter's declared `OwnershipKind` answers a different question from the
one its callers ask. `own` describes the **right to release**; retention is
about **what happens to the value**, and a callee can keep a borrowed argument
without claiming any right over it:

```axle
class Box { data : i64[]; }
fn keep(bx : Box, xs : i64[]) { bx.data = xs; }   // `xs` outlives the call
```

The HIR is unambiguous — `keep`'s entire body is `param#0.field#0 = param#1` —
so `axle_hir_facts::ownership::param::store_away` derives it, and `retains_arg` reads that
table **before** the convention.

A constructor is the same body under another spelling, and the commonest one:

```axle
class Holder { data : i64[]; constructor(xs : i64[]) { self.data = xs; } }
```

A `new Holder(..)` node carries no call target, so it is answered by
`allocation_ctor_args` rather than `retains_arg`. The one question that makes
the difference: the site resolved *which* constructor it runs, and the facts
are read at that `FunctionId` with the implicit `self` receiver skipped — a
class may declare several, and a class-keyed answer is whichever of them the
table recorded last. Both readers consult the body before the convention, or
the two spellings of one program would get opposite verdicts.

### A launch keeps its arguments too

A `spawn` hands its arguments to a task that reads them for its whole run —
longer than the frame that borrowed them. So a parameter this body passes to a
launch is **retained** in the same table, whatever the launched body does with
it. The rule lives in `crates/2-sema/axle_hir_facts/src/ownership/param/store_away/launch.rs`.

Left at "keeps nothing", the caller of this function would release, or
stack-promote and pop, an object the task still reads, and `monitor_exclusion`
would read its allocation as confined and drop the lock the task also takes. The
rung is `Retained`, never `Sole` — the task does not take possession of what
this body only borrowed — and three kinds of argument are not held: a
`Shared<T>` (the launch raises its own count), a stdlib handle (an index the
launch leaves open) and a type with no storage behind it. The price is a leak at
the caller, where the other reading is a use after free under a live task. The
*capture* the `spawn` walk performs on a local is another mechanism: it answers
for the frame's own bindings, and a parameter has none.

The parameter capture walk (`ownership/param/capture/walk.rs`) holds the same
line for an `own` parameter. Every launch argument is captured on the `Spawned`
channel, and the consumer's read-through policy is not asked: that policy proves
a callee that returns, not one that outlives the frame. A captured `own`
parameter is withheld from the frame's release, so the frame never frees what
the task still reads.

Who releases it is the handover stamp (`escape/handover`). An `own` parameter
whose only appearance in the body is the launch, outside a loop, is stamped
`Transferred` and the worker releases it once when the target returns; the frame
withholds it either way, so exactly one side releases. Any other use leaves it
`Lent`: a leak, never a second release.

A parameter the function only borrows is not on this path at all: handing a
borrowed object to a launch is refused (**E0509**, `hir_checks/ownership/launch_borrow.rs`).
The retention above therefore matters for the arguments that stay legal and still
name storage the caller keeps: an `own` parameter and a `string`.

### The fact does not stop at the function boundary

A body can retain a parameter without storing anything itself, by handing it to
someone who does:

```axle
fn make(xs : i64[]) : Holder { return new Holder(xs, 3); }
```

`make` writes to no field, so reading its body alone answers "retains nothing"
— and that reading is correct about `make` and wrong about the program. The
caller then releases the buffer at scope exit while `Holder`'s teardown
releases the same block.

So the table is built in two stages. Each body settles what it can alone, and
records the argument positions it forwards a parameter into; those forwardings
are the edges of a graph over `(function, parameter)` pairs — flattened to bare
node numbers by `axle_hir_facts::call::param_index::ParamIndex`, so the kernel driver never
learns what a node stands for (R-09) — and the fact is saturated along them by
the kernel's `propagate`. A parameter inherits the retention of every position
it reaches; the edge runs from the callee's parameter to the caller's, because
inheritance flows that way.

### A body compiled elsewhere

A stdlib method with an Axle body is compiled once, by the stdlib build, and
reaches a program as a declaration: no body to scan, and every parameter
rebuilt as borrowed. Its row would read "keeps nothing" for a constructor that
does `self.data = data`:

```axle
let data : i8[] = new i8[2];
let bs = new ByteArrayInputStream(data, 2);   // stores `data` in a field
```

The caller then kept `data` on its own release list while the stream's teardown
released it too. So the verdict travels with the declaration:

1. The build that has the body derives the row
   (`OwnershipFacts::exported_keeps`, declaration and body joined, since the
   consumer does not get the `own` either) and writes it to
   `HirFunctionExport::kept_params`, or to `HirClassExport::ctor_kept_params`
   for a constructor, which is not a function export.
2. The stdlib synthesis restates each entry on the parameter it builds
   (`HirParameter::set_body_keep`, a `BodyKeep`).
3. `store_away` starts every row from that stamp (`with_imported_keeps`), so a
   body-less function answers what its own build derived and a caller that
   forwards to it inherits the rung through the ordinary edge.

Which way the default runs: an entry nobody wrote is `Nothing`, the
double-free direction. That is what a foreign function with no Axle body has
always read as; a writer that has the body must fill the row. The guard is
`compile_pass/memory/stdlib_constructor_keeps_the_buffer_it_wraps.axle`.

### A callee it cannot name is not a callee it can clear

The saturation reaches a callee's verdict only when it can say which body runs.
A call through a function value, a cross-module import and a resolution that
missed all fail that, and recording no forwarding edge for them is not neutral —
it leaves the row at `false`, which *is* the claim "the callee does not keep
this", made about a body nothing read. So a site whose callee has no name marks
its arguments retained where they stand.

A trait slot is the case that looks unnameable and is not:

```axle
trait Sink { fn take(mut self, xs : i64[]); }
fn mid(s : Sink, xs : i64[]) { s.take(xs); }      // which `take`?
```

Which `take` runs is a run-time choice, but the set it is chosen from is closed:
the call lowers to a `switch` over the trait's dispatch rows, whose default arm
aborts. `axle_hir_facts::call::trait_rows::TraitRows` holds those rows (the
implementing classes, plus the coercion boxes of header-less implementers), and
the scan files one forwarding edge **per implementer**, for every argument, the
receiver included. The parameter then inherits the join of what each body does:
kept if one implementer parks it, lent if all only read. `retains_arg` and
`keep_of` answer a `TraitMethod` target the same way, over the same rows.

**One question, three axes.** Who may hold an argument once the call returns is
asked in one place, `OwnershipFacts::holders_of` (`retention/kept.rs`), and
answered as an `ArgumentHolders`: the callee (an `own` or parked parameter, an
unresolved target, a builtin row that keeps), the coroutine frame of an `async`
callee, and the owned container of a move-in slot. For a trait slot the three are
**joined over every body together**, so one `async` or container-moving
implementer is seen whichever axis the reader asks. `retains_arg`,
`retains_arg_async`, `moves_into_container`, `lends_arg` and `lends_address` are
projections of it; no reader derives a narrower answer of its own.

A method target resolves through the type's method slots
(`HirTypeDef::method_slots`), the table `HirProgram::resolve_call_fid` reads, so a
struct or enum method names its body here as a class method does. A type left out
of that table would answer every argument of its method calls as kept by an
unresolved callee: no release after the call, and a struct method called on a
constructor's field would keep the object off the stack.

**What a loan asks of the call's value.** `lends_arg` has two proofs for "the value
cannot be a view of the argument". The type: a primitive or `void`. And the callee's
result alias (`OwnershipFacts::result_alias`, the verdict the release side reads): a
`string` result of a callee that is a body, whose alias is `NoInput`, is a copy that
names no argument. That is what lets a scratch `new i8[n]` handed to `bytesToString`
(a native the stdlib contract makes fresh) stay in its frame instead of going to the
heap. The alias half stops at `string` and at a callee that is a body: a builtin,
a constructor and an extern answer `NoInput` for what they compute, and an object or
array result can embed the argument in a way only the callee's retention states.

| Result of the call | Lent when nobody holds the argument |
|---|---|
| primitive, `void`, a lane builtin's value | yes |
| `string` of a body with alias `NoInput` | yes |
| `string` with alias `Input`, `AnyInput` or `Unread` (a getter returning a field, a native the stdlib flags as returning a field) | no: the string may be a view of the argument |
| object, array, struct | no |

Which way it errs: a wrong `true` places the buffer in a frame or an arena reclaimed
while the returned string still points into it, a use-after-free; a wrong `false`
costs an allocator round trip.

**A loan is refused on an open slot.** `lends_arg` (the callee holds nothing and
the call's value cannot name the argument) is what a frame-confined buffer and a
loop's arena scope trust, and both stamps are persisted with the node. A stdlib
build compiles the library without the classes a user will write, so its trait
slots are an **open** implementer set (`ImplementerSet::Open`): a later class can
keep the buffer behind a call whose placement was decided without it, and the
frame slot or arena would be gone when it reads. A slot of such a build lends
nothing; a named callee, read whole, still does. The other projections keep
joining the rows they can see, because their answer costs a heap tier or a
leak, never a persisted placement.

The receiver gets no exemption. A method may store its `self` in a longer-lived
object (`reg.last = self;`), so a receiver read as "a borrow no implementer can
keep" is stack-promoted in its caller and named by the registry after the frame
is gone (`compile_pass/memory/trait_receiver_parked_by_an_implementer_outlives_the_frame.axle`).
The other direction is as real: read as "kept by an unknown callee", an object
lent to a trait-typed parameter is withheld from its owner's release and nobody
frees it (`compile_pass/memory/trait_param_borrow_leaves_the_object_with_its_caller.axle`).

A trait nobody implements, or a row that lacks the slot, is not a proof over
zero bodies: `TraitRows::bodies` answers `None` and the site falls back to
"retained". The cost is a value the caller keeps alive that it did not have to; the
alternative is `main` releasing the buffer `Box.data` now owns, and the
teardown releasing it again. A compiler intrinsic is the one edge dropped
without widening, and for a reason rather than by omission: it is lowered
inline and enters no Axle body at all.

Constructors need no special case: a constructor is a function, and an
allocation node resolves to its `FunctionId` like a call resolves to its
target — the only difference is the implicit `self` receiver, which shifts the
argument index by one. Both the resolution and that shift come from
`axle_hir_facts::call` (`resolve_target` / `resolve_alloc` /
`ALLOC_SELF_OFFSET`), the one copy the interprocedural passes share: reading the
shift as zero attributes the store to `self`, and the parameter that was
actually parked comes back unretained — the double-free direction.

A cycle in the call graph (recursion) settles rather than spins: `propagate`
enqueues each node once. What the saturation cannot follow is a target it
cannot resolve — a trait slot whose implementer set is not known whole, a
builtin, a lambda. A
parameter forwarded only through one of those keeps whatever its own body
settled, which loses a retention rather than inventing one; it is the same gap
`retains_arg` has always had at those sites.

That gap is the one place in the compiler where an unresolved call site has no
safe answer, which is why the shared resolution reports a miss rather than
picking a direction for everyone: the four analyses reading the same graph each
have a conservative side to fall on, and this one does not. The resolution
must also cover every receiver kind: `resolve_target` goes through
`HirProgram::resolve_method`, which indexes inherent methods on a `struct` or an
`enum` as well as on a class, so a parameter such a method parks away is
marked.

The order matters because the two failures are not symmetric, and the doctrine
demands that a defaulting rule name both. Answering *retained* when it is not
costs a leak, plus an allocation the escape pass could have promoted.
Answering *not retained* when it is costs a **double free**: the caller's
teardown releases a block the callee's object still points at, and the crash
lands in the caller on a line that did nothing wrong. So an unrecognised store
shape widens the retained set rather than narrowing it — the scan matches its
target by what it is *not* (a plain local or parameter slot) instead of
enumerating the escaping shapes.

Guard: `tests/samples/compile_pass/memory/array_argument_parked_in_a_field.axle`,
which carries an `// EXPECTED_EXIT: 0` header so the harness *runs* it. The
failure mode is a non-zero exit, not a wrong value, so a compile-only sample
would have certified the bug.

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
`async` and `carried_body` ones the promotion declines. `drop_insertion` reads
the stamp, so who owes a release is the same answer at every level. Reading the
surviving `HeapAlloc` shape instead is what left an owned local in an `async`
body with no destructor.

**A third verdict, for `new T[k]`.** The same row also stamps
[`FrameConfinement`] on each `NewArray` (`hir_passes::escape::frame_confinement`).
It is not about a `HeapAlloc`'s release but about a buffer's *placement*: a
constant-count buffer of plain scalars, bound by its `let` to a local that is
never re-bound and only indexed or measured, can only be reached from its own
frame, so `alloc_routing` may place it in an entry-block slot. The "only indexed
or measured" test is `axle_hir_facts::ownership::index_only::IndexOnlyLocals`,
read through the `lending` door (a bare local at a position `lends_arg` answers for
does not name it), while `drop_insertion`'s release plan reads the stricter `of`
door, which names every call argument: a buffer the stamp did not confine is a
heap buffer whatever it was lent to. It declines every body the rewrite
declines — an `async` body, a carried generic body — and a declaration inside an
`async` block, and it errs towards `Escapes`. The verdict is persisted with the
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

The exact ordering lives in `hir_passes/pipeline.rs` — see also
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

## What a call's result may be made of

A scope exit has to know which of its locals the returned value may name, and
the hard case is a **call**: `return f(h)` yields something the callee chose,
and the caller cannot see the body. `drop_insertion`'s
`ExitRetention::locals_kept_by` asks the **result**, and withholds every operand
of the call unless a property of the result proves it reaches no operand's
storage:

- **A scalar.** `is_value_primitive` (numeric, `Bool`, `Char`) is its bits and
  the caller receives a copy; `Unit` is not even that. Nothing is reachable
  through it, so the operands are pruned — bar the ones the callee's own
  convention parks past its return (`OwnershipFacts::retains_arg`: an `own`
  argument, a container that retains).
- **A `string` the callee is proven to mint.** The callees
  `OwnedStringProducers::call_returns_owned` collects — the native `string`
  shims, plus the functions every one of whose returns is an owning producer.
  Each of those shapes is a buffer of the callee's own (or rodata, which
  nothing frees), so the result names none of the operands.
- **A scalar buffer the callee builds and hands back.** A callee with a body
  whose declared result is a buffer of scalars (`i8[]`, `i64[]`) reaches no
  operand when every return path hands back either the allocation expression
  itself (`return new i8[n];`, an array literal) or a local declared from one
  that the body otherwise only indexes, measures or lends
  (`let out = new i64[2]; out[0] = …; return out;`). The buffer holds no
  pointer, and no other name exists to park it in an operand's field: the
  door is `IndexOnlyLocals::lending_and_returning`, the only one a bare
  `return x` passes. `hir_passes::drop_insertion::elements::fresh_arrays`
  collects the set. A local re-bound, stored, captured, read into a second
  name or passed to a call that may keep it stays outside it.
- **Everything else holds.** A `string` nothing proved to mint, a `T | null`, a
  `Shared<U>`, a raw pointer, an array not built as above, a struct, an owned
  object. Which way it
  errs: towards **holding**, so towards leaking — an open leak, described
  below.

Neither verdict the callee carries answers the question, and reading either as
an answer released storage the caller had just been handed:

- **Freshness** (`returns_fresh_alloc`) says what the result *is* — a freshly minted
  object is not that operand — and nothing about what it was *built from*:
  `fn inner(h : Holder) : Wrapper { return new Wrapper(h.buf); }` proves it mints
  its result and puts `h`'s buffer inside it. E0513 refuses returning a borrowed
  **parameter**, not storing a borrow of its field into a fresh object, and
  `return outer(inner(h))` freed `h`.
- **The argument's own convention** says who owns the value that was passed,
  never where the bytes that come back live: `fn firstOf(l : ArrayList<string>)
  : string { return l.get(0) ?? ""; }` hands back an element `l` still owns, and
  the exit that pruned `l` freed the payload it had just returned. That premise
  — *E0513 forbids returning a borrow* — reads one word too few in the same way.

### A fresh local that is also parked is not fresh

`let b = new i8[n]; self.buf = b; return b;` returns an allocation made on
the path, and a second owner holds it: the receiver's field. The verdict stays
`Unproven` for any name the body uses anywhere but as one of these
(`parked_locals`):

- the plain operand of a `return`;
- the base of an index, a field access or `.length`;
- a base of a bulk array statement (`ArrayCopy` / `ArrayFill` / `ArrayMove`): the
  copy loop `array_idioms` folded indexed it, so folding must not change the verdict
  (`HirStmtKind::bulk_array_operands`);
- a rename;
- an argument whose callee provably does not keep it;
- an argument of a new object stored back under the same name
  (`head = new Cell(t, head)`): the old value goes into the object the name
  then holds, so the name stays the only holder of both.

The caller then registers no release for the result, and the receiver's teardown
is the block's one release.

The rule covers a handed-back `own` parameter and a local re-bound from one as
well: `fn park(mut self, own b : i8[]) : i8[] { self.buf = b; return b; }`
is not a transfer. A rename joins both names, so parking either parks both.

- The shapes above are refused upstream: reading a local after a field store or
  an `own` argument took it is E0501, so no accepted source reaches this
  analysis with them.
- `parked_locals` is the defence in depth for what the flow check does not see.
  Its guards are the unit tests in `returns_fresh.rs` and `parked_locals.rs`
  (`test_returns_fresh_*_parked_*`, `test_parked_locals_*`); the bulk-statement half
  also has `compile_pass/memory/field_replaced_by_an_idiom_copy_releases_the_old_buffer.axle`.

### A rewritten local is fresh only if every write is

`let mut a = new Node(1); a = new Node(2); return a;` returns the second
allocation, which only `a` holds. `returns_fresh` keeps a rewritten local proven
when each write is a plain `a = <value>` whose value is proven on its own
(an allocation or a handing-over call) and does not read `a`; the verdict is the
weakest of the initialiser and the stores.

A value that reads `a` is usually a part of the old value (`a = a.next`), and
is refused. The one exception is a new object whose every read of `a` is a bare
argument its constructor consumes: `head = new Cell(t, head)` puts the old list
inside the new cell, so the store leaves `a` holding one object nothing else
names (`fresh_locals::moves_itself_into_a_new_object`). That is how a list is
accumulated, and the caller then releases all of it.

`parked_locals` asks the same question at the same door: a name rebuilt as
`name = new C(.., name, ..)` is not parked only when the constructor consumes
that argument (`ConstructorArgument::consumes_local`). A constructor that takes
it without consuming it leaves the old value named by the new object and by the
caller, so the name is parked.

A compound write, `++`, an address taken, a store from a parameter, another
local or a `match`, and any other self-reading value (`a = new Node(a.next)`)
leave the function `Unproven`: the caller then registers no release, the leak
side. A transferred name keeps the stricter rule, no rewrite at all. Guards:
`test_returns_fresh_local_rewritten_*`,
`test_returns_fresh_list_built_by_consuming_itself_is_fresh` and
`drop_releases::test_rebind_then_return_is_released_by_the_caller`.

### A returned struct literal that carries a buffer

`return SB { xs: xs, n: n }` hands the caller a value whose field is the local
`xs`. The literal's freshness asks of each owning field whether it is storage
the body obtained; a local qualifies on a return path when it is a buffer of
scalars declared from a new allocation and every other use only indexes,
measures or lends it, with this literal's one field the only place it leaves
(`IndexOnlyLocals::lending_and_carried_out`, read through
`path_verdict::ReturnSources`). No `let` literal can name such a buffer, so the
other readers of a literal's freshness are unchanged. Guards:
`test_returns_fresh_literal_carrying_its_filled_buffer_is_fresh`, and the
refusals for one buffer in two fields and for a literal bound before it is
returned.

### A nullable result

A `T | null` over a single-owner `T` is a single-owner return
(`returns_single_owner` reads through the nullable). A `return null` hands the
caller nothing to release and nothing another name holds, so it is proven like
an allocation, and the other paths decide: `null` or `new T(..)` is the
caller's, `null` or `self.field` is not. The caller's release skips a null.
Guards: `test_returns_fresh_null_or_new_is_fresh`,
`test_returns_fresh_nullable_field_view_is_not_the_callers`.

### Freshness is not independence

A **method call** gets no special path — the receiver is an operand like any
other — and the distinction none of the branches above draws is the one the
remaining leak is made of. `ReturnedStorage` answers *can the result be this
operand's storage*. It does not answer *does the result outlive this operand's
release*, and a receiver is exactly where the two come apart:

```axle
let inp : SocketInputStream = sock.getInputStream();
return new Wire(inp.rawHandle(), false);
```

`getInputStream` mints a fresh stream, so the verdict is `FreshAlloc` and the
result provably is not `sock`. Pruning `sock` on that ground releases the
socket at the exit, and the `Wire` built from its handle then reads a closed
descriptor — an `IOException` out of a program that had none. Freshness is not
independence, and nothing computes independence, so the receiver is held and
the leak stays open.

The corpus covers the withholding from both sides:
`tests/samples/compile_pass/ownership/returned_field_of_a_borrowed_arg_outlives_the_call.axle`
(a field of a borrowed argument, which the freshness premise alone let through)
and
`tests/samples/compile_pass/ownership/returned_element_of_a_borrowed_container_outlives_the_call.axle`
(an element of a container, reached through the receiver and through an
argument). The rule is stated where it is applied, in
`ExitEscapeCollector::result_may_name_an_operand`.

### A dependence fact reaches a fresh result, never a projection

The fact the branches above lack is **dependence** — what the result is *made
of*, rather than whether it *is* an operand. It is a real gap, and it would
decide some shapes. Its one implemented form is the scalar buffer built at the
return (above); an unproven `string` result and a buffer reached through a local
still hold their operands.

**The dependence fact does not reach a projection**, and no formulation of it
does.

- When a callee returns a field or an element of what it was handed, the
  result *is* the operand's storage: every reading of "what the result is made
  of" places that operand in the answer, and the binding is retained.
- `fn field(self) : i8[] { return self.buf; }` on a binding the frame owns
  retains the binding because the binding's teardown frees the very buffer the
  caller was handed. Pruning it is a use-after-free, not a reclaimed leak.
- A `get(0)` whose callee body this compilation cannot read
  (`ArrayList::get`) earns the same verdict for the same reason: nothing
  proves the element is not the list's.
- A projection retains identically through the receiver and through a
  non-receiver operand, so a dependence fact cannot separate the two.

**What a projection leaks.**

- The **object that held the returned storage**, never the storage itself.
  `tests/samples/compile_pass/ownership/getter_result_relayed_through_a_local.axle`
  and
  `tests/samples/compile_pass/ownership/returned_field_of_a_borrowed_arg_outlives_the_call.axle`
  pin the storage as live.
- Reclaiming that object means **moving the field out** of it: its teardown
  skips the field's release, and the object is then freed. That is a
  handover, not a dependence fact, and this pass does not perform it.

### A local value's escape is one fact, read by every consumer

`place::escape::FrameEscapes` answers, for one body, which locals can outlive
its frame. A local escapes through a `return`, a `throw`, a body tail, a `spawn`
argument, a store into storage the call does not own, an argument to a callee
that retains it, or **a value it feeds a local that escapes** — `let f =
after.field(1)` hands `f` a struct copied out of `after`, so the two share one
answer. A freshly produced value (a concat, a non-aggregate call result) is not
a dependence edge: it owns nothing of its operands. Neither is a value whose
type **owns no resource, transitively** (`HirProgram::is_inert_value_ty`): a
struct of scalars a call hands back is a copy, so following the call into its
operands would pin the receiver over a value that holds no pointer. That
exemption is what lets `let c = self.kid[0]; return c.measure(ctx);` — where
`measure` returns a `Size` of two floats — leave `kid` reclaimable. A caller
with no inert-value table passes `FrameFacts::owns_nothing` as `|_| false` and
keeps the conservative answer (the owned-string disqualifier does).

Readers of the fact:

- the owned-string disqualifier — a candidate stored into a trivially finalized
  struct literal bound to a non-escaping local stays freeable, so
  `let line = slurp(); let row = Line { src: line };` frees `line`; an enum
  payload, a heap array or a dtor-bearing struct still disqualifies, because each
  releases the string itself;
- `store_away` and the non-retaining parameter table;
- any later pass that must decide whether a store leaves the frame.

## Limits

- Promotion is decided per function. What crosses a call is read off the
  callee's retention facts (above), and a value passed to a callee the compiler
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

## See also

- [`keywords.md`](keywords.md) — why `borrowed` / `mut` don't cause escape
- [`../tiers/stack.md`](../tiers/stack.md) — what the stack enables
- [`flow-lattice.md`](flow-lattice.md) — E0501-E0506 use-after-move post-escape

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Independence of a fresh result from its receiver | Open. A fresh result built from a receiver's field keeps the receiver alive, so the receiver's teardown is withheld and the owner leaks. | A dependence fact over `axle_hir_facts::ownership`, reaching fresh results but not projections. |
| Releasing the object that held a returned field | Not performed. The object leaks, and the field stays owned by it. | A handover that moves the field out of the object before its teardown. |
| Calls to an unnameable callee (vtable, function value, cross-module import, unresolved method) | Arguments are marked retained. This is conservative and costs a leak. | Resolution of the callee in `axle_hir_facts::call`. |
| Dynamic arrays (`NewArray`) | Stay heap unless frame-confined with a constant count of plain scalars. `StackPromoter` and the arena pass rewrite only `HeapAlloc`, and a dynamic array is its own node kind; there is no arena tier for it. | The promoter's kind filter in `hir_passes/memory/escape/`, if a dynamic array ever needs an arena tier. |
| A buffer passed to a borrowing callee | Not frame-confined: any appearance beyond an index or `.length` names the local. | A per-callee retention proof in `frame_confinement`, reading `OwnershipFacts` as `collect_escaped_block` does. |

[`AllocEscape`]: ../../sema/transforms/escape-promote.md
[`FrameConfinement`]: ../../../../crates/0-base/axle_hir/src/verdict/confinement.rs

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| Dynamic arrays stay heap unless frame-confined with a constant count; "there is no arena tier for it" (Limits row and bullet) | A `NewArray` that is confined and of any other count is `ArenaBump` (`HirNewArray::lives_in_arena`). The arena section of this page says so, so the Limits rows contradict it | stale | `crates/0-base/axle_hir/src/expr/new_array.rs` (`lives_in_arena`); `crates/3-codegen/axle_codegen/src/hir_codegen/mem/new_array/arena.rs` |
| Escape promotion runs "after `lower_declarations`" and before the safety walkers | `lower_declarations` is a front-end stage, not the promotion's predecessor. In the pre-check schedule `ctor_inline` precedes the `escape_analyse` stamp, which the `escape_promote` row requires. `escape-promote.md` states the `ctor_inline` order | wrong | `crates/2-sema/axle_sema/src/hir_passes/transforms_schedule/pre_check.rs` (`escape_analyse` requires `ctor_inline`, `escape_promote` requires `escape_analyse`); `.claude/docs/sema/transforms/escape-promote.md` |
