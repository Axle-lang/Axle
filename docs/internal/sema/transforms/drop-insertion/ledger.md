# `drop_insertion`: the release ledger and the filing door

Part of [`drop_insertion`](../drop-insertion.md). This page answers two questions:
which release statements the pass can emit (the vocabulary), and how a storage
backing receives **one** release. The bindings that never reach the filing door are
in [`withholdings.md`](withholdings.md); who owes each allocation's release is in
[`release-owner.md`](release-owner.md).

The ledger named here is the kernel's `axle_sema_ownership::ReleaseLedger`,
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
| `StackDtor` | a stack object's destructor |
| `DropOwnedObject` | an owned heap object: dtor, then `libc::free`, with the `try_unwrap` recovery |
| `DropTraitObject` | a `Trait` value, by run-time dispatch (see below the table) |
| `ReclaimSlot` | the object an element store displaces, through the per-slot shape `ArrayElementCleanup` names; see [Element reclaim](elements.md) |
| `DropEnumPayload` | the payload of an enum local that owns one |
| `CloseStdlibHandle` | a stdlib handle, closed once at scope exit |
| `DropClosureEnv` | the heap environment of a closure |
| `WeakDec` (an expression) | a `Weak<T>` slot |
| `CancelFutureHandle` | an abandoned `Future<T>` handle; see [Off-ledger releases](off-ledger.md) |

`DropTraitObject` dispatches on `__type_id` over the trait's declarers. Each arm
runs the concrete class's dtor (when it has one), then the object's release.

## One backing, one release

