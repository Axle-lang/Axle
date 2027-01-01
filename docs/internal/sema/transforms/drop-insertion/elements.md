# `drop_insertion`: element reclaim

Part of [`drop_insertion`](../drop-insertion.md). This page answers one question: when
a store overwrites an element of an array whose slots own objects, which object is
released mid-scope, and when is the displaced object left to leak. The field and
local reclaims are on [`reclaim.md`](reclaim.md). It also holds the **teardown proof**: which
buffers have slots their scope exit may release.

## In the code

Paths are under `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/`.

| Question | File | Entry point |
|---|---|---|
| Are a buffer's slots solely owned at teardown? | `elements/elem_ownership.rs` | `ElementFacts` |
| May a slot take a value over? | `elements/slot_values.rs` | `SlotValues::moves_in` |
| Which appearance disqualifies a buffer? | `elements/elem_disqualifier.rs` | the appearance walk |
| May a store release the displaced object? | `elements/element_reclaim.rs`, `elements/reclaim_proof.rs` | the two candidate sets |
| May a body lose an object it still reads? | `elements/element_losses.rs` | `OwnershipScan::places_refused_by` |
| Does a call keep nothing of an array? | `elements/lent_array_params.rs` | `LentArrayParams::lends` |
| Where is the release emitted? | `walk/element_store.rs` | `Walker::reclaim_element_store` |
| Does a callee hand back owned slots? | `elements/owned_array_producers.rs` | `OwnedArrayProducers` |

## Element reclaim

A store into an element of an owned-object array ends one object's lifetime in
the slot and begins the next. `walk/element_store.rs` prepends a `ReclaimSlot`
before the store — the same statement the collection mutators use — so the
displaced object is released through the `ArrayElementCleanup` shape the
teardown walk would use.

A slot holding a **struct** whose fields hold storage owes the same release, on
the slot itself (`ArrayElementCleanup::ValueDtor`): the buffer's teardown runs the
struct's destructor on each slot's address, and an overwriting store runs it on the
slot it is about to write. A value stored into such a slot is a unique owner when
it is a call proven to hand its result over, or a literal whose fields hold only
storage obtained at that literal, on every path that yields it. A field asks it as a local
does: `shelf.rows[0] = Row { numbers: new i32[4] };` frees the numbers of the row it replaces.
Guard: `elements/struct_slot_tests.rs`.

A slot of a local **`T[][]`** holds a buffer, and owes the same release once the
binding is proven the one route to it (`ArrayElementCleanup::FreeBuffer`, under
`ElementOwnership::buffers`): the teardown frees each non-null inner buffer, and an
overwriting store frees the one it displaces. A fresh `new U[n]` or an array literal
is the unique owner a slot takes; the inner buffer's own slots are judged with no evidence, so a
`Shared<V>[][]` keeps no walk. A class field or an enum payload never grants the
evidence: a `drop()` may free its rows by hand.

A slot of a local **`Future<T>[]`** holds the number of a task, and owes the task to be
given up (`ArrayElementCleanup::CancelTask`, under `ElementOwnership::tasks`). A launch is
the unique owner a slot takes. A wait on a slot (`HirExpr::waited_handle`) asks the task
and leaves the slot its number, which names no row once the task was awaited. A slot
passed to a call disqualifies the array: who keeps a pointer is known of every callee, who
keeps a number is not.

