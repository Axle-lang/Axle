# `own ↔ Shared<T>` transitions

**What.** Moving a value from a single-owner `own T` slot into a refcounted
`Shared<T>` slot, or back, is an explicit operation. It has a typed HIR form,
sema-side ownership checks and a dedicated codegen lowering.

**Why.** The two families have different teardown rules. An `own` value is freed
once, at a known point. A `Shared<T>` is freed by its last reference. A silent
conversion between them would hide which rule applies, and it could free the
block twice or never. Making the crossing explicit keeps each value under one rule.

**How.** Two prefix verbs, `share` and `unshare`, are lowered by sema to two
dedicated HIR variants. No static `Shared::` spelling exists.

## Surface verbs

The transitions are written as prefix verbs. Each lowers to the HIR node that
names the transition, so no pass after sema learns a new shape.

| Surface | Lowering | Owner |
|---|---|---|
| `share x` | `ShareOwned(x)` | `hir_builder::expr::mem::ownership_verbs::share` |
| `share new C(..)` | `SharedAlloc` — one block, no copy | the same function, through `allocation::new_expr` with `AllocShape::Shared` |
| `share new T[n]` | `NewArray` typed `Shared<T[]>` | `shared_call::share_array_allocation` |
| `unshare s` | `TryUnwrapShared` | `ownership_verbs::transition` |
| `downgrade s` | `Downgrade` | `ownership_verbs::transition` |
| `upgrade w` | `UpgradeWeak` | `ownership_verbs::transition` |

Two more prefix words are written over a **struct** and are not transitions between `own` and `Shared<T>`:
`copy a` builds a second value and `own a` hands the value over. They lower to calls rather than to a node of their
own ([`value-gestures.md`](../../sema/lowering/value-gestures.md)); `copy` is contextual like the four below, and
`own` is the reserved word the parameter prefix already uses.

`share`, `unshare`, `downgrade` and `upgrade` are **contextual**: the parser reads
one as a verb only when the next token starts an operand (a name, `new`,
`self` or `ptr`), so `upgrade(x)`, `upgrade.n`, `upgrade[0]` and a bare `upgrade` stay
ordinary identifiers (`Parser::at_ownership_verb`). The operand binds like a unary
operator's: postfix operations belong to it, binary ones do not.

The checks on the operand (a class payload, a handle class, an array that must be
born shared) are the ones the static forms always ran: the verbs call into
`shared_call` and `weak_call` and only choose the node.

## Example

```axle
let buf = new Buffer(1024);
let s = share buf;                 // buf consumed; s counts 1

let unique = unshare s;            // Buffer when s was the last reference, else null
if (unique != null) {
    process(unique);
}
```

## The two directions

```
own T ──share──► Shared<T>          (move into a counted block)
   │                        │
   │ buf consumed           │ refcount handle
   ▼                        ▼
 (no longer readable)   unshare s
                            │
                ┌───────────┴────────────┐
           last reference           another reference live
                │                        │
     copy to malloc, free block    release our handle,
     ──► Nullable::Some(own T)     ──► Nullable::None
```

## HIR variants

- `HirExprKind::ShareOwned(Box<HirExpr>)`: `share x`. Carries the
  source expression that moves into the counted slot.
- `HirExprKind::TryUnwrapShared(Box<HirExpr>)`: `unshare s`. Returns
  `Nullable<own T>`, lowered as a diamond on the runtime strong count.

The verbs reach the dedicated forms through `axle_sema::hir_builder::expr::mem::ownership_verbs`, which calls `shared_call::{share, unshare}`; no ordinary FFI call is involved.

### Arrays are not a transition

`share new T[n]` produces no `ShareOwned`. `shared_call::share_array_allocation`
retypes the `NewArray` itself as the handle. `alloc_routing` then places it
in the shared tier (`HirAllocStrategy::SharedAlloc`). The array is born shared,
and nothing is copied or freed at the call. The layout is in
[`../tiers/shared-refcount.md`](../tiers/shared-refcount.md).

Two array shapes would need a copy, and both are refused with **E0766**:

- `share` of an array allocated anywhere except inside the verb's operand;
- `unshare` of a `Shared<T[]>`.

A shared array whose elements own something, or hold a SIMD vector wider than
the shared payload alignment, is refused with **E0766** as well.

## Ownership-flow handling

The flow lattice (`hir_checks::ownership::flow`) walks both variants in its
expression pass. A misuse surfaces through the `own`-flow codes E0501, E0505 and
E0506, and a `share` of a value the function does not own whole, or an
`unshare` of a reference it does not hold, is **E0521** (below). The array refusals above carry E0766, raised before either variant is
built.

