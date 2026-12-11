# `drop_insertion`: the release ledger and the filing door

Part of [`drop_insertion`](../drop-insertion.md). This page answers two questions:
which release statements the pass can emit (the vocabulary), and how a storage
backing receives **one** release, with the withholdings that take a binding out of
that answer.

The ledger named here is the kernel's `axle_sema_kernel::ownership::ReleaseLedger`,
the bookkeeping of one body's releases. It is not an open-work list.

## What it emits

Each binding is classified, and the pass produces cleanup statements at **every
exit edge** of each scope (fall-through, `Return`, `Throw`, `Break`, `Continue`) and
at each `defer` flush:

| Statement | Releases |
|---|---|
| `RefcountDec` (an expression) | a `Shared<T>` count |
| `Free` / `FreeArray` / `DropArray` | a buffer. Tier-aware: `libc::free` or `__axle_runtime_huge_free` |
| `StringFree` | an owned string |
| `MutexDestroy` | a mutex |
| `StackDtor` | a stack object's destructor |
| `DropOwnedObject` | an owned heap object: dtor, then `libc::free`, with the `try_unwrap` recovery |
| `DropTraitObject` | a `Trait` value, by run-time dispatch (see below the table) |
| `ReclaimSlot` | the object an element store displaces, through the per-slot shape `ArrayElementCleanup` names; see [Element reclaim](elements.md) |
| `DropEnumPayload` | the payload of an enum local that owns one |
| `CloseStdlibHandle` | a stdlib handle, closed once at scope exit |
| `DropClosureEnv` | the heap environment of a closure |
| `WeakDec` (an expression) | a `Weak<T>` slot |
| `CancelFutureHandle` | an abandoned `Future<T>` handle; see [Off-ledger releases](off-ledger.md) |

`DropTraitObject` dispatches on `__type_id` over the trait's implementers. Each arm
runs the concrete class's dtor (when it has one), then the object's release.

## One backing, one release

Every single-owner cleanup is filed against the *storage*, not the binding that
names it. The filing lives in the kernel's `axle_sema_kernel::ownership::ReleaseLedger`.

- A re-bind (`let b = a`) and a field projection parked in a local
  (`let old = obj.buf`) each give one piece of storage a second name. A second
  filing against that storage is **refused** rather than created.
- Aliases of one backing collapse onto it (`ReleaseLedger::alias`), so the
  release is filed once for every name that reaches the storage.
- What a backing owes is a `ReleasePlan` (`drop_insertion/ledger/release/plan.rs`), decided
  where the allocation is declared.

