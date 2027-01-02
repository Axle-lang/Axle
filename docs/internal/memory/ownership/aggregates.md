# Aggregates — one owner, no implicit copy, `own` to transfer, `share` to share

> **PARTLY IMPLEMENTED.** Everything above the heading *Decided, not built* is code: the written copy and transfer
> of a **struct**, what a copy duplicates, who releases a struct and an array of structs, and a `mut` struct
> parameter passed by address. The sections under *Decided, not built* (the same rule for arrays and class objects,
> `own` on a field, `share` of a value) are intent: read them for direction, never cite them as shipped behaviour.

**What.** The ownership rule for an **aggregate**: a `struct`, an array, a class object, and for the same reason an enum with a payload, a tuple and a static `T[N]`.

**Why.** A struct of two `i32` copies safely. A struct holding a `T[]`, copied the same way, would share the buffer, so a write through `b` would show through `a`.

**How to read it.** A struct that holds a resource is never copied in silence: the author writes `copy` or `own`. Start at the question you have.

| Question | Section |
|---|---|
| Does this line copy, or fail? | [What `let b = a;` does](#what-let-b--a-does) |
| What does `copy` duplicate? | [What a copy duplicates](#what-a-copy-duplicates) |
| Who releases a struct, and its arrays? | [Who releases the value](#who-releases-the-value), [An array of structs](#an-array-of-structs) |
| Does `h.f = V` release the old value? | [What a field store releases](#what-a-field-store-releases) |
| How does a struct parameter cross a call? | [Parameters](#parameters-lent-written-through-or-taken), [the read-only address](#a-struct-only-read-the-read-only-address) |

## In the code

| Step or question | File | Entry point |
|---|---|---|
| Is a gesture owed here? | `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/mem/value_gestures/contract.rs` | `note_whole_read` |
| `mut x` / `own x` at a call | `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/mem/value_gestures/grants.rs` | `ArgumentGrant` |
| Whose value does a literal own? | `crates/2-sema/axle_sema_facts/src/ownership/provenance.rs` | `Premises::of_field` |
| Releases, per exit | `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/` | `bindings/`, `walk/`, `fields/` |
| By value or by address | `crates/2-sema/axle_sema_passes/src/hir_passes/dispatch/param_passing/` | `stamp.rs`, `read_only.rs` |

## What `let b = a;` does

A line has one meaning, readable without knowing what the struct holds: it copies, or it does not compile.

| Written | Meaning | Struct concerned |
|---|---|---|
| `let b = a;` | implicit copy | plain data: numbers, `bool`, `char`, an enum that owns nothing, `string`, and structs of those |
| `let b = a;` | **E0794**: write `copy a` or `own a` | a struct that holds an array, an object or a `Shared<T>`, at any depth |
| `let b = copy a;` | an independent value; `a` stays readable | any struct whose fields all have a duplicate |
| `let b = own a;` | the value itself under a new name; `a` is dead (E0501 on a later read) | any struct |

The same rule holds wherever a struct read out of a place meets a second place: a `let`, a store into a binding, a
field or an element, a member of a struct, array or tuple literal, an enum constructor's argument, a `return` of
anything but a local or a parameter, and an argument bound to an `own` parameter. A conditional (`c ? a : b`,
`match`, `??`, a value block) is asked of each arm. A value built where it stands (a literal, a call result, a
`copy`, an `own`) has one name and asks for nothing.

`own` takes a local or a parameter, never a field or an element (E0795): only a binding can be dead.

Parameters follow the rule too. **The signature states the contract and the call site grants it.**

| The receiver asks | The caller writes | Result |
|---|---|---|
| `b : Buf` (lent for reading) | `f(a)` | accepted; nothing is copied or kept (E0513 if the function stores it) |
| `b : Buf` | `f(copy a)` or `f(own a)` | **E0795**: the function does not keep the struct |
| `b : own Buf` | `f(a)` | **E0794**: write `copy a` or `own a` |
| `b : own Buf` | `f(copy a)` or `f(own a)` | accepted |
| `mut b : Buf` | `f(a)` | **E0798**: write `mut a` |
| `mut b : Buf` | `f(mut a)` | accepted |

- A `mut` or `own` parameter given a place without its word is **E0798**. A struct holding a resource given to `own` with neither word is E0794.
- A word the parameter does not claim, or written over a temporary, is E0795.
- A call through a function value or to a trait method neither requires nor refuses a word.

Changing `Buf` to `own Buf` in a signature therefore fails every call with what to write: no line changes meaning in
silence.

Neither `copy` nor `own` of a struct adds an HIR node: each lowers to a call to a function synthesised for the struct, so every later pass reads an ordinary call. A missing gesture is found at one step, once the crate's declarations are known.

The functions, the moment a copy's body is written and the doors that note a read are in [`value-gestures.md`](../../sema/lowering/value-gestures.md).

### What a copy duplicates

`copy` walks the struct field by field, and each field is duplicated by what its type is:

| Field type | Duplicate |
|---|---|
| number, `bool`, `char`, enum that owns nothing, struct of plain data, tuple or `T[N]` of those | the bytes |
| `string` | a clone, so the copy owns its buffer |
| `Shared<T>` | the handle; the count goes up |
| `T[]` of numbers, of `Shared<T>` or of `string` | a buffer of its own, with the same contents |
| object whose class declares `clone(self)` answering an object of that class | what that `clone()` returns |
| struct holding any of the above | field by field |
| `T[]` of structs holding storage, or of objects whose class declares `clone()` | a buffer of its own, each element duplicated in its turn |
| `T \| null` over a `string`, an array or an object | `null` when the source is `null`, a duplicate of what is there otherwise |
| object of a class with no such `clone()`, function value, `Weak<T>`, nullable struct, array of arrays | **E0796**: nothing duplicates it |

Two rows are not the obvious answer.

**A `string[]` gets a buffer of its own and the same strings.** A plain `string[]` names its strings without owning
them ([`dynamic-arrays.md`](../tiers/dynamic-arrays.md#how-a-string-owns-its-payloads)), so its copy names them too.
Cloning each string would hand the copy storage nothing releases.

**An object is duplicated by its class, not by the compiler.** A class is built by its constructor, and a copy made
field by field would skip whatever that constructor establishes: a registration, an invariant between two fields, a
counter. So the class says how one of its objects is duplicated, by declaring `clone(self)`, written by hand or by
`@derive(Clone)`:

```axle
class Cell {
    pub v : i32;
    Cell(v : i32) { self.v = v; }
    pub fn clone(self) : Cell { return new Cell(self.v); }
}
struct Holder { pub cell : Cell; pub buf : i32[]; }

let g = copy h;      // g.cell is h.cell.clone(), g.buf is a buffer of its own
```

The method must take nothing but its receiver and answer an object of the class. Any other `clone` is not a copy, and the field is refused.

Whether the copy then *owns* what `clone()` returned is the ordinary freshness question:

- a body that returns a new object is proven to hand it over;
- a body that returns `self` proves nothing, so the copy's object is left unreleased rather than freed under the source.

Guard: `tests/samples/compile_pass/structs/copy_of_a_struct_holding_an_object_clones_it.axle`.

### Who releases the value

**A struct local whose fields hold storage is released where it goes out of scope.** The struct's synthesised destructor runs over the local's address (`StackDtor`), and the value itself dies with the frame.

A function that takes a struct `own` and does not hand it on releases it the same way: `drop_insertion::bindings::own_params` gives the parameter an entry binding, whose `StackDtor` runs at every exit.

```text
 let b = Buf { xs: new i32[4] };   literal over fresh storage: b owns xs
 ...
 StackDtor(&b)                     at every exit of b's scope: frees xs
```

**What makes a local the owner is where its value was built.** A struct literal owns its fields when each field that can carry storage is one of:

- a fresh allocation (an array literal of strings or objects included, which lowers to a block filling a buffer it allocates);
- the unnamed result of a call proven to hand its value over;
- a choice between `null` and one of those;
- a value that owns nothing (an enum without a payload, a struct of numbers).

The proof is in [`axle_sema_facts::ownership::provenance`](../../sema/ownership-engine.md#whose-a-value-is). A literal handed a buffer from elsewhere states no origin as a whole: its release is refused rather than made twice, unless it took other fields over (below).

A field the literal does not take over is a value it only carries, and one answer
(`Premises::of_field`, split per field by `Premises::takeover_of`) settles which is which for every
reader:

| Reader | A field taken over | A field carried (`Pair { a: node }`) |
|---|---|---|
| the release of the binding (`walk::carried_fields`) | released by the struct's destructor | emptied before it runs, unless a store took it over |
| where the value goes (`bindings::value_positions`) | leaves by the field door | goes where the literal goes |
| the escape walk (`escape::collector`) | stays on the heap | escapes only when the literal does |
| a store into the field (`fields::disqualifier`) | releases what it displaces | releases nothing |

So `node` stays with its own name while the struct stays in the frame, and leaves with the struct when the struct is returned, stored or kept by a callee.

Guard: `tests/samples/compile_pass/memory/struct_literal_named_field_released_by_its_owner.axle`.

#### A literal that carries a field and owes a release

A literal that carries a field for another owner is released over its own fields when it **owes a release of its own** (`LiteralTakeover::owes_a_release`, read by `carried_by_literal` in `walk/carried_fields.rs`):

- it took a value over, or
- it holds a `Shared<T>` or `Weak<T>` field, so it counts a reference of its own, even when it took no field over.

Each carried field is set to null, then the destructor runs and skips it (`ReleasePlan::StackDtorClearing`), giving back the counts. The carried value may live in the frame, since nothing but its own name releases it. A literal that only carries keeps no release.

Guard: `tests/samples/compile_pass/memory/struct_literal_taking_one_field_and_carrying_another.axle`, `tests/samples/compile_pass/memory/a_struct_lending_an_object_still_gives_its_count_back.axle`.

#### A store into a carried field

A store changes what the field holds (`walk::carried_fields`):

- A store of an object the struct is then the only holder of (`two.b = new Node(3)`, by the reading `Premises::of_field` gives a literal's field) **takes the field over**. The destructor releases it, so the exit must not empty the field.
- Any other store gives the field back to a value the struct does not own.

The store may run on one path only, so the field gets a drop flag:

```axle
var two : Two = Two { a: new Node(1), b: named };
let __moved$two = true;                  // b holds a value it does not own
if (c) {
    two.b = new Node(3);
    __moved$two = false;                 // b is the struct's now
}
if (__moved$two) { two.b = null; }       // every exit
StackDtor(&two);
```

| Step | What it does |
|---|---|
| the struct's `let` | declares one flag, set, per carried object field some store names by the local |
| a store of a fresh object | releases what it displaces if the flag is clear, then clears the flag; a value that raises leaves both as they were |
| any other store | sets the flag after it runs |
| a store left as a block's value | sets the flag before it, since nothing can follow it |
| each exit | empties the field behind the flag, then runs the destructor |

A field no store names keeps its unconditional emptying and no flag
(`tests/samples/compile_pass/memory/store_into_a_field_a_literal_carried_releases_once.axle`).

#### Carried fields that keep no release (they leak)

| Case | Why |
|---|---|
| a carried field no null can stand for (an inline struct or enum) | emptying it is not one store |
| a local the body binds again | a later literal may carry a field this one took |
| a value read into a name before a store displaces it (`let old = two.b;`) | another name may release it: neither `old` nor the store does |
| a buffer or a `string` stored into a carried field | its tier is a routing stamp the store does not show, so it is emptied with the field |
| a store into a carried field left as a block's value | the flag is set before it |

Only the value the literal put there belongs to another name. The field plan keeps such a
field apart (`FieldPlan::once_taken_over`), and a store releases what it displaces behind
the flag:

```text
 var two = Two { a: new Node(1), b: named };    flag set     b holds named's object
 two.b = new Node(3);    if (!flag) release     skipped      named's own release is the only one
                         flag = false
 two.b = new Node(4);    if (!flag) release     frees 3      the struct was its only holder
```

Where no flag follows the field (a parameter, a literal that owes no release), the store
releases nothing (`Decline::Carried`).

#### A struct that leaves takes what it holds

When a struct is stored into a field, a slot or an enum payload, or given to a callee that keeps it, **its new holder releases every field**, whoever released it before. So each name the literal carried leaves with it (`bindings::moved_out::held_by_literals`), whether the literal is written at the store or was bound to a name first.

Guard: `tests/samples/compile_pass/memory/a_struct_stored_in_a_field_takes_what_it_holds.axle`.

#### A returned literal

When the literal is what a `return` hands back, the carried name leaves with it and its own release is withheld at that exit. The caller then releases the struct, buffers included, when the function is proven to hand back a value it owns (`returns_fresh`).

A buffer of scalars proves it when it:

1. was allocated at its declaration;
2. is named by one field of the returned literal only;
3. is otherwise only indexed, measured or lent.

```axle
fn makeSB(n : i32) : SB { let xs = new i64[n]; /* ... */ return SB { xs: xs, n: n }; }
```

Two fields naming one buffer, or the literal bound to a name before it is returned, leave the function unproven: a leak, never two releases.

Guard: `tests/samples/compile_pass/memory/struct_returned_with_its_filled_buffer_is_released.axle`.

### An array of structs

**A slot of a `Buf[]` is the struct itself, not a pointer to one.** Its teardown is the struct's destructor on the slot's **address**, with nothing to load, test or free (`ArrayElementCleanup::ValueDtor`).

| Array | Release | Where |
|---|---|---|
| `new Buf[n]`, or a literal bound to a `Buf[]` | `FreeArray` walks the slots, then frees the buffer once | `drop_insertion::walk::emit_dec` |
| a literal bound to a `Buf[N]` laid out in the frame | one `ReclaimSlot` per slot, which runs the destructor on its address; there is no buffer and no length header, so the count is the type's | `drop_insertion::walk::inline_elements` |
| a `Buf[N]` field of an object or of a struct | the same releases, in the holder's destructor | [`synth_destructors`](../runtime/synthesised-destructors.md#array-fields-and-the-shared-slot-test) |
| a slot written a second time, of a local or of a field (`xs[0] = make(5);`, `shelf.rows[i % n] = make(i);`) | `ReclaimSlot` runs the destructor on the slot before the store, once the value is evaluated. The index is read twice, so it is a name, a literal or arithmetic over those | `drop_insertion::walk::element_store` |

Each release is granted under one proof: **the array is the only route to what its slots hold** ([`elements.md`](../../sema/transforms/drop-insertion/elements.md)).

- A stored value is a unique owner when it is a literal whose fields hold only storage obtained at that literal, or a call proven to hand its result over.
- An unwritten slot is safe to tear down: `new T[n]` is zeroed for such an element, a struct cannot declare `drop()`, and its synthesised destructor skips every null field.

Four uses leave the array the only route, and the proof clears them:

1. a field read or **written** through a slot (`xs[0].len`, `xs[0].buf = …`);
2. a scalar read through a buffer an element holds (`xs[0].buf[2]`);
3. an element lent to a parameter that keeps nothing;
4. the **whole array** lent to one. This holds for struct elements only: a struct leaves its slot as a copy the callee wrote out, or as a value nothing proves fresh and which its receiver therefore does not release.

The struct shape is asked **before** the class shape. A struct id read as a class would name `DtorThenFree`, which loads the slot's first word as an object pointer (the first field's buffer) and frees it as an object.

An array the proof refuses frees its buffer and leaves the elements' storage allocated: a leak, never a second release. The refused shapes are in [Limits](#limits--uncabled).

### What a field store releases

**`h.f = V` releases the value it displaces when the field is single-owner** (`field_plan`). A struct copied by value carries the handle of every field, so a field is eligible only while no struct that holds it is named twice.

`fields/whole_values.rs` asks every expression whose type lays a struct out where its value came from. It files the answer in the sema kernel's `SharingLedger`, keyed by struct: a struct named once stays `Sole`, one named twice is counted. These answers keep the fields eligible:

| The value is | Example |
|---|---|
| **built** where it stands | a literal |
| **handed over** by a call proven to | `make()` |
| only **lent** | a place read or written through, or passed for the length of a call |
| **moved** | a binding passed to a declared `own` parameter, a local returned |
| **discarded** | the value of a store written as a statement, `xs[i] = make();` |

Any other expression disqualifies the fields that struct carries, program-wide. **The default is the disqualification**: an expression kind the analysis does not know costs a leak, never a release under a live name.

That analysis, not the language rule, keeps the release sound. A second name the rule does not ask for (the element binding of a `for … of`, a value read inside an instantiated generic body) still disqualifies.

Guard: `tests/samples/compile_pass/structs/copy_then_replace_field_keeps_the_source_readable.axle`.

## Parameters: lent, written through, or taken

**A plain `struct` parameter is read only; an enum or a scalar is a word and is copied.** How a parameter crosses is an ABI fact stamped by sema, `HirParameter.passing`.

```text
 parameter                                 stamp                  what crosses
 ──────────────────────────────────────────────────────────────────────────────
 mut p : struct, tuple, T[N]          ──►  ByAddress           ──► &caller_storage
 p : wide Struct, only read, direct   ──►  ByReadOnlyAddress   ──► &copy_for_this_call
 everything else                      ──►  ByValue             ──► the value
```

- `ByAddress` is read from the signature alone (type, prefix, kind of function), so an indirect call and a trait call agree.
- `ByReadOnlyAddress` is read from the parameter's width and the body, and only for a function every caller reaches directly ([the read-only address](#a-struct-only-read-the-read-only-address)).

| Declaration | Meaning | Passage | State |
|---|---|---|---|
| `p : S` | read only by contract, does not outlive the call | by value, as an aggregate; a wide struct its body only reads, behind a read-only address | a write, a `mut self` call or a lend to a `mut` parameter is refused (E0283) |
| `mut p : S` (struct, tuple, `T[N]`) | writes through to the caller, `p = S { … }` included | a pointer to the caller's storage | implemented |
| `mut p : S` (enum, scalar, `string`) | nothing: no write would reach the caller | none | refused (**E0797**) |
| `own p : S` | the caller loses it, and writes `copy` or `own` when the struct holds a resource | by value | implemented; the function releases the struct unless it hands it on |

```axle
fn shift(mut p : Point) { p.x = p.x + 10; }
shift(mut a);        // a variable: the grant is written at the call
shift(mut h.pos);    // a field: the field's address
shift(mut a[i]);     // an element: the element's address, bounds checked at the call
shift(a);            // error E0798: write `mut`
shift(make());       // a temporary: a hidden copy, the write is lost, no error
fn w(p : P) { p.x = 1; }     // error E0283: a read-only parameter; declare it `mut`
```

Two `mut` arguments may name one place (`f(a, a)`); the compiler grants no `noalias` on such parameters, because
`mut` means *may write*, not *exclusive*.

### The stamp: `HirParameter.passing`

A three-variant enum (`ByValue`, `ByAddress`, `ByReadOnlyAddress`) written through one named setter (CONV-040) by `hir_passes::param_passing`. It is not persisted: it is a verdict over one program's type table, recomputed for every function, a precompiled one included.

A parameter is `ByAddress` when all four hold:

1. it is `mut`;
2. its type is a struct;
3. `HirFunction::admits_by_address_params` holds for its function;
4. the function is not a `spawn` target.

Trait contract parameters are stamped by the same rule, since a trait call is emitted from the contract while the body binds its parameter from its own signature. Trait conformance compares the two: `signature_matches` refuses a body that takes by address what the contract passes by value, or the reverse.

### The lending: the call site takes the address

The same pass turns every argument bound to a `ByAddress` parameter of a resolved callee into `&argument`, typed as the pointer the callee's slot is. Resolved callees are a direct call, a method call, a trait call through its contract, and the dispatcher `shared_trait_call` synthesises.

That is the shape a struct `mut self` receiver already has (`&receiver`, `calls/method/struct_receiver.rs`), so every analysis that models an address taken reads it as a write channel, and nothing downstream asks the callee. The pass runs once, after `bound_dispatch` has settled which body a trait call reaches and before the safety walkers.

### The body: the incoming pointer is the slot

The parameter stays typed as the value.

- `param_abi_type` reads the stamp: the LLVM slot is `ptr`.
- `bind_params` binds the parameter to the `Alloca` slot over the **incoming pointer** instead of a spill, so a read, a field write and a whole-value store all reach the caller's storage.
- A parameter handed on to another `mut` parameter passes the same address down.
- `slot_class` stamps it `Alloca`: there is no register value to keep.
- A `T[N]` crosses as a pointer under every convention, so its slot is that storage even when it is only read (`AbiParam::crosses_as_address`).
- An argument with no place (a call result, a literal) is addressed through the entry-block temporary the `&` of a non-place already gets.

```text
 set(mut row.xs)      ──►  set(&row.xs)      GEP into `row`            a[0] = 9 writes row.xs[0]
 set(mut rows[1])     ──►  set(&rows[1])     GEP into `rows`
 set(mut pair.0)      ──►  set(&pair.0)      GEP into the tuple        (mem::tuple_element_place)
 relay: set(mut a)    ──►  set(&a)           the pointer `a` came with
 new Holder(mut a)    ──►  Holder(&a)        an allocation lends like a call,
 super(mut a)         ──►  Base(&a)          and so does the call to a base constructor
```

### What is always by value

| Function or parameter | Why |
|---|---|
| `extern "C"` function, C export (struct, tuple) | the C convention classifies a record into registers |
| machine | the coroutine frame owns its arguments |
| a `spawn` target | the task owns the copy it runs from; the launching frame may be gone |
| constructor, destructor (struct, tuple) | their callers are the allocation sites |
| the code of a lambda | indirect callers know a signature of types |
| `own` parameter | the callee takes the value |

- A `mut T[N]` is the exception on the two rows that name a struct and a tuple: it is a pointer there already, so it is the caller's array.
- A `mut` value on any other would write a copy, so it is refused where it is declared, and at the launch for a `spawn` target (**E0793**).
- A function with a by-address parameter cannot be named as a function value: an indirect call would hand it a copy (**E0792**).

## A struct only read: the read-only address

**A struct parameter a body only reads crosses behind a pointer to a copy the caller makes for that call** (or, below, the caller's own incoming copy). The by-value form spreads the aggregate over scalar arguments: every field costs an `insertvalue`, an `extractvalue` and an outgoing stack store, at every call.

The copy is the soundness argument. Nothing reaches the caller's storage or the copy while the call runs, so no alias question is asked of the caller.

One argument needs no new copy: the caller's own read-only parameter, read whole, is passed on as the storage it was
given (`ReadOnlyArgSource::CallersIncomingCopy`). The mechanism and its freshness check are in
[`calls.md`](../../codegen/lowering/calls.md).

| Decided by | What |
|---|---|
| `param_passing/read_only.rs` (sema) | stamps `ByReadOnlyAddress`, after the lending, from the body |
| `functions/bind_params.rs`, `types/table.rs` (codegen) | the slot is `ptr`, bound to the `Alloca` over the incoming pointer; `slot_class` stamps it `Alloca` |
| `expr/args.rs` (codegen) | the call site reads the callee's stamp, evaluates the argument as a value and stores it into an entry-block slot (`readonly.arg.copy`) whose address it passes |
| `param_ref_attrs`, `param_abi_attrs` | `readonly` and `noalias` on the slot: the storage is written by no one for the call and the body writes none of it |
| `hir_analyses/effects/purity.rs` | a function with such a parameter is never `memory(none)`: a bare use of the parameter is a load |

The gates, each refusing toward by value and each journalled per parameter (`--emit=decisions`, subject *parameter
abi*, pass `param_passing`):

| Gate | Refused when |
|---|---|
| the function | it is native, a machine, a constructor, a destructor, a C export or a closure body |
| the function | it is launched by a `spawn` |
| the function | a trait slot can select it (a method of a type that lists a trait, its bases', an impl-block arm) |
| the function | it is named as a function value, or it calls itself |
| the function | its body is a precompiled generic's |
| the parameter | `own` |
| the parameter | narrow enough for the argument registers (fewer than six scalar leaves, nested structs flattened, a static array counting as wide) |
| the parameter | the body stores to it or to a part of it, takes its address (`&p`, a part of it, or a lend to a `mut` callee) or lets a closure capture it |

- A whole-value read (`return p`, `let q = p`, handing `p` on by value) is not an offence: it loads the aggregate from the copy, and the next callee gets its own.
- A write through a pointer held in a field (`p.node.count = 1`) is refused like a write to the struct: the walk roots both at `p`.
- Calls are not rewritten: the HIR argument stays the plain value, so no analysis sees an address taken. A caller that reaches the callee by anything but a direct call would pass a value into a pointer slot, which is why the gates are on the function rather than at the call.

## What a by-address argument must reach

A write channel that an analysis does not model is a miscompile, not a slowdown. Each of these must learn that an
argument passed to a `ByAddress` parameter is an address taken and a write:

| Where | How it is met |
|---|---|
| `slot_class` | the lent `&arg` marks the binding address-taken; a by-address parameter is itself stamped `Alloca` |
| bounds, at lowering and in `range` | the facts keyed on a binding go on `&x`; a struct binding carries no integer range, and a field or element yields no key |
| relational bounds (`address_escaped_fields`) | `&self.f` is an escaped field; the lent `self.f` is that node |
| `param_ref_attrs` | a by-address parameter never earns `readonly` or `writeonly` (`mut` is *may write*); `nocapture` follows the capture proof |
| `param_abi_attrs` | a by-address parameter counts as a pointer sibling, so a lone `own` pointer beside it earns no structural `noalias` |
| trait conformance (`signature_matches`) | the passing of every parameter is compared, not only the types |
| function types (`FunctionSig`) | carry no passing, so a function with a by-address parameter is refused as a function value (E0792, `hir_checks/unsupported_features.rs`) |
| tail-call and caller-local caches | the pointer-typed argument is not a by-value scalar, so the call is neither `tail` nor assumed to preserve caller locals |
| self-recursive tail rewrite | a by-address parameter is not shadowable: the shadow would hold a copy |
| a call a pass writes after `param_passing` | nothing lends it, so the pass refuses a function with a by-address parameter |
| a body spliced into its call site | refused at the one door the inliners ask (`may_be_spliced_into_call_site`): the body's reads would become the pointer |
| `E0281` | a `mut` parameter lent on to another by-address parameter counts as mutated |

## Decided, not built

Nothing in this part is code. It records the direction the built part was cut from.

### The rule for every aggregate

| Kind (read from the declaration) | `let b = a;`, `h.p = a;`, `return a;` |
|---|---|
| number, `bool`, `char`, enum without payload | copy |
| `string`, `Shared<T>` | co-ownership (the count goes up) |
| struct, array, class object, and the other inline aggregates | **no implicit copy**: `own a` transfers, or the author builds a new value |

An aggregate has **one owner**. There are exactly three ways to put one somewhere else:

```axle
let b = own a;                 // transfer: `a` is dead, a later read is E0501
let b = Vec3 { x: a.x, y: a.y, z: a.z };   // build a new value
let s = share a;               // several owners: `a` moves into a `Shared<Vec3>`
```

and one way to let a function look at it without taking it: pass it. Built: the struct row, with `copy` as
the fourth way. An array and a class object keep the meaning they had.

### `own` on a field, an element, an array or an object

`own place` cedes ownership of the value at `place` with the contract the `own` parameter already has: the source
is consumed. Built for a struct **binding** only; a field or an element is refused (E0795), and the gesture is
not accepted on an array or an object.

- **Written** where no declaration states the transfer and a named source would stay readable: a store, a `let` or
  an element, from a local, a non-`own` parameter or a field.
- **Not written** for a fresh producer (`new`, a call result), for an `own` parameter stored by a constructor, or for
  `return`.
- On a `string` or a `Shared<T>` it transfers without a count change; it is optional there.
- On a scalar or a payload-free enum it is an error: there is nothing to transfer.
- It is the **single source** of a consumption. Two drivers recognise a store that moves
  (`apply_store_consume` and `apply_alloc_consume`, see [`transitions.md`](transitions.md)), and which one applies
  depends on a transform's shape; an explicit node removes that dependence.

Copying an element (`a[i] = a[j]`) is refused for the same reason. Reading a whole aggregate field into a binding
(`let p = h.pos;`) stays a read: a `let` of a struct keeps its whole value (E0004 on a field write), so the copy
cannot be mistaken for the field, and a `var` read out of a place and then written in part must say `copy`
(E0799). The narrowing is D1-bis of the v0.23 syntax review; the door is
[`../../language/declarations.md`](../../language/declarations.md)'s `value_write`.

### Sharing a value

`share a` on a struct would move it into a shared block (the refcount header followed by the struct's bytes), with no copy:

- `s.x` would read and write through the handle;
- the last release would run the struct's synthesised destructor over the payload's address (the `StackDtor` shape), then free the block;
- as for a class, the payload would not be synchronised: `synchronized` protects it.

Open question: `unshare` returns `S | null`, and a struct that owns a resource cannot be nullable (the tagged form carries no teardown), so its return shape is undecided.

The sharing the compiler builds is the class case, described in [`transitions.md`](transitions.md):
`share` consumes an owned class object into a `Shared<T>` block.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| The rule for arrays and class objects | Not implemented: `let ys = xs;` and `let q = p;` keep their meaning | `Keep::of_stored_type` read from the kind; the `own` gesture accepted on those types |
| A whole read of an enum with a payload, a tuple or a `T[N]` | Not asked for a gesture: only a struct is. An enum's copy collapses onto one release. A `T[N]` holding a struct with storage, once named twice, is released by nobody | `contract::note_whole_read`, asked of every type `holds_a_resource` answers for |
| `copy` of a struct holding a function value, a `Weak<T>`, a nullable struct or an array of arrays | Refused, E0796 | a duplicate for each shape in `value_gestures::copy_shape`; a nullable struct is a tagged value whose teardown nothing runs |
| `copy` of a `string[]` field | A buffer of its own naming the same strings, because a `string[]` does not own its strings | a clone per element, the day a `string[]` slot owns its payload |
| An array of **objects** passed whole to a function | The buffer is freed and the objects are left allocated: an object slot is a pointer the callee can park, where a struct leaves its slot only as a copy | the retention verdict, extended to what a callee does with an element of its parameter |
| A struct slot overwritten at an index that calls or reads the array (`xs[next()] = …`) | The displaced element's storage is left allocated | the index hoisted into a binding ahead of the store |
| A `for … of` over an array of structs | The element binding is a second name for the struct, so a store into a field of any struct of that type does not release what it displaces | a binding read through the slot's address instead of a copy |
| A struct lending a field that is rebound to another literal, returned by a call (`let b = build(ground, player)`), nested in another struct literal, or placed in an array literal | No release for the literal: it leaks | the release planned for those shapes in `walk/carried_fields.rs` |
| A nullable struct slot (`Buf?[]`) | Never torn down: the walk does not read the presence tag | a tagged slot shape in `ArrayElementCleanup` |
| Lent argument with no place | A hidden copy: `shift(make())` writes a temporary and no error says so | the argument classification of the lending |
| Struct or tuple `mut` parameter of a constructor, a spawn target, a machine, an `extern "C"` function | Refused where it is declared (E0793), so no write to a copy compiles | their callers, which would have to lend an address |
| `share` of a value type | Refused until the shared block holds the bytes inline | the shared allocation and the field access through a handle |
| `unshare` of a struct that owns a resource | Return shape undecided | the transition lowering |

## See also

- [`../../sema/lowering/value-gestures.md`](../../sema/lowering/value-gestures.md) — how `copy` and `own` are lowered and where a missing gesture is found
- [`../../sema/transforms/drop-insertion/elements.md`](../../sema/transforms/drop-insertion/elements.md) — the proof an array of structs is released under
- [`../../sema/transforms/owning-tuples.md`](../../sema/transforms/owning-tuples.md) — why a tuple follows a struct's rules
- [`keywords.md`](keywords.md) — the parameter prefixes as they behave
- [`transitions.md`](transitions.md) — what a store does to its source, and `share` / `unshare`
- [`flow-lattice.md`](flow-lattice.md) — E0501 to E0506
- [`../../language/classes-and-structs.md`](../../language/classes-and-structs.md) — the two aggregate kinds
