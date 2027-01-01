# `drop_insertion`: reclaim of superseded values

Part of [`drop_insertion`](../drop-insertion.md). This page answers one question: when a
store overwrites an owned value, which pass releases the value it displaces, and
when it leaves that value to leak. Three places hold a store: an owned **field**
(here), an owned **local** (here), and a **string accumulator** (here). An element
of an owned array has its own page, [`elements.md`](elements.md).

## In the code

Paths are under `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/`.

| Store | File | Entry point |
|---|---|---|
| Into an owned field | `fields/field_store.rs`, `fields/field_plan.rs` | `Walker::handle_field_store`, `FieldPlan::build` |
| Into a `Shared<T>` local or field | `reclaim/shared_reclaim.rs` | `release_superseded_shared`, `release_superseded_shared_field` |
| Into an owned local | `reclaim/store_generation.rs` | `Walker::reclaim_reassigned_local` |
| Which locals may release at a store | `reclaim/local_reclaim.rs`, `reclaim/local_flow.rs` | the floor, `flow_extra_sites` |
| Into a string accumulator | `reclaim/string_reclaim.rs` | the accumulator set |

## Field reclaim

A store into a field ends one generation of the place and begins the next.
`fields::field_store` decides the generation it ends, on the function's one ledger, in
this order:

1. A local that still reads the old value (`let old = self.buf`) is offered the
   release. It is owed at that local's own block.
2. Otherwise, when `field_plan` proves the field single-owner, the old value is
   snapshotted before the store and released from the snapshot right after it. The
   release uses the destructor's own `FreeArray`, `DropObject`, `FreeString`,
   `EnumPayload` or `NestedValue` shape (`synth_destructors::field_cleanup`).
3. Otherwise the old value is left alone, and the ledger holds the `Decline` that
   says why.

```
self.f = V;   ──►   let old = self.f;  self.f = V;  release(old);
```

A field some literal carries another name's value in is left alone when it has a reader:
that name may be the one that releases the value, and the reader goes on reading it.

Otherwise a live reader wins over every refusal: the store files the displaced value as
handed on to that local, whatever `Decline` the store would otherwise have hit.
The reader's own block releases the value, so filing the refusal (a declared
leak) would claim a leak that does not happen.