| Variant | Effect on the operand |
|---|---|
| `ShareOwned`, `share x` | Walked as a read, then the binding becomes `Consumed`. `ReleasedElsewhere::consumed_by_transition` withholds it from `drop_insertion`'s release ledger, so no scope-exit cleanup is filed against it, including the strong-count decrement that a plain move would have left in place. A `share` on some paths only is a door like a move: the owned binding carries a drop flag set at the operand, and the scope exit releases it on the paths that skipped the `share` ([`drop-flags.md`](../../sema/transforms/drop-insertion/drop-flags.md#the-doors)). The kernel states it `DepartureKind::IntoCount`. A later read on the same path is **E0501**. |
| `TryUnwrapShared`, `unshare s` | Walked as a read, then **`Consumed`** when the function holds the reference ([below](#the-right-to-unshare)). The speculative decrement is the drop of this handle's reference, so `s` is gone on both branches and a later read is **E0501**. |

Both transitions consume their operand. `hir_passes::drop_insertion` collects
every transition operand and excludes it from scope-exit cleanup. The
transition lowering reclaims the storage itself, so the binding is released
exactly once. Whether the value was unique or shared is decided at run time by
the strong-count check below.

### The right to share

`share x` frees `x`'s block and hands a copy to the counted handle. That is one
release only when nothing else releases `x`, so the function must own `x` whole.
`hir_checks::ownership::flow::transition_right` asks it of every value the operand can be, a branch of
`share (c ? a : b)` included, before the binding is consumed:

| Operand | Verdict | Why |
|---|---|---|
| a fresh value, an owned local, an `own` parameter, `self` under `own self` | consumed | the function is its only releaser |
| a parameter it only borrows (`n : T`, `mut n : T`), `self` under `self` / `mut self` | **E0521** | the caller still releases it |
| a local naming such a parameter's storage (`let c = n;`) | **E0521** | renaming a borrow does not make an owner |
| a local held inside another binding (`let c = o.child;`) | **E0521** | `o`'s teardown still releases it |
| a field read (`o.child`), an element read (`xs[0]`) | **E0521** | the object or the array still releases it |

The parameter test is `Tracker::lent_param`, the same one `drop p` reads for
E0514: releasing a lent object and sharing it are the same second release. A
local is tied to what holds it through `Dependents::owners_of` and
`Dependents::holder_of`, the flow-sensitive edges the `drop` side already keeps.

A refused operand stays in its state, so a read after it is not a second
diagnostic. The fix is a word the language already has: `own n : T`, `own self`,
or `share new …` for an object counted from the start.

Which way it errs: a part reached through `self`, a loop variable or a call
whose result names nothing states no edge, and a global, a path or a tuple slot
is not asked. Those are accepted, a missed diagnostic rather than a refused
program.

### The right to unshare

`unshare s` releases the reference `s` holds: its decrement is that release,
on the recovering branch and the contended one alike. That is one release only
when `s` holds a reference of its own. The same door,
`TransitionRight::for_unshare`, asks it of every value the operand can be:

| Operand | Verdict | Why |
|---|---|---|
| a fresh handle (`unshare make()`), a `Shared<T>` local | consumed | the copy or the call that bound it raised a count of its own |
| a parameter (`s : Shared<T>`, `mut s`, `own s`, `s : Shared<T> \| null`) | **E0521** | it holds its caller's reference, which the caller releases at its scope exit |
| a field read (`h.s`, `self.s`), an element read (`xs[0]`) | **E0521** | the object or the array releases that reference at teardown |

`own` does not exempt a parameter. On a counted handle `own` co-owns: no
reference leaves the caller, whose handle stays live (`Keep::declared`), and
the callee's count operations are only the ones `refcount_balance` adds where it
retains the handle. An accepted `unshare` of the parameter would drop the
caller's count once more than it was raised: the runtime aborts on the
underflow, or frees the object under a live holder.

The fix needs no new word. The handle is unshared where the reference is held,
in the caller, or copied into a local first, whose `unshare` answers null for as
long as the parameter's caller, the object or the array still holds a reference.
A refused operand stays in its state, as for `share`. A `self` is never a
`Shared<T>` (E0039), so the receiver row has no `unshare` counterpart.

## Codegen — emitted

`alloc/transitions.rs::{emit_share_owned, emit_try_unwrap}` emit the IR. Both
escape collectors, the stack collector and the arena frame walker, treat the
`ShareOwned` operand as escaping the frame. It therefore stays a real libc
allocation and is never stack- or arena-promoted. The lowering frees it
explicitly, and an arena pointer cannot be freed one at a time.

### `emit_share_owned`

```
src_ptr    = lower(inner_own)          ; real heap allocation (escape-pinned)
shared_ptr = axle_shared_alloc(sizeof T)
memcpy(shared_ptr, src_ptr, sizeof T) ; copies the __type_id tag too
libc::free(src_ptr)                   ; old heap buffer reclaimed
return shared_ptr
```

- The whole struct is copied with its RTTI tag, leading for classes and
  trailing for exceptions, so no separate stamp is needed.
- The operand is marked `Consumed` and excluded from drop insertion, so this
  `free` is the only release.
- `axle_shared_alloc` aborts on out-of-memory and never returns null for a live
  allocation. So codegen emits no exception poll after it. This policy matches
  the arena and libc tiers, and it keeps the allocation inlinable as a native-IR
  leaf. A leaf that could throw would need the poll.

### `emit_try_unwrap`

```
shared_ptr = lower(inner_shared)
is_last    = axle_refcount_decrement(shared_ptr) == last   ; this IS the drop of our reference
if is_last {
    own_ptr = malloc(sizeof T)
    memcpy(own_ptr, shared_ptr, sizeof T)
    axle_shared_free(shared_ptr)      ; orphaned header and payload released
    return Nullable::Some(own_ptr)
} else {
    return Nullable::None             ; another reference is live; our handle is released
}
```

- The contended branch does not restore the increment. `try_unwrap` consumes
  `s` on both paths. A failed unwrap really releases the reference, and the
  surviving holders free at their own scope exits.
- `Nullable<own T>` lowers to an opaque pointer, so the merge is a single phi
  against null.
- On the unique branch an `Acquire` fence precedes the `memcpy` when the count is
  atomic, so the copy sees the writes another thread made before its release
  decrement.

### Scope exit of the recovered value

The `own T` that `try_unwrap` recovers is a fresh libc allocation that the escape
pass cannot promote. `drop_insertion` registers it and emits a scope-exit
`HirStmtKind::DropOwnedObject`: destructor, then `free`, null-guarded because
the value is `Nullable<own T>`. The binding is excluded from cleanup when it is
moved out (returned, passed, stored or re-wrapped), so `free` fires once.
The codegen path is `axle_codegen::hir_codegen::alloc::free::lower_drop_owned_object`.

## Owned-object fields

A `HeapOwned<class>` field is released by the container's synthesised
destructor, not by `drop_insertion`.

`field_cleanup::owned_field_cleanup` maps such a field to
`FieldCleanup::DropObject(Option<TypeId>)`. Every class pointee takes the same
statement, one release path for one question, whether or not the class has a
destructor:

| Pointee | Statement |
|---|---|
| a class, with a destructor | `HirStmtKind::DropOwnedObject`: call `__dtor`, then `free` |
| a class, no destructor | `HirStmtKind::DropOwnedObject` with the dtor call absent, then `free` |
| not a class | `HirStmtKind::Free`, a plain null-safe `free` |

**Alias safety.** Storing a `HeapOwned` object into a field, as in
`outer.inner = new Inner()`, is sound. The escape pass force-marks the object as
frame-escaping (`is_heap_owned_object` calls `mark_frame`), so it becomes a real
heap allocation. The source local is moved out and skipped by drop insertion
(the `moved_out` rule), so exactly one `free` fires through the container's
destructor.

## Constructor arguments

`new Class(args)` is a call like any other. A value parameter that the
constructor parks in a field outlives the call. From then on the object's
teardown releases it.

- `collect_moved_out` asks `OwnershipFacts::allocation_ctor_args` about the
  arguments of each allocation node (`HeapAlloc`, `StackAlloc`, `ArenaAlloc`,
  `SharedAlloc`) and moves a retained source local out. It does so only when
  the class has a destructor, so a teardown will run for what the object kept,
  and only when the declaring local is not rebound. Otherwise the source
  release would be suppressed and the buffer would leak.
- All four tiers answer alike. The question is what the constructor does with
  the argument, not where the object it builds lives.
- A retained argument is a **door**
  ([`drop-flags.md`](../../sema/transforms/drop-insertion/drop-flags.md#the-doors)), and so
  is the field store a spliced constructor leaves: a local parked in an object on some
  paths only carries a drop flag, set at the argument, and is released by its scope on the
  others. A door into an object bound under a rebound local moves nothing, and refuses
  the name a flag rather than set one there.
- An argument the constructor only **reads** is lent, as to a function: a
  temporary handed there (`new Holder(new Tag())`, `new Holder(make())`) has no
  other name, so `own_arg_temps` binds it and `drop_insertion` releases it at
  the caller's scope exit. The same question settles both halves, asked of the
  resolved constructor: `allocation_ctor_args(..).retains()` names the argument
  the object keeps, and an `own` parameter counts as kept.
- The **receiver of a field read** is the same position: `make().surface`
  runs `make()` first and nothing names the object, so `own_arg_temps` binds
  it and the read becomes a view into the bound name, released at the scope
  exit with everything it owns. A `Shared` receiver is a payload view over the
  handle, and the handle is what is bound.
- The **value of a store** is walked the
  same way when its place is reached without acting: a name
  (`n = n + make().size`, `n += make().size` unless `n`'s address is taken), or
  a field or an element of a name at an inert index (`h.tag = make().tag`). A
  store through a pointer, or into a place a call or a non-trivial index
  computes, is not: the place is evaluated first.
- A **struct value that owns storage**, returned by a call and read through a
  field (`makeSB(k).n`), is bound like an object: its release is the struct's
  destructor, which only a name can be filed against. Handed to a constructor
  it is the object's, and is not bound.
- A **cast of a name** is the name's: `h as Holder`, the non-null view of a
  nullable `h` read inside `if (h != null)`, is not bound, since a second
  binding would file a second release beside `h`'s own. A cast of an unbound
  call result (`make() as T | null`) owes the release like the call itself,
  and so does a `T | null` call result over an owning `T`.
- A call result that is a **view of one of the call's arguments** (an accessor
  returning a field) is not named: `OwnershipFacts::result_names_an_argument`,
  the result-alias door the release side reads, says its storage may be the
  argument's, which already has an owner. A callee no stamp narrowed (a native
  declared as returning a receiver field, a function value) answers that it
  may: a leak at worst. A strong `Shared` result is the
  exception, since a getter hands back a count of its own.
- A strong-counted argument is **co-owned, not moved**. The field store raises a
  `RefcountInc`, and the source keeps its own scope-exit decrement, balanced
  against the teardown's. This is the same exclusion that an `EnumCtor` payload
  makes.

### When the constructor is spliced into its caller

`ctor_inline` splices a constructor whose body is a straight line of
`self.field = rhs`, one per field, and nothing else. It then turns each field
store into an ordinary `Assign` to a `Field` lvalue, a shape the move collector
already recognises. A constructor with any other statement, such as an `if` or a
loop, is not spliced. The allocation node then survives with its arguments, and
that is the shape the constructor rule above reads. The sample is
`tests/samples/compile_pass/memory/array_argument_parked_in_a_constructor_field.axle`.

That dependence is guarded. If the sample's constructor became splicable, the
sample would still exit 0 while exercising none of the constructor rule, and the
loss would be silent. The `ctor_arg_tests` in `drop_insertion::bindings::moved_out` assert
that the sample's `main` still carries an allocation node with its arguments
attached. A regression then fails loudly.

## Stores that outlive their source

`place = value` is a transfer whenever the place outlives the binding the value
came from. This covers a hand-written `h.w = mine` and the `self.w = b` that a
spliced constructor performs.

What the store does to the source is read from the value's type
(`Keep::of_stored_type`, the same rung the parameter table carries):

| Value type | Verdict | Effect on the source |
|---|---|---|
| buffer or class object | `Sole` | the store takes it, the binding moves |
| `Shared<T>` or `string` | `Retained` | the store only co-owns it |
| value type owning nothing | `Nothing` | the copy duplicates no resource, nothing moves |
| value type owning a resource | `Retained` | the copy names that resource, so the caller keeps it |

Only `Sole` moves the binding. The ownership walk then reports any later read as
E0501.

The last row is why a struct holding an array or an object is never copied by a
bare read: `Retained` keeps the source readable, so two bindings would name one
resource. The line is refused (E0794) and the author writes `copy` or `own`
([`aggregates.md`](aggregates.md), *What `let b = a;` does*).

Two drivers reach the verdict, each needed for a shape the other cannot see:

- `apply_store_consume` reads the store itself. It is all that remains of the
  transfer once `ctor_inline` has spliced the constructor.
- `apply_alloc_consume` reads the allocation node's argument list. That is the
  caller's whole side of the transfer when the constructor is **not** spliced.
  A derived class is kept out of `ctor_inline`, so a derived constructor's
  transfer is read here.

A value read out of a **field**, not held in a binding (`new Wrapper(h.buf)`),
is charged to that **field**, not to the root binding. The object it left still
releases the field at its own teardown. A field still charged at the end of its
block, loop turn, `return` or function body is refused as **E0502**, so the
program is not accepted as a double free.

A local bound from a field (`let c = h.buf;`) is a second name for it, read off
`flow/field_aliases.rs`. Handing `c` on charges `c` and the field both, so the
two spellings of one transfer draw the one E0502. A local written more than once,
or bound from a field the function stores into after binding it, names no single
field and charges only itself.

An **element** is not charged. A
per-slot teardown is emitted only when nothing outside the binding can reach
the objects its slots hold, so `dst[0] = src[0]` abandons the object rather
than releasing it twice.

> **Unverified:** the handling of a projection argument (`new C(h.buf)`) by the
> constructor-call side. `apply_alloc_consume` (`hir_checks/ownership/flow/transfers.rs`)
> reads `allocation_ctor_args` (the verdicts of the constructor the site resolved)
> and resolves each argument through `transfer_source`; it carries no shape test of
> its own, and the code that answers for a projection was not located.

## See also

- [`flow-lattice.md`](flow-lattice.md): E0501 to E0506 in detail.
- [`keywords.md`](keywords.md): why `Shared<T>` is a type and not a prefix.
- [`../tiers/shared-refcount.md`](../tiers/shared-refcount.md): the 16-byte
  refcount header.
- [`../../errors/catalogue.md`](../../errors/catalogue.md): the live ownership-flow
  codes (E0501, E0502, E0504, E0505, E0506), the `share` / `unshare` refusal E0521, and the
  reserved E0503 and E0507, which hold ids so the live set reads as a range.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Transition of a flat buffer or of a `Shared<T[]>` into `own` | Refused with **E0766**. The transition copies a class layout, and an array has no class header to copy. | An array-aware copy through the `[capacity \| length]` header, in `alloc/transitions.rs`. |
| `share` and `unshare` of a non-class payload | Refused by `shared_transition_non_class`. | The same array-aware copy as above. |
| An owned `string` field that the caller's value is parked in | The store reads as `Retained`, so no diagnostic reports that the caller must not keep it. A missing diagnostic, never a wrong one. | A per-field ownership fact read by `Keep::of_stored_type`. |
| Field charges deeper than the chain bound, and fields reached through an array element | Not charged, so no E0502 is raised for them. | `MAX_FIELD_CHAIN` and `field_chain.rs`. |
| An enum with an owning payload, read out of a field and handed to an `own` constructor parameter that `ctor_inline` splices (`let c = h.s; new Other(c)`), or stored into a field by hand (`o.t = h.s`) | The spliced store is all the walk sees, and `Keep::of_stored_type` reads an owning enum as `Retained`, a copy, so neither the local nor the field is charged and no E0502 is raised. The unspliced `new Other(h.s)` reads the constructor's declared `own` and is refused. | One verdict for both drivers: the store door reading what the splice erased, or `ctor_inline` leaving such a constructor unspliced. |

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| The code that answers for a projection argument (`new C(h.buf)`) "was not located" (the Unverified note) | `transfer_source` reads a field read through `field_path_of`, charging the field path, or `UnkeyedField` (the root) when the chain is not keyed. The note is stale | stale | `crates/2-sema/axle_sema/src/hir_checks/ownership/flow/transfers.rs` (`transfer_source`); `crates/2-sema/axle_sema/src/hir_checks/ownership/flow/field_chain.rs` (`MAX_FIELD_CHAIN`) |
| `HirExprKind::TryUnwrapShared(Box<HirExpr>)` | The payload is `Box<HirTryUnwrap>`: the operand plus a `nullability` stamp that drives the null-check elision | stale | `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/intrinsics/shared_call.rs` (`unshare`); `crates/3-codegen/axle_codegen/src/hir_codegen/alloc/transitions.rs` (`emit_try_unwrap`) |
| `ctor_inline` splices any constructor that is a straight line of `self.field = rhs` | The gate is narrower: a base-less class with a synthesised destructor, every field written once, owned fields by `new Leaf(pure args)` of a destructor-free class, plain fields by a pure leaf | missing | `crates/2-sema/axle_sema/src/hir_passes/dispatch/ctor_inline/mod.rs` (`ctor_is_inlinable`, `rhs_is_field_init_ok`) |
