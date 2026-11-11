# Aggregates — one owner, no implicit copy, `own` to transfer, `share` to share

> **PARTLY IMPLEMENTED.** One part of this page is code: a `mut` parameter of a **struct** type is the caller's own
> storage, passed by address (the sections *Parameters* and *What a by-address argument must reach*). The rest: one
> owner, no implicit copy, `own` as an expression, `share` of a value, is decided and not built. Read it for intent and
> for the list of what each step must touch, never cite it as shipped behaviour. The pages [`keywords.md`](keywords.md)
> and [`transitions.md`](transitions.md) describe what the compiler does for those.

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

A `struct` parameter is **lent** like a class; an enum or a scalar is a word and is copied. The passage is an ABI fact stamped by sema from the signature
alone (type, `mut` / `own` prefix and the kind of function that declares it), never from the body, so an indirect call
and a trait call agree.

| Declaration | Meaning | Passage | State |
|---|---|---|---|
| `p : S` | read only by contract, does not outlive the call | by value, as an aggregate | a write, a `mut self` call or a lend to a `mut` parameter is refused (E0283) |
| `mut p : S` (struct) | writes through to the caller, `p = S { … }` included | a pointer to the caller's storage | implemented |
| `mut p : S` (enum, scalar) | nothing: the value is a word, copied | by value | `mut` is accepted and changes nothing |
| `own p : S` | the caller loses it | by value | by value |

```axle
fn shift(mut p : Point) { p.x = p.x + 10; }
shift(a);            // a `let` or `let mut` variable: accepted, the signature carries the permission
shift(h.pos);        // a field: the field's address
shift(a[i]);         // an element: the element's address, bounds checked at the call
shift(make());       // a temporary: a hidden copy, the write is lost, no error
fn w(p : P) { p.x = 1; }     // error: a read-only parameter; declare it `mut`   (not enforced yet)
```

Two `mut` arguments may name one place (`f(a, a)`); the compiler grants no `noalias` on such parameters, because
`mut` means *may write*, not *exclusive*.

**The fact** is `HirParameter.passing`, a two-variant enum (`ByValue`, `ByAddress`) written through one named setter
(CONV-040) by `hir_passes::param_passing`. The field is not persisted: it is a verdict over one program's type table,
recomputed from the signature for every function, a precompiled one included. A parameter is `ByAddress` when it is
`mut`, its type is a struct, and `HirFunction::admits_by_address_params` holds for its function. Trait contract
parameters are stamped by the same rule, since a trait call is emitted from the contract and the body it reaches binds
its parameter from its own signature; trait conformance compares the two (`signature_matches` refuses a body that takes
by address what the contract passes by value, or the reverse).

**The lending** is the same pass: every argument bound to a `ByAddress` parameter of a resolved callee (a direct call,
a method call, a trait call through its contract, the dispatcher `shared_trait_call` synthesises) becomes `&argument`,
typed as the pointer the callee's slot is. That is the shape a struct `mut self` receiver already has (`&receiver`,
`calls/method/struct_receiver.rs`), so every analysis that models an address taken reads it as a write channel, and
nothing downstream asks the callee. The pass runs once, after bound-dispatch has settled which body a trait call
reaches and before the safety walkers.

**The body** keeps the parameter typed as the struct. Codegen reads the stamp in `param_abi_type` (the LLVM slot is
`ptr`) and in `bind_params`, which binds the parameter to the `Alloca` slot over the *incoming pointer* instead of a
spill of the value: a read, a field write and a whole-value store all reach the caller's storage, and a parameter handed
on to another `mut` parameter passes the same address down. `slot_class` stamps such a parameter `Alloca`, since there
is no register value to keep. An argument with no place (a call result, a literal) is addressed through the entry-block
temporary the `&` of a non-place already gets.

Always by value, whatever the declaration: an `extern "C"` function (the C convention classifies a record into
registers) and a C export, an `async fn` (the coroutine frame owns its arguments), the function a `spawn` launches (the
task owns the copy it runs from, and the launching frame may be gone), a constructor and a destructor (their callers are
the allocation sites), the code of a lambda, and an `own` parameter. A `mut` struct parameter on one of them would
write a copy, so it is refused where it is declared, and at the launch for a `spawn` target (**E0793**). A function
with a by-address parameter cannot be named as a function value: an indirect call knows a signature of types and
would hand it a copy (**E0792**).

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
| `E0281` | a `mut` parameter lent on to another by-address parameter counts as mutated |

## Sharing

The decided shape, not yet built (see the limits table): `share a` on a struct would move it into a shared block, the
refcount header followed by the struct's bytes, with no copy. `s.x` would read and write through the handle, and the
last release would run the struct's synthesised destructor over the payload's address (the `StackDtor` shape a struct
local already gets) and then free the block. As for a class, the payload would not be synchronised; `synchronized`
is what protects it. Open: `unshare` returns `S | null`, and a struct that owns a resource cannot be nullable (the
tagged form carries no teardown), so its return shape is undecided.

The sharing the compiler does build today is the class case, described in
[`transitions.md`](transitions.md): `share` consumes an owned class object into a `Shared<T>` block.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Whole rule | Not implemented; today the contract of `let b = a` follows the type's contents | `Keep::of_stored_type` read from the kind; the explicit `own` node in `hir_checks::ownership` |
| `mut` on an enum or a scalar parameter | By design a copy: the value crosses in a register. `mut` is accepted and changes nothing, which the signature does not say | a refusal of the prefix on such a parameter |
| By-address passage of a read-only struct above a size threshold | Not implemented; a plain struct parameter is an aggregate by value | the same stamp, and `readonly` from `param_ref_attrs` |
| Lent argument with no place | A hidden copy: `shift(make())` writes a temporary and no error says so | the argument classification of the lending |
| Struct `mut` parameter of a constructor, a spawn target, an `async fn`, an `extern "C"` function | By value, so the write lands in a copy | their callers, which would have to lend an address |
| `share` of a value type | Refused until the shared block holds the bytes inline | the shared allocation and the field access through a handle |
| Array copy | No stdlib primitive duplicates an array, which rebuilding a struct that holds one needs | a stdlib function |
| `unshare` of a struct that owns a resource | Return shape undecided | the transition lowering |
| Enum with payload, tuple, `T[N]` | Written to follow the aggregate rule; to be confirmed one by one | the same predicate as a struct |

## See also

- [`keywords.md`](keywords.md) — the parameter prefixes as they behave today
- [`transitions.md`](transitions.md) — what a store does to its source today, and `share` / `unshare`
- [`flow-lattice.md`](flow-lattice.md) — E0501 to E0506
- [`../../language/classes-and-structs.md`](../../language/classes-and-structs.md) — the two aggregate kinds
