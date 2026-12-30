# `drop_insertion`: withholdings

**What.** The seven reasons a binding does not own the value it names, each naming
who releases the value instead.

**Why.** The ledger refuses a claim on a withheld backing, so no walker repeats the
test. Withholding is **sticky and order-independent**: it also drops a filing made
earlier.

**How to read it.** When each reason is recorded, then one section per reason.

## When a reason is recorded

```text
 untouched body ──► pre-walks (ledger/withheld.rs) ──► ledger: withholdings, no claim
                      moved out, drop inside defer/finally,
                      index escaped, transition, caller owned
                                                              │
                                                              ▼
                    the walk ──► claims (file_release) ◄── further withholdings:
                      a `drop` where it stands, a departing binding,
                      a displaced field value, a loan on some paths
```

A pre-walk has no name on the emission stack, so it discards what a withholding
displaces. During the walk that answer is honoured (`Walker::honour`).

## The seven withholdings

Each reason carries its name (`Withheld`, in `ledger/release/vocab.rs`):

| # | Reason | Who releases instead |
|---|---|---|
| 1 | moved out | the new holder |
| 2 | released by hand | the author's `drop` |
| 3 | consumed by a transition | the transition's own lowering |
| 4 | handle index escaped | a holder no name in the HIR reaches |
| 5 | caller owned | the caller, at the call site |
| 6 | displaced field value | nobody: a declared leak, with its reason |
| 7 | lent on some paths | the lender on the path that stored, nobody on the other |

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

A `drop local` the author wrote. A second release of the same storage would be a
double free.

- A `drop` in a `defer` or a `finally` runs at several exits, so the pre-walk
  withholds it for the whole body. A `drop` anywhere else retracts the release
  where it stands (`Walker::free_stmt`).
- A handle `close()`d by hand releases the resource, never the registration, which
  the compiler owns and stamps: it withholds nothing.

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
the call site. One exception: a borrowed enum its callers surrendered
(`bindings/surrendered_scrutinees`) is released by no caller, so it is not withheld.

A borrowed parameter copied into a `var` the body overwrites is named through an entry
binding (`bindings/caller_owned_params`). It starts on this withheld backing, and a store
moves it off:

```
   var b = p;            b = new Node(1);           scope exit
      │                        │                        │
      ▼                        ▼                        ▼
   caller's object        the body's object        release(b)
   (withheld)             (filed at the store)
```

The diagram holds when the store runs on every path. One under a branch or in a loop leaves two
possible owners at the exit, and a [drop flag](drop-flags.md) says which.

| The store | What it files |
|---|---|
| a value the body owns, `b` kept or handed on by a statement the walk reads (`eat(own b);`) | the release, taken off again by the hand-off |
| a value the body owns, `b` handed on elsewhere (`return eat(own b)`, `h.k = b`, `share b`, `drop b`) | nothing: the receiver releases it (`Walker::leaves_by_an_unwalked_door`) |
| a value someone else owns | nothing |

The tiers of an array copy are in
[`dynamic-arrays.md`](../../../memory/tiers/dynamic-arrays.md).

### 6. Displaced field value

A value that a field store displaces and that `field_store` declines to release. The
decline reason is recorded with it, and ends the store's journal line.

### 7. Lent on some paths

| Shape | Told apart by | When nothing tells |
|---|---|---|
| a branch gives a name another owner's storage | a drop flag | the name is withheld for the whole body |
| a name bound again on each turn reads what two owners share | nothing | the name is withheld |
| the turns leave an owner on another's storage | a snapshot ahead of the loop ([`reclaim.md`](reclaim.md#a-loop-that-leaves-two-owners-on-one-storage)) | the owner is withheld |
| an outer name reads a value of a block that ends first | the release passes to the outer name | the inner name is withheld |

In the first shape, one path leaves the name on the caller's object:

```
let c = b;
if (k > 0) { b = param; }      // b holds the caller's object on this path only
```

A flag says which path ran wherever one can follow the name
([`drop-flags.md`](drop-flags.md)). Where none can, an exit that released `b` would free
what the lender still holds. `DropFlags::settle_withheld` therefore withholds the name for
the whole body: the value it was declared with leaks, and nothing is freed twice.

In the second, the path is a turn of a loop whose owners got no snapshot:

```
for (k of 0..n) { let t = a; a = b; }   // from the second turn, t holds what a and b share
```

The loan carries its cause (`LoanCause`, in `ledger/release/vocab.rs`), which the
journal files with the name:

| `LoanCause` | Shape |
|---|---|
| `NoFlagFollows` | a branch gives the name another owner's storage, and no flag follows it |
| `SharedOnTheNextTurn` | a name declared each turn reads what two names share |
| `LeftOnEitherStorage` | a loop left the name on either of two storages |
| `OwnerEndsFirst` | an outer name reads a value whose block ends first |
| `SnapshotRefused` | the snapshot ahead of a loop could not be filed |
| `TurnsNotHeldApart` | no snapshot can hold the owners of a loop apart |

The store hands the buffer `a` leaves to `t`, and `t`'s release would run on every turn. The
rebind withholds it instead (`Walker::hand_left_backing_to`), unless `a` leaves the store
owning its new value alone. A swap is not this shape
([`reclaim.md`](reclaim.md#owners-that-trade-their-values)).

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
| an argument the callee only lends (`OwnershipFacts::lends_arg`) | any `spawn`, coroutine, closure or lambda in the statement |

Left with the body-wide answer:

- an allocation whose constructor parks its receiver (it left at its declaration);
- a name a drop flag serves;
- one dropped by hand;
- one stored into again;
- a binding no later statement of its block may hand on (the escape verdict stands).

A task's body follows the same rule. Its bindings become fields of the task's frame,
and the frame's teardown leaves alone a field the body also hands on
([frame teardown](../../../concurrency/frame-teardown.md#a-field-handed-on-and-a-copy)),
so the releases filed here are the only ones:

```text
 fn job(k) {                      a task that ends on this path
   let a = …; let b = …;
   sleep(1);                      ┌ frame ────────┐
   if (k == 0) { return a; } ───► │ a: handed on  │ ─► the awaiter
                                  │ b: released   │ ─► here, then its slot is null
   return b; ───────────────────► │ a: released   │ ─► here, then its slot is null
 }                                │ b: handed on  │ ─► the awaiter
                                  └───────────────┘
```

## Guards

Guard: `axle_sema/tests/pipeline/departing_release.rs` (the departing rule) and
`axle_sema/tests/pipeline/release_journal.rs` (a refused loan names its binding).

## See also

- [the releases nobody files](../../analyses/decision-journal.md#the-releases-nobody-files): what the journal says for each of these.
- [`ledger.md`](ledger.md): the filing door a withheld backing is refused at, and the vocabulary of the releases that remain.
- [`release-owner.md`](release-owner.md): who owes the release of each allocation, including the bindings a withholding leaves to a holder.
- [`drop-flags.md`](drop-flags.md): the flags that answer a move or a transition on some paths.
- [`../drop-insertion.md`](../drop-insertion.md): the index and the combined limits.
