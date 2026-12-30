# Explicit `drop`

**What.** `drop x;` ends a value's life before its scope exit, with the release the
scope exit would have taken. `drop a[i];` and `drop h.buf;` name a slot and a field
the same way.

**Why.** Some releases belong earlier than the end of the block: a buffer the code
has finished with, or an object a loop replaces each turn. A hand release must not
drift from the implicit one, so the two share one chooser.

**How to read it.** `hir_builder` lowers the statement to `HirStmtKind::Free`; `drop_insertion` turns it into the release statement; the ownership flow walk decides what is left dead afterwards; codegen transcribes.

| Question | Section |
|---|---|
| What can be dropped? | [Operand rules](#operand-rules) |
| What about fields, slots, aliases? | [Places](#places-fields-and-slots), [Aliases](#aliases) |
| Which release is left after a `drop`? | [What `drop` does not do](#what-drop-does-not-do) |
| Does storing again get a release? | [After a `drop`](#a-store-after-a-drop), [after an `own` move](#a-store-after-an-own-move) |

## In the code

| Step | File (under `crates/2-sema/`) |
|---|---|
| Operand checks and lowering | `axle_sema_lowering/src/hir_builder/stmt/drop_statement.rs` |
| Release statement, `defer`/`finally` drops | `axle_sema_passes/src/hir_passes/memory/drop_insertion/bindings/explicit_free.rs` |
| Re-arm after a store | `axle_sema_passes/src/hir_passes/memory/drop_insertion/bindings/hand_release.rs` |
| What is dead afterwards | `axle_sema_passes/src/hir_checks/ownership/flow/dependents/` |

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

A local takes its scope-exit statement rather than a type-derived one because a `T[N](v)` buffer is headerless (on the huge tier it must be unmapped at its exact size) yet typed `HeapOwned<T>` like a single object.

A local a `drop` names is released under a null guard (`HirStmt::guarded_against_null`).
A scope-owned local is never null, but a local named by a `drop` may have been bound
from a slot that nothing wrote.

## Nullable locals

`T[] | null` and `T | null` register their scope-exit release like the plain type,
under a guard that skips null:

- an array is released by `FreeArray`, never by the plan-driven `DropArray` (which
  frees `ptr - header` unconditionally);
- an object is released by a nullable `DropOwnedObject`.

A store of `null` is a reclaim site like any reassignment (`drop_insertion::reclaim::local_reclaim`): the superseded value is released before the store. `Premises::provenance_of` looks through the widening cast of a nullable initialiser, which changes the type and not the storage.

## Places: fields and slots

A `drop` of a field or of a slot leaves that place dead in the ownership flow
lattice:

- `drop h.buf;` makes the field a place in the `Dropped` state. A later read through
  the container is **E0506**.
- `drop a[i];` releases the element by the operand rule, then stores `null` into the slot (`explicit_free::clear_freed_slot`), when the access can be spelled twice (`HirIndexExpr::names_a_stable_slot`): the array is a local, parameter, or a field of one or of `self`, and the index made of names, literals and arithmetic that cannot trap (`a[i + 1]`).
- Any other index (`a[next()]`, `a[j++]`, `a[order[0]]`) is worked out once into a name ahead of the `drop` ([`own-arg-temps.md`](../../sema/transforms/own-arg-temps.md#the-index-of-an-emptied-slot)), which then names the slot twice.
- The array's teardown walk releases every non-null slot, so the emptied one is skipped. The element disqualifier asks the same question (`names_a_clearable_slot`): an array it keeps has every dropped slot emptied.
- A second `drop` of an emptied slot runs under the null guard and does nothing.
- A constant-index slot is a lattice place (`BindingKey::Element`): reading it, or
  dropping it again, is E0506 until a store refills it. A store through a variable
  index forgets every slot state of that array.

Freeing a place that a container also releases clears that place, so the container's
teardown finds nothing left to release. Identity decides this, not the spelling:
`drop bx.data` and `let a = bx.data; drop a;` reach one backing.

The holder itself is still the frame's to release: dropping one of its places does not
make it leave ([`escape-analysis.md`](../ownership/escape-analysis.md)).

## Aliases

One relation in the flow state, `hir_checks::ownership::flow::dependents`, says what each
name denotes. It has two links:

```
   let b = a;             let c = h.n;                 let e = xs[0];

   ┌───┐  is   ┌───┐      ┌───┐  is   ┌─────┐          ┌───┐
   │ b │◄─────►│ a │      │ c │◄─────►│ h.n │          │ e │
   └───┘       └───┘      └─┬─┘       └─────┘          └─┬─┘
                            │ inside                     │ inside
                            ▼                            ▼
                          ┌───┐                        ┌────┐
                          │ h │                        │ xs │
                          └───┘                        └────┘
```

A release reaches every name against the arrows: `drop a` ends `b`, `drop h` ends `c`,
`drop h.n` ends `c`, and `drop c` ends `h.n` while `h` stays readable.

| Written | Link stated |
|---|---|
| `let b = a;`, `b = a;`, a call that returns `a` itself (`ResultSources`) | `b` **is** `a` |
| `let c = h.n;`, `c = h.n;` | `c` **is** the place `h.n`, **inside** `h` |
| `let e = xs[0];`, a getter that returns a field | the name is **inside** the owner |
| a counted handle (`Shared<T>`, `Weak<T>`) | none to a binding: its release only lowers a count |

A name marked dead draws E0506 on its next read. The links follow the order of the code:

| Written next | What changes |
|---|---|
| `b = other;` | `b` alone moves, so a list pop (`let old = head; head = head.next; drop old;`) leaves `head` readable |
| `h.n = fresh;` | the place `h.n` alone moves: `drop c` no longer reaches the field |
| the middle name of `a`, `t`, `b` is rebound or leaves its scope | `b` is still `a` |
| two branches meet | the links of both |

> **Limits.** An alias held through an element, a loop variable or a `match` binder is not
> followed. A missed diagnostic is the side that errs, never a refused program.

In `drop_insertion`, an alias of a field-reading local joins the field's reader group,
so the clear store is found through any number of hops.

## What `drop` does not do

A `drop` takes the binding's scope-exit release off the stack **where it stands**. An exit the `drop` does not precede (a `return` written above it) still releases; exits after it release nothing more.

The retraction is per walk position, not per path: a `drop` inside a branch removes the release for everything after the branch, so the path that skipped the branch would leak.

| Name | On the path that skipped the `drop` |
|---|---|
| an owner of fresh storage (named directly or through a copy, `let b = a;`), stored into or not | released: its value carries a drop flag ([`drop-flags.md`](../../sema/transforms/drop-insertion/drop-flags.md)) |
| any other name | leaks, unless a store re-arms it (next section) |

### `drop` inside `defer` or `finally`

A `drop local` written **directly** in a `defer` or `finally` has a walk position after all (the `defer` registers where it stands; the `finally` runs on every way out of its `try`). The release is retracted there, or its flag set, when:

- the local is declared earlier in the block holding the `defer` or `try`;
- no other deferred body frees it;
- only statements of that block written before the `defer` or `try` store into it.

The retraction happens at the `defer` (`Walker::lower_deferred_drops`) or ahead of the `try` (`Walker::settle_finally_drops`). An exit taken before that point still releases the local; every later one runs the deferred body. A store before the `defer` is ordinary: it releases what it displaces, and the `drop` reaches the last value (`var a = new T(1); a = new T(2); defer { drop a; }` releases both).

**Any other `drop` inside a `defer` or `finally`** (nested in a branch, of a local declared elsewhere, or of a name stored into in a branch or after the `defer`) is withheld from the scope exit outright: that body runs at several exits and no walk position says which value it reaches. Both leak; neither releases twice.

## A store after a `drop`

A `drop a;` ends the current generation of `a`. The next store (`a = new Node()`, or a call handing its result over) gives the name a release again through `drop_insertion::bindings::hand_release`: the name leaves the withheld backing for a fresh one, filed as an owned object in the declaring block, so the scope exit releases the new value once. The store itself releases nothing, since the `drop` already did.

A release filed at the scope exit would double free on any path reaching it with the dropped object still in the name, so the store re-arms only where none can:

| Store | Re-armed |
|---|---|
| directly in the block that declared the binding | yes, wherever the `drop` was |
| in the block the `drop` was written in, no `break` or `continue` walked since and no `try` open | yes (a loop body `{ drop a; a = new T(..); }`, a branch arm) |
| anywhere else (`drop a; if (c) { a = new T(); }`), or a value that is not a heap allocation or hand-over call | no: the value leaks, the safe side |

How the record is kept:

- It is of the **value**, not of the name. After `let b = a;`, `drop b; a = new Node(2);` re-arms `a`: the `drop` released what `a` reaches too.
- A record kept against another name answers a store only when nothing was written against the stored name itself (a name the pre-walk saw leave, or one dropped by hand, may depart later in a way the walk cannot see).
- It stays with the names still on the released value, so a store into one of them answers the same way.
- A `drop` on a backing already withheld (moved out, dropped in `defer` / `finally`, or dropped and not re-armed) records nothing.

Two more cases:

- A tail store parked in a block's result is lifted into a statement when its target is named by a `drop`, so the release is filed after the unwind snapshot of the stored value: a raising constructor must not release the name it was about to replace.
- A store from a local (`a = c`) after the `drop` is not re-armed and carries the by-hand withholding onto the storage it joins.

## A store after an `own` move

Passing a local to an `own` parameter ends its generation like a `drop`: the callee releases the value and the name is withheld from the scope exit for the whole body. So `b = grow(b, ..)`, or `eat(a); a = new Node(2);`, stores a value nobody releases. `hand_release` gives it back under the block rule and store requirements above, plus:

- the store may also be a `new T[n]` outside the frame's reclaim, and the binding a dynamic array;
- the name must leave **nowhere but** an `own` argument of a call that a statement or block tail evaluates unconditionally.

`moved_out` records, beside the moved set, the names whose every departure is such a call. A name that also leaves through a field store, spawn, enum payload, constructor, deferred statement, or a call under a condition, loop header or short-circuit has a departure the walk cannot see, so a release filed for the later value would run twice.

A `let` initialiser is not one of those statements: the walk notes a spine call on an expression statement and a block tail only, so a name it moves is not re-armed. The drop-flag candidates do count that call, because a flag is minted from the pre-walk's own count.

The walk notes a spine call as it passes, exactly as it notes a `drop`: a name still on the withheld backing is recorded; a name already re-armed holds its own release, which the next move takes off at once, before the call's unwind snapshot, so a raise never releases a value the callee took.

| Shape | Result |
|---|---|
| `eat(a); a = new T();` in one block | new value released at scope exit, once |
| `let b = a; eat(b); a = new T();` | same: the move is recorded against the value `a` reaches too |
| `for (..) { b = grow(b, ..); }`, or in a branch holding move and store | released once at the declaring block's exit |
| `eat(a); a = new T(); eat(a);` | the second move takes the re-armed release off: nothing at the exit |
| `if (c) { eat(a); } a = new T();` | a drop flag answers: the displaced value released on the skipping path, the new one at the exit ([`drop-flags.md`](../../sema/transforms/drop-insertion/drop-flags.md)) |
| a name that also leaves by field store, spawn or an unseen call | not re-armed: the stored value leaks |

## Fresh storage and drop flags

The stores above re-arm a release only where no path can reach the exit with the old value
still in the name. A name that leaves on some paths only is served by a **drop flag**
instead, and what counts as fresh storage is one definition shared by every reader. Both
are the mechanism of `drop_insertion`, owned by
[`drop-flags.md`](../../sema/transforms/drop-insertion/drop-flags.md).

## See also

- [`destructors.md`](destructors.md): index.
- [`synthesised-destructors.md`](synthesised-destructors.md): the destructor body
  and the field release shapes, which an explicit `drop` reuses.
- [`exit-chain.md`](exit-chain.md): the scope-exit release a local `drop` replaces.
- [`../../sema/transforms/drop-insertion/drop-flags.md`](../../sema/transforms/drop-insertion/drop-flags.md): fresh storage and the drop flags.
- [`../../language/expressions-and-control-flow.md`](../../language/expressions-and-control-flow.md#drop-x-releases-a-value-by-hand): the user-facing rules.
