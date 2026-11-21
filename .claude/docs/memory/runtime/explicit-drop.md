# Explicit `drop`

**What.** `drop x;` ends a value's life before its scope exit, with the release the
scope exit would have taken. `drop a[i];` and `drop h.buf;` name a slot and a field
the same way.

**Why.** Some releases belong earlier than the end of the block: a buffer the code
has finished with, or an object a loop replaces each turn. A hand release must not
drift from the implicit one, so the two share one chooser.

**How to read it.** The statement is lowered in `hir_builder` as `HirStmtKind::Free`.
`hir_passes::memory::drop_insertion::bindings::explicit_free` turns it into the
release statement, and `flow` in `hir_checks::ownership` decides what is left
dead afterwards. Codegen transcribes the statement it receives.

Related: [`destructors.md`](destructors.md) (index),
[`synthesised-destructors.md`](synthesised-destructors.md) (the field releases a
destructor runs on its own).

## Operand rules

`drop` is a prefix statement, like `return`: the operand follows it bare, and the
parenthesised call spelling is refused. Sema checks the operand type in
`hir_builder::stmt::drop_statement::lower`.

| Operand | Release | Refused with |
|---|---|---|
| a local owned object (class or trait) | the scope-exit statement for that local (`Walker::mk_dec_stmt`), with a null guard | — |
| a local dynamic `T[]` | the scope-exit `FreeArray` (element walk first) or `DropArray` | — |
| a field or projection of an owned object | the operand's type decides: an owned object runs its destructor then frees, under a null guard; a dynamic `T[]` field keeps the bare `Free` (its element walk belongs to the container's teardown); a raw `ptr<T>` is the libc allocation itself | — |
| a nullable operand (`T | null`, `T[] | null`) | refused: the value may already be null | E0001 `drop_of_nullable`; write `x = null;` instead |
| an arena reference, a static `T[N]` | none | `drop_not_pointer` (`HirType::is_freeable` is false) |
| a field read out of a `Shared<T>` or `Weak<T>` payload | none: the block's own teardown releases it | `drop_of_refcounted_projection` |
| a field or slot of a **borrowed** parameter | none: the caller releases it | E0514 |

Why the operand's type is not enough for a local: a `T[N](v)` buffer is headerless
and must be unmapped at its exact size on the huge tier, yet it is typed `HeapOwned<T>`
like a single object. Taking the scope-exit statement for the local avoids the
question.

A local a `drop` names is released under a null guard (`HirStmt::guarded_against_null`).
A scope-owned local is never null, but a local named by a `drop` may have been bound
from a slot that nothing wrote.

## Nullable locals

`T[] | null` and `T | null` register their scope-exit release like the plain type,
under a guard that skips null:

- an array is released by `FreeArray`, never by the plan-driven `DropArray` (which
  frees `ptr - header` unconditionally);
- an object is released by a nullable `DropOwnedObject`.

A store of `null` into one is a reclaim site like any reassignment of an owned local
(`drop_insertion::reclaim::local_reclaim`): the superseded value is released before
the store, and `null` takes no value and disqualifies nothing.
`is_fresh_owned_alloc` looks through the widening cast a nullable initialiser carries,
because the cast changes the type and not the storage.

## Places: fields and slots

A `drop` of a field or of a slot leaves that place dead in the ownership flow
lattice:

- `drop h.buf;` makes the field a place in the `Dropped` state. A later read through
  the container is **E0506**.
- `drop a[i];` releases the element through the same operand rule, then empties the
  slot with a store of `null` (`explicit_free::clear_freed_slot`), when the access
  names a slot that can be spelled twice (`HirIndexExpr::names_a_stable_slot`: a bare
  array, a literal index, or a bare local index). The array's teardown walk releases
  every non-null slot, so the emptied one is skipped and its siblings still get the
  walk. The element disqualifier clears exactly that shape
  (`names_a_clearable_slot`), so the two cannot disagree about whether the store exists.
- A second `drop` of an emptied slot runs under the null guard and does nothing.
- A constant-index slot is a lattice place (`BindingKey::Element`): reading it, or
  dropping it again, is E0506 until a store refills it. A store through a variable
  index forgets every slot state of that array.

Freeing a place that a container also releases clears that place, so the container's
teardown finds nothing left to release. Identity decides this, not the spelling:
`drop bx.data` and `let a = bx.data; drop a;` reach one backing.

## Aliases