| `ReleasePlan` | Storage | Release |
|---|---|---|
| `Buffer` | a headerless heap array (`new T[n]`) | `DropArray`, at the tier and offset the allocation chose |
| `ClosureEnv` | a heap closure environment | `DropClosureEnv` |
| `StackDtor` | a stack-promoted class with a destructor | `StackDtor`; the frame reclaims the bytes |
| `StackDtorClearing` | a struct literal that took some fields over and carries others | carried fields nulled, then `StackDtor`, in one `Expression(Block)` |
| `ByType` | read off the binding's type in `emit_dec` | see the list below the table |
| `Container` | a field or element projection parked in a local | nothing in this scope; the container releases it |
| `BeforeFieldStore` | the value a field store displaces | released from its snapshot right after that store (see [Field reclaim](reclaim.md#field-reclaim)) |

- `StackDtorClearing` sets each carried field to null behind its flag when a store
  may take it over.
- `ByType` resolves to `FreeArray` (dynamic `T[]`), `WeakDec`, `CloseStdlibHandle`,
  `DropEnumPayload`, `DropOwnedObject` or `DropTraitObject`.

### The filing door

The door is `Walker::file_release`. It returns nothing: it reads the claim verdict
itself (`ReleaseLedger::claim`) and registers the release only when the claim is
granted.

The verdict is one of `Granted`, `Held` (a second filing), `Withheld` (released
elsewhere) or `Unproven` (no origin). The plan is recorded whatever the verdict,
first writer winning, because the consumer that performs another name's release needs
the shape too.

### A dynamic `T[]` the frame holds

A dynamic `T[]` local whose `new T[k]` initialiser the frame holds files **no** plan
at all. The tier `alloc_routing` stamps `StackAlloca` or `ArenaBump` is asked through
`reclaimed_with_frame`: the frame reclaims the slot, and the dispatcher free that
`ByType` would emit is a `free` of a stack address.

"Never re-bound, only indexed or measured" is
`axle_sema_facts::ownership::index_only::IndexOnlyLocals`. It is the floor that the
escape stamp that placed the buffer there reads a looser door of: a buffer lent to a
reading callee is confined, and still named here.

### `Trait` values

A trait-typed value is a bare object pointer: the class, and therefore the
destructor, is known only at run time. `program/owned_object.rs` classifies
`User(trait)` and `TraitObject` as an owned object through the program's trait set,
and `emit_dec` turns that into `DropTraitObject`; the same classifier answers the
`own`-parameter gate.

Only three things register one: a fresh allocation, a call proven to hand its result
over, or an `own` parameter's entry binding. A trait-typed value read out of a field or an array
is therefore never released as a second owner.

Two more places release a `Trait` in its own way:

- a local `Trait[]` takes the same dispatch as its per-slot cleanup when
  `elements/elem_ownership.rs` proves every slot sole-owned;
- a `Trait[]` **field** is walked by the class's synthesized destructor
  (`synth_destructors/field_cleanup.rs`).

A bare trait-typed field is still refused (E0709).

A `Trait` **local** is a reclaimable owned type, so a reassignment
(`c = new Big(2)`) releases the value it displaces before the store, and scope exit
releases the last one. The type alone cannot answer it, because `User(Cell)` is a
trait or a struct value, so `bindings/reclaimable_ty.rs` reads the program's trait
set. The release is the same `DropTraitObject` the scope exit emits, and a
`TraitObject { .. }` local names its trait in the type and needs no table.

### Reassignment

`a = c` moves the one name it names. Every other name that reached `a`'s previous
backing keeps reaching it. For example, `b` still holds that buffer's address in
machine terms.

- The release does not travel with the name. It passes to a name that still reaches
  the old backing, and it is registered in *that* name's declaring block, through
  `Walker::file_inherited_release` (`ledger/release/inherited.rs`), which refuses a
  name the ledger does not show holding the filing. If no such name exists, the
  backing is abandoned and leaks.
- A release also passes **to the moved name** when it outlives its source (`buf = bigger;`
  with `bigger` declared in a block that closes first) and the two are filed alike; the
  rules are in [`reclaim.md`](reclaim.md#local-reclaim).
- Two refusals keep the successor from becoming a second release:
  - the reclaim before the store stands down when the release was handed on. Doing
    it anyway would free the buffer early, under a name that reads it below the store;
  - a release that the author writes by hand follows the **name**. The ledger finds
    it through its name-keyed index, not its per-backing one.

A strong `Shared<T>` target is outside all of this: it files no release, and its
scope entry releases the *final* value of the name, which a reassignment does not
change. The entry stays.

What the store displaces is released by `reclaim::shared_reclaim`, when the new value
arrives with a count of its own (a fresh allocation, a call, `null`). The shape is
`let old = p; p = v; dec(old);`, the same snapshot-then-release a `string`
accumulator uses.

- An aliasing store (`p = q`) is already paired by `refcount_balance`.
- A right-hand side that may be either (a conditional) is left alone and leaks rather
  than double-frees.

### A `var` copy of a parameter

A parameter is never re-bound in source, so a body that evolves one copies it first:
`var cur = xs;`. The copy is the entry binding the pass would otherwise mint, written by
hand, and it is adopted as one rather than given a second name for the same value.

| Parameter | Copy adopted when | What the copy owns |
|---|---|---|
| `own` | declared at the top of the body, overwritten, the parameter's only reader, the body not `async` (`HirFunction::copies_standing_for_their_parameter`) | the transferred value from its declaration on (the claim the minted binding would file), and each later value through `local_reclaim` (`bindings/own_params`) |
| borrowed | overwritten, the parameter never handed on (`HirBlock::param_copies`) | nothing until a qualifying store, then that value ([5. Caller owned](#5-caller-owned), `bindings/caller_owned_params`) |

An `own` parameter whose copy does not qualify keeps a minted entry binding, and its copy
aliases that binding's backing: the values later stored into the copy leak rather than
free the transferred one twice.

### A store that re-arms a release

Five stores file a release that the block declaring the stored name owes at its exit,
not the store's own block:

1. a borrowed parameter's entry binding given a value it owns;
2. a name released by hand given a new object;
3. the displaced value handed to a second name;
4. the split of a value other names still reach;
5. the displaced value held behind the awaits of its tasks.

All five go through one walker door, `ledger/rearm.rs`.

The guard is stated once, in `Walker::rearm_site`: the declaring block is open and
the store is one of its statements, so no path reaches its exit around the store. A
store straight after a hand release in the block that release was written in also
qualifies, while no jump left that block and no handler is open.

The filing door `Walker::rearm` takes only the `RearmSite` the guard mints. It moves
the stored name to fresh storage and files it, or files the snapshot the walker
declared.

### A value-less declaration

`let a : T[];` has no initialiser, so no provenance question has an answer where
the declaration sits. `walk/first_store.rs` folds the value into the declaration
when the binding's first mention is a plain store in the same statement list.

A store inside a branch is not folded: `walk/decl.rs` starts the declaration at
null, and the store itself files the release (`Walker::claim_store_release`) in the
block that owns the binding. Every path that exits before the store releases the
null, which frees nothing; the path that stored releases what it acquired.

### Origin

A backing carries an `Origin`. A claim on a backing that nobody vouched for is
refused rather than granted: the refusal is `Claim::Unproven`, and storage whose
provenance cannot be stated is left alone and leaks. An example is a value that a
call hands back as a field of its receiver: the body did not acquire it, so it may
not release it.

A body whose walk ends with storage it acquired and no producer released or
handed over is refused: `ledger/release_audit.rs::unreleased` returns the
internal error for that body. Storage nobody vouched for is not refused; it is
only reported, behind `AXLE_OWNERSHIP_AUDIT`.

## How a declaration picks its release

`Walker::handle_variable_decl` (`walk/decl.rs`) tries one shape per binding, in the
order below. The first that matches files its release and ends the walk of that `let`.

Two things happen to every `let` before any shape is asked:

- its innermost open block is recorded (the `decl_scope` field of `Walker`), because
  the binding that later inherits an abandoned backing is the one that owed nothing
  here;
- the owned-local cleanups active while the initialiser runs are snapshotted before
  this binding registers, so a throwing call in it unwinds them on the synthesized
  post-call edge.

| Shape | What is filed | Why |
|---|---|---|
| Value-less owning buffer | starts at null; the first store files the release | the store may sit in a branch; null releases nothing |
| Abandoned `Future<T>` | `Walker::file_abandoned_handle_release`, no claim | a handle is a scalar index, not a backing the ledger collapses |
| Stack class with a destructor | `StackDtor`, through the ledger | two names on one stack object would each run the destructor |
| Same, promoted off the heap by the escape passes | nothing | the frame reclaims the children; the synthesized dtor would corrupt it |
| Struct value whose fields own storage | `StackDtor` over the fields' buffers only | the frame reclaims the value; a copy comes back `Held` |
| Same, a literal that took some fields and carries others | `StackDtorClearing`, as an acquisition | the whole value states no origin; the split is the acquisition |
| Frame `T[N]` of structs holding storage, proven the only route | `ByType`, as an acquisition | the literal that filled the slots has no backing of its own |
| `let g = make(...)` returning a fresh heap-env closure | `DropClosureEnv` with the stamped layout | this binding is the environment's sole owner |
| A directly-bound `Closure` literal | nothing | a heap-env literal has escaped, so freeing it could dangle |
| Branch initialiser (`?:`, `match`, `match type`, `??`) | one release for whichever arm ran, if every arm agrees | see [A branch initialiser](#a-branch-initialiser) |
| Owned object | see [An owned-object binding](#an-owned-object-binding) | |
| Owning-payload enum | `ByType` (`DropEnumPayload`) | the inline value is a single owner |
| Stdlib handle class | `ByType` (`CloseStdlibHandle`) | the local is a shared `i64` registry index |
| Dynamic `T[]` held by the frame | nothing | the dispatcher free would hand a stack address to `libc::free` |
| Other dynamic `T[]` | `Buffer` or `ByType` | a single-owner libc backing, freed once however many names reach it |
| Strong `Shared<T>` | `register_cleanup`, not the ledger | each alias keeps its own dec, paired with `refcount_balance`'s inc |
| `Weak<T>` | `ByType` (`WeakDec`), through the ledger | `WeakDec` has no `WeakInc` counterpart |

Notes on the rows, in order:

- **Value-less owning buffer.** A path that exits before the store must still release
  the slot, and null releases nothing.
- **Abandoned `Future<T>`.** A tracked handle is made `Mutable`: a store hands it over
  and clears the local, so the local is written after its declaration. A handle is a
  scalar index, not a backing the ledger collapses.
- **Stack class with a destructor.** Two names on one stack object (`let b = a`,
  `a = c`) would otherwise free its owned fields twice.
- **Promoted off the heap.** The synthesized dtor would `libc::free` each stack child
  and corrupt the frame; the frame reclaims the children.
- **Struct value.** The frame reclaims the value; a copy of another struct comes back
  `Held` rather than freed twice.
- **Literal that carries fields** (`walk/carried_fields.rs`).
  - The split (`reclaim::LiteralTakeover`) is the acquisition, because the whole
    value states no origin.
  - It is refused, and leaked, when a carried field is not a pointer a null can stand
    for, or the local is bound again.
  - A carried object field some store names by the local gets a drop flag declared
    set after the `let`: a store of a fresh object takes the field over and clears
    it, any other store sets it
    ([aggregates.md](../../../memory/ownership/aggregates.md#who-releases-the-value)).
- **Frame `T[N]` of structs.** The literal that filled the slots has no backing of its
  own to derive provenance from.
- **Heap-env closure.** The environment's layout names the co-owned `Shared<T>` fields.
- **Directly-bound `Closure` literal.** A heap-env literal has escaped (`env_tier` is
  `Heap` only when non-escape could not be proven). The `Return` handler's escape-skip
  covers `return g`.
- **Owning-payload enum.** A re-bind or projection must not register a second drop of
  the payload.
- **Stdlib handle class.** `let m2 = m` names one slot twice, so a second `close`
  would free it twice. A handle moved out is the withheld case.
- **Dynamic `T[]` held by the frame.** The decision is asked of the classifier the
  allocation site reads, so the two cannot disagree.
- **Other dynamic `T[]`.** A projection or re-bind reaches storage another owner
  releases.
- **Strong `Shared<T>`.** A call argument is a borrow, so a moved-out skip would still
  own its count. A binding `refcount_balance` stamped net-zero took no share.
- **`Weak<T>`.** A per-alias dec would double-decrement (`let w2 = w1` over a count
  `downgrade` raised once). A weak local moved into a container slot surrenders its
  reference to that slot's teardown.

### A branch initialiser

A `?:`, `match`, `match type` or `??` initialiser is judged by every value it can
yield (`walk/branch_owner.rs`). It is a fresh owner when each arm is `null` or an
object this body made, and the objects share a tier: all heap objects the frame
releases file `ByType`, all stack objects of one class file `StackDtor`.

The `ByType` release runs at the exits the arms' decisions owe (`HeapSite::exits_owed`),
met over the arms.

- Arms promoted together to `EscapesToJoinedTasks` owe the normal exits only, so a
  raise before the join leaks instead of freeing under a running task.
- A confined arm beside such an arm takes the narrower set.

A borrowed arm (a name, a field, a `??` over a place), an escaping or arena arm, or a
mix of stack and heap refuses the whole value and the binding leaks, never a second
release.

The facts-side rule is `is_fresh_owned_alloc_with`. It also covers a returned branch
and a branch stored into a slot; arrays, concatenations and strings stay out of it,
because their tier is routed per site.

### An owned-object binding

`register_owned_object_cleanup` handles an owned-object binding. A plain surviving
`HeapAlloc` has escaped, because `escape_promote` rewrites a non-escaping `new T()` to
`StackAlloc`, so it is left for its new owner. The backing is joined first, or a bare
`let c = b` matching no provenance would miss the ledger and double-release.

| Initialiser | What is filed | Why |
|---|---|---|
| `Shared.try_unwrap` | `ByType` | recovers a fresh libc allocation this scope owns |
| Headerless heap buffer (`T[N](v)`) | `Buffer`, a tier-aware `DropArray` | a libc or mmap allocation this scope owns |
| Entry binding of a solely-owned `own` parameter | `ByType` | the provenance is the convention |
| `let o = await f;` | `ByType` | when `f`'s launch is proven to hand its value over |
| `let m = make()` | `ByType` | when `make` provably returns a fresh owned object |
| Bare `new T()` still on the heap | `ByType` at the exits the site's decision names | the decision, not the shape, says who releases it |

Notes on the rows:

- **`Shared.try_unwrap`.** The release is a destructor, then the free.
- **Headerless heap buffer.** It is typed `HeapOwned<T>` by `promote_array_size`. A
  stack, arena or unknown-size huge buffer classifies `None` and is left unfreed. The
  plan reaches the ledger even when the claim is refused: it describes the
  allocation, and a hand-written `drop a` needs it, or the free aims at the payload
  instead of the `[capacity|length]` base.
- **Entry binding of an `own` parameter.**
  - `own` transferred the object, and the proof that this body hands it on to no one
    is the provenance.
  - A parameter handed on along some paths only, through marked doors, is bound before
    the flags are planned (`bindings/own_param_binding`) and its binding takes this
    row behind a drop flag
    ([`drop-flags.md`](drop-flags.md#an-own-parameter-handed-on-along-some-paths)).
- **`let o = await f;`.** It is the proof a `let o = target(args)` is released under. A
  target that may return an alias leaves `o` to its real owner.
- **`let m = make()`.** The proof is `returns_owned_fresh`. A returned alias
  (`return this`) is excluded here and skipped at the `Return` site.
- **Bare `new T()`.**
  - `SiteDecisions::exits_owed` gives every exit for a confined or outliving object,
    the normal exits only for an escape to joined tasks, and none for one that leaves.
  - A confined allocation is a `HeapAlloc` too, so reading the shape leaks confined
    ones and double-frees escaping ones.
  - An unproven stamp is an internal error.

## How a release statement is shaped

`Walker::mk_dec_stmt` (`walk/emit_dec.rs`) turns a registered local into its
statement, reading the type recorded at registration. An unknown `LocalId` means the
scope tracker drifted from the local table: it records a typed diagnostic and emits
an `Error` statement so the rest of the block still walks.

The rows are tried in this order:

| Local | Statement | Notes |
|---|---|---|
| Owning-payload enum | `DropEnumPayload` | an inline value: only the embedded resources are freed, by tag |
| Heap-env closure owner | `DropClosureEnv` | a stack env dies with the frame |
| Abandoned `Future<T>` | `CancelFutureHandle` | registered only where the cancel cannot race an owner |
| `string` accumulator (or `string \| null`) | `StringFree` | only accumulators register (`string_reclaim`) |
| Stdlib handle class | `CloseStdlibHandle` | the teardown `FunctionId` was resolved at registration |
| Heap buffer with a plan | `FreeArray` or `DropArray` | see the notes below |
| Struct or stack class | `StackDtor` | never a dynamic array; see the notes below |
| Inline `T[N]` of structs | per-slot teardown | filed only for a binding the element proof cleared |
| Payload binder that took a `T[]` out of a union | `FreeArray` | the variant owned it outright |
| Dynamic array without a plan | `FreeArray` over the buffer | the element discriminator picks the per-slot release |
| Single owned heap object | `DropOwnedObject` or `DropTraitObject` | a class-erased shape dispatches at run time |
| `Weak<T>` | `WeakDec` | releases the weak reference (`axle_weak_decrement`), never a strong count |
| Strong `Shared<T>` (fall-through) | `RefcountDec` | its last-drop verdict is read from the batch |

Notes on the rows:

- **Abandoned `Future<T>`.** `walk/decl.rs` registers it only for a handle no path
  reads, or whose only reads are stores that clear the local, so the cancel cannot
  race a surviving owner.
- **`string` accumulator.** The string door skips a static literal and a null.
- **Stdlib handle class.** Codegen emits one FFI call.
- **Heap buffer with a plan.**
  - An owning-element array must release each live slot first. `FreeArray` carries
    that walk only over the header-prefixed libc shape, so any other owning buffer
    keeps the cleanup-less `DropArray` and leaks its elements (memory-safe).
  - `DropArray` frees `ptr - ARRAY_HEADER_SIZE` with no null guard. That is sound
    because a binding reaches it only with a plan and sema refuses `null` on a `T[]`
    slot.
- **Struct or stack class.**
  - A `debug_assert` stops `stack_alloc_class_with_dtor` routing a dynamic array here
    and skipping the per-slot walk.
  - Every destructor's `self` is a pointer: a class local holds one, a struct local is
    the storage and passes its address, since reading it would hand the teardown a
    copy.
  - A `StackDtorClearing` plan wraps it in
    `Expression(Block[local.field#i = null …; StackDtor])`, each store behind
    `if (flag)` when the field has one; the destructor skips a null field.
- **Payload binder.** The slots are walked with the evidence `drop_enum` reads on the
  union field, not the weaker one a local's own buffer carries.
- **Dynamic array without a plan.** `Shared<U>[]` decs each count and `User<U>[]` runs
  the destructor per slot. A `T[] | null` local skips a null buffer, unlike the
  plan-driven `DropArray`.
- **Single owned heap object.** The concrete shape names its class whether or not it
  has a destructor, since codegen needs it to pick the release matching the
  allocation.
- **Strong `Shared<T>`.** The verdict is read from `Walker::mark_release_order`, never
  re-derived: a co-owner released later in the same batch keeps the count above one,
  so the last-drop arm is unreachable.

## Withholdings

Six reasons a binding can fail to own what it names are recorded **before** the
walk. Each one carries its reason (`Withheld`, in `ledger/release/vocab.rs`):

| # | Reason | Who releases instead |
|---|---|---|
| 1 | moved out | the new holder |
| 2 | released by hand | the author's `drop` |
| 3 | consumed by a transition | the transition's own lowering |
| 4 | handle index escaped | a holder no name in the HIR reaches |
| 5 | caller owned | the caller, at the call site |
| 6 | displaced field value | nobody: a declared leak, with its reason |

`Withheld::is_answered_by_a_flag` is true for moved out and consumed by a transition
only. Those are the two a drop flag can stand in for, because the value leaves through
a door the walk marks.

### 1. Moved out

Passed as an `own` argument, stored into a longer-lived place, or spawned. The new
holder releases it.

- A name that leaves only as an `own` argument of an unconditionally evaluated call
  gets the release of a value stored into it afterwards back from
  `bindings/hand_release`, with the same block rule as a `drop` (see
  [`explicit-drop.md`](../../../memory/runtime/explicit-drop.md)).
- A local owning fresh storage that leaves only under a branch is **not** withheld: it
  carries a drop flag (`bindings/drop_flags`, [`drop-flags.md`](drop-flags.md)) and its
  release is filed and guarded by the flag.
  - Fresh storage is an allocation, a call's handed-over result, or the binding of an
    `own` parameter handed on along some paths only.
  - The doors are an `own` argument, a constructor argument, a store into a field, a
    slot or through a pointer, and an enum payload
    ([`drop-flags.md`](drop-flags.md#the-doors)).
- A local owning fresh storage that leaves later in its own block is not withheld for
  the whole body either: see
  [the frame owns it until it leaves](#the-frame-owns-it-until-it-leaves).

### 2. Released by hand

A `drop local` the author wrote (or a handle closed by hand). A second release of the
same handle would be a double free.

- The release itself is lowered by `bindings/explicit_free` through the scope exit's
  own chooser, and empties the field or slot it names (see
  [`explicit-drop.md`](../../../memory/runtime/explicit-drop.md)).
- The withholding belongs to the backing the `drop` freed: a later store of a fresh
  object into the name `rebind`s it onto a new backing, filed and registered by
  `bindings/hand_release` under the block rule that page states.

### 3. Consumed by a transition

An `own ↔ Shared` transition (`share`, `unshare`) reclaims the operand in its own
lowering. A `share` on some paths only is a door a drop flag answers for, like a move
(`Withheld::is_answered_by_a_flag`): the name's release is filed and guarded.

### 4. Handle index escaped

A stdlib handle whose registry index the body read out as a bare `i64`
(`inp.rawHandle()`). That index has a holder that no name in the HIR reaches, so the
scope releases nothing.

### 5. Caller owned

A parameter whose convention is not `own`. Its owner is the caller, who releases it at
the call site.

A borrowed parameter copied into a `var` the body overwrites with a value it owns (or one
a pass writes) is named through an entry binding that starts on this withheld backing and leaves it at a qualifying store, filed
by `bindings/caller_owned_params` (see
[`dynamic-arrays.md`](../../../memory/tiers/dynamic-arrays.md)).

### 6. Displaced field value

A value that a field store displaces and that `field_store` declines to release. The
decline reason is recorded with it.

### The frame owns it until it leaves

`let t = new Leaf(x); risky(); return t;` (or `h.a = t`, or `keep(t)` into an `own`
parameter) hands `t` on, and read for the whole body that departure leaves the frame
owing no release. That is right after the departure and wrong before it: a raise in
`risky()`, or an early `return` above it, abandons a value nobody else has seen.

`bindings/departing` names such a binding: a `let` that is a statement of a block,
whose initialiser delivers storage the body solely owns, that has no release today
(moved out, or an allocation that escapes), and that a later statement of its block
may hand on. Its release is filed at the declaration on every exit, and the walk
withholds it again (`moved out`) just before the first statement of the block that may
hand it on.

| A statement keeps the binding here when every appearance is | Anything else is a departure |
|---|---|
| a field or element read whose value names no storage | a bare read, an alias, a store of it |
| a store into one of its fields or elements | a field read that yields a pointer (`return t.child`) |
| an argument the callee only lends (`OwnershipFacts::lends_arg`) | any `spawn`, `async` block, coroutine, closure or lambda in the statement |

Left with the body-wide answer:

- an allocation whose constructor parks its receiver (it left at its declaration);
- a name a drop flag serves;
- one dropped by hand;
- one stored into again;
- a binding no later statement of its block may hand on (the escape verdict stands);
- every binding of an `async` body.

### Who owes a site: the decision

The scope release of an allocation is not read off the escape verdict. Each producer
states what it proved as the kernel's `SiteFacts` (`drop_insertion/decision/`), the
kernel's `decide` answers with a `ReleaseOwner`, and the answer is filed per allocation
node in a `DecisionTable` the walker holds for the function.

The declaration then asks the table which exits release the binding
(`SiteDecisions::exits_owed`). A refusal is one of three values: `NoRuleClaimed`,
`TwoRulesClaimed` (two departures on one path) or `MixedArms` (exclusive branches
answering with different owners).

The producer facts and the owner each earns:

| Producer | States | Owner it earns |
|---|---|---|
| escape verdict `Confined`, `OutlivesItsSlot` | no departure: the frame keeps it | `Frame`, every exit |
| escape verdict `EscapesToJoinedTasks` | `Join` | `FrameAfterJoin`, normal exits only |
| escape verdict `Escapes`, a door `bindings/departure_kinds` records | that kind | its owner, below |
| escape verdict `Escapes`, no door recorded | no departure | `Unproven { NoRuleClaimed }` |
| a call or constructor that keeps an argument; a launch; a store; an aggregate literal | `OwnParam`, `Launch`, `Field`, `Container` | `Callee`, `Task`, `Field`, `Container` |
| a `return`, a body's value, a `throw`, a constructor that may park its receiver | `HandedOn` | `HandedOn` |
| a `drop` | `Dropped` | `Dropped` |
| `share x` | `IntoCount` | `Counted`; behind a flag on some paths, `FrameFlagged` |
| several of these on one binding | `HandedOn` | `HandedOn` |
| `bindings/drop_flags` | the same kind, `Conditional { flag }` | `FrameFlagged`: the flag settles it |
| `bindings/departing` | the same kind, `FromStatement` | `Frame` until the statement |
| escape verdict `Unproven` | `Leaks { EscapeUnproven }` | `Leaked` |
| a launch whose argument handover is `Abandoned` | `Leaks { HandleAbandoned }` | `Leaked` |
| a `share new` initialiser | `Counted` | `Counted` |
| a stack object with a destructor, a branch of objects the frame releases | none | `Frame` |
| a stack or arena allocation, an array buffer routed to the frame or the arena | `HeldByTier` | `TierReclaims`: nothing releases it |
| a heap array buffer a `let` binds | confined, or `Escapes` when the body moves the binding out | as an object |
| a heap object read in place | the escape verdict and the door its position records | as a bound object |
| a heap object or buffer written into a parameter's name | none | `Frame`, or `Leaked` |
| a heap buffer read in place | see the notes below | `Frame`, `Leaked`, or that door's owner |

Notes on the rows:

- **`Escapes` with no door recorded** is an internal error at the allocation.
- **Calls, launches, stores, literals.** The kinds and owners pair in that order. A
  call or constructor that keeps an argument is `OwnParam`; a store into a field, a
  slot or through a pointer, and an aggregate literal, are `Field` or `Container`.
- **`HandedOn`.** The caller, the handler or the parking place releases.
- **`Dropped`.** The `drop` releases, where it is written.
- **`share x`.** `IntoCount` means owned until the `share`, counted from it.
- **Several on one binding.** Each door hands it to a holder, and no single kind names
  which.
- **`bindings/drop_flags`.** `HandedOn` when no door is recorded, the flag proving one.
- **`bindings/departing`.** `HandedOn` when no door is recorded, the statement proving
  one.
- **Escape verdict `Unproven`.** A departure the flag or the statement proved stands
  instead of the leak.
- **Abandoned launch.** The handle is left open and nothing closes it
  (`bindings/departure_kinds`).
- **Stack object, or a branch the frame releases.** The arms keep their own decision,
  `FrameAfterJoin` for a joined arm.
- **Heap object read in place.** An argument, a returned or stored value, a branch arm.
  The door is recorded by `bindings/value_positions`, or taken from the departures of
  the name it is written into.
- **Written into a parameter's name.** The entry binding that name is given holds it;
  a store under a branch or a loop files `Leaks { StoredOffTheDeclaringBlock }` itself
  (`bindings/caller_owned_params`).
- **Heap buffer read in place.** Written into a name that stays: no departure. With no
  position: `Leaks { UnnamedTemporary }`. Otherwise the door its position records.

The owner depends on the reach of the departure:

| Reach | Owner |
|---|---|
| on every path | the kind's own owner |
| on some paths (`Conditional { flag }`) | `FrameFlagged` |
| from a statement of the block (`FromStatement`) | `Frame`, until that statement |

`Counted`, `Join` and a declared leak ignore the reach.

The flag key is the owning binding, not the flag local: the flag is a local the walk
mints after the declaration, so a decision taken at the declaration cannot name it,
and `bindings::drop_flags` still files and declares the flag.

The flag local itself belongs to the value: `DropFlags` keys it by the backing it was
minted for, and every name reaching that backing reads it (`Walker::flag_of`, through
`ReleaseLedger::resolve` for a key filed before a merge).

Where a value goes is read once, off the position it is written in
(`bindings::value_positions`): a door out of the frame, or a local it is written into,
through casts, branch arms, block tails, `??`, `*&` and the arguments a call's result
may be, an awaited call's included.

An argument the call keeps leaves by the door `CallMoves::argument_holders` names, the
same answer the caller's withheld release reads. An `async` callee whose result may
name the argument does not keep it, so it neither departs nor is withheld, and the
caller releases it.

`bindings::departure_kinds` gives each local the doors its reads reach, and every door
of a local its value is written into, to a fixpoint. A local that leaves by no recorded
door states none; it is never read as handed on, and an escaping site that states none
is the kernel's refusal.

`AXLE_OWNERSHIP_AUDIT=1` lists every refused and every declared-leak site, one line
each, with its span and reason. A site is decided once; a second filing is an internal
error with the allocation's span.

#### A store that displaces a value

The same table holds the store of a value that displaces another, keyed by the store's
assignment node, with the kernel's `Escape::Displaced`. Three reclaims each file the
verdict they conclude through `Walker::file_displaced_store`:

- the field overwrite reclaim (`fields/field_store.rs`);
- the element reclaim (`walk/element_store.rs`);
- the local reassignment reclaim (`reclaim/store_generation.rs`,
  `bindings/flagged_stores.rs`, `bindings/split_store.rs`).

| Reclaim concluded | States | Owner |
|---|---|---|
| the store releases the displaced value | none | `StoreReclaims` |
| the slot was never written | none | `StoreReclaims`, releasing nothing |
| another holder settles the displaced value | `HandedOn` | `HandedOn` |
| the displaced value may be shared | `Leaks { DisplacedValueShared }` | `Leaked` |
| the release has no place to run | `Leaks { DisplacedStoreUnplaced }` | `Leaked` |
| no owner of the displaced value is proven | `Leaks { DisplacedOwnerUnproven }` | `Leaked` |

What each row covers:

- **The slot was never written.** A constructor's first store into a field its own
  class declares, with no earlier store of `self` to it in any position, or the first
  store into a container `ctor_inline` spliced.
- **Another holder settles it.** A name that still reads it, another name holding its
  release, a release behind the awaits of a launch, or the snapshot a split store hands
  a shared value to.
- **Shared.** The field is not proven sole-held, the element place is not proven owned,
  or the local's new value may be the displaced one (`x ??= v`, `x = f(x)`).
- **No place to run.** The place cannot be read twice, the store is a block's value,
  whether an earlier store ran is unknown (a branch store, or a base field `super(..)`
  may have written), or a store into an alias set outside the name's block.
- **Owner unproven.** No other name holds the local's release and the new value
  survives it, the target is a parameter left on the caller's name or a place behind a
  pointer, a split store's snapshot was refused, or the element kind has no per-slot
  release.

The field reclaim's refusal (`Decline`), what the local reclaim read before its name
moved, and the holder the ledger names for a target that holds no release of its own
are read as a row of this table in one place, `decision::facts::DisplacedLeft`
(`of_field`, `of_local`, `of_holder`). That is how the reclaims cannot declare the same
refusal differently.

### The floor: every store onto an owning target has a verdict

`crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/decision/store_sites.rs`
reads, before the walk rewrites the body, the assignments whose value type
`ReclaimableTypes::admits`: an owned object, a dynamic array, a trait object, a struct
with a teardown, an enum with an owning payload, a nullable of one. A scalar, a
`string` and a counted handle are not sites: their discipline is balance or none.

The table is closed against the allocation sites and the store sites together. Every
reclaim files the verdict it concludes for the store it examines, so a store with no
verdict is a shape no reclaim handles: it is an internal error (`E0001`) at the store,
as a store filed `Unproven` is. Nothing leaks in silence; the declared leaks are listed
by `AXLE_OWNERSHIP_AUDIT`.

A verdict filed on a node neither floor lists is reported too, at the function's span:
the table is closed over every filed decision, and a refusal with no span of its own is
still an internal error rather than a dropped one.

### The floor: every owned allocation has a verdict

`decision/sites.rs` reads the owned allocation sites of a body before the walk rewrites
it: an object on the heap, in the frame, in an arena or under a count, and an array
buffer of any tier (`NewArray`, `HeapArrayInit`, `ArrayRepeat`, tiered by the router's
own classifier because `alloc_routing` stamps after this pass).

Three things are not sites:

- a headerless literal (`[a, b]`), which is a value in its frame slot;
- a concatenation, which is released by the string and array discipline;
- the snapshot a reassignment displaces (`reclaim/joined_displaced`), which is a value
  that already existed.

At the end of the walk `Walker::close_site_decisions` files what a tier or a position
fixes (`AllocationSite::residual`), reports the table, and closes it against the sites
(`DecisionTable::close`). A heap site a `let` binds is the declaration's to decide
(`file_bound_heap_site`, at the top of the declaration): the residual leaves it open,
so a declaration shape that files nothing for its allocation is reported.

| Finding | Result |
|---|---|
| a site with no verdict | internal error `E0001` at the allocation |
| a verdict that is a refusal (`Unproven`) | internal error `E0001` naming the refusal |
| a second filing | internal error `E0001`, at filing time |
| `Leaked { reason }` | accepted, listed by `AXLE_OWNERSHIP_AUDIT` |

The table is closed inside the pass, and it is not carried on the program: the verdict
has no reader after `drop_insertion` (the exits it owes are already registered, and
codegen reads the releases). A separate `Verify` row would only need the table copied
out to refuse what the pass can refuse with the real span. The corpus guard is
`axle_sema/tests/release_owner_verifier.rs`.

`AXLE_OWNERSHIP_AUDIT` lists, per body, the sites decided `Unproven` or `Leaked`. The
table's raising half is not read: the owner of the block a raising constructor
abandons is one fact per constructor, `HirFunction::unwind_owner`.

### What stays off the ledger

A producer whose discipline is exactly-*balanced* rather than exactly-*once* is kept
off the ledger. `HeapShared<T>` is the example: its aliases are balanced one-for-one
by `refcount_balance`. Its dec stays through a move and is dropped only by a genuine
consumption. That is why `HeapShared` is deliberately **off the ledger**.

## See also

- [`exits.md`](exits.md): which of these releases an exit emits, and in what order.
- [`reclaim.md`](reclaim.md): the reassignment and field-store releases built on the filing door.
- [`elements.md`](elements.md): the `ReclaimSlot` releases of element stores.
- [`off-ledger.md`](off-ledger.md): `CancelFutureHandle` and the `HeapShared` exception.
- [`../drop-insertion.md`](../drop-insertion.md): the index and the combined limits.
