# Exactly-once release — making a double free unrepresentable

**What.** A ledger that records, for each storage a function body holds, at most
one release and the reason that release is owed.

**Why.** A double free happens when two producers each decide that one storage
owes a release.

**How to read it.** The ledger answers rather than obeys: a producer that files a
release and drops the answer may still emit it. Start with provenance, then the
five operations; the later sections are separate structures beside the ledger.

`axle_sema_ownership` is generic over the name, the release plan and the
withholding reason: it names no HIR node. The verdicts it answers with
(`Retention`, `ResultAlias`, `UnwindOwner`, `LeakReason`, `DepartureKind`) are
`axle_hir_core`'s, because they ride on `HirFunction`.

## In the code

| Question | File (under `crates/2-sema/`) | Entry point |
|---|---|---|
| Who may release this value | `axle_sema_facts/src/ownership/provenance.rs` | `Premises::provenance_of` |
| Filing and querying releases | `axle_sema_ownership/src/ledger/` | `ReleaseLedger` |
| Where a release runs | `axle_sema_ownership/src/exits/` | `ExitFrames` |
| One verdict per site | `axle_sema_ownership/src/decide/` | `decide`, `DecisionTable` |
| The consumer | `axle_sema_passes/src/hir_passes/memory/drop_insertion/driver.rs` | `FunctionRewriter::rewrite` |

In this program `b` is a second name of `a`'s storage, so one release covers
both:

```axle
fn main() : void {
    let a : i32[] = i32[4](0);
    let b = a;
}
```

