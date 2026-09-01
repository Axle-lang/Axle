# Exactly-once release — making a double free unrepresentable

`axle_sema_kernel::ownership` — the mechanism that decides *what* a release is
about and *how many* releases it may get. Language-agnostic (L0, R-09): the
name, the release plan and the withholding reason are all caller generics.

| Module | Owns |
|---|---|
| `ownership::backing` | **identity** — which names reach the same storage (`Backings`, a union–find over `BackingId`) |
| `ownership::ledger` | **arity** — that one storage carries at most one release (`ReleaseLedger`), filed with the plan its allocation determined |

Ordering is deliberately *not* here. Releases fire in the consumer's own order
— LIFO within a scope, before a `return`, at a `break` — and a structure that
owned both would have to model scopes, which is the consumer's language.

## The failure it removes

Cleanup insertion is many producers deciding independently that some storage
owes a release: a scope exit, a class's field teardown, a reassignment reclaim,
a user's explicit `free`, a move into a callee. A double free is two of them
deciding it about the **same** storage.

The defence that does not scale is a skip set per producer pair — "an explicitly
freed local must not also get a scope-exit drop", "a moved-out local must not
also get a `DropOwnedObject`". Each pair is a separate rule, written in prose
beside each producer, and a new producer is one consultation short of correct.
Nothing goes red; the program double-frees.

`drop_insertion` carried six such registries plus three withholding sets plus a
`deregister_cleanup` that erased a local from all six at once. Two shapes it
never paired were real defects, both found by the migration and both now
samples: two locals reading one container field before it is reassigned
(`field_aliases_free_the_abandoned_buffer_once.axle`), and a reassignment
between two owned-object locals (`owned_object_realias_frees_once.axle`).

A third followed from the same identity: a user's `free` of a container field
double-freed, because the container's destructor releases that field too. The
compile-time half of the answer is here — the ledger says which *place* the
storage is reached through, whether the free named it (`free(bx.data)`) or
reached it through a local (`let a = bx.data; free(a);`). The other half cannot
be: a destructor is written once per class and the fact is per-instance, so the
free clears the place and the teardown finds null
(`free_of_a_container_field_clears_it.axle`). Both halves are the same rule —
the release is synchronised with the storage — one at compile time and one in
the slot that holds it.

## The four operations

```
declare(name)            this name reaches storage of its own
alias(name, of)          name reaches `of`'s storage from here on; `of` survives
claim(name, plan)        file the one release this backing gets
withhold(name, reason)   this storage is released outside the ledger
```

plus `withdraw` (retract a filing, leaving the backing claimable) and `rebind`
(this name now reaches *fresh* storage, leaving the old backing intact).

`claim` returns three answers, and they are three because they mean different
things:

| Answer | Meaning |
|---|---|
| `Granted` | this name is the releaser — exactly one name per backing gets it |
| `Held` | the backing already has a releaser. **Not an error**: it is the answer an alias should get, and the point is that the caller need not have known it was an alias |
| `Withheld` | released outside the ledger — and a later `claim` keeps getting this answer, whichever order the two facts were discovered in |

## Two asymmetries that are load-bearing

**`alias(name, of)` — `of` survives.** The direction is the caller's alias
direction. `a = c` makes `a` reach `c`'s storage, so `c` is the canonical owner
and the release filed against `a` is the one that must go. A symmetric merge
would leave which release survives to the union–find's internal ranking, which
is no answer at all. What was dropped is *reported* (`Displaced::superseded`),
because that is the moment a double free would have been created and a caller
keeping a side table needs to know which name stopped being a releaser.

**A withholding carries a reason.** "Released elsewhere" is not one fact. A
discipline that is exactly-*balanced* rather than exactly-*once* — a
refcounted binding, whose aliases are balanced one-for-one by an inc at each
alias site — keeps its release through a *move*, because the callee borrows,
and drops it only through a genuine *consumption*. Asking `withheld_reason` is
how that producer stays on the ledger instead of keeping a set of its own beside
it.

## Invariant

**The plan is a property of the storage, not of the releaser.** A claim records
the release *shape* — the tier, the header offset, the field layout — and that
answer is as true of a backing somebody else releases as of one this filing
wins. So it is kept on the backing rather than inside the filing, and it survives
a `withhold` and a `withdraw`: a buffer the author frees by hand is withheld
before the walk begins, and that `free(a)` is the only release it will get, so it
must still aim at the `[capacity|length]` base and use the tier's own
deallocator. Dropping the plan with the filing is what forced the consumer to
keep a second table beside the ledger — two tables written at one site, which is
the drift this structure exists to remove.

