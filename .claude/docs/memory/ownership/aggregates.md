# Aggregates — one owner, no implicit copy, `own` to transfer, `share` to share

> **SPEC ONLY — NOT IMPLEMENTED.** The decisions below are taken; no code provides them yet. Read this for
> intent and for the list of what each step must touch; never cite it as shipped behaviour. The pages
> [`keywords.md`](keywords.md) and [`transitions.md`](transitions.md) describe what the compiler does today.

**What.** The rule for a value that is an *aggregate*: a `struct`, an array, a class object (and, for the same
reason, an enum with a payload, a tuple and a static `T[N]`). **Why.** Today what `let b = a;` means for a struct
depends on what the struct *contains*: a struct of two `i32` is copied, a struct holding a `string` co-owns it, and
a struct holding a `T[]` shares the buffer, so a write through `b` shows through `a`. A rule that changes when a
field is added cannot be read on the line. **How.** The behaviour is read off the **kind** of the type, never off
its contents.

## The rule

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

and one way to let a function look at it without taking it: pass it (below).

## `own` as an expression

`own place` cedes ownership of the value at `place` with the contract the `own` parameter already has: the source
is consumed.

- **Written** where no declaration states the transfer and a named source would stay readable: a store, a `let` or
  an element, from a local, a non-`own` parameter or a field.
- **Not written** for the argument of an `own` parameter (the signature says it), for a fresh producer (`new`, a call
  result), for an `own` parameter stored by a constructor, or for `return`.
- On a `string` or a `Shared<T>` it transfers without a count change; it is optional there.
- On a scalar or a payload-free enum it is an error: there is nothing to transfer.
- It is the **single source** of a consumption. Today two drivers recognise a store that moves
  (`apply_store_consume` and `apply_alloc_consume`, see [`transitions.md`](transitions.md)), and which one applies
  depends on a transform's shape; an explicit node removes that dependence.

Reading a whole aggregate field into a binding (`let p = h.pos;`) and copying an element (`a[i] = a[j]`) are refused
for the same reason. The author reads `h.pos.x`, lends `h.pos` to a function, or builds a new value. A borrowed
parameter cannot be bound or stored (E0513, as for a class).

## Parameters: lent, written through, or taken

A parameter of a value type is **lent** like a class. The representation is an ABI fact stamped by sema from the
signature alone (type and `mut` / `own` prefix), never from the body, so an indirect call and a trait call agree.

| Declaration | Meaning | Passage |
|---|---|---|
| `p : S` | read only, does not outlive the call | registers when small, else a `readonly` pointer |
| `mut p : S` (struct, enum, scalar) | writes through to the caller, `p = S { … }` included | a pointer to the caller's storage |
| `own p : S` | the caller loses it | by value |

```axle
fn shift(mut p : Point) { p.x = p.x + 10; }
shift(a);            // a `let` or `let mut` variable: accepted, the signature carries the permission
shift(h.pos);        // a field: the field's address
shift(a[i]);         // an element: the element's address, bounds checked at the call
shift(make());       // a temporary: a hidden copy, the write is lost, no error
fn w(p : P) { p.x = 1; }     // error: a read-only parameter; declare it `mut`
```

Two `mut` arguments may name one place (`f(a, a)`); the compiler grants no `noalias` on such parameters, because
`mut` means *may write*, not *exclusive*.

The fact is `HirParameter.passing`, a two-variant enum written through one named setter (CONV-040), in the manner of
`ReceiverPassing` in `bound_dispatch.rs`. The HIR keeps the parameter typed as a value; codegen reads the fact in
`param_abi_type`, binds the parameter to a `ByAddress` slot beside `Direct` and `Alloca`, and passes the address of
the argument's place (a temporary when it has none).

Always by value, whatever the declaration: an `extern "C"` function (the C convention classifies a record into
registers), an `async fn` and the target of a `spawn` (the coroutine frame and the task own their arguments), and an
`own` parameter.

## What a by-address argument must reach

A write channel that an analysis does not model is a miscompile, not a slowdown. Each of these must learn that an
argument passed to a `ByAddress` parameter is an address taken and a write:

| Where | What follows |
|---|---|
| `slot_class` | the argument's binding becomes an `Alloca` |
| bounds scope (`invalidate_place`) | the facts keyed on the place go, as for `&x` |
| relational bounds (`address_escaped_fields`) | a `self` field passed `mut` bears no invariant |
| `param_ref_attrs` | a struct pointer parameter earns `readonly` and `nocapture` |
| trait conformance (`signature_matches`) | the ownership prefix of every parameter is compared, not only the types |
| function types (`FunctionSig`) | carry no ownership, so a function with a `mut` by-address parameter is refused as a function value |
| `E0283` | the rule that refuses a write through a read-only `self` extends to every ordinary parameter |

## Sharing

`share a` on a struct moves it into a shared block: the refcount header followed by the struct's bytes, with no copy.
`s.x` reads and writes through the handle, the last release runs the struct's synthesised destructor over the
payload's address (the `StackDtor` shape a struct local already gets) and then frees the block. As for a class, the
payload is not synchronised; `synchronized` is what protects it. Open: `unshare` returns `S | null`, and a struct that
owns a resource cannot be nullable (the tagged form carries no teardown), so its return shape is undecided.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Whole rule | Not implemented; today the contract of `let b = a` follows the type's contents | `Keep::of_stored_type` read from the kind; the explicit `own` node in `hir_checks::ownership` |
| By-address parameters | Not implemented; a struct crosses as an aggregate and `mut` writes a copy | `param_abi_type`, `bind_params`, `slot_class` |
| `share` of a value type | Refused until the shared block holds the bytes inline | the shared allocation and the field access through a handle |
| Array copy | No stdlib primitive duplicates an array, which rebuilding a struct that holds one needs | a stdlib function |
| `unshare` of a struct that owns a resource | Return shape undecided | the transition lowering |
| Enum with payload, tuple, `T[N]` | Written to follow the aggregate rule; to be confirmed one by one | the same predicate as a struct |

## See also

- [`keywords.md`](keywords.md) — the parameter prefixes as they behave today
- [`transitions.md`](transitions.md) — what a store does to its source today, and `share` / `unshare`
- [`flow-lattice.md`](flow-lattice.md) — E0501 to E0506
- [`../../language/classes-and-structs.md`](../../language/classes-and-structs.md) — the two aggregate kinds