| Module | Owns |
|---|---|
| `backing` | **identity** — which names reach the same storage (`Backings`, a union–find over `BackingId`, with the names of each backing in the order they joined it, a union's absorbed names after the survivor's) |
| `provenance` | **whose it is** — where a value came from (`StorageProvenance`), and what a literal over several parts or a choice between several values is worth ([below](#whose-a-value-is)) |
| `ledger` | **origin and arity** — how this body came to hold each storage (`Origin`), and that one storage carries at most one release (`ReleaseLedger`), filed with the plan its allocation determined |
| `sharing` | **multiplicity** — which families of objects may be held by several owning places and so must be counted (`SharingLedger`, `Arity`), one level above a single backing |
| `count` | **giving back** — whether a name of a counted object gives one count back when its scope ends (`CountFacts`, `CountTable`), and the facts that contradict each other ([below](#giving-a-count-back)) |
| `reach` | **pointing into** — which names a value read through a name may reach (`Reach`), and the closure of a set of names under it |
| `exits` | **where** — the frames a walk is inside, the loops and handlers it is under, and the entries each way out of them runs (`ExitFrames`, `FrameSerial`, `Raise`, `ExitFault`) |
| `final_release` | **after everything** — what each storage a finished body makes has become at each of its points (`FinalReleases`, `Standing`), and so whether a release is a second one (`ReleaseCheck`) or a storage is never released (`EndCheck`) |
| `handover` | **from whom** — whether every caller hands a parameter a value it owned alone ([below](#the-caller-handover)) |
| `decide` | **who owes** — one verdict per allocation site, field and function result, from property facts ([below](#the-decision-layer-decide)) |

The ledger answers *whether* a storage is released and *with what plan*; it
holds no order. Where a release runs is the exit frames' answer, kept apart
because it is a different structure: a stack that follows the nesting of
blocks, not a partition of names.

## The failure it removes

Cleanup insertion is many producers deciding independently that some storage
owes a release: a scope exit, a class's field teardown, a reassignment reclaim,
a user's `drop x;`, a move into a callee. A double free is two of them
deciding it about the **same** storage.

The defence that does not scale is a skip set per producer pair — "an explicitly
freed local must not also get a scope-exit drop", "a moved-out local must not
also get a `DropOwnedObject`". Each pair is a separate rule, written in prose
beside each producer, and a new producer is one consultation short of correct.
Nothing goes red; the program double-frees.

The shape that the ledger replaces is one registry per producer pair. In
`drop_insertion` that would mean six registries, three withholding sets and a
hand-written door erasing a local from all six at once.

Two shapes of such a design are held by samples: two locals reading one
container field before it is reassigned
(`tests/samples/compile_pass/memory/field_aliases_free_the_abandoned_buffer_once.axle`),
and a reassignment between two owned-object locals
(`tests/samples/compile_pass/memory/owned_object_realias_frees_once.axle`).

A third follows from the same identity: a user's `free` of a container field
would double-free, because the container's destructor releases that field too.

The compile-time half of the answer is here — the ledger says which *place* the
storage is reached through, whether the free named it (`drop bx.data`) or
reached it through a local (`let a = bx.data; drop a;`).

The other half cannot be: a destructor is written once per class and the fact is
per-instance, so the free clears the place and the teardown finds null
(`tests/samples/compile_pass/memory/free_of_a_container_field_clears_it.axle`).

Both halves are the same rule — the release is synchronised with the storage —
one at compile time and one in the slot that holds it.

## Whose a value is

Every claim starts from one question about an expression: *is what it evaluates to
mine alone?* `StorageProvenance` is the answer, and a refusal is one of its values,
with its reason.

| Provenance | The value |
|---|---|
| `Made(shape)` | storage this expression allocates, or a value built only from such storage |
| `HandedOver` | storage made before, whose only holder gives it up here |
| `Counted` | one reference among several, given back by a decrement |
| `FrameResident` | an object the frame reclaims |
| `Static` | text of the program image |
| `Nothing` | nothing to release: a scalar, `null`, a branch that leaves |
| `Unproven(reason)` | somebody else may release it |

Two rules combine them, and both are total:

```
 a literal over parts    every part given up  ─► the whole is owned
                         one part kept        ─► Unproven(BorrowedPart)

 a choice of values      every branch owned   ─► the choice is owned
                         owned and borrowed   ─► Unproven(SomeBranchesBorrow)
                         else not one release ─► Unproven(MixedReleases)
```

An array and a text lose their one release plan as soon as they are one of several:

| Choice | Provenance | Released by |
|---|---|---|
| two arrays | `Made(ChosenArray)` | the slot that receives it, which reads the header of what it holds; no name, since each branch has its own tier |
| two texts, or a text and a literal | `Made(ChosenText)` | the analysis of `string` fields alone: one branch may be text of the image |

A reader does not match on the variants; it asks the view its position needs:

| View | Asked by |
|---|---|
| `made_here` | a reader that adds the premises of its own position |
| `owes_a_release` | a binding, a caller, a task |
| `moves_in` | a slot about to become the only holder: a chosen array counts, a chosen text does not, `null` leaves it empty |
| `becomes_a_part` | a literal's field, where text of the image is as good as owned |

**One walk reads the HIR.** `axle_sema_facts::ownership::provenance` holds the only
`match` that gives an expression its provenance, over `HirExpr::storage_origin()`.
What a reader knows of the body around the expression comes in through the `Premises`
trait, and each premise only turns a refusal into a claim:

| Premises | Adds |
|---|---|
| `NoPremises` | nothing: the expression alone |
| `CalleeReturns` | what each call hands back, which types own nothing |
| `SoleUseTemps` | the `string` temps read once, and the types that hold nothing |
| `LiteralSources` | what calls hand back and the temps a literal takes over |
| `ReturnSources` | those, and the buffers a returned literal carries out |
| `MoveInPremises` | the clean temps and the `own` parameters a store takes over |
| `FateTables` | what calls hand back, for the escape handover |

```text
 provenance_of(value)
  │
  ├─ casts ──────────────► peeled: the same storage under another type
  ├─ new, [..], a + b ───► Made
  ├─ struct, enum ───────► every part walked ──────► of_parts
  ├─ a tuple ────────────► Unproven(BorrowedPart)
  ├─ await, a launch ────► Unproven(ResultOfLaunch)
  ├─ shared, weak, env ──► Counted
  ├─ a frame object ─────► FrameResident
  ├─ ?:  ??  match ──────► every branch walked ────► of_choices
  ├─ { ..; tail } ───────► what the tail was made from
  │      { let r = next(t); drop t; r }   ──► next(t)
  │      a tail read elsewhere in the block ──► the name itself
  ├─ f(x) ───────────────► Premises::call_hands_over
  ├─ a local, a param ───► Premises::of_local, of_param
  └─ x.f, x[i], a global ► Unproven: it existed before
```

A name is not given up to every position alike. A store takes a clean temp over; a
struct literal's field does not, since the temp is still released under its own name.
`Premises::of_field` is where a reader says so.

## The first link: a release is filed against an acquisition

Identity says which names reach one storage; arity says it is released once.
Neither says the storage is *this body's to release*. The gap is real: a method
that hands back a field of its receiver —
`fn pixels(self) : i32[] { return self.px; }` — yields a value nothing in the
caller names.

It is not an alias (no local, parameter or projection reaches it), so it gets a
backing of its own, and a ledger that grants the first claim on any unclaimed
backing grants that one. The caller freed the object's own buffer, once per
call, and the object's destructor freed it again.

Not a missing alias rule — a release with no acquisition behind it.

So a backing carries an **`Origin`** — how this body came to hold the storage:

| Origin | Meaning |
|---|---|
| `Acquired` | obtained here: an allocation made in this body, a call proven to hand back a fresh value, an `own` parameter transferred in. The one origin a release may be granted against |
| `Held` | reached through a container that owns it — a field, an element. The container's teardown releases it; a name here claims it only to say so (a plan that emits nothing), which is what lets a later alias be told it is second |

A producer states the origin when it declares the name (`originate`). A claim
on a backing nobody vouched for is `Unproven`, and files nothing. That is the
gate every producer passes through: a producer that forgets to ask where the
storage came from gets the refusal, not the double free. Which way it errs:
towards leaking. A value whose provenance nobody can state is left alone, and
`unproven()` lists it so the fact can be supplied.

Every producer states the origin from a **declaration's initialiser**, so a
binding declared without one (`let a : T[];`) has nothing to state, and the
allocation stored into it a line later is released by nobody.

`drop_insertion` does not teach each producer a second spelling; it first moves
such a declaration down to its first store
(`first_store::fold_into_declarations`), when that store is the first statement
of the same list to mention the binding and does not read it.

The move is unobservable — the slot held no value before that store — and from
there the binding is an ordinary `let a = v`. A first mention that is anything
else (a store inside a branch, a read, an address) leaves the declaration as
written, and its value stays unproven.

The ledger keeps two maps that meet at the backing. Names are unioned onto
backings; a backing carries at most one filing, an origin and a plan:

```
names                 backings (union–find)          per backing
a ──┐
b ──┴──────────────── #0  ── origin: Acquired   ── filed by `a`, plan P
c ─────────────────── #1  ── origin: none       ── nothing filed: Unproven
d ──┐
e ──┴──────────────── #2  ── origin: Held       ── filed by `d`, plan Container
```

## The five operations

```
originate(name, origin)  how this body came to hold the storage `name` reaches
alias(name, of)          name reaches `of`'s storage from here on; `of` survives
claim(name, plan)        file the one release this backing gets
withhold(name, reason)   this storage is released outside the ledger
repoint(name, of)        name — and only name — reaches `of`'s storage from here on
```

Beside these, `declare` (a name of its own, no origin yet), `withdraw` (retract a
filing, leaving the backing claimable) and `rebind` (this name reaches
*fresh* storage, leaving the old backing intact, with no origin until the store
says what it placed). The old filing stays with the old backing; a caller that
wants a surviving alias to release it `withdraw`s it before the `rebind` and
claims it under the alias.

`close` is the sixth, and it is the only one that consumes the ledger. The
ceiling needs no closing step — `claim` refusing a second filing is a property
of every operation, in any order — while the floor is a property of the *walk*:
a walk that ends without asking reads exactly like a walk that found nothing.

`close` hands back the two readings of the floor, each backing named by the
first name interned for it, and `Closed` is `#[must_use]` on a workspace that
denies `unused_must_use`, so a caller that closes and drops the answer does not
compile.

`claim` returns four answers, and they are four because they mean different
things:

| Answer | Meaning |
|---|---|
| `Granted` | this name is the releaser — exactly one name per backing gets it |
| `Held` | the backing already has a releaser. **Not an error**: it is the answer an alias should get, and the point is that the caller need not have known it was an alias |
| `Withheld` | released outside the ledger — and a later `claim` keeps getting this answer, whichever order the two facts were discovered in. Answers before the gate: a withholding is a decision about the storage, and a decision outranks a missing fact |
| `Unproven` | nobody said how this body obtained the storage. Nothing is filed. The one answer that names a *missing fact* rather than a decision |

```
   declare(name) / originate(name, origin)
              │
              ▼
        backing exists, unfiled
              │
   ┌──────────┼──────────────────┐
   │          │                  │
 claim(plan) withhold(reason)   (walk ends with nothing filed)
   │          │                  │
   ▼          ▼                  ▼
 Granted   Withheld        ReleaseLedger::unaccounted()
 (by=name) (sticky — a               │
   │        later claim()   ┌────────┴────────┐
   │        on this backing │                 │
   │        also answers    origin=Acquired   origin=Unproven
   │        Withheld)       unaccounted_acquired()   unproven()
   │                        (leak by omission —       (nobody vouched for
   │                         the set a consumer         the storage — the
   │                         should find empty)         safe direction)
   ▼
 a SECOND claim() on the
 same backing ──▶ Claim::Held
   (not an error — this is
    the answer an alias gets)
```

## Three asymmetries that are load-bearing

**`alias(name, of)` is the declaration; `repoint(name, of)` is the
reassignment.** `let b = a` gives `a`'s storage a second name, and every name
already collapsed onto `a` should come along — a union. `a = c` makes `a`, and
only `a`, reach `c`'s storage; `b`, which read `a` earlier, still names the
buffer `a` held.

A union there carried `b` onto `c`'s backing: every later question about the old
buffer was answered with the new one's facts, its filing was superseded, and
nobody released it. `repoint` moves one name.

The release does not travel with it: when the moved name held its old backing's
release, that backing still exists under its other names and still owes exactly
one, so the release passes to the first name still reaching it — reported as
`Repointed::successor`, because the consumer must emit it where *that* name
lives.

When no name is left, the filing is withdrawn and the backing is reported
`abandoned`: a release nothing names is a release nothing emits.

**`alias(name, of)` — `of` survives.** The direction is the caller's alias
direction. `a = c` makes `a` reach `c`'s storage, so `c` is the canonical owner
and the release filed against `a` is the one that must go.

A symmetric merge would leave which release survives to the union–find's
internal ranking, which is no answer at all. What was dropped is *reported*
(`Displaced::superseded`), because that is the moment a double free would have
been created and a caller keeping a side table needs to know which name stopped
being a releaser.

**A withholding carries a reason.** "Released elsewhere" is not one fact.

A discipline that is exactly-*balanced* rather than exactly-*once* — a
refcounted binding, whose aliases are balanced one-for-one by an inc at each
alias site — keeps its release through a *move*, because the callee borrows, and
drops it only through a genuine *consumption*.

Asking `withheld_reason` is how that producer stays on the ledger instead of
keeping a set of its own beside it.

## Invariant

**The plan is a property of the storage, not of the releaser.** A claim records
the release *shape* — the tier, the header offset, the field layout — and that
answer is as true of a backing somebody else releases as of one this filing
wins.

So it is kept on the backing rather than inside the filing, and it survives a
`withhold` and a `withdraw`: a buffer the author frees by hand is withheld
before the walk begins, and that `drop a` is the only release it will get, so it
must still aim at the `[capacity|length]` base and use the tier's own
deallocator.

Dropping the plan with the filing is what forced the consumer to keep a second
table beside the ledger — two tables written at one site, which is the drift
this structure exists to remove.

**A verdict nobody reads is the mechanism switched off.** `Claim`, `Displaced`
and `Repointed` are `#[must_use]`. The ledger *answers* rather than silently
obeying, so a producer that files a release and drops the answer would emit it
whatever the ledger decided.

Dropping a `Displaced` leaves a revoked releaser on the emission stack, and that
frees a buffer twice when a hand-written `drop` has already returned it to the
allocator. The attribute turns that class of fault into a compile error.

A backing is **never both filed and withheld**, and **never filed without an
origin**: `withhold` drops any filing, `claim` refuses on a withheld backing and
on one nobody vouched for, and `alias` propagates both the withholding and the
origin to the merged backing (the canonical owner's own answer standing when it
has one).

So the operations cannot produce a state in which two answers to "who releases
this" are both live, or one answer stands on storage nobody obtained.

The guarantees are exercised over **every ordering** of six-operation sequences
(720 permutations each), because the failure this structure exists to prevent is a
pair of producers meeting in an order nobody drew:

- `prop_one_backing_never_carries_two_releases_under_any_operation_order` — a
  colliding pair, a withheld backing and an untouched one; asserts some ordering
  actually displaced a filing, so a green result cannot mean "collapsed nothing".
- `prop_a_reassignment_never_leaves_a_backing_with_two_releases` — a
  declaration, a prior alias, a reassignment and a hand free; every filed
  release is held by a name that still reaches its backing, and some ordering
  handed a release on.
- `prop_a_reassignment_against_a_by_hand_release_never_files_twice` — the
  same, against a release the author wrote by hand.
- `prop_a_filed_release_always_has_an_origin_behind_it` — the origin arrives at
  any point or never; no filing ever stands without one, and some ordering met
  the gate.

## The ceiling, and the floor

The filing operations bound a backing at **at most one** release. That is the
ceiling, and it is the direction that corrupts: two producers filing against one
allocation is a double free. It says nothing about the other direction — a
backing that gets **no** release — and no per-producer check can, because the
failure there is that no producer ran.

`ResourceState` (`resource.rs`) names the three answers instead of
leaving the third as the absence of two lookups, and every arm carries the
origin:

| State | Meaning |
|---|---|
| `Claimed { by, plan, origin }` | a release is filed; `by` owes it |
| `Withheld { reason, plan, origin }` | released outside the ledger, for a stated reason |
| `Unaccounted { plan, origin }` | **nobody decided** |

`ReleaseLedger::unaccounted()` enumerates the third. A deliberate leak is not in
it — a producer that means to leave storage alone `withhold`s it, which is a
decision and is recorded as one.

What remains is storage nobody decided about, and it reads two ways, told apart
by the origin: `unaccounted_acquired()` is storage this body obtained and nobody
released — a leak by omission, the set a consumer should find empty;
`unproven()` is storage nobody vouched for, where every claim was refused — the
safe direction, and the list of facts a producer could still supply.

`drop_insertion` reads the same two sets off the closed floor, as
`Closed::acquired()` and `Closed::unproven()`.

**What the acquired set holds.** A shape whose release happens *elsewhere* is
not in it as long as its producer says so: storage a `rebind` abandons, the
value a call hands back, an `own` parameter a body returns each file their decision, a claim or a
`withhold`. What remains is storage a producer forgot to decide about.

**Who asks.** `ReleaseLedger::close` turns the floor's two readings into a
`Closed`, each backing named, and `drop_insertion` closes each body it walks
in `FunctionRewriter::rewrite` (`drop_insertion/driver.rs`), once per body that is not a
carried generic body. The two readings are treated
apart (`drop_insertion::ledger::release_audit`):

- a non-empty `Closed::acquired()` is **refused** with an internal error naming the
  function. A release nobody filed is a leak no exit code shows, so the
  compiler says so instead of emitting it;
- a non-empty `unproven()` is a trace behind `AXLE_OWNERSHIP_AUDIT`. It is the
  safe direction: every claim on that storage was refused, so nothing was
  forgotten.

`rebind` puts the shape a store to a place creates into that set: after
`self.f = new T[n]` the old allocation is abandoned under no name, and unless
a surviving alias claims it, it is unaccounted. That is the reading a
constructor's second store into one field needs.

The `drop_insertion` walk calls neither of the next two doors: they are the
engine's answer for a producer that files as it goes.

`ReleaseLedger::resource(name)` returns a `Resource` handle whose `claim`,
`withhold`, `alias_of`, `originate`, `repoint_to` and `rebind` are the same operations addressed **to the
storage** rather than about its name — one resource at a time, which is the
shape a transition wants.

`withhold_unaccounted(reason)` is the closing move of a walk that files as it
goes: whatever is still open at the end goes to `reason` in one call, and an
existing filing is never revoked. Only the engine can offer it — `withhold`
closes a backing by *name*, and the ledger hands out no names, so a consumer
doing this itself keeps a parallel set of everything it touched, which is the
second table this structure exists to remove.

## Stores that permute, and loop turns

Two ledger doors answer what one store at a time cannot.

| Door | Answers | Consumer |
|---|---|---|
| `settle_leading_exchange(stores)` | whether a run of stores (`let t = a; a = b; b = t;`) only permutes the storage its owners hold; if so each owner is re-filed on its new backing, else nothing changes | `drop_insertion::reclaim::exchange` |
| `owners_mixed_by_turns(runs)` | which owners a later turn of a loop may leave on another's storage, where a release through them is right on the first turn only | `drop_insertion::reclaim::turns` |

```text
              a ──► A      b ──► B
 turn 1       return: release(a), release(b)     A and B, once each
              a = b
              a ──► B      b ──► B
 turn 2       return: release(a), release(b)     B twice, A never
```

An exchange is the exception: each owner keeps one storage whatever the number
of turns. Both doors err towards one owner too many, so the consumer moves or
gives up a release and never runs it twice.

## Multiplicity: what the ceiling cannot see

The ceiling bounds the releases of one **backing**. A slot of an array field
holds a pointer that is a run-time value, no name reaches it, and a store
`self.b[i] = self.a[j]` gives one object a second holder the ledger was never
asked about: both owners' teardowns release it.

`ownership::sharing` answers that question per **family**, the set of kinds
whose instances share one representation (a class and its descendants, the
declarers of one dynamic slot type), because one header has to serve every
instance a slot can hold. Two sema producers file into this ledger, each with
its own notion of a family:

| Producer | Family | A second holder is | What the verdict gates |
|---|---|---|---|
| `hir_analyses::memory::object_sharing` ([`layout-and-dispatch.md`](analyses/lowering-stamps/layout-and-dispatch.md)) | a class and its descendants | a store read out of another owning place | whether the family's objects carry a count |
| `drop_insertion::fields::whole_values` ([`aggregates.md`](../memory/ownership/aggregates.md#what-a-field-store-releases)) | one struct type | a struct value named a second time: neither built where it stands, handed over by a call, lent, nor moved | whether a store into one of the struct's fields may release what it displaces |

The second has no count to add — a struct value has no header — so `Counted` there means only *not provably one
holder*, and the field store declines.

| Operation | Meaning |
|---|---|
| `store(into, family, source, witness)` | a value entered the owning place `into`. `Source::Fresh` / `Moved` have one holder and change nothing; `Source::Place(p)` is read out of another owning place and makes the family need counting, unless `p` is `into` itself |
| `require_count` / `forbid` | a reason to count outside a store; a reason the family's representation cannot carry a count |
| `unite(a, b)` | one representation: counted together |
| `close` | consumes the ledger; `Sharing::arity` answers `Sole`, `Counted` or `Unrepresentable` (needs a count and is forbidden one). |

The verdict is **monotone** (`Sole → Counted`, never back), **independent of
the order facts were filed in**, and **deterministic** (families in declaration
order, witnesses sorted). It leans towards counting: a producer that cannot
prove a store unique files it as `Source::Place`, and being wrong costs a count,
never a double release. What counts as *fresh* or *moved* is the producer's
policy; the engine holds the lattice only.

## Giving a count back

The ledger releases a storage once, however many names reach it. A count is the
other discipline: **each name that took one gives one back**. So a `Shared<T>`
name files no claim; it states three facts, and the engine answers.

```text
 how the name got its count ─┐
 was its pair dropped? ──────┼─► CountFacts::settle ─► gives one back, at every exit
 did a transition take it? ──┘                     ├─► owes nothing
                                                   └─► refused: the facts contradict each other
```

| The count | The pair | A transition took it | Answer |
|---|---|---|---|
| came with the value, or was raised for the name | standing | no | gives one back |
| came with the value, or was raised for the name | standing | yes | owes nothing |
| was never raised (reading twice would call twice) | standing | no | owes nothing |
| was raised, or never was | dropped | no | owes nothing |
| came with the value | dropped | no | refused: nobody would give it back |
| was never raised, or its pair was dropped | either | yes | refused: the count is somebody else's |

`drop_insertion` asks it in one file, `walk/strong_count.rs`, for a `let` and for a
pattern binder. `CountTable` keeps one answer per name:

- a body copied on several exits settles its names once per copy, and another answer
  the second time is refused;
- `close` holds the table against every strong name the body declares. A name nobody
  settled and a refused one are both internal errors, at the declaration, or on the
  function when an arm binds the name.

The raise itself is written by `refcount_balance`, from the same classification
(`RcInitSource::count_origin`). The table trusts that classification: it does not check
that the statement was written.

Guard: `crates/2-sema/axle_sema_ownership/src/count_tests.rs` replays every
combination of facts against a counter, so an accepted answer leaves the object
with the count it had, and a refusal is one no answer would balance.

## Pointing into: the reach relation

`Backings` says two names are one storage. `Reach<K>` holds the weaker fact: a
name whose value may point **into** storage another name owns. Such a name owes
no release, which is what hides it — an exit handing it out reads a name with
nothing to release, while the owner it points into is released on the way out.

- `record(name, sources)` adds edges, drops a name's edge onto itself, and keeps
  no entry for a name with no source, so a consumer may ask it of every
  declaration.
- `rebind(name, sources)` replaces a name's edges once the name is bound again. What
  it reached goes first to every name read from it, which still holds that value:

  ```text
  u = t;  w = u;      w ──► u ──► t
  u = v;              w ──► u ──► v
                      └───────────► t
  ```

- `withdraw(name, unreachable)` removes the sources no value computed from the
  name can reach.
- `close(seed)` adds everything reachable from the seed. Each name is expanded
  once, so a cyclic relation drains.

`drop_insertion` keeps two of them per function: what a `let` or a pattern
binder points into (`bindings::borrow_alias`), and what a net-zero `Shared<T>`
alias reads through (`bindings::net_zero_alias`). Every exit closes its set of
kept bindings through the first by one door (`Walker::kept_at_exit`,
`Walker::read_at_exit`).

The second only widens what an expression reads (`Walker::reads_through`): a
binding whose release is due at an exit but which the expression names through a
net-zero alias is still read by it.

## Where a release runs: the exit frames

A body has several ways out, and each releases a different slice of the blocks
it is inside. A consumer that slices its own stack per exit gets one slice
wrong without any signal: the entries it missed are simply not released, and a
leak changes no exit code. `ExitFrames<E, H>` holds the stack and takes the
slicing away from the consumer.

```text
  the walk says                         the stack answers
  ─────────────                         ─────────────────
  open() / close()            a block   close()        → what the block owed
  register(e) / register_in   an entry  leaving_body() → every frame        (return)
  enter_loop() / leave_loop() a loop    leaving_loop() → the loop body's    (break, continue)
  enter_handler(h) / leave    a `try`   raising(pred)  → released + withheld (a raise)
```

- **`E`** is one thing a block owes. **`H`** is what a handler receives; only the
  predicate handed to `raising` reads it, so the engine never learns what an
  exception class is.
- **Order.** Every answer lists entries innermost frame first and last
  registration first — the order they run.
- **`leaving_body` and `leaving_loop`** answer in `Step`s: `Run(entry)`, and
  `LeaveHandler(h)` at each handler the exit crosses, placed after what its body owed.
  What follows such a step runs out of the handler, which is where the consumer puts
  its `finally`.
- **`raising`** finds the innermost handler the predicate accepts. `released` is
  every frame from that handler's floor. `withheld` is the rest, cut at the
  handler floors: one level per enclosing handler, innermost first, each the
  frames opened before that handler and after the one around it.

  A level is owed when the exception leaves that handler unhandled — its clauses
  may read those frames, and nothing further out can — and the last level when
  the exception leaves the body. Together the lists name every entry of every
  open frame exactly once.

  A site no handler receives withholds nothing, since `released` is then every
  frame.
- **`retract(gone)`** removes every entry the predicate accepts from every open
  frame and answers how many it removed. The walk takes it (`drop_scope_entry`)
  where the ledger reports that a local stopped holding its backing's release, so
  the frames and the ledger cannot disagree on what will be emitted.
- **`FrameSerial`** names a block independently of depth: a sibling reopens at
  the same depth, so an entry decided away from its block
  (`register_in`) is filed against a serial, and refused when that block has
  closed.
- **Refusals.**

  `ExitFault` names what the stack could not do — no frame open, a serial that
  names no open frame, a region left without having been entered, a frame closed
  under a region still open, a loop left while a handler entered inside it is
  open or the reverse (`RegionsCrossed`: loops and handlers nest in one order),
  every serial already handed out (`SerialsExhausted`) — and the stack is left
  unchanged.

  A region's floor therefore never exceeds the depth, which is why no exit can
  be asked about a slice that does not exist.

## Reading the finished body

The ledger bounds what one walk *files*. The body is rewritten after that walk
closed it: a callee is inlined with its releases, a release is upgraded, a
machine is cut. `FinalReleases` reads the result, with no knowledge of what
anybody decided.

It is told what the body does, one point at a time:

| Told | Means |
|---|---|
| `make(name, site)` | the name holds what this place of the body makes |
| `copy(name, of)`, `clear(name)` | the name holds what the other one does, or nothing followed |
| `release(name)` | what it holds is released |
| `hand_over(name)` | what it holds is somebody else's from here on |

A storage's `Standing` is the **set** of what may have become of it, over every
path that reaches the point: unmade, owed, released, handed over. Two paths join
by keeping both sides, and a question is answered only when the whole set agrees.

| Asked | Certain | Otherwise |
|---|---|---|
| a release | `First`, or `Second` when every path has released it already | `Unproven` |
| the end of the body | `Settled`, or `Leaked` when a path made it and none settled it | `Unproven` |

A name that may hold several storages, or one that a path emptied, settles none
of them for certain. The engine never accuses a program it cannot follow.

### The walk that feeds it

`hir_checks::ownership::final_exit` runs between the last transform and the
analyses, on every build that emits code. It reads the finished HIR and rewrites
nothing.

```text
 body ─► flow graph ─► effects of each node ─► solve ─┬─► a second release: refused, E0001
         (descent)     (final_exit::effects)          └─► a leak: a journal line
                                              (final_exit::solve)
```

A second release would corrupt the memory of the program, so the build stops on it as
on any broken invariant of the compiler. A leak leaves the program right, and is filed
on `Subject::FinalRelease` with everything else the walk reads.

Each value is read with the use the code around it makes of it: given a name,
looked at, or given away. A construct with no rule gives away what it reads,
which is the silent direction.

| Not followed | What it answers |
|---|---|
| a `try`, a `defer`, a jump or a loop inside an expression | the body is filed `BodyNotFollowed` |
| a machine, a body carried from another build | not read |
| a name released under a drop flag | given away: only the flag knows which path released it |
| a counted handle, a `string`, a value with no header | no storage is made for it |
| what a raise leaves owed | not judged: it is in the replay list of the raise |

The corpus test `axle_sema/tests/final_release_agreement.rs` holds that no
finished body of a `compile_pass` sample releases a value twice, that the walk
still follows the corpus, and prints the leaks.

## What rides it

`axle_sema_passes::hir_passes::drop_insertion` — see
[`../../sema/transforms/overview.md`](transforms/overview.md) for the
six single-owner shapes it files and the one (`HeapShared<T>`) it deliberately
does not.

The same walk files the value a **field store** displaces
(`drop_insertion::fields::field_store`) — one resource per store, since a field
is a place that outlives every value it holds.

A field is modelled the way the place behaves: a **sequence of generations**,
where a store ends the one it displaces and `rebind`s to the one it places, and
the generation a place ends on is the container's teardown's.

The generation a store ends gets exactly one of three filings on the function's
one registry: a claim by a local still reading it, a `BeforeFieldStore` claim
when the release of a snapshot is spliced after the store, or a `withhold`
carrying the `Decline` that says why it is left alone.

Because the reader's release and the reclaim are claims on one backing in one
registry, the ceiling runs between them: both cannot be granted.

## Writing the release

Deciding ends with a **name**, never with a statement. A pass that concludes a value is
owed a release names a `Release`, and `Release::statement_over`
([`release.rs`](/crates/0-base/axle_hir/src/build/release.rs)) is the one place that spells
the HIR statement.

```text
 the engine: is it owed, where, by whom?      the writer: with which statement?

 exit of a scope    emit_dec       ─┐
 destructor         field_cleanup  ─┤                        ┌─► StringFree, FreeArray, …
 `drop x`           explicit_free  ─┼─► Release ─► statement ┼─► DropOwnedObject, StackDtor, …
 displaced value    snapshot       ─┤     ▲                  └─► RefcountDec, WeakDec
 task handle        handles        ─┘     │
                                     HeldValue: the read, may it be null,
                                     can this count be the last one
```

| `Release` | What is released | Statement |
|---|---|---|
| `Owned(ReleaseShape)` | what a field, a payload or a name owns | by shape: `StringFree`, `FreeArray`, `DropOwnedObject`, `DropEnumPayload`, `StackDtor` over the value's address, one release per slot of a `T[N]`, or a count given back |
| `Slot(cleanup)` | what one slot of an array holds | `ReclaimSlot` |
| `TraitObject(trait)` | a value whose class is read at run time | `DropTraitObject` |
| `ObjectInPlace(class)` | an object whose block goes back with somebody else | `StackDtor` |
| `Buffer { .. }` | an array buffer whose allocation said how it is freed | `DropArray` |
| `Environment { .. }` | the environment of a closure | `DropClosureEnv` |
| `Task`, `StdlibHandle { .. }` | a handle | `CancelFutureHandle`, `CloseStdlibHandle` |
| `Pointer` | a block no type describes | `Free` |

Three rules hold there, once, for every caller:

- **Null.** A value nobody proved (`HeldValue::unproven`) is tested first: a field and a slot
  start zeroed, whatever their type says.
- **No name, no guess.** The payload of an enum and an environment are read through a name.
  Handed anything else, the writer evaluates the value and leaves it: a leak, never a second
  release.
- **`Free` is what the program wrote.** An object without a class is still a
  `DropOwnedObject`, so a pass that reads a `Free` may take it for a `drop`.

The rule `release-written-outside-door` of `axle_internal_lint` refuses a release statement
built anywhere else. Its two other doors are what the program writes itself: `drop x` and
the count intrinsic of an `unsafe` block, before any pass has shaped them.

## The caller handover

`ownership::handover` answers what no body can: whether **every** caller hands a
parameter a value it owned alone. The consumer records, per slot, what each call
site hands it (`Handed::Unique`, `Handed::Forwarded(slot)`, `Handed::Unproven`) and
marks the slots a site it cannot see may reach; `CallerHandovers::solve` returns
`UniqueHandovers`, total over every slot.

| A slot is refused when | `HandoverRefusal` |
|---|---|
| no call site was recorded, and the consumer does not list them all (`list_every_site`) | `NoCallSite` |
| a site outside the walk may reach it | `OpaqueEntry` |
| one site handed an unproven value | `SiteUnproven` |
| a site forwards a slot that is itself refused | `ForwardedUnproven` |

The solve is a **least** fixpoint: a relay is proven only from a proven entry, so a
recursion that only ever forwards stays refused. A refusal costs the callee a leak;
a wrong proof would release storage a caller still reaches.

Ridden by `drop_insertion::elements::unique_array_params`, which stamps
`HirParameter::caller_elements` for an `own` array of objects (see
[`../../sema/transforms/drop-insertion/elements.md`](transforms/drop-insertion/elements.md)).

## The decision layer: `decide`

Above the ledger sits the one place that turns facts into a verdict. A caller
states **properties** of a site — how far the allocation escapes, whether its
constructor can raise and what it does with the receiver, every way the value
departs the frame — and `decide` answers one owner for the normal path and, when
the constructor may raise, one for the raising path.

The properties arrive as a `SiteFacts`, and `DecisionTable` files one verdict
per site: a second filing is `Filed::Held`, and `close` returns a `Closed`.
`ResultAlias` and the solved `ResultAliasTable` answer, over a call graph, which
input a function's result may name.

`DepartureKind::HandedOn` is a departure proved without naming the holder: a
returned value, a thrown one, a place the frame does not reclaim. It is stated
only by a producer that proved it; a value nobody records a door for states no
departure, and an escaping one is refused.

`DepartureKind::Dropped` is a `drop` the program writes, which releases the
value where it is written (`ReleaseOwner::Dropped`).

`DepartureKind::IntoCount` is an owned value that becomes counted storage at its
door (`share x`): a transfer like the others, so the count owns it on the paths
through the door and the frame, behind a flag, on the paths that skip it.

`DepartureKind::Counted` is a value born counted (`share new`), the count's on
every path, whatever the reach. `DepartureReach::FromStatement` is a departure
at a statement of the frame's own block, the frame owning the value until it.

`LeakReason::EscapeUnproven` is the declared leak of a site no escape verdict
reached; `StoredOffTheDeclaringBlock` the value written into a name under a
branch or a loop, where the name's exit release would also run on the paths that
skipped the store; `UnnamedTemporary` an array buffer built where it is read
that no name holds; `LentToAnUnjoinedTask` a value a task borrows that no proof
found the frame waiting for; `PartHeldElsewhere` a value one part of which something
else holds (`let p = [h.node];`).

`ReleaseOwner::TierReclaims { tier: ReclaimingTier }` is the owner of storage whose tier
hands the bytes back whole: `FrameSlot` (popped with the frame) and `ArenaRewind`. It is
its own variant because `Frame` means a release statement runs at the scope exit, and a
slot or an arena object has none.

The departures come shaped by the paths they lie on (`Departures`), because two
departures on exclusive branches are one rule per path, and the same two in
sequence are two rules for one value.

| Input shape | Normal owner |
|---|---|
| held by a tier (`Escape::HeldByTier`), whatever departs | `TierReclaims { tier }` |
| a value a store displaces (`Escape::Displaced`), `None` | `StoreReclaims`; a departure or a declared leak answers as for an allocation |
| `None`, confined or outlives its slot | `Frame` |
| `None`, escapes | `Unproven { NoRuleClaimed }` |
| `One` | by the departure's kind and reach (below) |
| `Exclusive { flag, arms }` | each arm decided as a conditional departure; the shared owner when every arm agrees (transfers all leave `FrameFlagged`), else `Unproven { MixedArms }` |
| `Stacked`, two or more on one path | `Unproven { TwoRulesClaimed }` |

For `One` the departure's kind picks the owner, and its reach may override it:

| Departure kind | Owner |
|---|---|
| `Launch`, `OwnParam`, `Container`, `Field` | `Task`, `Callee`, `Container`, `Field` |
| `HandedOn`, `Dropped` | the same name |
| `IntoCount` | `Counted` |
| `Counted` (born counted), `Join`, `Leaks` | `Counted`, `FrameAfterJoin`, `Leaked`, whatever the reach |

For the kinds that follow the reach, a `Conditional` departure leaves
`FrameFlagged`. A `FromStatement` one leaves `Frame` for the exits before the
statement, which is itself the transfer.

A shape holding fewer departures than its name promises answers as the shape it
is: an empty list departs nowhere, a list of one departs once.

| Constructor receiver | Raising-path owner (`UnwindOwner<F>`) |
|---|---|
| contained | `Allocation { fields }`: the block, after the constructor released each of the `sole_fields` it had written |
| kept | `Leaked { ReceiverParked }`: neither the block nor a field |
| unread | `Leaked { ReceiverUnread }`: neither the block nor a field |

The raising side is its own type: it never refuses and never names a flag or a
join, and `decide_unwind` answers it from the constructor alone, for a caller
that knows nothing yet of the normal path.

`F` is the key of a field of the object the constructor builds: in the compiler, the class
that declares it and its index there (`FieldSlot`). The fields are those the class's teardown
would give back, the ones of its base classes first: a value the field owns alone, or the
count a `Shared<T>` field holds. The verdict is stamped once the field plan exists
(`drop_insertion::program::unwind_owners`).

A value a store takes out of the place it was written to is a site of its own,
keyed by the store, not an allocation: `Escape::Displaced` earns `StoreReclaims`
when nothing departs with it (a store into a slot nothing wrote earns it too, and
releases nothing), and `LeakReason::DisplacedValueShared` / `DisplacedStoreUnplaced` /
`DisplacedOwnerUnproven` name the three reasons a reclaim declines.

No variant means "nobody": `Unproven` is a refusal, listed by
`DecisionTable::close` for a verifier to reject, which also lists the sites of
the caller's own set that have no decision filed (`Closed::acquired`).

The rule table has no default arm, so a new fact must be handled in `decide`
before the crate compiles; a test enumerates the site shapes it builds from the
departure, escape, constructor and receiver alphabets (`decide/tests/rules.rs`)
and holds each to exactly one owner; it samples the product of facts, it does
not close it.

`RetentionTable` is the greatest fixpoint of "what does a function keep of its
input": it starts from every function contained and only moves toward unread or
kept, so a cycle in a base chain stays contained. The engine owns the loop; the
caller's `CaptureWalk` reads one body.

A function outside the solve answers `Unread`, a value rather than a guess.

Each round keeps the worse of the old verdict and the walk's answer, so no walk
can keep the solve moving: the round cap's refusal, `Unconverged`, is never
returned, and
`test_retention_table_converges_under_a_walk_that_changes_its_answer` holds that
against a walk that changes its answer every time.

The receiver of a constructor is solved this way (`axle_sema_facts`'
`ReceiverWalk`, stamped by `hir_passes::memory::retention`, which reports an
`Unconverged` refusal as an internal error and stamps nothing); a position the
walk does not classify is `KeptAt::Unmodelled`, still a keep.

`FieldClaims::verify` compares a destructor's claims against the final solve in
both directions: a claim not proven sole would free storage another holder keeps,
and a proven release no destructor tears down has no owner.

`FieldDecisions` is the table for the payloads no allocation or store site
names: a `FieldSite` is a holder, a field and a `FieldScope` (`Constructor(F)`
for a raising constructor's written fields, `Teardown` for the value the field
holds last). Each site gets one `FieldOwner`.

Its verdict is `Released` or `Leaked { reason }`; a second filing is
`Filed::Held`, and `close(owed)` lists the owed sites nothing filed.
`LeakReason::HolderWithoutDestructor` is the declared leak of a sole-held field
whose holder has no destructor to release it.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A release decided but never emitted | Out of the ledger's sight: a backing that is `Claimed` or `Withheld` counts as decided, whether or not an exit then runs the release. | The exit frames (`ownership::exits`), which own the list each exit runs, and the allocation-balance marker on the run corpus. |

## See also

- [`../../memory/tiers/dynamic-arrays.md`](../memory/tiers/dynamic-arrays.md) — the alias collapse as a user sees it
- [`../../memory/tiers/shared-refcount.md`](../memory/tiers/shared-refcount.md) — the exactly-balanced discipline that stays off the ledger
- [`../../memory/runtime/destructors.md`](../memory/runtime/destructors.md) — the container-side release a projection defers to
