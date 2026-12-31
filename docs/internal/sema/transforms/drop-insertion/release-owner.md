# `drop_insertion`: who owes each release

**What.** The verdict that names, for each owned allocation and each store onto an owning target, the owner of its release and the exits that owner settles.

**Why.** The producers prove different facts (the escape verdict, the departures, the drop flags, the tier), and none of them answers "who releases this" alone. The decision reads one fact set per site, and a site that no rule claims is a refusal, so a release missing from the output fails the build rather than leaking in silence.

**How to read it.** The decision table by producer, then the store side, then the two
floors that make a missing verdict an error.

```text
 producers (escape stamp, departures,     kernel: axle_sema_ownership::decide
 drop flags, departing, tier)                      │
        │  state facts                             ▼
        ├──► SiteFacts ─────────────────────► decide ──► Decision { normal: ReleaseOwner, unwind }
        │                                                        │ filed once
        ▼                                                        ▼
 SiteDecisions (one DecisionTable per function) ◄── file_displaced_store (displacing stores)
        │
        ├── declaration asks `exits_owed` ──► which exits release the binding
        └── end of walk: close against allocation sites and store sites
                         no verdict, or Unproven ──► internal error E0001
```

| `ReleaseOwner` | Who releases |
|---|---|
| `Frame`, `FrameFlagged`, `FrameAfterJoin` | this frame: every exit, behind a flag, or normal exits after a join |
| `Task`, `Callee`, `Container`, `Field`, `HandedOn` | the holder the value left for |
| `Dropped`, `Counted` | the written `drop`; the reference count |
| `StoreReclaims`, `TierReclaims` | the displacing store; the frame slot or arena rewind |
| `Leaked` | nobody: declared, with its reason |
| `Unproven` | refusal (`NoRuleClaimed`, `TwoRulesClaimed`, `MixedArms`): an internal error |

## Who owes a site: the decision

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
| escape verdict `Escapes`, no door recorded, lent to a launch | `Leaks { LentToAnUnjoinedTask }` | `Leaked` |
| escape verdict `Escapes`, no door recorded, a part of it leaves (`[h.node]`) | `Leaks { PartHeldElsewhere }` | `Leaked` |
| a `share new` initialiser | `Counted` | `Counted` |
| a stack object with a destructor, a branch of objects the frame releases | none | `Frame` |
| a stack or arena allocation, an array buffer routed to the frame or the arena | `HeldByTier` | `TierReclaims`: nothing releases it |
| a heap array buffer a `let` binds | confined, or `Escapes` when the body moves the binding out | as an object |
| a heap object read in place | the escape verdict and the door its position records | as a bound object |
| a heap buffer read in place | see the notes below | `Frame`, `Leaked`, or that door's owner |

Notes on the rows:

- **`Escapes` with no door recorded** is an internal error at the allocation.
- **Calls, launches, stores, literals.** The kinds and owners pair in that order. A
  call or constructor that keeps an argument is `OwnParam`; a store into a field, a
  slot, through a pointer or over the value of a `mut` parameter, and an aggregate
  literal, are `Field` or `Container`.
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
- **Abandoned launch.** The handle is left open and nothing closes it. One whose
  every task is awaited is lent instead, and decided `FrameAfterJoin`
  (`bindings/departure_kinds`).
- **Lent to a launch.** A launch argument no handover, keep or result carries away is
  borrowed by the task (`ValuePositions::lent_to_tasks`). The launches the frame
  awaits promote the object to `EscapesToJoinedTasks` first, so what still escapes here
  is lent to a task nothing proves ended. An exit written before the launch
  still releases the object: the task has nothing yet.
- **Stack object, or a branch the frame releases.** The arms keep their own decision,
  `FrameAfterJoin` for a joined arm.
- **Heap object read in place.** An argument, a returned or stored value, a branch arm.
  The door is recorded by `bindings/value_positions`, or taken from the departures of
  the name it is written into.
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
same answer the caller's withheld release reads. A machine callee whose result may
name the argument does not keep it, so it neither departs nor is withheld, and the
caller releases it.

`bindings::departure_kinds` gives each local the doors its reads reach, and every door
of a local its value is written into, to a fixpoint. A local that leaves by no recorded
door states none; it is never read as handed on, and an escaping site that states none
is the kernel's refusal.

`AXLE_OWNERSHIP_AUDIT=1` lists every refused and every declared-leak site, one line
each, with its span and reason. A site is decided once; a second filing is an internal
error with the allocation's span.

### A store that displaces a value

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
  whether an earlier store ran is unknown (a branch store, or a base field with no
  `super(..)` known to have completed), or a store into an alias set outside the name's block.
- **Owner unproven.** No other name holds the local's release and the new value
  survives it, the target is a parameter left on the caller's name or a place behind a
  pointer, a split store's snapshot was refused, or the element kind has no per-slot
  release.

The field reclaim's refusal (`Decline`), what the local reclaim read before its name
moved, and the holder the ledger names for a target that holds no release of its own
are read as a row of this table in one place, `decision::facts::DisplacedLeft`
(`of_field`, `of_local`, `of_holder`). That is how the reclaims cannot declare the same
refusal differently.

## The floor: every store onto an owning target has a verdict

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

## The floor: every owned allocation has a verdict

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

## Guards

Guard: `axle_sema/tests/release_owner_verifier.rs` (the corpus), the tests of
`axle_sema_ownership/src/decide/tests/`, and `decision/table.rs`
(`test_site_decisions_close_reports_a_site_nobody_filed`).

## See also

- [`ledger.md`](ledger.md): the filing door and the release statements a granted site emits.
- [`withholdings.md`](withholdings.md): the bindings that release nothing here, because a holder elsewhere owes it.
- [`reclaim.md`](reclaim.md): the reassignment and field-store reclaims that file the verdict of each displacing store.
- [`off-ledger.md`](off-ledger.md): the releases decided outside the ledger, and what decides them.
- [`../drop-insertion.md`](../drop-insertion.md): the index and the combined limits.
