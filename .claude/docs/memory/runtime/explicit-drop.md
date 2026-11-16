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
the path that skipped the branch leaks unless a store re-arms it (below). A `drop` inside a `defer` or a `finally` is
withheld from the scope exit outright, since that body runs at several exits and no walk
position says where it takes effect. Both leak; neither releases twice.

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

A `drop` on a backing already withheld — moved out, dropped in a `defer` or `finally`,
or dropped before and not re-armed — records nothing, so a store after it files nothing.
A tail store parked in a block's result is lifted into a statement when its target is
named by a `drop`, so the release is filed after the unwind snapshot of the stored
value is taken: a constructor that raises must not release the name it was about to
replace. A store from a local (`a = c`) after the `drop` is not re-armed, and carries the
by-hand withholding onto the storage it joins.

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