`let a = h.buf;` makes `a` a second name for the field's storage.
`hir_checks::ownership::flow::field_aliases` lists the locals bound once to a field
place (or to another such alias) and never re-pointed. A field the body also stores
into is excluded: `let old = h.buf; h.buf = fresh; drop old;` releases the storage the
field held before the store, and the field's own release must not free it again. A `drop`
through either spelling marks the other dead.

A **whole** binding is aliased the same way: `let b = a;` and `b = a;` name one object,
and a field object read out of `h`, or the result of a getter that hands `a` or a field of
it back (`ResultSources`), lives in the owner's storage. `hir_checks::ownership::flow::dependents`
keeps those relations in the flow state: `drop a` marks every name that reads `a`'s storage
dead (E0506 on its next read), `drop` of a name that is the same object marks the others
dead too, and a rebinding of either name ends the relation, so a list pop
(`let old = head; head = head.next; drop old;`) leaves `head` readable. A counted handle
(`Shared<T>`, `Weak<T>`) states no relation: its release only lowers a count. An alias held
through an element, a loop variable or a `match` binder, and the aliases of one field
dropped by hand, are not followed; a missed diagnostic is the side that errs.

In `drop_insertion`, an alias of a field-reading local joins the field's reader group,
so the clear store is found through any number of hops.

## What `drop` does not do

A `drop` takes the binding's scope-exit release off the stack where it stands, so an exit the
`drop` does not precede — a `return` written above it — still releases the buffer, and the
exits after it release nothing more. The retraction is per walk position, not per path: a
`drop` inside a branch removes the release for everything that follows the branch too, so
the path that skipped the branch would leak. An owner of fresh storage is the exception,
whether the `drop` names it or a copy of it (`let b = a;`), and whether or not a store follows:
its value carries a drop flag (below), so the path that skipped the `drop` still releases. Any
other name keeps the leak unless a store re-arms it (next section).

A `drop local` written directly in a `defer` or a `finally` has a walk position after all: the
`defer` registers where it stands, and the `finally` runs on every way out of its `try`. When
the local is declared earlier in the block holding the `defer` or the `try`, freed by no other
deferred body and never stored into, the release is retracted there — at the `defer` (the
`drop` is lowered into the deferred body, `Walker::lower_deferred_drops`) or ahead of the `try`
(`Walker::settle_finally_drops`) — or its flag set. An exit taken before that point still
releases the local; every later exit runs the deferred body, which releases it. Any other `drop`
inside a `defer` or a `finally` (nested in a branch of the body, of a local declared elsewhere,
or of a name stored into) is withheld from the scope exit outright, since that body runs at
several exits and no walk position says where it takes effect. Both leak; neither releases twice.

## A store after a `drop`

A `drop a;` ends the current generation of `a`. The store that starts the next one
(`a = new Node()`, or a call that hands its result over) gives the name a release again,
through `drop_insertion::bindings::hand_release`: the name leaves the withheld backing
for a fresh one, filed as an owned object in the block that declared the binding, so the
scope exit releases the new value once. The store itself releases nothing before it,
because the `drop` already did.

A release filed at the scope exit is a double free on any path that reaches that exit
with the dropped object still in the name, so the store re-arms only where none can:

| Store | Re-armed |
|---|---|
| directly in the block that declared the binding | yes, wherever the `drop` was: every later statement of that block is reached only through the store |
| in the block the `drop` was written in, with no `break` or `continue` walked since and no `try` open | yes: a loop body `{ drop a; a = new T(..); }`, a branch arm |
| anywhere else (`drop a; if (c) { a = new T(); }`), or a value that is not a heap allocation or a hand-over call | no: the value leaks, the safe side |

The record is of the **value**, not of the name the `drop` was written against. After
`let b = a;`, `drop b; a = new Node(2);` re-arms `a`: the `drop` released what `a` reaches
too, and the store gives `a` a value nobody else releases. A record kept against another name
answers a store only when nothing was written against the stored name itself — a name the
pre-walk saw leave, or one dropped by hand, may depart after the store in a way the walk does
not see. The record stays with the names still on the released value, so a store into one of
them is answered the same way.

A `drop` on a backing already withheld — moved out, dropped in a `defer` or `finally`,
or dropped before and not re-armed — records nothing, so a store after it files nothing.
A tail store parked in a block's result is lifted into a statement when its target is
named by a `drop`, so the release is filed after the unwind snapshot of the stored
value is taken: a constructor that raises must not release the name it was about to
replace. A store from a local (`a = c`) after the `drop` is not re-armed, and carries the
by-hand withholding onto the storage it joins.