The release follows the store, as a `Shared<T>` field's does
([below](#a-sharedt-field)), and both bind their snapshot through
`fields/snapshot.rs`. Three things follow from the order:

- `V` is computed against a field that still holds a live buffer, so a callee that
  reads the field through its receiver (`self.f = self.resized(n)`) reads it safely.
- A `V` that raises leaves the field holding what it held. The store never ran and
  nothing was released, so the container's destructor frees that buffer once.
- The old value's teardown runs after the field names its replacement.

A store parked as the **value of a block** has nothing after it to run the release
at; it is declined (`BlockValue`). A store in statement position, a block's tail
lifted into its statements, and a loop body are all positions a release can follow.

A field of a **struct** adds one question to the eligibility in step 2.

A struct value copies, so the field has as many holders as the struct has names.
`fields/whole_values.rs` asks every expression whose type lays a struct out where its
value came from, and files a second name into the kernel's `SharingLedger`.

`field_plan` keeps a struct's fields only while that struct's arity is `Sole`
([`aggregates.md`](../../../memory/ownership/aggregates.md#what-a-field-store-releases)).

The decline reasons are `Decline` in `fields/decline.rs`, the constructor and spliced-container rule `FieldStoreRule` in `fields/store_rule.rs`:

| `Decline` | Why the old value is left alone |
|---|---|
| `NotEligible` | whole-program eligibility refused the field: aliased out somewhere, a store that does not move a unique owner in, or a refcounted slot |
| `Carried` | a struct literal carries another name's value in the field, and no flag says whether it still sits there, or a local still reads it |
| `PartGivenAway` | a local reads the old object, and a part of it was given to an owner: `let first = self.head; self.head = first.next;`. Releasing `first` would free what the field now holds |
| `ImpureReceiver` | re-reading the receiver is not free of effect, so the release cannot address the object without evaluating it twice. A receiver is pure when it is `self`, a parameter, a local, a field chain over one, or one of its slots at an index that is arithmetic over names (`xs[i].buf = …`) |
| `BlockValue` | the store is the value of a block, so no statement can follow it to run the release |
| `FirstStore` | nothing is displaced: the slot holds what `zero_init` left |
| `NotStraightLine` | a constructor store inside a branch or nested block, where whether an earlier store ran is not known |
| `NotSelfReceiver` | a constructor store whose receiver is neither `self` nor a parameter |
| `EarlierWriteUnplaced` | a constructor's first top-level store into a field something else may have written: a store of `self` to it in a branch, or for a field a base class declares, a `super(..)` not known to have completed |

`super(..)` settles the question for the fields the base classes declare (`BaseFields`):

```text
 super(new Tag(1))         Base wrote `kept`        ──► `kept` holds a value, or a null
 self.kept = new Tag(2)    displaces the first tag  ──► released after the store
 self.kept = new Tag(3)    displaces the second     ──► released after the store
```

A field the base left unwritten holds the null of the zeroed object, and a release skips a null. The
zero-fill is dropped only when the base constructor writes every field it declares
([`shape.md`](../../analyses/shape.md#ctor_initrs)), so the slot never holds stray memory here.

`field_plan`'s eligibility is whole-program, and it is solved before any body is
rewritten. A field qualifies when it is a single-owner owned slot, when no value is ever aliased out of it, and when every store moves a unique
owner in. A unique owner is a fresh allocation, a clean single-owner temp, a call that
hands its result over, or an `own` parameter one run of the body names exactly once (the
caller gave it up, and a second mention would be a second holder; `ownership::sole_use_params`).
Any doubt leaks, and nothing is double-freed.

| The body | A run names `c` | The field qualifies |
|---|---|---|
| `if (odd) { self.c = c; } else { self.c = c; }` | once: one branch runs | yes |
| `match k { 0 => { self.c = c; }, _ => { self.c = c; } }` | once: one arm runs | yes |
| `if (odd) { self.c = c; } read(c);` | twice on the first path | no |
| a guard reads `c` and a later arm stores it | twice: the guard runs first | no |
| a store inside a loop | once a turn | no |

A field is known by the class that placed it, whichever class of the hierarchy reads or
writes it, so the proof of an inherited field sees every access under one key
([one key per field](../../lowering/ast-to-hir-contract.md#an-inherited-field-has-one-key)).

A struct literal writes its fields as a store does, so a field only literals write is a
candidate too: that is what lets the destructor of `Pair { slot: Slot::Full(new Node(1)) }`
release the payload ([an enum field](../../../memory/runtime/synthesised-destructors.md#an-enum-field)).
A field it only **carries** (`Two { a: new Node(), b: named }`'s `b`)
holds a value its own name keeps releasing. The plan keeps such a field apart: a later
`two.b = V` releases what it displaces only behind the flag that says an earlier store took the field over
([a store into a carried field](../../../memory/ownership/aggregates.md#who-releases-the-value)).

Which fields a literal carries is `Premises::takeover_of`, asked with the temps the release side asks
the same literal with (`fields/disqualifier.rs`).

### A field holding a struct

A struct is laid out in its holder, so there is no allocation to free: releasing the
displaced value is releasing each field it owns, through the struct's own teardown
(`StackDtor` over the snapshot).

```
 s.kept = Pack { .. };      old Pack ─┬─ node ──► one object   its own proof
                                      ├─ rows ──► one buffer   its own proof
                                      └─ k                     nothing to release
```

`fields/field_release.rs` admits it when every part passes the test the outer field
passes, structs inside structs included:

| Part of the old struct | Released when |
|---|---|
| an object, a string, an enum payload | nothing else in the program names that field's value |
| an array | the same, and its slots release nothing a move could have taken |
| a struct | each of its own parts passes |
| a `Shared<T>` | always: the teardown lowers the count the struct held |

One part refused keeps the whole value. A name read out of it (`let n = s.kept.node`)
is one of those refusals, by [the rule below](#a-value-read-inside-what-a-store-displaces).

### A field holding an enum

An enum field whose payload owns a resource (`enum Slot { Empty, Full(Node) }`) is a
single-owner slot like the rest, with one difference in the release: `DropEnumPayload`
reads a local, so the snapshot temp of step 2 is the operand
(`let old = h.s; h.s = V; DropEnumPayload(old)`), and no copy is needed. The enum is an
inline value, so a whole-enum read out of the field (`let t = h.s`) copies the payload
pointers: it is held as a view, judged like the one an accessor returns (below), and
disqualifies the field when it escapes or may outlive a store or a release of its holder.

A store qualifies when it moves a fresh enum in (an enum constructor whose
every owning operand is given up to it).

A `match` binder that only reads the payload aliases nothing. A `T | null` enum field is not
a candidate.

The same plan decides the destructor: `synth_destructors` writes every enum teardown as a candidate,
and the prologue prunes the ones this plan does not keep, then checks the rest against it
(`synth_destructors/enum_teardown.rs`, [`synthesised-destructors.md`](../../../memory/runtime/synthesised-destructors.md#an-enum-field)).
The plan is solved once and is the single proof; replacement and teardown cannot disagree on
a field.

### A value read inside what a store displaces

Releasing the displaced object releases everything it owns. A name read **out of**
that object is therefore lost with it, and so is what a call handed back from it.

```
 let n = s.head.next;           s ──► head ──► Node ──► next ──► Node
 s.head = new Node(2);                          ▲                 ▲
                                      displaced by the store      n still reads this
```

One question answers it for fields and for variables, `CalleeReturns::values_enclosing`:
which values take this one with them when they are released.

| Value | Read out of |
|---|---|
| `s.head.next` | `s.head`, `s` |
| `s.child()`, which returns `self.head.next` | `head`, recorded with the accessor |
| `child(s.head)`, whose result may lie in its argument | `s.head`, `s` |
| `a[0].next` | `a[0]`, `a` |
| `a[0]` | nothing: an element may move to another array, and the element proofs own that question |
| `s.head.v`, a number; a `Shared<T>` | nothing: a copy, or a count of its own |

```
                      values_enclosing(value)
                               │
          ┌────────────────────┴────────────────────┐
          ▼                                         ▼
   a field on the way                       a variable on the way
   fields/disqualifier.rs                   reclaim/{reclaim_scan,flow_escapes}.rs
          │                                         │
   can a store into the field run           the variable escapes: no later
   while the value has a name?              store releases what it displaces
```

A field on the way is refused in the same positions as the field itself, with one
addition for a value that is only lent:

| Who keeps the value | The field is refused when |
|---|---|
| a local, a loop | that function may store into it, or the value leaves the function |
| an argument, while the call runs | a body the call may run can store into it (`f(s.head.next, mut s)`, `f(s.first(), mut s)`), and the call can reach the object (below) |
| a store, a `return`, an aggregate, an argument the callee keeps | always |

A refusal keeps the displaced object: a leak, never a read of a released block.

### Two objects of one class

`pack(from.data, mut out)` reads the array of one `Buf` and grows another. The field is the
same, the objects are not, so nothing is lost. `caller_reach/separate_objects.rs` asks it
of the call:

```
   pack(from.data, mut out)
        │              │
        ▼              ▼
   from is alone,   out is alone, is another name than from,
   and not given    and a Buf holds no Buf
        │              │
        └──── either ──┘
               ▼
   the call cannot reach `from`: the store in `push` releases
```

An object is **alone** when one name leads to it (`caller_reach/sole_names.rs`):

| Name | Alone when |
|---|---|
| a local | the body built the object and gave it no second name; `let b = from` only renames it |
| a parameter | every call hands it an object that is alone, and gives it once (`CallerHandovers`) |
| a parameter of a function nothing calls | always: no run fills it |
| a parameter of a constructor, a destructor, a trait method, a function used as a value | never: a call of it may be written nowhere |
| a `Shared<T>` | never: a count is a second name |

| Call | Verdict |
|---|---|
| `pack(from.raw(), mut out)`, two locals | released |
| `pack(b.raw(), mut b)`; `let c = b; pack(c.raw(), mut b)` | kept |
| the same with a subclass, `let b : Buf = wide; pack(wide.raw(), mut b)` | kept: an inherited field belongs to the same object |
| `fill(b.buf.raw(), mut b)`, where `b` holds the `Buf` | kept |
| `new Reader(list.items, mut list)` | kept |
| a callee that runs a function value | kept |
| `super(from.data)` | kept: the body also runs on the object being built, which no argument names |

Guards: `fields/separate_objects_tests.rs`, `fields/constructor_view_tests.rs`, and the
samples `tests/samples/compile_pass/memory/an_array_lent_beside_another_object_is_released_when_replaced.axle`
and `tests/samples/compile_pass/memory/an_argument_whose_field_is_replaced_before_the_call_stays_readable.axle`.

### A field a method returns

A function that returns `recv.f` (an accessor: `return self.f`, or the body's own
tail) hands the caller a view, and does not by itself make `f` ineligible. It is an
accessor too when the field leaves through a call that may hand its argument back
(`return same(self.f)`), at any depth: `CalleeReturns::fields_named_by` follows the
arguments a result may name, and a callee whose result is its own allocation names none. The
field is disqualified where a call to an accessor has its result **kept**
(`fields/accessor_views.rs`):

| Position of the call | Verdict |
|---|---|
| inside one expression (`out.raw()[0]`, `h.raw().len`) | stays eligible |
| `let` initialiser, a `for` iterable | the view lives in this function: disqualifies only when the function can store into the field, or reads the local as anything but an array in place (below) |
| `return`, whatever the number of functions that hand it on | the function is an accessor too, and its own callers are asked |
| assignment or compound value, a non-primitive block tail, an aggregate operand, an argument the constructor keeps | disqualifies |
| argument a constructor only reads | lent to its body while it runs |
| `spawn`: the result waits in a handle | disqualifies |
| argument a callee may retain | disqualifies |
| argument of a call whose own result names storage (it may hand the view back) | disqualifies |
| result of a call through a trait | the fields the methods it may run return, as if each were called by name; in a build of the standard library, where a later program adds methods, every viewed field |
| result of a function value, or of a callee that does not resolve | disqualifies every viewed field |

A call whose result is a primitive or `void` cannot carry a view and keeps nothing.

**A view held by a local.** `let raw = b.raw();` cannot outlive the function that
binds it, so the buffer is at risk only from what stores a new one into the field
while the local may still be read. A whole field read straight into a local is the same view without the call, as
long as the holder is a name and not a temporary. Such a view is also lost when its holder
may be released under it (`ViewLife::may_release_a_holder_under`).

| The field holds | `let p = h.f;` |
|---|---|
| an object, nullable or not (`let p = h.part;`) | a view |
| an enum (`let t = h.s;`) | a view |
| a buffer of scalars (`let data = self.data;`, indexed in a hot loop) | a view |
| a buffer whose slots hold objects | never a view, see below |

**A view a pattern binds.** `match (h.slot) { Full(p) => … }` names the object the field
owns, as `let t = h.slot` followed by a `match` on `t` does. Each name the pattern binds
holds a view of the field and of every field on the way to it
(`fields/local_views.rs::give_views_to_binders`). A number is a copy, and a payload the
binder took away is its own (`HirFunction::binds_inside_what_it_matches`): neither holds
one.

```text
 match (h.slot) {
     Full(p) => { h.replace(8); show(p); }     read across a store: disqualified
     Full(p) => { show(p); h.replace(8); }     `p` is dead by then: released
 }
```

**A view carried by a struct.** A struct is a value, so a literal that carries a field
is a view of it under another shape. Binding or returning the literal is binding or
returning each of its parts (`fields/literal_views.rs`), nested literals included:

```text
 fn pack(self) : Pack {                       pack is an accessor of `cells`,
     return Pack { cells: self.cells };       as `return self.cells` makes it
 }
 let p = h.pack();                            p holds a view of `h.cells`
        │
        ├── p.cells[0], p.cells.length        looked at in place: `cells` stays eligible
        ├── h.cells = new i32[8]; p.cells[0]  read across a store: disqualified
        └── k.pack = h.pack(), [h.pack()]     kept: disqualified
```

A literal in any other position (stored, passed, put in an array), and a part whose type
is no view (a string, a buffer whose slots hold objects), disqualify what they carry.

A buffer whose slots hold objects is never a view. Its slots are released by the
holder's destructor on the field's shared-slot proof, which sees the stores into the
field and not a store through a local alias of its buffer (`let d = self.items;
d[0] = other.obj;`), so the alias keeps the field disqualified. The name a `for` loop
walks the array under is the exception: no source can store through it
(`LocalRole::WalkedArray`).

```text
 for (item of self.items) { … }
        │
        ▼
 let $for_array = self.items;            a view, alive until the loop ends
 for $i of 0..$for_array.length {
     let item = $for_array[$i];          a name for a slot of `self.items`
     …                                   self.items = next   here: left alone
 }                                       self.items = next   after: released
```

Two facts decide, both gathered by the field walk:

- *How the local is read* (`fields/local_views.rs`). A read the table does not name
  lets the view leave, and the field is disqualified as for a kept call.

  | Read | The view |
  |---|---|
  | `raw[i]` read or written, `raw.length`, `for (x of raw)` | stays |
  | the same through a field, `p.cells[i]`, `p.cells.length`, for a buffer of scalars | `p` stays |
  | `p.value`, `p?.value`, when the field is a number | stays |
  | `p == null`, `match t { … }`, `match p.slot { … }` (each binder is judged in turn) | stays |
  | `valueOf(p)`, `p.doubled()`, when the callee keeps nothing and its result cannot name `p` | stays |
  | `let q = p`, `let next = p.next`, `let cells = p.cells` | the new name holds it too, judged in turn |
  | `return p`, `return p.next`, `q = p`, `k.kept = p`, `keep(own p)` | leaves |

- *What the function can store.* `memory/caller_reach/field_writers.rs` records, per function,
  the fields it stores into and the functions it calls, and answers which
  functions may store a given field: a direct store, a store reached through a
  callee, or code the walk cannot follow, which counts as a store of every field
  (a call that names no body, a function value or lambda, a launch, a suspension,
  a `synchronized` body, a `super` call, a constructor the site does not resolve).
  The address of a field is a store into that field. The address of anything else
  stores nothing: `*p = v` releases nothing it replaces. The body of a template is not
  read: its instances run in its place (`HirProgram::iter_runnable_functions`), except in
  the standard library, whose templates run in the programs that import them. A method call runs the body its target names, also through a base
  class. A trait call runs one body among the declarers of its slot, so it may store what
  any of them stores; a stdlib build does not know them all, and there it stores into
  every field. A callee
  that is a native shim that returns stores no Axle field; one declared
  `@wait(parks)` counts as a store of every field, since the task it parks lets
  another one store while the view is held.

- *When the local is alive.* A store that runs before the local is declared, or after
  its last read, takes nothing away from it (`caller_reach/view_life.rs`):

  ```text
   for size of 2..8 { frame.resize(size); }     before `p`                  harmless
   let p = frame.planes();                ─┐
   show(p.cells.length);                   │    `p` is alive                a store here
   total = total + p.cells[0];            ─┘                                disqualifies
   frame.resize(9);                             after the last read         harmless
  ```

  A life is counted in whole statements, so `f(p, replace(h))` keeps `p` alive until
  the call. A `match` that is a whole statement, or the whole value of a `let` or a
  `return`, counts the statements of its arms like the branches of an `if`, and a name an
  arm binds lives in that arm only. A life is longer than the text suggests in two places: a name read in a loop
  that does not declare it lives until that loop ends, and one a `defer` reads lives
  until the body ends (`caller_reach/name_lives.rs`). A pointer has no life to follow,
  so the name whose address is taken loses its view, and no other name does:

  | Written while `p` holds a view of `h.part` | `p` |
  |---|---|
  | `let at = &p.value; replace(h); *at` | loses the view, when the function may replace `h.part` |
  | `let at = &n; replace(h); *at` | is judged by its own reads alone |

  A view a loop iterates, and one a caller lends, have no name to follow: any store the function may reach counts.

A held view no store reaches while it is alive leaves the field eligible, so the
displaced buffer is released. Any doubt keeps the field disqualified and the buffer
leaks.

The calls the function makes are the ones the call graph names, so a callee that is
only a reader keeps the field eligible too.

The value is followed through the constructs that select it. A `c ? h.data : x`, a
`match` arm, an `a ?? h.f` and a block tail are each read leaf by leaf. Casts around a
leaf or a branch are peeled (`HirExpr::value_leaves_through_casts`).

So a field reached on one branch escapes, and a `return c ? self.a : self.b` makes the
function an accessor of both.

The same leaf classifier answers the store's own question. `m.cur = make(1)` stores
`make(1) as T | null`, and the producer is read through that widening (`peel_casts`).
So a call that hands its result over keeps a nullable owner field eligible.

A viewed array of owned elements is freed bare even when no slot is read by name,
since a slot read through the accessor's result is invisible to the written-never-read
scan. A viewed field needs no guard on the stored value: a view of the old buffer
stored back into the field is a store that does not move a unique owner in, which
disqualifies the field, and a call that merely reads it runs while the buffer is live.

A displaced **array** is the one value whose elements the proof does not carry. It
says the *buffer* is single-owner, not the slots: a slot read can move an element
into another owned buffer (the grow idiom `bigger[i] = old[i]`, where the old
buffer is then overwritten), and no pass tracks a move at element granularity.

- When the field's element cleanup would release a slot the move already handed on
  (`ArrayElementCleanup::releases_a_moved_element`: `FreeString`, `DtorThenFree`,
  `TraitObject`, `ValueDtor`, `FreeBuffer`, `CancelTask`, and `WeakDec`, whose move has no matching increment), the reclaim
  asks `elements::element_reclaim::FieldElementOwners::among`, the scan a store into
  one slot is judged by.
- A field whose objects no body takes out of their slots keeps the walk. A name that
  dies with the call (`let k = self.kids[i]; return k.v;`) takes nothing out.
- Every other field is freed **bare**: the buffer goes, its elements are
  abandoned. That is a leak, and it is the direction to be wrong in.

Inside a **constructor**, a field's first store displaces nothing, because the slot
holds what `zero_init` left. A store releases only when an earlier store to the same
field sits in the body's own statement list. That covers a field initialiser that
the constructor assigns over. The "same field" is a place, so it carries the
receiver: only a store through `self` is about this object's `zero_init` value, and
no other store marks the pair as stored.

| Receiver, in a constructor | The first store |
|---|---|
| `self` | fills the field: nothing to release |
| a parameter (`parent.next = …`) | releases what the field held: the argument was built before |
| anything else | a declared leak (`NotSelfReceiver`): it may name the object being built |

"Nothing displaced" is filed as `StoreReclaims`, a store releasing nothing, only when
no store of `self` reached the field before in any position and the field is the
constructor's own class's. A base field, or one a branch already stored, may hold a
value: that store is a declared leak (`EarlierWriteUnplaced`), never a silent one.

### A `Shared<T>` field

A strong handle field is not `field_plan`'s (its `NotEligible` covers refcounted
slots): every value that reaches it arrives with a count of its own, raised by
`refcount_balance` for an alias or brought by a fresh value, so the field always
holds one. `reclaim::shared_reclaim` releases it, the way it releases a `Shared<T>`
local's:

```
h.cur = v;   ──►   let old = h.cur;  h.cur = v;  dec(old);
```

The value is computed before the release, so a right-hand side that reads the field
(`h.cur = share new Node(h.cur.v + 1)`) sees the old object, and one that raises leaves
the field holding it. A nullable handle (`Shared<T> | null`) takes the same path; the
decrement skips a null.

| Store | Released |
|---|---|
| a receiver that reads again without acting (`HirExpr::is_readable_twice`): a name, also one a test narrowed, a field chain, a payload view of a handle, a slot at an arithmetic index | yes |
| a receiver that runs a call, or follows a pointer | no — reading it twice would run it twice |
| a slot's first fill, as `FieldStoreRule::displaced_by` reads it (a constructor's own field, a container `ctor_inline` spliced into the body) | no — the slot holds no value yet |

The statement between the snapshot and the release is walked like any other. It is there
that a flagged name the store gives away is marked, once
([`drop-flags.md`](drop-flags.md)): the detour adds the two statements around the store
and nothing else.

`FieldStoreRule` is asked through two doors, `displaced_by` (asks, records
nothing) and `record_store` (the store ran), so the owned-field reclaim above and
this one read one answer about whether a slot holds a value.

### A `Shared<T>` local

`p = V` takes the same three statements while the exit still owes `p` a release. The value
decides whether the store may release what it displaces.

| `V` | Whose count | Old object |
|---|---|---|
| `share new T(…)`, `share b`, `upgrade w`, a call, a wait, `null` | its own (`HirExpr::arrives_with_a_count`) | released |
| a branch whose every path is one of these, or an alias raised in place | its own (`branch_owns_its_count`) | released |
| a read of another handle (`p = q`) | raised by `refcount_balance`, which also releases the old one | released there |
| anything else | unknown | left to leak |

## Local reclaim

A store into an owned local ends one **generation** of its value and begins the next
(`reclaim/store_generation.rs`; moving the name onto the backing a store from another
local joins is `reclaim/store_rebind.rs`). `s = V` settles three questions, in this
order, and a case nobody can prove keeps leaking and never releases a value twice.

A local declared at `null` that some store makes the sole owner of its value files its
release at the declaration (`bindings::null_start`,
[`drop-flags.md`](drop-flags.md#drop-flags)), so the first store into it displaces a
`null`.

1. **Who owns the old value.** When `s` is its sole owner at this store (the floor
   or a flow site, below) the pass prepends `mk_dec_stmt(s)`. This is the same
   origin-aware cleanup the local gets at scope exit, so the statement frees the
   superseded buffer with the right shape: a `DropArray` reads the header and the
   tier. The statement is **built before the
   ledger moves `s`**, because after `s = c` the plan the ledger holds for `s` is
   the plan of the storage it just joined. A name that is only an alias of another
   name's release (`holder(s)` is not `s`) releases nothing.
2. **Where the new value's release lives.** `s = c` puts both names on `c`'s
   backing, and the release stays with `c`... unless `s` outlives `c`, the two
   are filed alike (same plan, same type or its nullable form, `c` holds the release,
   neither is withheld), and one static verdict holds on every path (below). Then it
   **passes to `s`**: `c`'s block closes first, and a release left there frees a
   buffer `s` still reads. This is the grow loop: `buf = bigger;` as the last
   word of the loop body. When `c` only reads what another name of its block holds
   (`let made = mk(); let c = made; s = c;`), the release that passes is the one of `made`.
3. **Where the release runs.** It depends on what computes the new value, and
   there are two orders, never a third:

   | The new value | Order | Why |
   |---|---|---|
   | a read of a name (`s = c`) | `release(old); s = c` | a read cannot raise and cannot read what it displaces. A call that hands a name back can do both, so it takes the order below |
   | anything else (`s = f(s)`, `s = new T[n]`, `s = g()`) | `let old = s; s = V; release(old)` | `V` sees a live buffer, and a `V` that raises leaves `s` holding what it held, so scope exit releases it once |

   The second order is the one a displaced field gets (`fields/snapshot.rs`; both
   bind the temp through `Walker::snapshot_into_temp`). A value that reads `s`
   (`s = f(s)`, `s = new T[s[0] + 1]`) is released that way only when it is an
   allocation or a call handing its result over: a call that may return its
   argument would be released as the value it just produced.

   The statement after the store is parked in the `store_epilogue` field of `Walker`. The
   statement walk splices it after the store; a store that is a block's tail
   makes `finalize_block_tail` run the store ahead of the frame's exit entries
   and put the release right behind it.

**The order of the calls.** One statement holding a store runs these steps
(`walk/stmt.rs`), and each reads what the one above it settled:

```text
 s = V;
  │
  ├─► flag_moves_before          mark the flagged names V gives away
  ├─► note_own_moves             a name handed to a callee stops owing its release
  ├─► stamp_throwing_calls       snapshot what a raise inside V must release
  │
  ├─► defuse_realiased_assigns   the stores nested in V, and the names lent to one
  │      StoredNames::of ─┬─ exactly one name ──► rebind_stored_name
  │                       └─ one of several ────► lend_owners_outlived_by
  │      either way: note_reached_by_store, what the name reads from here on
  │
  ├─► reclaim_reassigned_local   the store the statement is
  │      ├─ settled elsewhere ─────────► nothing
  │      ├─ s owns the old value alone ─► release_displaced_here ──► rebind_stored_name
  │      └─ otherwise ─────────────────► leave_displaced
  │
  ├─► flagged_store              the release a drop flag guards
  ├─► rearm_after_hand_release, rearm_caller_owned_store
  ├─► handle_field_store         the owned field the store displaces
  └─► reclaim_element_store      the object an array slot displaces

 emitted:   let old = s;   s = V;   release(old);
            └─ ahead ──┘            └ store_epilogue ┘
```

The two steps share one entry. `defuse_realiased_assigns` moves the names of nested
stores; the store a statement or a block's tail *is* is moved by
`reclaim_reassigned_local`, after its own release is built. The node is asked for
its shape, not its id, so a nested store sharing the statement's id is still moved.

### One verdict for every path

Whether the stored value reads the local it overwrites is `HirExpr::contains_read_of`; the one walk the local reclaim reads is `reclaim/reclaim_scan.rs`.

The walk visits a loop body or a branch once, so the verdict of step 2 is emitted
once and must hold on every path to `s`'s exit, including the paths that skip the
store (`TransferEvidence::verdict`).

| The store | `s`'s old value | Release of `c`'s value |
|---|---|---|
| a statement (or tail) of `s`'s own block | any | passes: no path reaches `s`'s exit around it |
| under a branch or in a loop body | `s` owned it alone | passes: a path that skips the store leaves `s` releasing a value only it held |
| under a branch or in a loop body | only a name of the store's own block still reaches it, and `c` is declared there too (`{ let t = s; let c = mk(); s = c; }`) | passes: `t` inherits the old value, and a path that skips the store has neither `t` nor `c` |
| under a branch or in a loop body | only names of blocks that have ended reach it (`if (k) { let c = mk(); s = c; } else { let d = mk(); s = d; }`: `c` is over when `d` is stored) | passes: nobody is left to read the old value |
| under a branch or in a loop body | a name declared outside that block reaches it (`let b = s`), or `c` is | stays with `c`, or neither when `c`'s block ends before `s`'s: the other name inherits the old value, and a skipping path would release it twice |
| nested inside a larger expression | any | stays with `c`, or neither when `c`'s block ends before `s`'s: it may sit under one arm |

`let b = a; while (..) { let c = new T[n]; a = c; }` is the fifth row. `b`
inherits the first buffer, and `a` reads the last `c` once the loop has ended, so no `c`
is released ([below](#a-value-of-an-inner-block-taken-by-an-outer-name)).

### Owners that trade their values

`let t = a; a = b; b = t;` moves no release. Each of `a` and `b` held one buffer
before the three statements and holds one after them, so "each releases what it
holds" is true whether the body ran or not, and on every turn of a loop.

`reclaim/exchange.rs` reads the run of stores, and `ReleaseLedger::settle_leading_exchange`
proves it: the names that hold a release end on the backings they started from, one each.
The run must be consecutive statements that each store a bare local into another, so
that nothing between two of them can raise or leave the block.

| The run | Verdict |
|---|---|
| a swap, a rotation of any length, a temporary declared inside or outside the loop | settled: the ledger moves the names, and no release passes |
| a statement between two of its stores (`a = b; f(); b = t;`) | refused: an exit there would see `a` and `b` on one buffer |
| a store that only copies (`let t = a; a = b;`) | refused: `a` and `b` end on one buffer |

A refused run is read one store at a time.

### A loop that leaves two owners on one storage

A loop body is walked once, as its first turn. After `a = b;` the second turn starts with
both names on `b`'s storage, and an exit written above the store would release it twice:

```
 for (..) {                 turn 1              turn 2
     if (..) { return; }    a─►A   b─►B         a─►B   b─►B
     a = b;                 release A, B        release B, B
 }
```

`a` is a **mixed owner**: which storage it holds depends on the turns that ran. Its release
moves out of the loop's reach before the body is walked, to a snapshot no store writes. So
does the release of `b`, whose storage `a` may hold:

```
 let held_b = b;  let held_a = a;
 for (..) {
     if (..) { release(held_a); release(held_b); return; }
     a = b;                                  // `a` and `b` release nothing
 }
 b = make();                                 // B stays with held_b, `a` may read it
```

| Step | Who |
|---|---|
| read the stores between names of one turn: body, update, test, and an argument a call hands back | `reclaim/turns/stores.rs` |
| name the mixed owners, and whose storage each may hold | `ReleaseLedger::owners_mixed_by_turns` |
| say which values may leave the body | `reclaim/turns/leaving.rs` |
| hand each release to a snapshot, or give it up | `Walker::hold_apart_ahead_of`, through `hand_release_to_snapshot` |

| The loop | Mixed owners |
|---|---|
| `a = b;`, under a branch, in a `while`, in a nested loop | `a` |
| `a = b; b = c;` | `a` and `b` |
| a swap or a rotation | none: each owner holds one storage on every turn |
| the same, through a name read **ahead** of the loop, or with a statement between its stores | every owner it writes |
| `let c = mk(); a = c;` | none: `c` is bound again on each turn |
| `a = c ? mk() : b;` under a drop flag of `a` | none: the flag says at each exit whether `a` owns what it holds |

A snapshot releases its storage at every exit of the owner's block, so none is taken when
that storage may leave the body another way:

| No snapshot when | Then |
|---|---|
| the mixed owner, or a name read from it, is given away, dropped, returned or thrown | neither it nor the owners it may hold release: it may leave with their storage |
| the owner is declared by the `for` header | it releases nothing: nothing ahead of the loop can read it |
| the body is a machine, or the owner it may hold carries a drop flag | it releases nothing |

What nobody releases leaks ([7. Lent on some paths](withholdings.md#7-lent-on-some-paths)). A
loop under an `if` or a `try` is asked about twice: around that statement, where a snapshot
has a place in the owner's block, then at the loop.

### A value of an inner block taken by an outer name

```
 var a = p;                      // `p` is the caller's: `a` releases nothing
 for (..) { let c = make(); a = c; }
 return a[0];                    // reads the last `c`, whose block has ended
```

The release of `c` passes to `a` when `a` can run it on every path. When it cannot, `c`
keeps none either (`Walker::lend_owners_outlived_by`): its block ends first, and the
release would free what `a` still reads. The value leaks.

```text
 {                                    a's block ─────────────────────────┐
     let c = make();                  c's block ──────────┐              │
     a = yes ? c : make();            a may read c        │              │
 }                                    release(c)?  ◄──────┘  no: lent    │
 a.v                                  still reads c's object             │
                                      ◄──────────────────────────────────┘
```

The value need not be spelled as a name. `StoredNames::of` reads every store of the
statement against what each callee hands back, and sorts it:

| The store | Read as | What follows |
|---|---|---|
| `a = c`, `a = c.me()` when `me` returns `self` | exactly `c` (`CalleeReturns::local_that_is`) | the name moves, as above |
| `a = yes ? c : make()`, `a = pick(c, d)`, `a = yes ? c.row : e` | the storage of one of several names, or a part of it (`locals_reached_by`) | each of those whose block ends before `a`'s releases nothing (`lend_owners_outlived_by`) |
| `a = make()` | nobody's storage | a new value |

A name that held nothing before the store (`var a : T | null = null`) leaves nothing
behind, and reads another's storage from there on all the same.

**The owner may be several names away.** The names a store reads are followed to every
name they were themselves read from, by the relation the exits use
([Pointing into](../../ownership-engine.md#pointing-into-the-reach-relation)):

```text
 { let t = make();
   let u = yes ? t : make();        u ──► t
   let w = u;                       w ──► u ──► t
   a = w; }                         a reads w, so u, so t:  t ends first, t is lent
```

A store changes what its own name reads, for the stores after it
(`Walker::note_reached_by_store`):

| The store of `u` | Afterwards `u` reads |
|---|---|
| `u = v;` in the block that declares `u` | `v`, and nothing it read before |
| `if (c) { u = v; }`, a turn of a loop, `f(c && (u = v).ok)` | `v`, or what it read before |

A name read from `u` before the store still reads what `u` held then (`Reach::rebind`).

### An array literal is not a second name

`a = [mk(), mk()]` lowers to a block that allocates a buffer, fills it and ends
in the block's own binding. That binding is gone once the block has yielded, so
the store is a new value and not a rename: `a` holds the buffer alone, and owes
its elements at the next store and at the end of the body
(`HirExpr::stored_local`). A block that ends in a name from outside, or that
hands its buffer to one, still counts as that name.

The rule is the same behind a branch, in a loop and in a call's argument: a reader that
asks which names a value may be is answered the literal's block itself, never the name
inside it (`HirExpr::value_leaves_through_casts`).

### A second name inherits the old value

`let b = a; a = mk();`: the store's value is not a name, so nothing moves `a`
onto another backing, and `b` still reaches the old one. When nothing releases
the old value at the store and the store is a statement of `a`'s own block,
`reclaim/alias_handoff.rs` (`hand_displaced_to_alias`) settles both values:

1. `a`'s filing on the old backing is withdrawn;
2. `b` files the old value's release in **its** declaring block, through the
   filing door (`file_release_in`), under the plan the old value had;
3. `a` is rebound to fresh storage and files its new value through the re-arm
   door (`ledger/rearm.rs`, see [`ledger.md`](ledger.md#a-store-that-re-arms-a-release)),
   as a `let` of that value would: a value no producer proves this body obtained
   earns no release.

The site decision is the store's `HandedOn`. A store under a branch or in a loop
is refused: a path that skips it would leave `a` holding the value `b` now
releases. A strong `Shared<T>`, a flagged name, a withheld backing or a heir of
another type refuses too, and the old value leaks as before.

### The floor

`reclaim::local_reclaim::eligible_reassigned_locals` is flow-insensitive. A local qualifies
when all of these hold:

- it has a reclaimable owned type (`bindings/reclaimable_ty.rs`): a dynamic `T[]`, an
  owned object, a `Trait`, a struct with a teardown, or an **owning enum** — one
  with a payload field that owns a resource, whose payload the store displaces and
  whose release is the tag-keyed `DropEnumPayload`;
- its initialiser is a fresh allocation (an enum constructor is one when every owning
  payload operand is: a `Shared<T>` operand always is, its count being balanced by
  `refcount_balance`; a read of a borrowed object or string is not);
- it is reassigned at least once;
- no value [read out of it](#a-value-read-inside-what-a-store-displaces) has a name;
- no move or alias takes its value out — a store, an argument any party keeps
  past the call (the callee, a container it fills, the frame of a
  machine callee: `OwnershipFacts::holders_of` whole, the widest answer the move
  collector gives), an aggregate operand (struct, array, tuple, enum payload,
  concat slot), a retaining constructor argument or the operand a `share`
  consumes, stated once in `reclaim/aliasing.rs` and read by both stages;
- every assigned value owns what it holds (`owns_result`): an allocation, an array or a
  struct literal over storage of its own, a choice between such values, a `null` (which
  supersedes a value without taking one), or a call whose callee hands its result over;
- no assigned value is a huge-tier (mmap) allocation, since the free would use the wrong
  allocator for it (`wrong_tier_def`).

`field_plan` asks the same question of a stored value, through the same
[provenance walk](../../ownership-engine.md#whose-a-value-is).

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
- **Shapes covered:** linear code, `if`, a `match` whose value nothing reads, the four
  loop forms, `break`,
  `continue`, the bulk array statements and nested blocks. `break` reaches the
  loop's exit and `continue` its header; a `do`/`while` is read header-first,
  an extra path that only joins one more state. `try`/`catch`, `synchronized`,
  `defer`, a cleanup statement, a `for` update that touches a candidate (the
  `continue` edge skips the update's node), or a candidate inside
  intra-expression control flow makes the pass fall back to the floor.
- **Iterated buffer:** a `for-of` holds what it walks for its whole run, so a
  bare candidate as the iterable is aliased at the header and no store inside
  the loop frees it.
- **Reclaim point:** each store where the slot is `Unique` on entry. Sites are keyed
  by the assignment's node id (`flow_extra_sites`). The in-state is read back through
  `dataflow::arriving_at`.
- **Non-convergence:** a solve that does not converge yields no site at all.
  `Solved::trusted` returns a fixpoint and nothing else.
- **Positions:** a statement-position store (`s = V;`) and a tail-position store
  (`if { s = V }`) are both reclaimed.
- **Fresh values:** a slot is defined fresh by an allocation, by a call whose callee
  hands its result over (`HandOvers::fresh_values`), and by a **transfer**
  (`HandOvers::transfers`): an `s = c` that is the last word on `c` on its path,
  where `c` was declared earlier in the same block from an owning value and every
  place `c` escapes is such a store (`reclaim/store_transfer.rs`). Two positions
  qualify: the last statement of that block to mention `c`, and a store in an arm
  of one of its `if` statements when the arm mentions `c` no more and never falls
  through (`if (..) { buf = bigger; break; }`). After a transfer `s` owns what `c`
  owned, so the next store of a loop may release it.
- **Moved out later:** a local whose value moves out (an `own` argument, a
  retaining constructor) is a candidate like any other. Its move is an escape the
  analysis places, so a store ahead of it displaces a value only `s` holds and one
  after it does not; the move collector's set is not consulted, for the candidate
  or for a transfer's source (the collector counts the transfer itself as a move
  out of the source's block). `buf = bigger` in a growth loop before
  `return new Bytes(buf, used)` releases each buffer it outgrows
  (`tests/samples/compile_pass/memory/grown_buffer_handed_to_an_owner_releases_each_superseded_buffer.axle`).
- **Guard:** the walker releases at a flow site only when `s` holds the release of its
  backing, or holds none only because its value moves out later
  (`Withheld::MovedOut`, no other name on it): the site proves the displaced value
  reached no escape, so it is still `s`'s alone. A transfer the walker declined
  (plans or types differ, the source lives in a block that outlives the target)
  leaves the source holding it, and the next store of `s` releases nothing.

Candidates are the locals with a reclaimable type and a fresh initialiser whose
assigned values never cross the huge-tier boundary, aliased ones included. The
flow pass refines them per store, and the floor's conditions are asked differently:

| Condition | Asked by the flow sites? | Why |
|---|---|---|
| `non_fresh_def` | no | it describes a store's out-state (the slot may become an alias), not the value the store displaces; `y = x` says nothing about the buffer `y` held until then, which is what a reclaim frees |
| `wrong_tier_def` | yes, for every shape | the free shape comes from the declaration's plan, so a store that crossed the huge boundary would use the wrong allocator |
| A store whose value reads the local (`s = new T[s[0] + 1]`) | a site like any other | the walker releases it after the store, from a snapshot, when the value is an allocation or a hand-over call |

## An object with a destructor

An object with a destructor stored into a reassigned slot keeps the slot's
declaration in the same tier (`escape::collector`, `keep_declaration_with_stores`).
The store may be a fresh allocation or another local declared with one: an alias
of a value no allocation of the body leads to carries nothing to follow, and the
declaration stays promotable.
Where that tier is the arena, nothing is released at the store: each object
registered its destructor at its allocation, and the rewind drains them newest
first.

| Body | Tiers | Destructors run |
|---|---|---|
| `let p = new T(1); p = new T(2);` | both arena | at the rewind: `2`, then `1` |
| `let p = new T(1); let c = new T(2); p = c;` | both arena | at the rewind: `2`, then `1` |
| `let p = new T(1); while (..) { let c = new T(i); p = c; }` | `p`'s declaration and each `c` off the stack | every object once, at the rewind |

The reclaim never runs a destructor for a stack object it displaces: a rebound
stack declaration files no release (`stack_alloc_class_with_dtor`), and a release
built from the slot's type alone would free a stack address. The walker holds no
record of which declaration was a stack object, so a release there needs that
fact carried to it first.

## String accumulators

A string accumulator is reclaimed by the same store decision as any owned local,
`reclaim_reassigned_local`. The accumulator set is its proof of sole ownership in
place of the floor and the flow sites, and the store files `StoreReclaims` like
any other released store. `reclaim/string_reclaim.rs` owns the set, the
scope-exit release of the final value — filed through the one door as this body's
acquisition, `file_release_acquired(.., ByType)`, so a hand release of the
accumulator withholds it like any other — and the returned copy.

- **Qualifies:** a **string accumulator**. The predicate
  `hir_analyses::memory::string_accumulator` states the rule once
  (`Usage::is_accumulator`): exactly one declaration, declared from an owning
  initialiser, at least one owning store, every write an owning store, every read
  either a copy or the whole returned value, and no closure capture. The body must
  also not be carried, launch a task or build a lambda.
- **In a machine** the snapshot and the accumulator are two frame fields naming one
  buffer while the new value is waited for. Neither is on the frame's release list
  then ([`../machine-lowering.md`](../machine-lowering.md)), so a frame torn down
  inside that wait loses the buffer rather than freeing it twice.
- **The nullable lift:** a `string | null` local qualifies by the same rule, with
  `null` and a `NullableWrap` of an owning value counting as owning. The release
  skips a null, so the store that displaces the initial `null` frees nothing. The
  snapshot and its `StringFree` keep the local's nullable type. This is what owns
  the copy a handler stores into a nullable declared outside its `try`
  (`kept = e.message`; [`../../../memory/runtime/propagated-exception.md`](../../../memory/runtime/propagated-exception.md#a-handlers-message-kept-in-a-nullable)).
  A nullable read through `??`, `?.` or `!` is a view the predicate does not follow,
  so it stays unreleased.
- **Rewrite:** at each store, `let old = s; s = V; StringFree(old)`: the snapshot
  path `release_over_snapshot`, whose release `mk_dec_stmt_over` shapes from the
  local's type. The final value is registered for a scope-exit `StringFree` when
  the accumulator is declared. The new value is computed first, so `s = s + s`
  reads the old buffer before it is freed.
- **Otherwise:** any other read, write, capture or launch leaves the
  local alone.

## Limits

| Item | State | Where it would plug in |
|---|---|---|
| A field store that `field_plan` declines (an aliased field, a non-unique store) | Designed to leak. The old value is not released. | `field_plan` eligibility, once the aliasing fact is provable |
| A reassignment whose value is not a direct fresh allocation, an owning call or a transfer, or whose function has unmodelled control flow or a non-convergent solve | The superseded value leaks. The floor and the flow pass both decline. | `local_flow`'s shape coverage and the `local_cfg` bridge |
| `s = c` where `s` outlives `c` but the two are filed differently (another plan, another class) | Nobody releases `c`'s value when `c`'s block ends before `s`'s: it leaks, since `s` may still read it. | a transfer that re-files `s` under `c`'s plan |
| `s = c` under a branch or in a loop, where another name reaches `s`'s old value | Nobody releases `c`'s value when `c`'s block ends before `s`'s: it leaks, since `s` may still read it. | a release conditional on the store having run |
| A store whose value is another local that is read again afterwards | The release passes to `s`, but the displaced value is not proven unique, so it leaks. | a liveness fact on `c` |
| A loop that stores one owner into another where no snapshot can be taken (the table above) | Nobody releases the storages the turns may mix | a flag that says which storage a name holds |
| A string accumulator that is captured, launched or read in another shape | Left alone, so each superseded string leaks | the `string_accumulator` predicate, and a per-store release that covers those reads |

## See also

- [`ledger.md`](ledger.md): the filing door, `BeforeFieldStore` and the reassignment rules these releases use.
- [`elements.md`](elements.md): the element store, the other place a store reclaims.
- [`../drop-insertion.md`](../drop-insertion.md): the index and the combined limits.