**A verdict nobody reads is the mechanism switched off.** `Claim` and `Displaced`
are both `#[must_use]`. The whole design is that the ledger *answers* rather than
silently obeying, so a producer that files a release and drops the answer emits
it whatever the ledger decided. That is not hypothetical: `join_backing` dropped
a `Displaced`, left a revoked releaser on the emission stack, and freed twice a
buffer a hand-written `free` had already returned to the allocator. The attribute
turns that class of fault into a compile error, and it found four more ignored
verdicts the moment it was added.

A backing is **never both filed and withheld**: `withhold` drops any filing,
`claim` refuses on a withheld backing, and `alias` propagates the withholding to
the merged backing. So the three operations cannot produce a state in which two
answers to "who releases this" are both live.

The guarantee is exercised over **every ordering** of a six-operation soup (720
permutations, `prop_one_backing_never_carries_two_releases_under_any_operation_order`),
because the failure this structure exists to prevent is a pair of producers
meeting in an order nobody drew. The soup carries a colliding pair, a withheld
backing and an untouched one, so the check has something to be about — and it
asserts that some ordering actually displaced a filing, so a green result cannot
mean "collapsed nothing".

## The ceiling, and the floor

The four operations bound a backing at **at most one** release. That is the
ceiling, and it is the direction that corrupts: two producers filing against one
allocation is a double free. It says nothing about the other direction — a
backing that gets **no** release — and no per-producer check can, because the
failure there is that no producer ran.

`ResourceState` (`ownership/resource.rs`) names the three answers instead of
leaving the third as the absence of two lookups:

| State | Meaning |
|---|---|
| `Claimed { by, plan }` | a release is filed; `by` owes it |
| `Withheld { reason, plan }` | released outside the ledger, for a stated reason |
| `Unaccounted { plan }` | **nobody decided** |

`ReleaseLedger::unaccounted()` enumerates the third. A deliberate leak is not in
it — a producer that means to leave storage alone `withhold`s it, which is a
decision and is recorded as one. What remains is storage nobody decided about,
which is what a forgotten release actually is.

`rebind` puts the shape a store to a place creates into that set: after
`self.f = malloc(...)` the old allocation is abandoned under no name, and unless
a surviving alias claims it, it is unaccounted. That is the reading a
constructor's second store into one field needs.

`ReleaseLedger::resource(name)` returns a `Resource` handle whose `claim` /
`withhold` / `alias_of` / `rebind` are the same operations addressed **to the
storage** rather than about its name — one resource at a time, which is the
shape a transition wants.

`withhold_unaccounted(reason)` is the closing move of a walk that files as it
goes: whatever is still open at the end goes to `reason` in one call, and an
existing filing is never revoked. Only the kernel can offer it — `withhold`
closes a backing by *name*, and the ledger hands out no names, so a consumer
doing this itself keeps a parallel set of everything it touched, which is the
second table this structure exists to remove.

## What rides it

`axle_sema::hir_passes::drop_insertion` — see
[`../../sema/transforms/overview.md`](../../sema/transforms/overview.md) for the
six single-owner shapes it files and the one (`HeapShared<T>`) it deliberately
does not.

`axle_sema::hir_passes::field_reclaim` rides it too, for the *superseded* value
a field store displaces — one resource per store, since a field is a place that
outlives every value it holds. It files a claim when it splices a reclaim and a
`withhold` carrying its reason when it declines, so `unaccounted()` over a
function is zero: a store that reached no verdict would be a clause nobody
wrote.

It models a field the way the place actually behaves: a **sequence of
generations**, where a store ends the one it displaces and `rebind`s to the one
it places. The generation each place ends on is handed to the container's
teardown, so the split between the two producers is a fact the registry holds
per generation rather than a sentence in two module docs. Both name places
through the same `axle_hir_facts::place::receiver` vocabulary, so neither can
see two places where the other sees one.

They still hold **separate** registries, so the ceiling does not run *between*
them: that needs one registry live across both walks, which is
`.claude/roadmap/refactor.md` §40.

## See also

- [`../../memory/tiers/dynamic-arrays.md`](../../memory/tiers/dynamic-arrays.md) — the alias collapse as a user sees it
- [`../../memory/tiers/shared-refcount.md`](../../memory/tiers/shared-refcount.md) — the exactly-balanced discipline that stays off the ledger
- [`../../memory/runtime/destructors.md`](../../memory/runtime/destructors.md) — the container-side release a projection defers to