## A store after an `own` move

Passing a local to an `own` parameter ends its generation the way a `drop` does: the
callee releases the value, and the name is withheld from the scope exit for the whole
body. `b = grow(b, ..)`, or `eat(a); a = new Node(2);`, then stores a value nobody
releases. The same module gives it back, under the same block rule and the same store
requirements as above, plus two more:

- the store may be a `new T[n]` outside the frame's reclaim as well as a heap object, and
  the binding may be a dynamic array as well as an owned object;
- the name must leave **nowhere but** an `own` argument of a call that a statement (or a
  block tail) evaluates unconditionally. `moved_out` records, beside the moved set, the
  names whose every departure is such a call — the departures the walk sees. A name that
  also leaves through a field store, a spawn, an enum payload, a constructor, a deferred
  statement, or a call under a condition, a loop header or a short-circuit has one the walk
  cannot see, and a release filed for the value stored after it would run a second time.
  A `let` initialiser is not one of those statements for this reading: the walk notes a
  spine call on an expression statement and a block tail only, so a name a `let` initialiser
  moves is not re-armed and the stored value leaks. The drop-flag candidates count that call
  on the spine because a flag is minted from the pre-walk's own count, not from the walk's
  hand-release notes.

The walk notes a spine call as it passes, exactly as it notes a `drop`: a name still on the
backing `moved_out` withheld is recorded; a name a store already re-armed holds a release
of its own, which the next move takes off at once, before the call's unwind snapshot, so a
raise in the call never releases a value the callee took.

| Shape | Result |
|---|---|
| `eat(a); a = new T();` in one block | the new value is released at the scope exit, once |
| `let b = a; eat(b); a = new T();` | the same: the move is recorded against the value `a` reaches too |
| `for (..) { b = grow(b, ..); }`, or the same in a branch holding move and store | released once at the declaring block's exit, whichever path ran |
| `eat(a); a = new T(); eat(a);` | the second move takes the re-armed release off: nothing at the exit |
| `if (c) { eat(a); } a = new T();` | a drop flag answers it: the displaced value is released on the path that skipped the move, the new value at the exit (below) |
| a name that also leaves by a field store, spawn or any unseen call | not re-armed: the stored value leaks |

## What counts as fresh storage

Three readers ask whether an initialiser or a stored value delivers storage the binding
solely owns: the drop-flag candidates, the bindings the frame owns until they leave, and
the store that re-arms a release. They share one definition,
`drop_insertion::bindings::fresh_storage::FreshStorage::of`, a single match over every
expression kind:

| Expression | Answer |
|---|---|
| `new T(..)` | `Allocation(Object)`; the escape verdict and the parked receiver stay the reader's own conditions |
| `new T[n]` outside the frame's reclaim | `Allocation(HeapArray)` |
| `new T[n]` the frame reclaims (stack, arena) | `Allocation(FrameReclaimedArray)`: owned, never released by the name |
| a call whose callee hands its result over | `HandedOverCall` |
| array literal, repeat, concatenation, string concatenation | `NotFresh(TierDecidedLater)`: the tier is routed after this pass |
| stack or arena object, `Shared`, closure | `NotFresh(FrameResident)` / `NotFresh(OtherReleasePlan)` |
| struct, enum or tuple literal | `NotFresh(ValueAggregate)` |
| cast, block, branch | `NotFresh(Wrapper)`: the node is read bare, as the declaration files it |
| a read, a launch, a scalar, any other call | `NotFresh`, with the reason named |

A `NotFresh` answer leaks and never frees twice. Widening a row is one edit here and
reaches all three readers.

The kind half of that table is not written here: `FreshStorage::of` maps
`HirExpr::storage_origin()` (`axle_hir`), the one exhaustive match over every expression
kind. The other readers of "is this storage fresh" read the same origin through their own
projection, and keep only what they trust:

| Reader | Reads | Keeps its own |
|---|---|---|
| `allocation_shape` | origin, bare | nothing |
| `is_fresh_owned_alloc_with` (`axle_hir_facts`) | origin, past casts | the sole-use temp and callee oracle the caller passes |
| element analyses, disqualifier, reclaim proof | `HirExpr::slot_fill()`, past casts, blocks and address wrappers | clean temporaries, `own` parameters, callee verdicts |

A new expression kind breaks `storage_origin`; a new origin breaks every projection that
names it. No reader re-matches `HirExprKind` for this question.

