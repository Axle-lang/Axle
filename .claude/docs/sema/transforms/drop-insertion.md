# `drop_insertion` — scope-exit cleanup and the one-release ledger

Module: `hir_passes/memory/drop_insertion/`. It is a mutating row of the
blocking-check schedule (`hir_builder/pipeline/checks_schedule.rs`), not of the
transform tables. It runs after `refcount_balance`, which inserts the
reference-count increments that the releases here pair with (see
[`overview.md`](overview.md)), and before the async and double-await checks that
read the cleanups it synthesises.

`drop_insertion` gives each owned binding its release. The pass decides, for every
heap value a body owns, who releases it and when. Its answer is written into the
HIR as explicit cleanup statements, so codegen emits them and never decides
anything itself.

```text
let s = make_string();          owned by s
let p = Point::new();           owned by p (a heap object)
if (c) { return; }              exit edge 1: release s, p
……                              exit edge 2 (fall-through): release s, p
```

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
| `ReclaimSlot` | the object an element store displaces, through the per-slot shape `ArrayElementCleanup` names; see [Element reclaim](#element-reclaim) |
| `DropEnumPayload` | the payload of an enum local that owns one |
| `CloseStdlibHandle` | a stdlib handle, closed once at scope exit |
| `DropClosureEnv` | the heap environment of a closure |
| `WeakDec` (an expression) | a `Weak<T>` slot |
| `CancelFutureHandle` | an abandoned `Future<T>` handle; see [Off-ledger releases](#off-ledger-releases) |

### A call that never returns is an exit with no edge

`walk/terminates.rs::stmt_exits` asks `HirStmt::terminates`, which counts a
statement call stamped `CallReturn::NeverReturns` (`exit`, `panicMsg`, the panic
helpers). Unlike `Return` and `Throw`, nothing flushes the scope's cleanups
before such a call, and nothing needs to: the process ends there. So no
scope-exit cleanups are appended after it (`finalize_block_tail` only pops the
frame), and an owned local live before an `exit(...)` is not released, exactly
as it is not on the path of a runtime abort. A `defer` body that ends in such a
call cuts the batch the way one that returns does. Only a statement call counts;
a never-returning call in a `let` initialiser or an argument keeps the ordinary
shape.

## Layout

`hir_passes/memory/drop_insertion/` groups by what a file answers. `mod.rs` is wiring
and the `//!` that states the mutation window; `driver.rs` is the entry.

| Folder | Answers | Files |
|---|---|---|
| `program/` | the shared-borrow facts every body reads, computed once before the first body is rewritten | `program_facts`, `program_tables`, `collectors`, `returns_fresh`, `callee_returns`, `closure_env`, `join_ownership`, `owned_object` |
| `bindings/` | what one body's names own, give away or alias | `borrow_alias`, `net_zero_alias`, `moved_out`, `transferred`, `own_params`, `parked_locals`, `explicit_free`, `sole_use_temps`, `classify`, `reclaimable_ty` |
| `ledger/` | the release vocabulary and its bookkeeping | `release` (`ReleasePlan` and the one filing door), `release/vocab` (`Backed`, `Withheld`, `FieldReader`), `withheld`, `release_order`, `release_audit`, `acquisition`, `scope` |
| `walk/` | the per-function walk and the steps it takes | `walker`, `walker_ops`, `rewrite`, `for_function`, `stmt`, `element_store`, `decl`, `return_exit`, `block_tail`, `first_store`, `emit_dec`, `exit_retention`, `terminates` |
| `reclaim/` | the value a reassignment supersedes | `aliasing`, `local_reclaim`, `local_flow`, `local_cfg`, `shared_reclaim`, `string_reclaim`, `reassign` |
| `fields/` | the value a field store displaces | `field_plan`, `field_store` |
| `handles/` | `Future<T>` launch handles | `abandoned`, `stores` |
| `elements/` | objects held in `T[]` slots | `elem_ownership`, `elem_disqualifier`, `deferred_buffer`, `owned_array_producers`, `element_reclaim`, `reclaim_proof`, `fresh_arrays` |
| `unwind/` | which `try` receives a raised class, and what each raising site replays | `unwind_reach`, `unwind_stamp`, `unwind_withheld` |

- `driver.rs` computes the program-level facts under a shared borrow, then makes one
  mutable pass over the bodies.
- `walk/walker.rs` holds the per-function state the pass threads; `walk/for_function.rs`
  builds it.
- The frames of the open blocks, the loop bodies and the `try` bodies live in the
  kernel's `ExitFrames` (`Walker::exits`). The walk opens and closes a frame per block
  and enters a region per loop and per `try`; every exit asks the frames for its list
  (`leaving_body` at a `return`, `leaving_loop` at a `break` or `continue`, `raising`
  at a throwing site, `close` at the end of a block), and never slices the stack
  itself. See [`../../overview/kernels/ownership.md`](../../overview/kernels/ownership.md).
- Two folders carry the reclaim: `fields/` for owned **fields**, `reclaim/` for owned
  **locals**.
- `elements/` carries the third: the object an **element store** displaces.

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
| `BeforeFieldStore` | the value a field store displaces | released right before that store (see [Field reclaim](#field-reclaim)) |

A dynamic `T[]` local whose `new T[k]` initialiser the frame holds (the tier
`alloc_routing` stamps `StackAlloca`, asked through `allocates_in_frame`) files
**no** plan at all: the frame reclaims the slot, and the dispatcher free that
`ByType` would emit is a `free` of a stack address. "Never re-bound, only indexed
or measured" is `axle_hir_facts::ownership::index_only::IndexOnlyLocals`, the
answer the escape stamp that placed it there was given too.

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
  the old backing, and it is registered in *that* name's declaring block. If no
  such name exists, the backing is abandoned and leaks.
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

## Withholdings

Six reasons a binding can fail to own what it names are recorded **before** the
walk. Each one carries its reason (`Withheld` in `ledger/release.rs`):

1. **moved out**: passed as an `own` argument, stored into a longer-lived place,
   or spawned. The new holder releases it;
2. **released by hand**: a `drop local` the author wrote. A second release of the
   same handle would be a double free. The release itself is lowered by
   `bindings/explicit_free` through the scope exit's own chooser, and empties the
   field or slot it names (see [`destructors.md`](../../memory/runtime/destructors.md#an-explicit-drop));
3. **consumed by a transition**: an `own ↔ Shared` transition
   (`share`, `unshare`) reclaims the operand in its own lowering;
4. **handle index escaped**: a stdlib handle whose registry index the body read out
   as a bare `i64` (`inp.rawHandle()`). That index has a holder that no name in the
   HIR reaches, so the scope releases nothing;
5. **caller owned**: a parameter whose convention is not `own`. Its owner is the
   caller, who releases it at the call site;
6. **displaced field value**: a value that a field store displaces and that
   `field_store` declines to release. The decline reason is recorded with it.

A producer whose discipline is exactly-*balanced* rather than exactly-*once* is kept
off the ledger. `HeapShared<T>` is the example: its aliases are balanced one-for-one
by `refcount_balance`. Its dec stays through a move and is dropped only by a genuine
consumption. That is why `HeapShared` is deliberately **off the ledger**.

## Off-ledger releases

`HeapShared<T>` is the first off-ledger release. A `Future<T>` handle is the second:

- **Selected:** a handle that a launch (`spawn` or a direct `async fn` call) minted,
  and that **no path leaving the body reads**, plus the handles only a store reads
  (below). `handles::abandoned::abandoned_future_handles` computes the first set.
  A local **copy** (`let h = g;`) names the same one-shot handle and does not read
  it away: the reservation follows the handle's owner, one cancel is emitted on
  that owner, and a reading through either name settles the whole alias set. Only
  a **declared** copy is released — its target dies no later than the source.
  An assignment copy (`h = g;`) is left alone, because the two names' lifetimes
  are unordered there and a cancel under a surviving name is a double release.
- **Why the must-polarity:** this set is the *must* dual of the set E0769 reads. A
  refusal may rest on one path that abandons a borrow. A release may not, because it
  is emitted at every exit.
- **Emitted:** `emit_dec` builds a scope-exit `CancelFutureHandle` for the handle.
  Codegen lowers it to `axle_coro_cancel`, which abandons a live task so that its
  settled result is released, or releases a settled one outright.
- **Handed over by a store:** a launch-minted handle whose only reads are
  statement-position stores into a place joins the set
  (`handles::abandoned::HandleStoreScan::stores_by_handle`).
  - Each store is followed by `x = NO_TASK_HANDLE` (`axle_common::abi`, the value the
    runtime never mints), so the exit cancel reaches only a handle still owned here.
  - A relaunch (`x = spawn …`) cancels the old handle first.
  - The scan counts the stores and the walk counts the clearings (`HandleStores`).
    A mismatch is one reported invariant break per handle, naming it, never a silent
    cancel under a surviving owner.
  - A store parked in a block's tail (`if (c) { g = h; }`) is lifted into the
    statements first — by `settle_tail_stores`, which does the same for a string
    accumulator and a `Shared<T>` store — but only where nobody reads the block's
    value: an assignment is typed by its target, so a block in value position (and
    the body of a function that returns a value) keeps its tail, and the scan refuses
    a handle stored there.
  - Not eligible: a handle stored more than once, a store deeper in a loop than the
    declaration, a store in a `defer`, an async block or a value-position block, a
    store into another local.
- **Left alone:** a handle that any other path reads (awaited, returned, passed,
  stored) is absent from the set and left to that owner. It leaks where a path
  abandons it, instead of being cancelled under a surviving owner.
- **Outside the set:** a handle held in a `Future<T>[]` element. The release is
  registered per scalar local and the walk cannot name one element of a buffer,
  so a partly-drained array leaks its unread elements rather than cancelling a
  handle an index may still read.

## Field reclaim

A store into a field ends one generation of the place and begins the next.
`fields::field_store` decides the generation it ends, on the function's one ledger, in
this order:

1. A local that still reads the old value (`let old = self.buf`) is offered the
   release. It is owed at that local's own block.
2. Otherwise, when `field_plan` proves the field single-owner, the old value is
   released right before the store. The release uses the destructor's own
   `FreeArray`, `DropObject` or `FreeString` shape (`synth_dtor::field_cleanup`).
3. Otherwise the old value is left alone, and the ledger holds the `Decline` that
   says why.

`field_plan`'s eligibility is whole-program, and it is solved before any body is
rewritten. A field qualifies when it is a single-owner owned slot of a standalone
class, when no value is ever aliased out of it, and when every store moves a unique
owner in. Any doubt leaks, and nothing is double-freed.

A displaced **array** is the one value whose elements the proof does not carry. It
says the *buffer* is single-owner, not the slots: a slot read can move an element
into another owned buffer (the grow idiom `bigger[i] = old[i]`, where the old
buffer is then overwritten), and no pass tracks a move at element granularity.

- When the field's element cleanup would release a slot the move already handed on
  (`ArrayElementCleanup::releases_a_moved_element`: `FreeString`, `DtorThenFree`,
  `TraitObject`, and `WeakDec`, whose move has no matching increment), the reclaim
  asks `elements::element_reclaim::FieldElementOwners::never_read` — the same
  written-never-read scan `element_reclaim` uses.
- A field whose slots nothing reads anywhere in the program keeps the walk.
- Every other field is freed **bare**: the buffer goes, its elements are
  abandoned. That is a leak, and it is the direction to be wrong in.

Inside a **constructor**, a field's first store displaces nothing, because the slot
holds what `zero_init` left. A store releases only when an earlier store to the same
field sits in the body's own statement list. That covers a field initialiser that
the constructor assigns over. The "same field" is a place, so it carries the
receiver: only a store through `self` is about this object's `zero_init` value. A
store through another object's receiver (`parent.next = …`) neither displaces a
value this constructor placed nor marks the pair as stored, so the first `self`
store of that field is still its initialisation.

## Local reclaim

At an eligible `s = V` reassignment of an owned single-owner local, the pass
prepends `mk_dec_stmt(s)`. This is the same origin-aware cleanup that the local gets
at scope exit, so the statement frees the superseded buffer with the right shape.
A `DropArray`, for example, reads the header and the tier and does not use a bare
`free`.

### The floor

`reclaim::local_reclaim::eligible_reassigned_locals` is flow-insensitive. A local qualifies
when all of these hold:

- it has a reclaimable owned type;
- its initialiser is a fresh allocation;
- it is reassigned at least once;
- no move or alias takes its value out — a store, a moved argument, an aggregate
  operand (struct, array, tuple, enum payload, concat slot) or a retaining
  constructor argument, stated once in `reclaim/aliasing.rs` and read by both
  stages — and no reassignment reads the local itself;
- every assigned value is a direct fresh allocation of a tier the free matches.

The move predicates are shared with `field_plan` through
`axle_hir_facts::ownership::reclaim`.

### The flow-sensitive refinement

`local_flow`, with the `local_cfg` HIR-to-CFG bridge, adds sites that the floor
misses. The floor's "never aliased anywhere" gate rejects a local that is aliased
early and then freshly reassigned. Such a local uniquely owns its later values, so
the flow pass can reclaim at those later stores. The refinement only adds sites. It
never removes one that the floor found.

- **Lattice:** per slot, `Unique ⊑ Bottom ⊑ Aliased`. The solve is the kernel's
  worklist engine, `axle_sema_kernel::dataflow::solve_forward`, over the body's CFG.
- **Order:** states are ordered by how much each one forbids. `Unique` is the lattice
  bottom, so climbing the lattice means losing the right to reclaim.
- **Shapes covered:** linear code, `if`, `while` and nested blocks. Any other
  control flow, or a candidate inside intra-expression control flow, makes the pass
  fall back to the floor.
- **Reclaim point:** each store where the slot is `Unique` on entry. Sites are keyed
  by the assignment's node id (`flow_extra_sites`). The in-state is read back through
  `dataflow::arriving_at`.
- **Non-convergence:** a solve that does not converge yields no site at all.
  `Solved::trusted` returns a fixpoint and nothing else.
- **Positions:** a statement-position store (`s = V;`) and a tail-position store
  (`if { s = V }`) are both reclaimed.

## Element reclaim

A store into an element of an owned-object array ends one object's lifetime in
the slot and begins the next. `walk/element_store.rs` prepends a `ReclaimSlot`
before the store — the same statement the collection mutators use — so the
displaced object is released through the `ArrayElementCleanup` shape the
teardown walk would use.

What makes a buffer whose slots owe that walk is a fact about the **binding**,
and it is asked wherever the binding receives its value:

- an initialiser that allocates here, comes from a callee proven to hand back a
  fresh array whose slots nobody else owns, or is the block an array literal
  lowers to (`{ let t = new P[…]; t[0] = new P(); t }`, where the temp owes no
  release of its own);
- a binding that **declares no value** and is filled by a store —
  `let mut all : ProcInfo[]; all = list();`. `elements/deferred_buffer.rs`
  reads the stores, accepts the binding only when every one of them clears the
  same test, and `elem_disqualifier` treats that store as the acquisition
  rather than as a rebinding of storage it never examined. Without it, every
  per-refresh snapshot kept the objects of the array it was handed.

The evidence is stricter than the teardown walk's, because the release runs
**mid-scope**. `elements/elem_ownership.rs` answers at scope exit, when every read
of a slot has already happened and an alias parked in a local is harmless. A
release at the store would leave anything that still names the object dangling,
so `elements/element_reclaim.rs` admits a buffer only when its slots are
**written, never read**:

- `arr.length`;
- a scalar field of a slot's object (`arr[i].v`);
- a write of one of its fields through the slot (`arr[i].v = …`);
- a statement-position `arr[i] = <fresh unique owner>`;
- for a field, a whole-field store of a fresh, slot-owning buffer (`new T[n]`,
  or a literal every element of which is fresh).

One read is admitted: `let k = arr[i]` bound to a local that cannot escape the
frame (`ReadPolicy::NonEscapingBinding`). The binding is a borrow that dies with
the call, so it does not alias past a store in another function. Its live range
is kept honest on two sides:

- a body that reads through the binding **and** stores into the same place
  refuses it (`reject_read_then_written`);
- code that runs while the binding is still live — a call, a construction, a
  release, a task-runtime entry (`NodeEffect`) — refuses the place
  (`elements/binding_life.rs`), because it can store into the slot and release
  the object the binding still names. A binding whose last use is an argument of
  that very call is dead afterwards, so `let c = self.kid[0]; return c.measure();`
  still reclaims.

A displaced **buffer** keeps the strict rule (`ReadPolicy::Strict`): any read
refuses it.

Every other appearance refuses the place: an element read outside such a binding,
an element passed or returned, a field that names storage (a borrowed view), or
an element store whose value may be an alias. A refused place keeps the teardown
walk and leaks what a store overwrites — never a second release.

"Aliasing" is asked in one place. `program/callee_returns.rs` answers what a call
hands the caller, and a store, a return path and the ledger's acquisition all
read it there:

- a `Function` / `Method` target resolves to one body and takes that body's
  verdict;
- a `TraitMethod` target names none — the receiver's run-time `__type_id` picks the
  body — so its verdict is the **weakest among every row of
  `HirProgram::trait_dispatch_rows`** for that trait, plus the coercion boxes
  recorded in `trait_box_rows`. One implementer that hands back storage it still
  owns (`return self.kept[0]`) makes the whole trait call unproven; a trait with
  no row, or a row missing the slot, is unproven too, because a call whose
  implementer set is not fully known must not read as a vacuous proof. The rows
  are re-derived (`trait_dispatch_rows::build_by_trait`) rather than read off the
  program, because this pass runs before the analysis that fills that field.

The same proof answers two element kinds whose teardown is not a storage
release, because an overwrite still owes the slot something:

- a `Shared<U>[]` / `Weak<U>[]` slot — the displaced value's count is
  decremented (`RefcountDec` / `WeakDec`) through the same `ReclaimSlot` the
  collection mutators use. This is a local array's shape; the field candidate
  set names only object slots;
- a heap class with no `drop()` — the displaced object is freed even though
  there is no destructor to run, in a local array and in a `T[]` field.

`element_reclaim` states that rule once and computes two sets from it:
`LocalElementOwners` refines a body's `sole_object_owners`, and
`FieldElementOwners` proves a standalone class's `T[]` field once for the whole
program (an element read in any body refuses it). Both are frozen before the
first body is rewritten.

The store's value is first materialised into a pass temporary, so every raising
evaluation (`new Big()`) runs **before** the release: a constructor throw then
unwinds with the slot still owning what it holds. The `ReclaimSlot` that follows
null-skips the slot, and the store itself is a pointer write and cannot raise.
`ReclaimSlot` re-evaluates the index, so the index must be a literal, a local or
a parameter; an effectful index is refused.

## String accumulators

A `string` is off the reclaim path above, because its superseded value may be read by
the store itself (`s = s + s`). It has its own reclaim, in `reclaim/string_reclaim.rs`.

- **Qualifies:** a **string accumulator**. The predicate
  `hir_analyses::memory::string_accumulator` states the rule once
  (`Usage::is_accumulator`): exactly one declaration, declared from an owning
  initialiser, at least one owning store, every write an owning store, every read
  either a copy or the whole returned value, and no closure capture. The body must
  also not be async, carried, or one that launches a task, builds a lambda or an
  async block.
- **Rewrite:** at each store, `let old = s; s = V; StringFree(old)`, which is what
  `release_superseded` emits. The old value is registered for a scope-exit
  `StringFree` as well. The new value is computed first, so `s = s + s` reads the
  old buffer before it is freed.
- **Otherwise:** any other read, write, capture, launch or async body leaves the
  local alone.

## Unwind edges

`stamp_throwing_calls` (in `walk/walker_ops.rs`) stamps each raising site with the owned
locals that are live there. The raising nodes are:

- every throwing `Call`;
- every allocation that invokes a constructor (`HeapAlloc`, `StackAlloc`,
  `ArenaAlloc`, `SharedAlloc`);
- every `Await` and `AwaitTimeout`, because they poll for a throw after the runtime
  consume;
- every launch that the platform refuses to start (a task, or a `Thread::run`).

The node carries the owned-local cleanups that are active at its site. A call carries
them on its `CallEffect`, and the other raising nodes carry them on their
`UnwindEdge`. Codegen replays them on the unwind edge taken when no `try` encloses
the site.

- Each list is interned per function by the released locals, in order. The interned
  list gets a `CleanupSetId`, stored beside the statements in `UnwindCleanups`.
- A list that holds a `defer` body is never interned. A `defer` body is user code, and
  a second site would run it against its own frame. Such a list gets an arm of its own.
- Codegen emits one unwind arm per set. Sites that carry the same id share one arm.
- A **call** inside a `try` also carries `UnwindCleanups::withheld`: the cleanups of
  the scopes below the floor the site's own list stops at, as one `WithheldLevel` per
  enclosing `try`, innermost first. A level holds the scopes opened before that `try`
  and after the one around it.
  - A level is owed when the exception leaves that `try` unhandled, after its
    `finally`: its clauses may read those locals, and nothing further out can name
    them. Codegen's exit release replays each level at that `try`'s rethrow tail (see
    [`../../codegen/lowering/exceptions.md`](../../codegen/lowering/exceptions.md)).
  - A site no `try` receives has floor `0`: its own list releases every scope, so
    it carries no level and nothing is released twice. A site whose levels are all
    empty carries none either.
  - The split is the kernel's (`Raise::released`, `Raise::withheld`): the lists name
    every scope entry exactly once. An operation the frames refuse is a drifted walk
    and is reported as `drop_insertion_scope_imbalance`.
  - Each level follows the batch order of the site's own list.
- A **`throw`** statement inside a `try` carries the same levels on its payload
  (`HirThrowStmt::withheld`), built by `withheld_throw_decs` from the withheld half
  of the same `Raise` its own releases came from. A binding the thrown value reads is left out of both:
  it may be the exception itself.
  - An `async fn` has none: its locals move into the coroutine frame after this pass.

## Value-position blocks

A `match` arm body such as `=> { let s = …; s.n }` lives in expression position.
`visitor::rewrite_value_blocks` reaches it, and the arm is rewritten as its own scope,
so an owning binding declared inside it is cleaned up.

- A scalar tail result (`is_returnable_pod`) lets the arm free its owning bindings. A
  copy of a scalar cannot alias freed storage.
- An owning tail result is kept alive, because ownership transfers out of the arm.
  The same hoist applies on the `Return` path.
- A `Unit` tail runs ahead of its frame's releases whenever the frame owes any. It
  binds no temporary, and its operands may carry a raw address into a buffer that the
  frame frees (`addrAsPtr(bufferAddr(buf))`). No `LocalId` test can see that address.

A block is a value only where something reads it. The braced arms of a `match` or
`match type` whose value is dropped are walked in statement position
(`walk::block_tail::reach_discarded_expr`). Two places drop it: an expression statement, and
the tail of a block that is itself in statement position (a loop, `if` or `try` body,
the body of a function that returns `Unit`).

- Their tail stores are lifted into statements, so a string accumulator or a
  `Shared<T>` store there still releases the value it supersedes.
- The scrutinee and the guards are read, and stay value positions.
- A block expression in those places (what a `match type` over a concrete type folds
  to) is walked in statement position as well.
- A block whose value is read (`let r = match …`, a function that returns a value)
  keeps its arms as values.

The same rules govern the `Return` path (`walk/return_exit.rs`, which names
`block_tail` as its mirror). Which tails run first is decided by
`block_tail::tail_must_run_first`: a pending `defer`, a tail that reads a
released binding, a `Unit` tail when the frame owes releases, or a primitive tail
that reads through a released local.

## Payload binders moved out of a `match` scrutinee

A `match` payload binder is a projection of the scrutinee's inline union: codegen
copies a union field into the binder's own alloca, and the scrutinee's tag-keyed
`DropEnumPayload` releases the field at scope exit. When the arm hands the binder
to a new owner, `hir_passes::payload_binder_move` states the **partial move** by
stamping `HirLocal::binder_owns_payload`; codegen then clears the union slot when
the arm body starts, and this pass files the binder itself as the arm's release.

- **The scrutinee is released at the exit its `match` is returned from.** A
  `match` hands out one of its arm values, so `ExitRetention` reads the arm
  bodies and not the scrutinee: a local is not kept alive for having been
  scrutinised. What ties a value back to the scrutinee is the binder it reads,
  and `bindings::borrow_alias` seeds that relation from every pattern before
  the walk (`BorrowAliases::of_pattern_binders`): a read-only binder names the
  storage of the local its `match` scrutinises, a binder stamped
  `binder_owns_payload` does not. So `return match s { A(x) => x, B(y) => new
  T() }` hoists the value, then runs `s`'s `DropEnumPayload` — the payload of
  `A` is `x`'s and its slot is cleared, the payload of `B` is released there —
  while `B(y) => y.tags` keeps `s` alive, because the buffer handed out is in
  the payload `s` still owns. A scrutinee that is not a bare local is read as
  before.
- `Walker::rewrite_arm_body` gives the arm body a block when it was a bare
  expression, sets `pending_binders`, and `rewrite_block` drains them into that
  block's frame. The release therefore fires at the arm's end, before the arm's
  value leaves it, and the block-tail hoist keeps a result that still reads the
  binder ahead of it.
- `register_binder_cleanup` files a single-owner shape through
  `file_release_acquired`: a binder has no initialiser to derive an origin from,
  so the release door's entry point for a moved acquisition states
  `Origin::Acquired` itself. An arm that moved the payload into a callee still
  withholds the release — the callee owns it. A strong-refcounted `Shared<T>`
  binder registers directly — its dec balances the call-site co-ownership —
  unless a `Shared` transition consumed it.
- A `T[]` binder classifies its slots with `ElementOwnership::owns_objects`,
  the same evidence `drop_enum` reads on the union field: the variant owned the
  payload outright, so the arm's release walks the elements.
- The stamp covers a top-level `EnumVariant` binder whose scrutinee is a local
  the body initialises with an `EnumCtor`. Every other binder keeps the
  ownership check's E0502 and never reaches this pass. The scrutinee local is
  stamped `payload_moved_out` alongside the binder, and the ownership flow
  refuses any later read of it (E0501): the slot is cleared, so a second match
  or a pass by value would carry null.
- The **arm value** is a binder transfer when an arm yields its binder
  (`match s { Slot::Full(x) => x }`). Over a parameter, `store_away` marks the
  parameter `Sole` and `returns_fresh` proves the yielded value the caller's, so
  the caller surrenders the enum and releases the result. Over a **local**
  scrutinee the same proof holds only for a stamped binder: the stamp cleared the
  union slot, so the local's `DropEnumPayload` does not release the payload and
  `returns_fresh::match_storage` proves the result `SoleOwner`. The leaving walk
  follows a control-flow carrier, so the value-position spelling
  `return match s { … => x, … }` stamps exactly as `return x` inside the arm
  does. An unstamped local still releases the payload; the result stays unproven
  — a leak, never a double free.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A local released by hand on some paths only (`if (c) { drop a; }`, or an early `return` before the `drop`) | The scope-exit release is withheld on every path, so the path that did not drop leaks. | A ledger that holds a release per path rather than per backing |
| A field store that `field_plan` declines (an aliased field, a subclass origin, a non-unique store) | Designed to leak. The old value is not released. | `field_plan` eligibility, once the aliasing fact is provable |
| A reassignment whose value is not a direct fresh allocation, or whose function has unmodelled control flow or a non-convergent solve | The superseded value leaks. The floor and the flow pass both decline. | `local_flow`'s shape coverage and the `local_cfg` bridge |
| A string accumulator that is captured, launched, read in another shape, or sits in an async body | Left alone, so each superseded string leaks | the `string_accumulator` predicate, and a per-store release that covers those reads |
| An element store into a buffer `element_reclaim` refuses (an element read or alias anywhere, a non-fresh value, an effectful index) | The displaced object leaks until teardown; nothing is freed twice | the `elements/element_reclaim.rs` rows |
| A launch-minted handle that some path reads, or a handle whose registry index was read as a number | Not cancelled. It leaks where a path abandons it, because the owner or the withholding decides. | `handles::abandoned::abandoned_future_handles` (the must-polarity walk) |
| A value read out of a parked name by index or field (`self.buf = b[0]`-shaped reads, `self.f = b.f`) | Not counted as parking the name: the read is the value, not the name | `parked_locals` |
| Unwind release of a `Future<T>` handle that is cancelled only on the normal exit | Unverified: whether `CancelFutureHandle` is replayed on the unwind edge. | `stamp_throwing_calls` and the cleanup batch in `ledger/release_order.rs` |