The uses that leave a buffer the only route to its elements are an allowlist, and everything else refuses:
a statement-position store of a unique owner, `arr.length`, a field read or written through a slot
(`arr[i].f`, `arr[i].f = v`), a scalar read or written through the buffer a `T[][]` slot holds (`arr[i][j]`,
`arr[i].length`, `arr[i][j] = v`), an element lent to a parameter proven to keep nothing, and the whole
buffer [lent to one](#an-array-lent-to-a-function). The stricter reclaim proof clears that last lend
unless [the callee may replace the objects](#a-store-after-the-lend). It also clears a scalar read or written
through a buffer an element holds (`arr[i].buf[k]`, `arr[i].buf.length`, `arr[i].buf[k] = v`, or the slot's own
buffer `arr[i][k]`, `arr[i][k] = v`), and a store at an index that is arithmetic over names and literals.

The lend of a whole buffer is decided in one place, `LentArrayParams::lends`: the callee keeps neither
the buffer nor one of its objects. Each walk only asks whether the argument is one of *its*
candidates (a `LocalId` for the teardown walk, a `Place` for the reclaim walk), so the two proofs cannot
conclude differently about the same array. What a slot takes over is also one answer (below). The walks share no
other row table: the reclaim walk is keyed by `Place` and refuses more (a second name, a storage-naming projection),
so the rest they share is the list of HIR kinds neither has a row for (`elements/unrowed_kinds.rs`).

### What a slot takes over

`SlotValues::moves_in` answers for the three readers: a store judged at teardown, a store that releases what it
displaces, and an element of a literal. It is the answer a field gives of what it stores, with what is particular
to an array beside it.

```text
 the value written                       the slot is its only holder
 ───────────────────────────────────    ────────────────────────────────
 new Node(), null, make()                yes: made here, nothing, handed over
 t, own p                                when nothing else reads the name
 c ? new A() : make(), match …           when every choice is
 Pair { left: …, right: … }              when every part is
 [new Node(), make()], a row             when every value of the row is
 other[j], h.node(), a copied row        no: the array is refused
 a + b on strings                        no: released elsewhere
```

### An array laid out in the frame

A literal bound without a `T[]` annotation is a `T[N]`: its slots lie in the frame, with no buffer to free
and no length header to walk. It is asked the same proof, and its release is one `ReclaimSlot` per slot,
as many as its type counts (`walk/inline_elements.rs`).

```text
 let a = [new Node(1), make()];        a : Node[2]

 frame   ┌──────┬──────┐
         │ a[0] │ a[1] │
         └──┬───┴──┬───┘
            ▼      ▼                   at every exit of the scope of a:
          Node   Node                  ReclaimSlot(a[0]); ReclaimSlot(a[1]);
```

| The binding is | Its slots |
|---|---|
| proven the only holder of what its slots hold | released at every exit of its scope |
| a copy, `let b = a` or `let b = c ? a : d` | left to the arrays it names: `b` holds the same objects, and cannot be written |
| `drop b[1]`, `return b[1]`, `b` a copy | nobody: the object would leave the slot of `b` and stay in the slot of `a` |
| anything else | left, and the decision journal says `SlotMayHaveAnotherOwner` |

An object that had a name before it went into a slot is the array's from there, and only for a proven array:
an unproven one releases nothing, so the name keeps its release (`elements/placed_names.rs`). The slot is a
door like a stored field's ([Drop flags](drop-flags.md)), so a path that never builds the array releases the
object by its name.

```text
 let n = make();
 let a = [n, make()];      a proven         ─►  a releases both, n nothing
 let a = [n, h.lent()];    a not proven     ─►  n releases its object, a nothing
 if (c) { let a = [n]; }   a proven         ─►  a releases it when c, n when not
```

The rows of a `T[N][M]` are laid out one after the other in the same storage, so they have no release of
their own: the slots released are those of the rows, and a store or an exposure through a row is judged on the
whole array (`HirExpr::enclosing_array`).

```text
 let g = [[a, b], [c, d]];             g : Node[2][2], one storage of four pointers

 g      ┌───────────────┬───────────────┐      InlineSlots { Row(InlineSlots { Value(…) }) }
        │ g[0]          │ g[1]          │      ReclaimSlot(g[0][0]); ReclaimSlot(g[0][1]);
        │ [0][0] [0][1] │ [1][0] [1][1] │      ReclaimSlot(g[1][0]); ReclaimSlot(g[1][1]);
        └───────────────┴───────────────┘
 g[1][0] = new Node(5)                 g still the only holder; what the slot held is left
 g[0] = g[1]                           two rows name the same objects: g is refused
```

`SlotTables::inline_slots` (`hir_passes/memory/slot_tables.rs`) chooses the release by the element's type, with the
`ArrayElementCleanup` a dynamic array of the same element uses. The texts of an array are the
analysis of strings' own.

A dynamic array whose buffer is freed and whose slots are not files the same line, once per
array (`Walker::note_slots_left`, told by `release_audit::report_slots_left`).

What makes a buffer whose slots owe that walk is a fact about the **binding**,
and it is asked wherever the binding receives its value:

- an initialiser that allocates here, comes from a callee proven to hand back a
  fresh array whose slots nobody else owns, or is the block an array literal
  lowers to (`{ let t = new P[…]; t[0] = new P(); t }`, where the temp owes no
  release of its own), or a heap literal (`Trait[]`'s `HeapArrayInit`)
  whose every element is a fresh allocation or a clean temp the literal alone
  takes over (`ElementFacts::clean_temps`);
- a binding that **declares no value** and is filled by a store —
  `var all : ProcInfo[]; all = list();`. `elements/deferred_buffer.rs`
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
- a scalar field of a slot's object, at any depth (`arr[i].v`, `arr[i].part.v`);
- a write of one of its fields through the slot (`arr[i].v = …`);
- a scalar read or written through a buffer a slot's value holds (`arr[i].buf[k]`,
  `arr[i].buf.length`, `arr[i].buf[k] = …`): the buffer's address is used and dropped
  inside the expression;
- the whole array lent to a parameter proven to keep nothing, when its slots
  hold values (`OwnershipFacts::slots_hold_values`) or objects the callee leaves in
  place (`LentArrayParams`), and the call's result cannot name
  one of its objects: after `let n = first(arr)`, a store into the slot would release
  what `n` names. A launch (`spawn read(arr)`) is no such lend: the task reads the array
  until it is awaited, and a store may run meanwhile;
- a statement-position `arr[i] = <fresh unique owner>`, at an index that reads
  the same twice — a name, a literal, or arithmetic over those;
- for a field, a whole-field store of a fresh, slot-owning buffer:

  | Stored | Slot-owning |
  |---|---|
  | `new T[n]`, a literal every element of which is fresh | yes |
  | `[new T(), held(h)]`, one element of which another holder keeps | no |
  | `pair(k)`, a callee `OwnedArrayProducers` proved to hand its objects over | yes |
  | `c ? pair(k) : new T[n]` | when every value it may be is |
  | `pool.row()`, whose objects stay with the pool, `grown(self.kids)`, which copies them | no |

One read is admitted: `let k = arr[i]` (or the `k` of `for (k of arr)`) bound to a local that cannot escape the
frame (`NamedSlot`). The binding is a borrow that dies with
the call, and the object must stay while the name may be read:

| The array is | The object may be released by | Refused when |
|---|---|---|
| a field | a store into the slot or the field, or the release of the holder, in this body or in one it calls | one of them runs while the name is alive |
| a local | a store of its own body: no other can write its slots | the body stores into the array at all |

The life of a name is the one the views of a field are judged by
(`caller_reach/view_life.rs`, [`reclaim.md`](reclaim.md)):

```text
 let k = h.kids[0];            ─┐
 let part = k.part;             │  `part` lies in the object, so `k` lives as long
 total(k, h.replace());         │  `k` waits for the call: refused
 return part.value;            ─┘
```

So `let k = self.kids[0]; return k.measure();` still reclaims when `measure` replaces
nothing, and `let k = h.kids[0]; h.grow(); …` does once `k` is no longer read.

A displaced **buffer** (`self.kids = bigger`) asks the same question of the whole
program, since its release takes every object with it:

| Somewhere in the program | The displaced objects are |
|---|---|
| `let k = self.kids[i]; return k.v;` | released with the buffer |
| `bigger[i] = self.kids[i]`, `let k = self.kids[i]; bigger[i] = k;` | left alone: they moved |
| `let k = self.kids[0]; self.kids = bigger; return k.v;` | left alone: `k` still reads one |

Every other appearance refuses the place: an element read outside such a binding,
an element passed or returned, a field that names storage (a borrowed view), or
an element store whose value may be an alias. A refused place keeps the teardown
walk and leaks what a store overwrites — never a second release.

"Aliasing" is asked in one place. `program/callee_returns.rs` answers what a call
hands the caller, and a store, a return path and the ledger's acquisition all
read it there. The passes before the walks — `synth_destructors`, `object_sharing`,
`result_alias` — reach it through `hir_analyses::memory::ProgramCallees`, solved by
`solved_returns` without the taken-element refinement: proving less, never more,
which the file's *Which way the early table errs* section states and `drop_insertion`
checks.

- a `Function` / `Method` target resolves to one body and takes that body's
  verdict;
- a `TraitMethod` target names none — the receiver's run-time `__type_id` picks the
  body — so its verdict is the **weakest among every row of
  `HirProgram::trait_dispatch_rows`** for that trait, plus the coercion boxes
  recorded in `trait_box_rows`. One declarer that hands back storage it still
  owns (`return self.kept[0]`) makes the whole trait call unproven; a trait with
  no row, or a row missing the slot, is unproven too, because a call whose
  declarer set is not fully known must not read as a vacuous proof. The rows
  are re-derived (`axle_sema_facts::call::trait_rows::TraitRows`) rather than read off the
  program, because this pass runs before the analysis that fills that field.

The same proof answers two element kinds whose teardown is not a storage
release, because an overwrite still owes the slot something:

- a `Shared<U>[]` / `Weak<U>[]` slot — the displaced value's count is
  decremented (`RefcountDec` / `WeakDec`) through the same `ReclaimSlot` the
  collection mutators use. This is a local array's shape; the field candidate
  set names only object slots;
- a heap class with no `drop()` — the displaced object is freed even though
  there is no destructor to run, in a local array and in a `T[]` field.

The teardown walk also releases the slots of the `string[]` an awaited join mints
(`FreeString`); any other local `string[]` borrows its elements.

Guard: the unit tests of `elements/unique_array_params/tests.rs` and
`elements/elem_disqualifier/tests.rs`.

`element_reclaim` states that rule once and computes two sets from it:
`LocalElementOwners` refines a body's `sole_object_owners`, and
`FieldElementOwners` proves a class's `T[]` field, under the class that placed it, once for the whole
program (an element read in any body refuses it). Both are frozen before the
first body is rewritten.

The local rows only ever refuse a seed, so a body whose `sole_object_owners` is
empty is not walked.

The store's value is first materialised into a pass temporary, so every raising
evaluation (`new Big()`) runs **before** the release: a constructor throw then
unwinds with the slot still owning what it holds. The `ReclaimSlot` that follows
null-skips the slot, and the store itself is a pointer write and cannot raise.
`ReclaimSlot` re-evaluates the index, so the index must be a literal, a local or
a parameter; an effectful index is refused.

## The teardown proof's rows

The proof that a buffer's slots are solely owned (`elements/elem_disqualifier.rs`)
is deny by default: every appearance of a candidate disqualifies it unless a row
below clears it. Enumerating the leaking positions instead would fail open on the
position nobody thought of; asked this way round, `return arr[i]`, `obj.f = arr[i]`,
`spawn take(arr)` and a future variant's shape are all just appearances outside the
allowlist.

| Appearance | Verdict | Why |
|---|---|---|
| `return <candidate>` under `Returns::HandOver` | cleared | the buffer and its slots leave together, and the caller's own proof is what the producer verdict asks about; any other return expression is walked. `return [ held(h) ]` reaches this row as a block that fills the buffer and names it, so the block's own statements are judged first: a lent object stored there leaves the slots to its holder |
| Statement-position `arr[i] = <fresh owner>` | cleared | the store discards its own value, so the object reaches nothing but the slot. As a block tail the object also goes to whatever consumes the block |
| Value-position store (`Assign`) | disqualifies | the assignment's value is the pointer just parked in the slot, so its consumer is a second owner |
| `all = list();` on a binding declared without a value, or `let all = await h;` | cleared | that store is where the buffer arrives; the producer verdict judges its value, not the rebinding rule. For a handle kept in a local, it judges every function the handle may have launched |
| `let k = arr[i]` | cleared | a second name, never a second owner; the binding is not an exposure, and every use of `k` goes through the same rows |
| `look(arr)`, the array lent to a borrowed parameter whose body keeps none of its objects | cleared | the caller holds the array and its objects before the call and after it ([An array lent to a function](#an-array-lent-to-a-function)) |
| Bare candidate in any other position | disqualifies | the buffer leaves the scope, as argument, cast operand, field or returned value |
| Element read outside a cleared position | disqualifies | the object goes somewhere the walk cannot follow; the alias `k` gets the same verdict |
| `arr.length` | cleared | reads the header, never a slot |
| A **part** looked at: `arr[i].f`, `arr[i].f.g`, `arr[i][j]`, `arr[i].f.length`, `pick(arr[i]).v`, `arr[i].f == null` | cleared | the value is used and dropped inside the expression; see [A part of an element](#a-part-of-an-element) |
| A part written into: `arr[i].f = v`, `arr[i].f.g = v`, and `arr[i][j] = v` for a scalar | cleared | the object stays in its slot; an object written into an inner buffer disqualifies |
| A part given away: `h.f = arr[i].f`, `h.f = pick(arr[i])`, `return pick(arr[i])` | disqualifies | the walk releases the part with its element, and the new holder would release it again |
| `let k = arr[i].f`, `let k = pick(arr[i])` | cleared, `k` a second name | every use of `k` is then judged by these same rows |
| Argument `arr[i]` to a non-retaining parameter | cleared | the callee borrows the object for the call; without this row `arr[i].play()` and `println(arr[i].name)` would disqualify every real program, a method receiver being argument 0 |
| Compound store `arr[i] += x` | disqualifies | reads the old slot before storing, an element read in an unexamined position |
| Statement-position `arr = <buffer acquired here>` on a candidate not filled by a store | cleared | every value the name holds is judged by the same rows, and the displaced one is released at the store with its slots; refused afterwards if any `let k = arr[i]` names one of its objects, which would outlive that mid-scope release |
| Statement-position `arr = other`, or `arr = c ? other : third`, between candidates | cleared, one group | both buffers are judged by the same rows, and the ledger says which name releases each ([A second name](#a-second-name)) |
| Any other rebinding of the array or an alias (lvalue `Local`) | disqualifies | the name stands for storage the walk never examined; asked on the lvalue so every present and future assignment spelling is covered |
| Hand `drop arr` | cleared | it is the teardown itself and withholds the scope-exit release, so the walk it lowers to is the only one that visits the slots |
| Hand `drop arr[i]` | cleared | it empties its slot, so the array's own walk finds nothing there and still visits the siblings; the reclaim proof clears the same shape, for a field's array as well (`drop self.items[i]`) |
| Bare candidate handed to an asked `own` parameter, under `OwnArgs::HandOver` | cleared | the call is the end of the caller's story; the question is what the caller gave up |
| `let k = arr[i]`, under `OwnArgs::HandOver` | disqualifies | the second name outlives the hand-over, and the callee releases the object it names |
| `return arr[i]` at a stable object slot of an array the body names (`names_a_slot_of_a_binding`) | cleared | the walk takes the object out of its slot before the teardown ([A returned element](#a-returned-element)); any other spelling of the slot is an element read |
| `let b = arr`, or `let b = c ? arr : other`, `b` immutable | cleared, `b` a candidate too | a second name of the buffer, which `b` alone reaches once `arr` is re-bound ([A second name](#a-second-name)); the two names are judged as one group, so a refusal of either refuses both |

## An array given away on some paths

The rows read the body whole, so a store into a field refuses the array it gives away. Its
release runs under a [drop flag](drop-flags.md#drop-flags) though, and only where the array
stayed:

```text
 let k = new Card[1];
 k[0] = new Card(4);
 if (c) { hand.cards = k; }        flag set: the field holds the objects
 if (!__moved$k) { release(k) }    flag clear: nobody but `k` does
```

`elements/kept_arrays.rs` asks the same proof of a copy of the body where each
[door](drop-flags.md#the-doors) `k` leaves by reads `null` instead
(`bindings/doors_taken_out.rs`). What is left is what the body does with an array it keeps.

| The body also | On the path that keeps the array |
|---|---|
| reads, lends or names an object of it | the objects are released |
| fills a slot with somebody else's object (`k[0] = h.card`) | the slots are left: a leak |
| places a name in a literal of the array, that keeps its own release | the slots are left to that name |

The answer holds for a release behind the flag and for no other: `Walker::owns_its_slots`
asks for both. An array no door of which can be marked has no flag, and keeps its slots.

Guard: `elements/kept_arrays_tests.rs`.

## An array lent to a function

A borrowed array is still the caller's, objects included, unless the function stores one of
them somewhere. Its body tells (`elements/lent_array_params.rs`), read by the rows above, the
parameter standing in for the array.

```text
 var a : Node[] = new Node[2];         fn look(a : Node[]) : i32 { return a[0].v; }
 a[0] = new Node(1);                       │
 a[1] = new Node(2);                       └─ every appearance of `a` is a cleared row
 look(a);  ────────────────────────────►  `look` keeps nothing: `a` stays proven
 }                                         the release at the end walks the slots
```

| The function | The array |
|---|---|
| reads elements, writes their fields, walks the array | stays proven |
| puts a new object in a slot: `a[0] = new Node(7)` | stays proven: the caller's release finds it there |
| hands an element back: `return a[0]` | stays proven; the result is [a part](#a-part-of-an-element) of the array at the call |
| copies an element to a second place: `b[0] = a[0]`, `a[1] = a[0]` | refused |
| lends it on, to itself included | what the last function answers |
| is a trait method | proven when every body the slot can run is |
| is a function value, a native, a body carried from another build | refused: nothing was read |
| runs in a task, `spawn look(a)` | refused: the task may read after the launcher released |

Functions that lend an array to each other are settled together: every parameter starts out
as lent, one that fails is struck out, and the bodies that relied on it are read again.

```text
 round 1   even: lent    odd: lent       assumed
 round 2   even: lent    odd: refused    `odd` runs a[1] = a[0]
 round 3   even: refused odd: refused    `even` lends its array to `odd`
 round 4   nothing changes: settled
```

### A store after the lend

A store into a slot, or over the whole array of a field, releases what it displaces, and the
same proof answers for the lends before it (`elements/reclaim_lends.rs`). It runs mid-scope,
so for a field it asks one question more: may the function replace an object while it still
reads it?

```text
 look(shelf.cells, mut shelf)         fn look(cells : Cell[], mut shelf : Shelf)
       │              │                   let first = cells[0];
       └── the array  └── its holder      shelf.cells[0] = new Cell(2);   would release `first`
                                          return first.value;
```

| While the function runs, it, or what it calls, may | The displaced objects are |
|---|---|
| do none of the following | released |
| store into the field, into a slot of it, or into a slot of the array it borrows | left: a leak |
| release an object that may hold the field | left: a leak |
| run code nobody can name | left: a leak |

`caller_reach` answers, by class: a function that replaces the array of another `Shelf`
counts too. Only its own body releases an object of a local array, so it owes no such
question.

Not covered: the object a function displaces itself in a slot of an array it **borrows**
(`fn renew(mut cells : Cell[]) { cells[0] = new Cell(1); }`) is left.

Guards: `elements/lent_objects_tests.rs`, and
`compile_pass/memory/the_objects_of_an_array_lent_to_a_function_are_released_when_replaced.axle`.

### One object lent out of its slot

`price(hand.cards[0])` and `hand.cards[0].cost()` lend the object, not the array. The same proof
clears them when the callee keeps nothing of it (`OwnershipFacts::lends_arg`), and the table
above judges what the callee does meanwhile.

The object is in hand one step earlier than an array would be: from the moment the slot is read.
So the arguments **after** it count as well (`elements/operand_runs.rs`).

```text
 add(hand.cards[0], hand.deal())
          │               └── stores into `cards[0]` before `add` starts
          └── read first, still to be used
```

| A later argument | The displaced objects are |
|---|---|
| reads, computes, or calls a function that replaces nothing | released |
| calls a function that may replace one, or that nobody can name | left: a leak |
| stores, releases, launches or constructs in place | left: a leak |

An argument before it is over when the slot is read, and owes nothing. A result that may name
the object (`hand.cards[0].me()`) is no lend, and the objects are left.

Guards: `elements/lent_slot_tests.rs`, and
`compile_pass/memory/an_object_lent_out_of_its_slot_is_released_when_replaced.axle`.

## A part of an element

An object read out of an element belongs to that element, whose destructor releases
it. `Disqualifier::arrays_behind` (`elements/elem_disqualifier/parts.rs`) says which
arrays a value may come from, and one rule covers every way to reach it:

```
 arr ──► slot ──► Cell ──► item          arrays_behind = { arr } for all of:
                                           arr[i]            the element
                                           arr[i].item       a field, at any depth
                                           pick(arr[i])      a call that may hand it back
                                           k                 a name bound to one of them
                                           n                 match arr[i].slot { Full(n) => … }

 looked at  ─► arr[i].item.v, same(arr[i].item)     the walk stays the one release
 given away ─► h.n = arr[i].item, return pick(…)    the walk stands back: a leak,
                                                    never a second release
```

The walk asks two questions, one file each. `parts.rs` says which arrays a value comes
out of, and refuses nothing. `looks.rs` says what a position does with it:

```
 visit_expr   the value goes on     ─► a part disqualifies its array ─┐
 look_at      the value is dropped  ─► a part is left where it is ────┤
                                                                      ▼
                                       visit_operands: one row per kind of expression
```

A number carries no owner, and a `string` or a counted handle has its owners settled
elsewhere, so none of them is a part (`OwnershipFacts::names_an_object`).

## An `own` array parameter

A parameter is not acquired by the scope, so the candidate rule refuses it: only
the callers know whether the objects in its slots have another name. The answer
is split in two, and both halves must hold before the callee's teardown walks the
slots.

```
 callers                                   callee
 ┌────────────────────────────┐            ┌─────────────────────────────┐
 │ elements/unique_array_params│  stamp    │ elements/param_elements      │
 │ every site hands a sole    ├──────────►│ the body keeps the objects   │
 │ owner (kernel handover)    │ caller_    │ alone (the rows above)       │
 └────────────────────────────┘ elements   └──────────────┬──────────────┘
                                                          ▼
                                    entry binding joins sole_object_owners
```

1. **The callers.** `UniqueArrayParams` asks every direct call of a free
   function's `own` array parameter whose slots owe a release. A site hands
   `Unique` for a buffer acquired right there, or a local its caller's proof
   clears with the hand-over counted as the departure (`OwnArgs::HandOver`); it
   hands `Forwarded` for the caller's own parameter cleared the same way. A call
   under a `spawn`, from a body the pass does not read, or through any other
   spelling is unproven, and so is a slot `EnumeratedCalls` does not list
   completely. A function nothing calls is handed nothing: its slot is proven. The
   kernel's `ownership::handover` solves the least fixpoint: one unproven site refuses
   the slot for all callers, and a relay cycle with no proven entry stays refused. The verdict is stamped on
   `HirParameter::caller_elements` by `set_caller_elements`.
2. **The callee.** `ElementFacts::sole_owners_with_params` runs the same proof
   over a copy of the body where the stamped parameter's readings are retargeted
   onto a stand-in binding admitted as a candidate. When it survives, the entry
   binding `enter_body` mints for the parameter joins `sole_object_owners`, and
   its `FreeArray` carries the per-slot walk.

A refusal anywhere leaves the slots unwalked: a leak, never a release of an object
a caller still reaches.

## An array inside an enum

The teardown of an enum belongs to its type: every value of it releases the same way. So one
array that shares an object refuses the payload for all of them.

```text
 let k = new Card[1];                 enum Deal { Full(Card[]), Empty }
 k[0] = h.cards[0];                                     ▲
 let d = Deal::Full(k);  ── the card is `h`'s ──────────┘  refused:
                                                           the array is freed, its cards stay
```

`elements/payload_arrays.rs` reads every body once:

| In the body | Must show |
|---|---|
| `Deal::Full(value)` | each array `value` may be (a name, a literal, a call, an arm of a choice) is the only holder of its objects |
| `Deal::Full(a) => …` | `a`, the array read back, still is when the arm ends: `a[0] = h.card` and `h.card = a[0]` refuse |
| `Deal::Full(a) => Other::Held(a)` | a refusal of `Full` refuses `Held` too |

It is the proof of a local array, asked of a copy of the body where an array that leaves whole
is gone ([An array given away on some paths](#an-array-given-away-on-some-paths)). An `own`
parameter stands for what its callers gave, once `caller_elements` says they proved it.

The refused payloads are kept on `OwnershipProofs::shared_payload_arrays`, and
`HirProgram::derive_enum_teardown` reads them. A library refuses every payload: it does not see
what its users build. So does a body the stdlib build already decided.

Guards: `elements/payload_arrays_tests.rs`, and the sample
`compile_pass/memory/enum_array_shares_an_object.axle`.

## A returned element

`return arr[i]`, where `arr`'s teardown walks its slots, hands one object out of
a buffer that is about to be released. The walk takes it out first
(`walk/return_exit.rs`, `take_returned_element`):

```
let __ret = arr[i];     // the object, bound before any release
arr[i] = null;          // the per-slot walk skips an empty slot
free_array(arr) [walk]  // the siblings and the buffer
return __ret;
```

The element proof clears exactly this `return` and the walk takes out exactly
the slots the proof cleared: both ask `elements/taken_element.rs`
(`TakenElement`), so a walked buffer never reaches the chain still holding the
returned object. The slot must be spelled twice to the same place, a bare array
and an index made of names, literals and arithmetic that cannot trap
(`arr[n + 1]`), and hold an object pointer.

The caller then owns the object, and `program/returns_fresh` says so. The arrays
each body walks are only known once the element verdicts are, so the prelude
computes the return verdicts a second time (`compute_taking`) after
`UniqueArrayParams`, with `TakenElementOwners` naming, per body, the locals and
the `own` parameters its walk will tear down. Such a path is `SoleOwner`, never
`FreshAlloc`: the pointer existed before the call. The readers that ran before
keep the first table, which proves less, never more.

Only the `return` itself takes the object out. `let k = arr[i]; return k;`
leaves it in its slot, so `PathCtx::storage_of`, which also judges initialisers, does
not read the table.

## A second name

`let b = arr` puts a second name on the buffer. While `arr` is not re-bound the
two reach one storage and the ledger releases it once, through `arr`. When a
statement of `arr`'s own block re-binds it to a value that is not a name
(`arr = mk();`), `b` is the only name of the old buffer, and the store hands it
the release (`reclaim/alias_handoff.rs`, [`reclaim.md`](reclaim.md#a-second-name-inherits-the-old-value)).

Two questions, two owners:

```
 which name releases this buffer?       the release ledger        reclaim/, bindings/split_store.rs
 does that release walk the slots?      the group's one answer    elements/array_aliases.rs
```

`ArrayAliases` puts in one group every name that may stand for one buffer:

```
 let b = a;           a ◄──── b                 b is declared from a
 let b = c ? a : d;   a ◄──── b ────► d         from one of the two
 a = d;               a ────► d                 a joins d
```

A name declared from an array is a candidate too, and its appearances go through the
same rows. A refusal of one name, or a re-binding of one, is spread over the group: any of
them may be the one whose teardown runs. A choice with a branch that names no array
(`c ? a : mk()`) makes no group, and every array it names is refused.

The value a store displaces may go to a hidden name
([`drop-flags.md`](drop-flags.md#drop-flags)), which takes the group's answer with
the release (`Walker::pass_slots_to`). The
element-store reclaim judges one name at a time, so it is not seeded with a
grouped name.

## Limits

| Item | State | Where it would plug in |
|---|---|---|
| An element bound to a local and returned through it | The element read leaves the proof and the exit retains the whole array: nothing is freed | a take-out that follows the local |
| A buffer re-bound under a branch or in a loop while a second name holds the old one | The stored name keeps the old value's release, and a value a store displaces leaks | a release conditional on the store having run |
| An element store into a buffer `element_reclaim` refuses (an element read or alias anywhere, a non-fresh value, an effectful index) | The displaced object leaks until teardown; nothing is freed twice | the `elements/element_reclaim.rs` rows |

## See also

- [`reclaim.md`](reclaim.md): the field and local reclaims, the other two stores that release what they displace.
- [`unwind.md`](unwind.md): the unwind edge of the `ReclaimSlot`'s own raising evaluation.
- [`../drop-insertion.md`](../drop-insertion.md): the index and the combined limits.