Every single-owner cleanup is filed against the *storage*, not the binding that
names it. The filing lives in the kernel's `axle_sema_ownership::ReleaseLedger`.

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
| `own` | declared at the top of the body, overwritten, the parameter's only reader, the body not a machine (`HirFunction::copies_standing_for_their_parameter`) | the transferred value from its declaration on (the claim the minted binding would file), and each later value through `local_reclaim` (`bindings/own_params`) |
| borrowed | overwritten, the parameter never handed on (`HirBlock::param_copies`) | nothing until a qualifying store, then that value, behind a [drop flag](drop-flags.md) when only some paths store one, unless the copy itself leaves ([5. Caller owned](withholdings.md#5-caller-owned), `bindings/caller_owned_params`) |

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

### A binding that starts at null

`var a : T[];` and `var a : T | null = null;` hold nothing where they are declared, so
the declaration has no provenance to state. What decides is what the body stores later:

| The body | The declaration |
|---|---|
| stores the value in the same statement list, before any other mention | the value moves up into it (`stores/first_store.rs`), and it is an ordinary `let` |
| stores, somewhere, a value the binding becomes the one owner of | starts at null **and files the release** (`bindings/null_start.rs`) |
| is given, at the end of a block, an object that block made and named (`{ let a = new T(); t = a; }`) | the same: the first name ends with the block |
| stores only borrowed values | starts at null, files nothing |

**A null is owned by nobody, so releasing one is always right.** That is what lets the
release be filed at the declaration, in the block that owns the name, and lets every
store be judged like a store over an ordinary owned value:

```text
 var a : Node | null = null;     release filed here, a holds null
      │
      ├─ a = make();  ─────────► releases what a held: null the first time,
      │                          the previous node on the next turn
      ├─ a = other;   ─────────► a borrow: the owner goes behind a drop flag
      │                          (drop-flags.md)
      ├─ keep(own a); ─────────► the name leaves: moved_out withholds it
      ▼
 end of the block ─────────────► releases what a holds: a node, or nothing
```

A struct or an enum held in place is excluded: its null is a tag beside its bytes, not a
pointer a release may skip.

### A store written as a value

The release of a displaced value is a statement next to its store, so a store must
be a statement. `stores/nested_store.rs` rewrites the ones that are not, before
anything is decided:

| Written | Becomes |
|---|---|
| `f(a = b)` | `f({ a = b; a })` |
| `for (…; …; a = b)` | `for (…; …; { a = b; })` |
| `for (…; (a = b).v < 2; …)`, `while (…)`, `return f(a = b)` | the same block, where the value is read |
| `for (a = b; …; …)` | the store runs ahead of the loop |
| `f(made().node = b)` | `f({ let t = made(); t.node = b; t.node })` |
| `f(xs[next()] = b)` | `f({ let i = next(); xs[i] = b; xs[i] })` |

The value is read back from its place, never from a temporary: a temporary would be
a second name for the storage. What stands between the place and a second reading (a
call, a computed index, a name the value moves) is named first, in the order the
store evaluates it: the target before the value. A struct or a `T[N]` is never
named: the name would be a copy, and the store would land in it.

A store through a raw pointer stays as written, and closing the decision table
refuses it.

Guards: the tests of `stores/nested_store.rs`,
`compile_pass/memory/a_store_written_as_a_value_releases_what_it_displaces.axle` and
`compile_pass/memory/a_store_behind_a_call_is_read_back_from_its_object.axle`.

### Origin

A backing carries an `Origin`. A claim on a backing that nobody vouched for is
refused rather than granted: the refusal is `Claim::Unproven`, and storage whose
provenance cannot be stated is left alone and leaks. An example is a value that a
call hands back as a field of its receiver: the body did not acquire it, so it may
not release it.

A body whose walk ends with storage it acquired and no producer released or
handed over is refused: `ledger/release_audit.rs::unreleased` returns the
internal error for that body. Storage nobody vouched for is not refused; each
local holding it is journalled `StorageOriginUnstated`, and `AXLE_OWNERSHIP_AUDIT`
prints it
([the releases nobody files](../../analyses/decision-journal.md#the-releases-nobody-files)).

## How a declaration picks its release

`Walker::handle_variable_decl` (`walk/decl.rs`) is four steps, the same for every `let`:

```text
 let x = init;
   │
   ├─ note_declaration              what every let records, owning or not
   ├─ start_at_null                 only `let x : T;`, when a release reads x early
   ├─ file_release_of_declaration
   │     ├─ storage_bound_by        what x holds: one BoundStorage
   │     └─ one arm per kind        the release that kind owes
   └─ the declaration, then the flags its release reads
```

`storage_bound_by` (`walk/bound_storage.rs`) asks in the order of the table below, and
the first kind that matches is the answer. It promises nothing: the ledger may still
refuse the release to a second name on the same storage.

Two things are recorded for every `let` before that:

- its innermost open block is recorded (the `decl_scope` field of `Walker`), because
  the binding that later inherits an abandoned backing is the one that owed nothing
  here;
- the owned-local cleanups active while the initialiser runs are snapshotted before
  this binding registers, so a throwing call in it unwinds them on the synthesized
  post-call edge.

| Shape | What is filed | Why |
|---|---|---|
| Value-less owning buffer | starts at null; the first store files the release | the store may sit in a branch; null releases nothing |
| Abandoned `Future<T>` | `register_cleanup`, no claim | a handle is a scalar index, not a backing the ledger collapses |
| Stack class with a destructor | `StackDtor`, through the ledger | two names on one stack object would each run the destructor |
| Same, promoted off the heap by the escape passes | nothing | the frame reclaims the children; the synthesized dtor would corrupt it |
| Struct value whose fields own storage | `StackDtor` over the fields' buffers only | the frame reclaims the value; a copy comes back `Held` |
| Same, a literal that took some fields and carries others | `StackDtorClearing`, as an acquisition | the whole value states no origin; the split is the acquisition |
| Frame `T[N]` whose slots owe a release, proven the only route | `ByType`, as an acquisition | the literal that filled the slots has no backing of its own |
| `let g = make(...)` returning a fresh heap-env closure | `DropClosureEnv` with the stamped layout | this binding is the environment's sole owner |
| A name given a heap-env closure once, and read only by calls that lend it | `DropClosureEnv` | this binding is the only holder (`ClosureNames`) |
| Any other name of a closure | nothing | somebody else may hold the environment |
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
  - The split (`Premises::takeover_of`) is the acquisition, because the whole
    value states no origin.
  - It is refused, and leaked, when a carried field is not a pointer a null can stand
    for, or the local is bound again.
  - A carried object field some store names by the local gets a drop flag declared
    set after the `let`: a store of a fresh object takes the field over and clears
    it, any other store sets it
    ([aggregates.md](../../../memory/ownership/aggregates.md#who-releases-the-value)).
- **Frame `T[N]`.** The literal that filled the slots has no backing of its own to derive
  provenance from. A copy (`let b = a`) files nothing: `a` releases what both name.
- **Heap-env closure.** The environment's layout names the co-owned `Shared<T>` fields.
- **A name given a closure.** A second name, a store, or a callee that keeps the closure or
  hands it back gives the environment a second holder. The `Return` handler's escape-skip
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

The facts-side rule is [`Premises::provenance_of`](../../ownership-engine.md#whose-a-value-is).
It also covers a returned branch and a branch stored into a slot. A buffer among the
branches is `Made(ChosenArray)`: a slot takes it over, since it frees by the header of
what it holds, and a name does not, its tier being routed per site.

### An owned-object binding

`file_object_release` handles an owned-object binding. A plain surviving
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

The plan the ledger kept is asked first (`release_by_plan`: an environment, a buffer,
storage in the frame), because the allocation settled how it is freed. A name with no
plan is released by its type (`release_by_type`). Only the array
rows overlap: a payload binder is asked before any other array without a plan.

| Local | Statement | Notes |
|---|---|---|
| Owning-payload enum | `DropEnumPayload` | an inline value: only the embedded resources are freed, by tag |
| Heap-env closure owner | `DropClosureEnv` | a stack env dies with the frame |
| Abandoned `Future<T>` | `CancelFutureHandle` | registered only where the cancel cannot race an owner |
| `string` accumulator (or `string \| null`) | `StringFree` | only accumulators register (`string_reclaim`) |
| Stdlib handle class | `CloseStdlibHandle` | the teardown `FunctionId` was resolved at registration |
| Heap buffer with a plan | `FreeArray` or `DropArray` | see the notes below |
| Struct or stack class | `StackDtor` | never a dynamic array; see the notes below |
| Inline `T[N]` | one `ReclaimSlot` per slot | filed only for a binding the element proof cleared |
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

## What stays off the ledger

A producer whose discipline is exactly-*balanced* rather than exactly-*once* is kept
off the ledger. `HeapShared<T>` is the example: its aliases are balanced one-for-one
by `refcount_balance`. Its dec stays through a move and is dropped only by a genuine
consumption. That is why `HeapShared` is deliberately **off the ledger**.

## See also

- [`exits.md`](exits.md): which of these releases an exit emits, and in what order.
- [`reclaim.md`](reclaim.md): the reassignment and field-store releases built on the filing door.
- [`elements.md`](elements.md): the `ReclaimSlot` releases of element stores.
- [`off-ledger.md`](off-ledger.md): `CancelFutureHandle` and the `HeapShared` exception.
- [`withholdings.md`](withholdings.md): the six bindings that never reach the filing door, and who releases each instead.
- [`release-owner.md`](release-owner.md): the verdict that names the owner of each allocation and each store.
- [`../drop-insertion.md`](../drop-insertion.md): the index and the combined limits.
