# `drop_insertion`: the release ledger and the filing door

Part of [`drop_insertion`](../drop-insertion.md). This page answers two questions:
which release statements the pass can emit (the vocabulary), and how a storage
backing receives **one** release, with the withholdings that take a binding out of
that answer. The ledger named here is the kernel's `axle_sema_kernel::ownership::ReleaseLedger`,
the bookkeeping of one body's releases; it is not an open-work list.

## What it emits

Per-binding classification, producing cleanup statements at **every exit edge**
of each scope (fall-through, `Return`, `Throw`, `Break`, `Continue`) and at each
`defer` flush:

| Statement | Releases |
|---|---|
| `RefcountDec` (an expression) | a `Shared<T>` count |
| `Free` / `FreeArray` / `DropArray` | a buffer. Tier-aware: `libc::free` or `__axle_runtime_huge_free` |
| `StringFree` | an owned string |
| `MutexDestroy` | a mutex |
| `StackDtor` | a stack object's destructor |
| `DropOwnedObject` | an owned heap object: dtor, then `libc::free`, with the `try_unwrap` recovery |
| `DropTraitObject` | a `dyn Trait` value: a run-time dispatch on `__type_id` over the trait's implementers, each arm running the concrete class's dtor (when it has one) then the object's release |
| `ReclaimSlot` | the object an element store displaces, through the per-slot shape `ArrayElementCleanup` names; see [Element reclaim](elements.md) |
| `DropEnumPayload` | the payload of an enum local that owns one |
| `CloseStdlibHandle` | a stdlib handle, closed once at scope exit |
| `DropClosureEnv` | the heap environment of a closure |
| `WeakDec` (an expression) | a `Weak<T>` slot |
| `CancelFutureHandle` | an abandoned `Future<T>` handle; see [Off-ledger releases](off-ledger.md) |

## One backing, one release

Every single-owner cleanup is filed against the *storage*, not the binding that
names it. The filing lives in the kernel's `axle_sema_kernel::ownership::ReleaseLedger`.

- A re-bind (`let b = a`) and a field projection parked in a local
  (`let old = obj.buf`) each give one piece of storage a second name. A second
  filing against that storage is **refused** rather than created.
- Aliases of one backing collapse onto it (`ReleaseLedger::alias`), so the
  release is filed once for every name that reaches the storage.
- What a backing owes is a `ReleasePlan` (`drop_insertion/ledger/release.rs`), decided
  where the allocation is declared:

| `ReleasePlan` | Storage | Release |
|---|---|---|
| `Buffer` | a headerless heap array (`new T[n]`) | `DropArray`, at the tier and offset the allocation chose |
| `ClosureEnv` | a heap closure environment | `DropClosureEnv` |
| `StackDtor` | a stack-promoted class with a destructor | `StackDtor`; the frame reclaims the bytes |
| `ByType` | read off the binding's type in `emit_dec` | `FreeArray` (dynamic `T[]`), `WeakDec`, `CloseStdlibHandle`, `DropEnumPayload`, `DropOwnedObject`, `DropTraitObject` |
| `Container` | a field or element projection parked in a local | nothing in this scope; the container releases it |
| `BeforeFieldStore` | the value a field store displaces | released from its snapshot right after that store (see [Field reclaim](reclaim.md#field-reclaim)) |

The filing door is `Walker::file_release`. It returns nothing: it reads the claim
verdict itself (`ReleaseLedger::claim`) and registers the release only when the
claim is granted. The plan is recorded whatever the verdict, first writer winning,
because the consumer that performs another name's release needs the shape too.

A dynamic `T[]` local whose `new T[k]` initialiser the frame holds (the tier
`alloc_routing` stamps `StackAlloca`, asked through `allocates_in_frame`) files
**no** plan at all: the frame reclaims the slot, and the dispatcher free that
`ByType` would emit is a `free` of a stack address. "Never re-bound, only indexed
or measured" is `axle_hir_facts::ownership::index_only::IndexOnlyLocals`, the
floor the escape stamp that placed it there reads a looser door of (a buffer lent to a
reading callee is confined, and still named here).

### `dyn Trait` values

A trait-typed value is a bare object pointer: the class, and therefore the
destructor, is known only at run time. `program/owned_object.rs` classifies
`User(trait)` and `TraitObject` as an owned object through the program's trait
set, and `emit_dec` turns that into `DropTraitObject`; the same classifier
answers the `own`-parameter gate. Only a fresh allocation, a call proven to hand
its result over, or an `own` parameter's entry binding registers, so a `dyn`
read out of a field or an array is never released as a second owner. A local
`dyn Trait[]` takes the same dispatch as its per-slot cleanup when
`elements/elem_ownership.rs` proves every slot sole-owned, and a `dyn Trait[]`
**field** is walked by the class's synthesized destructor
(`synth_dtor/field_cleanup.rs`). A bare trait-typed field is still refused
(E0709).

A `dyn Trait` **local** is a reclaimable owned type, so a reassignment
(`c = new Big(2)`) releases the value it displaces before the store and scope
exit releases the last one. The type alone cannot answer it — `User(Cell)` is a
trait or a struct value — so `bindings/reclaimable_ty.rs` reads the program's
trait set; the release is the same `DropTraitObject` the scope exit emits. A
`TraitObject { .. }` local names its trait in the type and needs no table.

### Reassignment

`a = c` moves the one name it names. Every other name that reached `a`'s previous
backing keeps reaching it. For example, `b` still holds that buffer's address in
machine terms.

- The release does not travel with the name. It passes to a name that still reaches
  the old backing, and it is registered in *that* name's declaring block, through
  `Walker::file_inherited_release` (`ledger/release/inherited.rs`), which refuses a name
  the ledger does not show holding the filing. If no such name exists, the backing is
  abandoned and leaks.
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
change. The entry stays. What the store displaces is released by
`reclaim::shared_reclaim`, when the new value arrives with a count of its own (a fresh
allocation, a call, `null`) — `let old = p; p = v; dec(old);`, the same
snapshot-then-release shape a `string` accumulator uses. An aliasing store
(`p = q`) is already paired by `refcount_balance`; a right-hand side that may be
either (a conditional) is left alone and leaks rather than double-frees.

### A store that re-arms a release

Five stores file a release that the block declaring the stored name owes at its exit,
not the store's own block: a borrowed parameter's entry binding given a value it owns,
a name released by hand given a new object, the displaced value handed to a second
name, the split of a value other names still reach, and the displaced value held
behind the awaits of its tasks. All five go through one walker door,
`ledger/rearm.rs`.

The guard is stated once, in `Walker::rearm_site`: the declaring block is open and
the store is one of its statements, so no path reaches its exit around the store. A
store straight after a hand release in the block that release was written in also
qualifies, while no jump left that block and no handler is open. The filing door
`Walker::rearm` takes only the `RearmSite` the guard mints; it moves the stored name
to fresh storage and files it, or files the snapshot the walker declared.

### A value-less declaration

`let a : T[];` has no initialiser, so no provenance question has an answer where
the declaration sits. `walk/first_store.rs` folds the value into the declaration
when the binding's first mention is a plain store in the same statement list. A
store inside a branch is not folded: `walk/decl.rs` starts the declaration at
null, and the store itself files the release
(`Walker::claim_store_release`) in the block that owns the binding. Every path
that exits before the store releases the null, which frees nothing; the path
that stored releases what it acquired.

### Origin

A backing carries an `Origin`. A claim on a backing that nobody vouched for is
refused rather than granted. The refusal is `Claim::Unproven`, and storage whose
provenance cannot be stated is left alone and leaks. An example is a value that a
call hands back as a field of its receiver: the body did not acquire it, so it may
not release it.

A body whose walk ends with storage it acquired and no producer released or
handed over is refused: `ledger/release_audit.rs::unreleased` returns the
internal error for that body. Storage nobody vouched for is not refused; it is
only reported, behind `AXLE_OWNERSHIP_AUDIT`.

## How a declaration picks its release

`Walker::handle_variable_decl` (`walk/decl.rs`) tries one shape per binding, in the
order below; the first that matches files its release and ends the walk of that
`let`. Two things happen to every `let` before any shape is asked: its innermost
open block is recorded (`Walker::decl_scope`), because the binding that later
inherits an abandoned backing is the one that owed nothing here, and the owned-local
cleanups active while the initialiser runs are snapshotted before this binding
registers, so a throwing call in it unwinds them on the synthesized post-call edge.

| Shape | What is filed | Why, and what goes wrong without it |
|---|---|---|
| Value-less owning buffer | the declaration starts at null; the first store files the release | the store may sit in a branch, so a path that exits before it must still release the slot, and null releases nothing |
| Abandoned `Future<T>` | registered by `Walker::file_abandoned_handle_release` (`ledger/release/inherited.rs`), no claim; a tracked handle is made `Mutable` | a handle is a scalar index, not a backing the ledger collapses; a store hands it over and clears the local, so the local is written after its declaration |
| Stack class with a destructor | `StackDtor`, through the ledger | two names on one stack object (`let b = a`, `a = c`) would each run the destructor and free its owned fields twice |
| Same, promoted off the heap by the escape passes | nothing | its synthesized dtor would `libc::free` each stack child and corrupt the frame; the frame reclaims the children |
| Struct value whose fields own storage | `StackDtor` over the fields' buffers only | the frame reclaims the value; a copy of another struct comes back `Held` rather than freed twice |
| Frame `T[N]` of structs holding storage, proven the only route | `ByType`, as an acquisition | the literal that filled the slots has no backing of its own to derive provenance from |
| `let g = make(...)` returning a fresh heap-env closure | `DropClosureEnv` with the stamped layout of co-owned `Shared<T>` fields | this binding is the environment's sole owner |
| A directly-bound `Closure` literal | nothing | a heap-env literal has escaped (`env_tier` is `Heap` only when non-escape could not be proven), so freeing it could dangle; the `Return` handler's escape-skip covers `return g` |
| Owned object | see the next table | |
| Owning-payload enum | `ByType` (`DropEnumPayload`) | the inline value is a single owner; a re-bind or projection must not register a second drop of the payload |
| Stdlib handle class | `ByType` (`CloseStdlibHandle`) | the local is a shared `i64` registry index, so `let m2 = m` names one slot twice and a second `close` would free it twice; a handle moved out is the withheld case |
| Dynamic `T[]` held by the frame | nothing | the frame reclaims it; the dispatcher free would hand a stack address to `libc::free` (asked of the classifier the allocation site reads, so the two cannot disagree) |
| Other dynamic `T[]` | `Buffer` or `ByType` | a single-owner libc backing, freed once however many names reach it; a projection or re-bind reaches storage another owner releases |
| Strong `Shared<T>` | `register_cleanup`, not the ledger | each alias keeps its own dec, paired with the inc `refcount_balance` prepends at every alias site; a call argument is a borrow, so a moved-out skip would still own its count; a net-zero binding took no share |
| `Weak<T>` | `ByType` (`WeakDec`), through the ledger | `WeakDec` has no `WeakInc` counterpart, so a per-alias dec would double-decrement (`let w2 = w1` over a count `downgrade` raised once); a weak local moved into a container slot surrenders its reference to that slot's teardown |

A `?:`, `match`, `match type` or `??` initialiser is judged by every value it can
yield (`walk/branch_owner.rs`). It is a fresh owner when each arm is `null` or an
object this body made, and the objects share a tier: all heap objects the frame
releases file `ByType`, all stack objects of one class file `StackDtor`.

The `ByType` release runs at the exits the arms' decisions owe (`HeapSite::exits_owed`),
met over the arms. Arms promoted together to `EscapesToJoinedTasks` owe the normal exits
only, so a raise before the join leaks instead of freeing under a running task; a
confined arm beside such an arm takes the narrower set. A borrowed arm
(a name, a field, a `??` over a place), an escaping or arena arm, or a mix of
stack and heap refuses the whole value and the binding leaks, never a second
release. The facts-side rule is `is_fresh_owned_alloc_with`, which also covers
a returned branch and a branch stored into a slot; arrays, concatenations and
strings stay out of it, because their tier is routed per site.

`register_owned_object_cleanup` handles an owned-object binding (`try_unwrap`
recovery, heap array buffer, awaited result, fresh call result). A plain surviving
`HeapAlloc` has escaped, because `escape_promote` rewrites a non-escaping `new T()`
to `StackAlloc`, so it is left for its new owner. The backing is joined first, or a
bare `let c = b` matching no provenance would miss the ledger and double-release.

| Initialiser | What is filed | Why |
|---|---|---|
| `Shared.try_unwrap` | `ByType` | recovers a fresh libc allocation this scope owns: a destructor, then the free |
| Headerless heap buffer (`T[N](v)`, typed `HeapOwned<T>` by `promote_array_size`) | `Buffer`, a tier-aware `DropArray` | a libc or mmap allocation this scope owns; a stack, arena or unknown-size huge buffer classifies `None` and is left unfreed. The plan reaches the ledger even when the claim is refused: it describes the allocation, and a hand-written `drop a` needs it, or the free aims at the payload instead of the `[capacity\|length]` base |
| Entry binding of a solely-owned `own` parameter | `ByType` | the provenance is the convention: `own` transferred the object and `sole_owned_params` proved this body hands it on to no one |
| `let o = await f;` | `ByType` | when `f`'s launch is proven to hand its value over, the proof a `let o = target(args)` is released under; a target that may return an alias leaves `o` to its real owner |
| `let m = make()` | `ByType` | when `make` provably returns a fresh owned object (`returns_owned_fresh`); a returned alias (`return this`) is excluded here and skipped at the `Return` site |
| Bare `new T()` still on the heap | `ByType` at the exits the site's decision names (`SiteDecisions::exits_owed`): every exit for a confined or outliving object, the normal exits only for an escape to joined tasks, none for one that leaves | the decision, not the shape, says who releases it: a confined allocation is a `HeapAlloc` too, so reading the shape leaks confined ones and double-frees escaping ones; an unproven stamp is an internal error |

## How a release statement is shaped

`Walker::mk_dec_stmt` (`walk/emit_dec.rs`) turns a registered local into its
statement, reading the type recorded at registration. An unknown `LocalId` means the
scope tracker drifted from the local table: it records a typed diagnostic and emits
an `Error` statement so the rest of the block still walks.

| Local | Statement | Notes |
|---|---|---|
| Owning-payload enum | `DropEnumPayload` | the enum is an inline value, so only the embedded resources are freed, by tag |
| Heap-env closure owner | `DropClosureEnv` | a stack env dies with the frame; the layout names the co-owned `Shared<T>` fields |
| Abandoned `Future<T>` | `CancelFutureHandle` | `walk/decl.rs` registers it only for a handle no path reads, or whose only reads are stores that clear the local, so the cancel cannot race a surviving owner |
| `string` accumulator (or `string \| null`) | `StringFree` | only accumulators register (`string_reclaim`); the string door skips a static literal and a null |
| Stdlib handle class | `CloseStdlibHandle` | the teardown `FunctionId` was resolved at registration, so codegen emits one FFI call |
| Heap buffer with a plan | `FreeArray` or `DropArray` | an owning-element array must release each live slot first; `FreeArray` carries that walk only over the header-prefixed libc shape, so any other owning buffer keeps the cleanup-less `DropArray` and leaks its elements (memory-safe). `DropArray` frees `ptr - ARRAY_HEADER_SIZE` with no null guard, sound because a binding reaches it only with a plan and sema refuses `null` on a `T[]` slot |
| Struct or stack class | `StackDtor` | never a dynamic array (a `debug_assert` stops `stack_alloc_class_with_dtor` routing one here and skipping the per-slot walk). Every destructor's `self` is a pointer: a class local holds one, a struct local is the storage and passes its address, since reading it would hand the teardown a copy |
| Inline `T[N]` of structs | per-slot teardown | filed only for a binding the element proof cleared |
| Payload binder that took a `T[]` out of a union | `FreeArray` | the variant owned it outright, so the slots are walked with the evidence `drop_enum` reads on the union field, not the weaker one a local's own buffer carries |
| Dynamic array without a plan | `FreeArray` over the buffer | the element discriminator picks the per-slot release (`Shared<U>[]` decs each count, `User<U>[]` runs the destructor per slot); a `T[] \| null` local skips a null buffer, unlike the plan-driven `DropArray` |
| Single owned heap object | `DropOwnedObject` or `DropTraitObject` | a class-erased shape has no single destructor to name, so it dispatches at run time over the trait's implementers; the concrete shape names its class whether or not it has a destructor, since codegen needs it to pick the release matching the allocation |
| `Weak<T>` | `WeakDec` | releases the weak reference (`axle_weak_decrement`), never a strong count |
| Strong `Shared<T>` (fall-through) | `RefcountDec` | its last-drop verdict is read from the batch (`Walker::mark_release_order`), never re-derived: a co-owner released later in the same batch keeps the count above one, so the last-drop arm is unreachable |

## Withholdings

Six reasons a binding can fail to own what it names are recorded **before** the
walk. Each one carries its reason (`Withheld`, in `ledger/release/vocab.rs`):

1. **moved out**: passed as an `own` argument, stored into a longer-lived place,
   or spawned. The new holder releases it. A name that leaves only as an `own`
   argument of an unconditionally evaluated call gets the release of a value stored
   into it afterwards back from `bindings/hand_release`, with the same block rule as
   a `drop` (see [`explicit-drop.md`](../../../memory/runtime/explicit-drop.md)). A local
   owning fresh storage (an allocation, or a call's handed-over result) and moved only
   under a branch is not withheld: it carries a drop flag
   (`bindings/drop_flags`, same page) and its release is filed and guarded by the flag.
   A local owning fresh storage that leaves later in its own block is not withheld for
   the whole body either: see [the frame owns it until it leaves](#the-frame-owns-it-until-it-leaves);
2. **released by hand**: a `drop local` the author wrote. A second release of the
   same handle would be a double free. The release itself is lowered by
   `bindings/explicit_free` through the scope exit's own chooser, and empties the
   field or slot it names (see [`explicit-drop.md`](../../../memory/runtime/explicit-drop.md)).
   The withholding belongs to the backing the `drop` freed: a later store of a fresh
   object into the name `rebind`s it onto a new backing, filed and registered by
   `bindings/hand_release` under the block rule that page states;
3. **consumed by a transition**: an `own ↔ Shared` transition
   (`share`, `unshare`) reclaims the operand in its own lowering;
4. **handle index escaped**: a stdlib handle whose registry index the body read out
   as a bare `i64` (`inp.rawHandle()`). That index has a holder that no name in the
   HIR reaches, so the scope releases nothing;
5. **caller owned**: a parameter whose convention is not `own`. Its owner is the
   caller, who releases it at the call site. A borrowed parameter the body overwrites
   with a value it owns is named through an entry binding that starts on this
   withheld backing and leaves it at a qualifying store, filed by
   `bindings/caller_owned_params` (see
   [`dynamic-arrays.md`](../../../memory/tiers/dynamic-arrays.md));
6. **displaced field value**: a value that a field store displaces and that
   `field_store` declines to release. The decline reason is recorded with it.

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

Left with the body-wide answer: an allocation whose constructor parks its receiver (it
left at its declaration), a name a drop flag serves, one dropped by hand, one stored
into again, a binding no later statement of its block may hand on (the escape verdict
stands), and every binding of an `async` body.

### Who owes a site: the decision

The scope release of an allocation is not read off the escape verdict. Each producer
states what it proved as the kernel's `SiteFacts` (`drop_insertion/decision/`), the
kernel's `decide` answers with a `ReleaseOwner`, and the answer is filed per allocation
node in a `DecisionTable` the walker holds for the function. The declaration then asks
the table which exits release the binding (`SiteDecisions::exits_owed`).

| Producer | States | Owner it earns |
|---|---|---|
| escape verdict `Confined`, `OutlivesItsSlot` | no departure: the frame keeps it | `Frame`, every exit |
| escape verdict `EscapesToJoinedTasks` | `Join` | `FrameAfterJoin`, normal exits only |
| escape verdict `Escapes`, a door `bindings/departure_kinds` records | that kind | its owner, below |
| escape verdict `Escapes`, no door recorded | no departure | `Unproven { NoRuleClaimed }`: an internal error at the allocation |
| a call or constructor that keeps an argument, a launch, a store into a field, a slot or through a pointer, an aggregate literal | `OwnParam`, `Launch`, `Field`, `Container` | `Callee`, `Task`, `Field`, `Container` |
| a `return`, a body's value, a `throw`, a constructor that may park its receiver | `HandedOn` | `HandedOn`: the caller, the handler or the parking place releases |
| a `drop` | `Dropped` | `Dropped`: the `drop` releases, where it is written |
| `share x` | `Counted` | `Counted` |
| several of these on one binding | `HandedOn` | `HandedOn`: each door hands it to a holder, and no single kind names which |
| `bindings/drop_flags` | the same kind, `Conditional { flag }`; `HandedOn` when no door is recorded, the flag proving one | `FrameFlagged`: the flag settles it |
| `bindings/departing` | the same kind, `FromStatement`; `HandedOn` when no door is recorded, the statement proving one | `Frame` until the statement |
| escape verdict `Unproven` | `Leaks { EscapeUnproven }` | `Leaked` |
| a `share new` initialiser | `Counted` | `Counted` |
| a stack object with a destructor, a branch of objects the frame releases | none | `Frame` (the arms keep their own decision, `FrameAfterJoin` for a joined arm) |
| a stack or arena allocation, an array buffer routed to the frame or the arena | `HeldByTier` | `TierReclaims`: nothing releases it |
| a heap array buffer a `let` binds | confined, or `Escapes` when the body moves the binding out | as an object |
| a heap object read in place (an argument, a returned or stored value, a branch arm) | the escape verdict, and the door its position records (`bindings/value_positions`), or the departures of the name it is written into | as a bound object |
| a heap object or buffer written into a parameter's name | none: the entry binding that name is given holds it; a store under a branch or a loop files `Leaks { StoredOffTheDeclaringBlock }` itself (`bindings/caller_owned_params`) | `Frame`, or `Leaked` |
| a heap buffer read in place | written into a name that stays: none; with no position: `Leaks { UnnamedTemporary }`; else the door its position records | `Frame`, `Leaked`, or that door's owner |

The flag key is the owning binding, not the flag local: the flag is a local the walk mints
after the declaration, so a decision taken at the declaration cannot name it, and
`bindings::drop_flags` still files and declares the flag. The flag local itself belongs to the
value: `DropFlags` keys it by the backing it was minted for, and every name reaching that
backing reads it (`Walker::flag_of`, through `ReleaseLedger::resolve` for a key filed before a
merge).

Where a value goes is read once, off the position it is written in
(`bindings::value_positions`): a door out of the frame, or a local it is written into, through
casts, branch arms, block tails, `??`, `*&` and the arguments a call's result may be.
`bindings::departure_kinds` gives each local the doors its reads reach, and every door of a
local its value is written into, to a fixpoint. A local that leaves by no recorded door states
none; it is never read as handed on, and an escaping site that states none is the kernel's
refusal. `AXLE_OWNERSHIP_AUDIT=1` lists every refused and every declared-leak site, one line
each, with its span and reason.

A site is decided once; a second filing is an internal error with the allocation's span.

The same table holds the store of a value that displaces another, keyed by the store's
assignment node, with the kernel's `Escape::Displaced`. The field overwrite reclaim
(`fields/field_store.rs`), the element reclaim (`walk/element_store.rs`) and the
local reassignment reclaim (`reclaim/store_generation.rs`, `bindings/flagged_stores.rs`, `bindings/split_store.rs`)
each file the verdict they conclude through `Walker::file_displaced_store`:

| Reclaim concluded | States | Owner |
|---|---|---|
| the store releases the displaced value | none | `StoreReclaims` |
| the slot was never written: a constructor's first store into a field its own class declares, with no earlier store of `self` to it in any position, or the first store into a container `ctor_inline` spliced | none | `StoreReclaims`, releasing nothing |
| a name that still reads it, another name holding its release, a release behind the awaits of a launch, or the snapshot a split store hands a shared value to, holds it | `HandedOn` | `HandedOn` |
| the field is not proven sole-held, the element place is not proven owned, or the local's new value may be the displaced one (`x ??= v`, `x = f(x)`) | `Leaks { DisplacedValueShared }` | `Leaked` |
| the place cannot be read twice, the store is a block's value, whether an earlier store ran is unknown (a branch store, or a base field `super(..)` may have written), or a store into an alias set outside the name's block | `Leaks { DisplacedStoreUnplaced }` | `Leaked` |
| `local_reclaim` did not prove the local the sole owner, the target is a parameter left on the caller's name or a place behind a pointer, a split store's snapshot was refused, or the element kind has no per-slot release | `Leaks { DisplacedOwnerUnproven }` | `Leaked` |

The field reclaim's refusal (`Decline`), what the local reclaim read before its name moved,
and the holder the ledger names for a target that holds no release of its own are read as a
row of this table in one place, `decision::facts::DisplacedLeft` (`of_field`, `of_local`,
`of_holder`), so the reclaims cannot declare the same refusal differently.

### The floor: every store onto an owning target has a verdict

`crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/decision/store_sites.rs` reads, before the walk rewrites the body, the assignments whose
value type `ReclaimableTypes::admits` (an owned object, a dynamic array, a trait object, a
struct with a teardown, an enum with an owning payload, a nullable of one). A scalar, a
`string` and a counted handle are not sites: their discipline is balance or none.

The table is closed against the allocation sites and the store sites together. Every reclaim
files the verdict it concludes for the store it examines, so a store with no verdict is a
shape no reclaim handles: it is an internal error (`E0001`) at the store, as a store filed
`Unproven` is. Nothing leaks in silence; the declared leaks are listed by
`AXLE_OWNERSHIP_AUDIT`.

A verdict filed on a node neither floor lists is reported too, at the function's span: the
table is closed over every filed decision, and a refusal with no span of its own is still an
internal error rather than a dropped one.

### The floor: every owned allocation has a verdict

`decision/sites.rs` reads the owned allocation sites of a body before the walk rewrites it:
an object on the heap, in the frame, in an arena or under a count, and an array buffer of
any tier (`NewArray`, `HeapArrayInit`, `ArrayRepeat`, tiered by the router's own classifier
because `alloc_routing` stamps after this pass). A headerless literal (`[a, b]`) is a value in
its frame slot, a concatenation is released by the string and array discipline, and the
snapshot a reassignment displaces (`reclaim/joined_displaced`) is a value that already
existed, so none of the three is a site.

At the end of the walk `Walker::close_site_decisions` files what a tier or a position fixes
(`AllocationSite::residual`), reports the table, and closes it against the sites
(`DecisionTable::close`). A heap site a `let` binds is the declaration's to decide
(`file_bound_heap_site`, at the top of the declaration): the residual leaves it open, so a
declaration shape that files nothing for its allocation is reported.

| Finding | Result |
|---|---|
| a site with no verdict | internal error `E0001` at the allocation |
| a verdict that is a refusal (`Unproven`) | internal error `E0001` naming the refusal |
| a second filing | internal error `E0001`, at filing time |
| `Leaked { reason }` | accepted, listed by `AXLE_OWNERSHIP_AUDIT` |

The table is closed inside the pass, and it is not carried on the program: the verdict has
no reader after `drop_insertion` (the exits it owes are already registered, and codegen reads
the releases), so a separate `Verify` row would only need the table copied out to refuse what
the pass can refuse with the real span. The corpus guard is
`axle_sema/tests/release_owner_verifier.rs`.

`AXLE_OWNERSHIP_AUDIT` lists, per body, the sites decided `Unproven` or `Leaked`. The table's
raising half is not read: the owner of the block a raising constructor abandons is one fact
per constructor, `HirFunction::unwind_owner`.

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

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| A dynamic `T[]` local's `new T[k]` initialiser is asked through `allocates_in_frame` | No symbol `allocates_in_frame` exists; the frame-reclaim predicate is `reclaimed_with_frame` | stale | `crates/2-sema/axle_sema/src/hir_analyses/memory/alloc_routing/release_plan.rs`, `reclaimed_with_frame` |