## Drop flags

A move under a branch leaves the scope exit unable to tell which path ran. A local that owns
fresh storage (an allocation, or a call's handed-over result) and leaves **only** as an `own` argument of a call the walk reads in place, on some paths only,
carries a **drop flag**: a boolean local the walk mints beside the
binding (`drop_insertion::bindings::drop_flags`, named `__moved$<id>` through
`naming::moved_flag_temp`). The decision is sema's and the result is ordinary HIR, so codegen
transcribes it.

```
let a = new T();        let __moved$a = false;     // right after the declaration
__moved$a = true;       eat(a);                     // ahead of the statement that moves
if (!__moved$a) { release(a); }                     // every exit that releases `a`
```

| Where | What the flag does |
|---|---|
| declaration | declared clear right after the `let`; the release is filed under the name's own backing: the pre-walk's withholding does not apply to a candidate |
| a spine call of an expression statement or a block's tail that moves the name | the flag is set **before** the statement, so a callee that raises has taken the value and a handler that resumes past the call finds the flag set |
| a call off the spine (a condition, `&&`, a ternary), or any call in a `let` initialiser or a `return` value | the argument `a` becomes `{ flag = true; a }` (`bindings::flag_in_place`): the flag is set exactly when the call is reached |
| scope exit, `return`, `break`, `continue`, every unwind edge | the one door that emits a release (`Walker::push_entry`) wraps it as `if (!flag) { release }` |
| a store `a = V` of storage this body owns | the old value is copied into a temp, the store runs, the copy is released behind the flag, and the flag is cleared: the name then holds a value of its own. When another name still reaches the old value the store splits it instead, or the stored name parts from it (below) |
| a store of any other value | the old value is released behind the flag the same way, then the flag is set, so the exit does not release a value another owner frees. A value that reads the name may be the old value itself, and leaves it unreleased (`Leaks { DisplacedValueShared }`) |
| a `drop` of the name (`Walker::free_stmt`) | the flag is set before the release the `drop` emits, and the scope-exit release is not retracted: it reads the flag |

`drop_insertion::bindings::flag_candidates` reads the body before the walk. What qualifies a
binding is that it **solely owns** the storage its initialiser delivers, not how the
initialiser is spelled: a bare `new T(..)` / `new T[n]`, or a call whose callee provably hands
its result over (`CalleeReturns::hands_over`, the proof `let m = make();` is released under).
A call that may return an alias of an argument or of a field delivers storage someone else
owns, so its binding is no candidate. A local qualifies when it is such a `let`, its move is conditional, never leaves except through such a call, and has
every store as a statement of its own or a block's tail. The walk asks the same ownership
question again at the declaration (`Walker::flag_intent`), so a pre-walk answer that was too
generous costs a withholding, never a release.

A move is conditional when it sits in another block than the declaration, or off the spine of
its statement. The spine is what runs whenever the statement runs: an expression statement or
a block's tail, a `let` initialiser, a `return` value, through a store's value, a call's
arguments and both operands of an arithmetic, comparison, bitwise or unary operator
(`CallMoves::spine_moves`). `let r = eat(a);` or `return eat(a);` in the declaring block always moves `a`: no
flag, and the declaration withholds the release, so the caller files none.

A flag belongs to a **value**, the ledger backing it was minted for, not to a name:
`DropFlags` keys it by `BackingId`, and a name reads the flag of the backing it reaches at that
walk position (`Walker::flag_of`). Which names share a flag is the ledger's answer, never a
table beside it.

A `let alias = owner;` names the storage a second time without a second release: its
declaration joins the owner's backing (`ReleaseLedger::alias`), so it reads the owner's flag.
**One flag for the value**, set by the move of any name that reaches it, read by the one
release the ledger files for the backing. The pre-walk groups such names into an `OwnerSet`
only to prove the conditions below; the set carries no identity. It is a candidate only when
every departure of every member is a statement-spine call and every store into a member is one
the walk can order: statements of the owner's own block (a split, below), or the stores of a
member that parts from the value (further below). A chain `let c = b;` is the same set.

A store into a member makes the set a candidate even when every departure is unconditional:
`let b = a; a = new T(); eat(b);` gives the two names two values, and only the flags keep them
apart. A set nothing departs from and no member parts from is left to the reclaim of the
displaced value, which hands it to the name that still reaches it (`reclaim/alias_handoff.rs`),
and so is an array whose slots own storage, whose split would release the buffer and leave them.

A store into one name of a value other names still reach **splits the value**
(`bindings::split_store`). Releasing the old value at the store would free what the others
still read, and leaving its release with the stored name would free the new value on the paths
that moved the old one:

```
let mut a = new T();   let __moved$a = false;
let b = a;
let old = a;           let __moved$a2 = false;   // ahead of the store
a = new T();
if (!__moved$a2) { release(a); }                 // every exit after the store
if (!__moved$a)  { release(old); }               // the old value, under its own flag
```

| Step | What it does |
|---|---|
| snapshot | `old` copies the value ahead of the store and joins its backing; the name that held the release hands it to `old`, registered in the owner's block |
| the stored name | moves to a fresh backing (`ReleaseLedger::rebind`); when the value is storage this body owns it is filed there and given a flag of its own, declared at the store, otherwise nothing releases it |
| the other names | still reach the old backing, so a later move of `b` sets the flag that guards `old` (`ReleaseLedger::names_reaching` is who still shares the value) |
| the exits | one emitted before the store read the old flag over `a`; one emitted after reads the new flag over `a` and the old one over `old` |

The first store must be a statement of the owner's own block, so it runs on every path that
reaches the exits after it. A later statement of that block stores into a name that holds its
value alone, an ordinary flagged store behind the flag the split gave it. A block's tail and a
member stored as the source of a copy keep the set unflagged; a store anywhere else is a member
that parts from the value, or keeps the set unflagged.

A member stored into under a branch or in a loop **parts from the value**
(`Walker::part_from_the_value`). No walk position says which value it holds at a later exit,
so the shared value's release cannot stay with it, nor go to a snapshot taken at the store:

```
let mut a = new T();  let __moved$a = false;
let held = a;                                    // the shared value's release, from here
let __moved$a2 = true;                           // a's own flag: no value of its own yet
let b = a;
if (c) {
    let old = a;
    a = new T();
    if (!__moved$a2) { release(old); }           // what an earlier store gave a
    __moved$a2 = false;
}
if (!__moved$a2) { release(a); }                 // every exit after the store
if (!__moved$a)  { release(held); }              // the shared value, under its flag
```

| Step | What it does |
|---|---|
| the owner's declaration | hands the shared value's release to `held`, a hidden copy that never leaves it, filed in the owner's block (`Walker::settle_parting`) |
| the member's declaration | declares the member's own flag, set: the name holds no value of its own |
| each store into the member | releases the previous value behind the own flag (nothing on the paths that never stored), moves the name to a fresh backing that answers to the own flag, files its release in the member's block, and clears the flag |
| a move of another member | sets the shared value's flag, which guards `held` |

The member parts only when nothing it does depends on which value it holds:

| Condition | Why |
|---|---|
| the member never leaves: no move, no `drop`, no other departure | a move after the branch would set the flag of the value it holds on one path and not the other |
| no exit value that may name storage mentions a member of the set | the exit keeps a name, and on one path the name is the value `held` releases |
| every alias is a `let` of the owner's block written before the first store | a copy made after it, or made again by a loop, could name either value |
| every store delivers storage this body owns, and the set has no join | the own flag states only "a value of its own", which a foreign value or a join is not |
| the type is not an array whose slots own storage | `held` is not the proven owner of the slots |

A member that fails one keeps the set unflagged, and its stores leak.

The flag is declared beside the owner, so every member must be declared in the owner's block or
inside it. A value block hides the other direction: `let words = ["ab", "cd"];` lowers to
`{ let buf = new string[2]; …; buf }`, and the block's tail makes `words` read as a copy of
`buf`, a temp whose block ends before `words` is used. Such a set is refused, the binding owns
the storage the block hands it, and a move at the binding's own depth is not conditional.

A statement `b = a;` between two names of one block joins the same way **from the store on**
(`OwnerSet::joined`, `bindings::flagged_stores`). `b` owns a value of its own until the store
releases it, behind `b`'s own flag; the store then moves `b` onto `a`'s backing
(`ReleaseLedger::repoint`), so from then on `b` owes no release and a move of `b` sets the flag of
`a`'s value, which guards the one release of the shared value.

The store's value is read through one door, `CalleeReturns::local_that_is`: the name itself, or a
call whose result is exactly one argument (`ResultAlias::Input`, as `b = a.me()` when `me` returns
`self`). A result that may name one argument or another is no join. `bindings::result_names`
withholds the argument a moved `b` takes along, and reports it a move a flag can serve when only
such exact stores reach it. It is sound only when:

| Condition | Why |
|---|---|
| both names are `let`s of the declaring block, owning fresh storage, and the store is a statement of that block | the store then runs on every path that reaches the later statements |
| `b` is stored into once and never moved before the store | the displaced value has no other name |
| `a` is never stored into | the value `b` takes stays `a`'s |
| both sets are served | a pair with one side unflagged would release the shared value twice |

A target the declaration withheld (an arena object, for instance) is not an owner, so the pair is not
a candidate and keeps leaking.

The repoint passes no release to a name still on `b`'s old value: at the store `b` holds its flagged
release, which the store withholds, or nothing. A successor there would be a release no scope
registered, so the walk reports it as an internal error (`E0001`) rather than emitting nothing.

A `for` header's `let` is a candidate like any other: the flag declaration the walk mints behind
the binding is hoisted ahead of the loop statement, since the header has no block to hold it.

A `drop` of a local is a departure like a move: it counts toward the conditional reach and sets the
flag. The flag is the value's, so `drop b` after `let b = a;` sets the flag the release of `a`'s
value reads, exactly as `drop a` does. A store after the `drop` is ordered by the flag as a store
after a move is: the displaced value is released behind the flag (nothing runs on the path that
dropped it), and the stored value starts clear, under the same flag for a lone name or under a flag
of its own when the store splits a shared value. The re-armed release (above) answers only a name no
flag serves, so the two never answer for one value. A set a join touches is not served when dropped:
the join hands one name another set's value, whose flag the `drop` would have to follow across the
store. The reclaim of a reassigned local stands aside for a flagged name, whose store only the flag
can order. A `drop` written directly in
a `defer` or a `finally` sets the flag where its body registers (above); any other `drop` inside one
still withholds the name.

A statement that moves the name into a callee and stores a result back into it
(`b = grow(b)`) does not disqualify it when the stored value is storage this body solely owns
(`FreshStorage`: a fresh allocation, or a call whose callee hands its result over): the statement
orders the argument, the call and the store, so the flag is set ahead of the call (the callee owns
the old value, and the store's snapshot release, guarded by the flag, runs nothing), and the store
clears it over the new value. A result that may alias another name's storage keeps the name out.

A name assigned from another outside that shape is not a candidate, and the
declaration withholds it as before. A candidate
whose release cannot be filed under its own name when the declaration is reached is withheld
again.

What still leaks, never frees twice:

- a name that is not a candidate (the list above): the value leaks on the path that did not
  move it;
- a call argument that raises before the callee is entered: the flag is already set, so the
  name's value leaks on that path;
- a store of a value this body does not own into a name no other name shares: the displaced
  value leaks;
- a member stored into under a branch or in a loop that also leaves, that an exit value names,
  that a later copy names, or whose slots own storage: the set keeps no flag;
- the slots of an owning-element array a split hands to its snapshot: the snapshot is not the
  proven sole owner of the slots, so its release frees the buffer and leaves them.

A binding of an `async fn` is planned like any other. The flag is a body local, so the
frame rewrite (`async_lowering`) gives it a field beside the binding: it survives a suspension, and
every guard that reads it, in the statement stream or on an unwind edge, addresses that field.

A flag every set of which is written right before the statement the value leaves at (a move into a
callee, a `drop`) is stamped `LocalRole::DepartureFlag`; any other set (a name given a value it does
not own, a `finally` drop settled ahead of the `try`) stamps it `LocalRole::DropFlag`. The coroutine
teardown clears a departure flag's slots where it is set, so the release it guards stays on the
descriptor; the rules are in [`../../concurrency/async-world.md`](../../concurrency/async-world.md).

## See also

- [`destructors.md`](destructors.md): index.
- [`synthesised-destructors.md`](synthesised-destructors.md): the destructor body
  and the field release shapes, which an explicit `drop` reuses.
- [`exit-chain.md`](exit-chain.md): the scope-exit release a local `drop` replaces.
- [`../../language/expressions-and-control-flow.md`](../../language/expressions-and-control-flow.md#drop-x-releases-a-value-by-hand): the user-facing rules.

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| `names_a_stable_slot` admits a bare array, a literal index, or a bare local index | Also admits a parameter as the array and a parameter as the index (`HirExprKind::Param`) | wrong | `crates/0-base/axle_hir/src/expr/projection_root.rs`, `HirIndexExpr::names_a_stable_slot` |
