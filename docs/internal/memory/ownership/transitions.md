# `own ↔ Shared<T>` transitions

**What.** Moving a value from a single-owner `own T` slot into a refcounted
`Shared<T>` slot, or back, is an explicit operation. It has a typed HIR form,
sema-side ownership checks and a dedicated codegen lowering.

**Why.** The two families have different teardown rules. An `own` value is freed
once, at a known point. A `Shared<T>` is freed by its last reference. A silent
conversion between them would hide which rule applies, and it could free the
block twice or never. Making the crossing explicit keeps each value under one rule.

**How to read it.** Two prefix verbs, `share` and `unshare`, are lowered by sema to two dedicated HIR variants. No static `Shared::` spelling exists. This page also covers **what a store or a constructor does to its source**.

| Question | Section |
|---|---|
| Which verbs exist and what do they lower to? | [Surface verbs](#surface-verbs) |
| Who may `share` or `unshare`? | [The right to share](#the-right-to-share), [the right to unshare](#the-right-to-unshare) |
| What IR comes out? | [Codegen](#codegen--emitted) |
| Who releases an object stored in a field or passed to a constructor? | [Owned-object fields](#owned-object-fields), [Constructor arguments](#constructor-arguments) |
| Does a store move its source? | [Stores that outlive their source](#stores-that-outlive-their-source) |

## In the code

| Step | File | Entry point |
|---|---|---|
| Lower the verbs | `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/mem/ownership_verbs.rs` | `share`, `transition` |
| Right to share / unshare | `crates/2-sema/axle_sema_passes/src/hir_checks/ownership/flow/transition_right.rs` | `TransitionRight` |
| Consumption in the flow walk | `crates/2-sema/axle_sema_passes/src/hir_checks/ownership/flow/transfers.rs` | `apply_store_consume`, `apply_alloc_consume` |
| Emit the IR | `crates/3-codegen/axle_codegen_lowering/src/alloc/transitions.rs` | `emit_share_owned`, `emit_try_unwrap` |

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

`copy a` and `own a` over a **struct** are not transitions: `copy` builds a second value and `own` hands the value over, and both lower to calls ([`value-gestures.md`](../../sema/lowering/value-gestures.md)). `copy` is contextual like the four verbs; `own` is the reserved word of the parameter prefix.

**`share`, `unshare`, `downgrade` and `upgrade` are contextual.** The parser reads one as a verb only when the next token starts an operand (a name, `new`, `self` or `ptr`), so `upgrade(x)`, `upgrade.n`, `upgrade[0]` and a bare `upgrade` stay identifiers (`Parser::at_ownership_verb`). The operand binds like a unary operator's: postfix operations belong to it, binary ones do not.

The checks on the operand (class payload, handle class, an array that must be born shared) live in `shared_call` and `weak_call`; the verbs only choose the node.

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
     ──► the value (T | null)      ──► null
```

## HIR variants

- `HirExprKind::ShareOwned(Box<HirExpr>)`: `share x`. Carries the
  source expression that moves into the counted slot.
- `HirExprKind::TryUnwrapShared(Box<HirTryUnwrap>)`: `unshare s`, carrying the operand and a `nullability` stamp that drives the null-check elision. Returns
  `T | null` (the owned value on the unique path, `null` otherwise), lowered as a diamond on the runtime strong count.

The verbs reach the dedicated forms through `axle_sema_lowering::hir_builder::expr::mem::ownership_verbs`, which calls `shared_call::{share, unshare}`; no ordinary FFI call is involved.

### Arrays are not a transition

`share new T[n]` produces no `ShareOwned`: `shared_call::share_array_allocation` retypes the `NewArray` as the handle and `alloc_routing` places it in the shared tier (`HirAllocStrategy::SharedAlloc`). The array is born shared, with nothing copied or freed. Layout: [`../tiers/shared-refcount.md`](../tiers/shared-refcount.md).

Two array shapes would need a copy, and both are refused with **E0766**:

- `share` of an array allocated anywhere except inside the verb's operand;
- `unshare` of a `Shared<T[]>`.

A shared array whose elements own something, or hold a SIMD vector wider than
the shared payload alignment, is refused with **E0766** as well.

## Ownership-flow handling

The flow lattice (`hir_checks::ownership::flow`) walks both variants.

- Misuse surfaces as E0501, E0505 or E0506.
- `share` of a value the function does not own whole, or `unshare` of a reference it does not hold, is **E0521**.
- The array refusals are E0766, raised before either variant is built.

| Variant | Effect on the operand |
|---|---|
| `ShareOwned`, `share x` | read, then `Consumed`: no scope-exit cleanup is filed ([below](#what-share-does-to-the-binding)) |
| `TryUnwrapShared`, `unshare s` | read, then `Consumed` when the function holds the reference ([below](#the-right-to-unshare)) |

Both transitions consume their operand, and `hir_passes::drop_insertion` excludes every transition operand from scope-exit cleanup: the lowering reclaims the storage itself, so the binding is released exactly once. A later read on the same path is **E0501**. Uniqueness is decided at run time by the strong-count check.

### What `share` does to the binding

- `ReleasedElsewhere::consumed_by_transition` withholds it from the release ledger, including the strong-count decrement a plain move would have left.
- A `share` on some paths only is a door like a move: the owned binding carries a drop flag set at the operand, and the scope exit releases it on the paths that skipped the `share` ([`drop-flags.md`](../../sema/transforms/drop-insertion/drop-flags.md#the-doors)). The kernel states it `DepartureKind::IntoCount`.

For `unshare`, the speculative decrement is the drop of this handle's reference, so `s` is gone on both branches.

### The right to share

`share x` frees `x`'s block and hands a copy to the counted handle. That is one release only when nothing else releases `x`, so **the function must own `x` whole**. `hir_checks::ownership::flow::transition_right` asks it of every value the operand can be (each branch of `share (c ? a : b)` included) before consuming:

| Operand | Verdict | Why |
|---|---|---|
| a fresh value, an owned local, an `own` parameter, `self` under `own self` | consumed | the function is its only releaser |
| a parameter it only borrows (`n : T`, `mut n : T`), `self` under `self` / `mut self` | **E0521** | the caller still releases it |
| a local naming such a parameter's storage (`let c = n;`) | **E0521** | renaming a borrow does not make an owner |
| a local held inside another binding (`let c = o.child;`) | **E0521** | `o`'s teardown still releases it |
| a field read (`o.child`), an element read (`xs[0]`) | **E0521** | the object or the array still releases it |

- The parameter test is `Tracker::lent_param`, the one `drop p` reads for E0514: releasing a lent object and sharing it are the same second release.
- A local is tied to what holds it through `Dependents::owners_of` and `holder_of`, the flow-sensitive edges the `drop` side keeps.
- A refused operand stays in its state, so a later read is not a second diagnostic.
- The fix is `own n : T`, `own self`, or `share new …` for an object counted from the start.

The check errs toward accepting: a part reached through `self`, a loop variable or a call whose result names nothing states no edge, and a global, a path or a tuple slot is not asked.

### The right to unshare

`unshare s` releases the reference `s` holds, on the recovering branch and the contended one alike. That is one release only when **`s` holds a reference of its own**. The same door, `TransitionRight::for_unshare`, asks it of every value the operand can be:

| Operand | Verdict | Why |
|---|---|---|
| a fresh handle (`unshare make()`), a `Shared<T>` local | consumed | the copy or the call that bound it raised a count of its own |
| a parameter (`s : Shared<T>`, `mut s`, `own s`, `s : Shared<T> \| null`) | **E0521** | it holds its caller's reference, which the caller releases at its scope exit |
| a field read (`h.s`, `self.s`), an element read (`xs[0]`) | **E0521** | the object or the array releases that reference at teardown |

**`own` does not exempt a parameter.** On a counted handle `own` co-owns: no reference leaves the caller (`Keep::declared`), and the callee only has the counts `refcount_balance` adds where it retains. An accepted `unshare` would drop the caller's count once more than it was raised, aborting on underflow or freeing the object under a live holder.

The fix is to unshare where the reference is held (in the caller), or to copy into a local first, whose `unshare` answers null while the caller, object or array still holds a reference. A `self` is never a `Shared<T>` (E0039).

## Codegen — emitted

`alloc/transitions.rs::{emit_share_owned, emit_try_unwrap}` emit the IR. Both
escape collectors, the stack collector and the arena frame walker, treat the
`ShareOwned` operand as escaping the frame. It therefore stays a real libc
allocation and is never stack- or arena-promoted. The lowering frees it
explicitly, and an arena pointer cannot be freed one at a time.

### `emit_share_owned`

```text
src_ptr    = lower(inner_own)          ; real heap allocation (escape-pinned)
shared_ptr = axle_shared_alloc(sizeof T)
memcpy(shared_ptr, src_ptr, sizeof T) ; copies the __type_id tag too
libc::free(src_ptr)                   ; old heap buffer reclaimed
return shared_ptr
```

- The whole struct is copied with its RTTI tag (leading for classes, trailing for exceptions), so no separate stamp is needed.
- The operand is `Consumed` and excluded from drop insertion, so this `free` is the only release.
- `axle_shared_alloc` aborts on out-of-memory and never returns null, so codegen emits no exception poll. This matches the arena and libc tiers and keeps the allocation inlinable as a native-IR leaf.

### `emit_try_unwrap`

```text
shared_ptr = lower(inner_shared)
is_last    = axle_refcount_decrement(shared_ptr) == last   ; this IS the drop of our reference
if is_last {
    own_ptr = malloc(sizeof T)
    memcpy(own_ptr, shared_ptr, sizeof T)
    axle_shared_free(shared_ptr)      ; orphaned header and payload released
    return own_ptr                    ; the T | null result, non-null
} else {
    return null                       ; another reference is live; our handle is released
}
```

- The contended branch does not restore the increment: a failed unwrap really releases the reference, and the surviving holders free at their own scope exits.
- The `T | null` result lowers to an opaque pointer, so the merge is one phi against null.
- When the count is atomic, an `Acquire` fence precedes the `memcpy` on the unique branch, so the copy sees writes made before another thread's release decrement.

### Scope exit of the recovered value

The `own T` recovered by `try_unwrap` is a fresh libc allocation the escape pass cannot promote. `drop_insertion` emits a scope-exit `HirStmtKind::DropOwnedObject` (destructor, then `free`, null-guarded since the value is `T | null`), unless the binding is moved out (returned, passed, stored or re-wrapped). Codegen: `axle_codegen_lowering::alloc::free::lower_drop_owned_object`.

## Owned-object fields

A `HeapOwned<class>` field is released by the container's synthesised
destructor, not by `drop_insertion`.

`field_cleanup::owned_field_cleanup` maps such a field to `ReleaseShape::Object(Option<TypeId>)`. Every class pointee takes the same statement, with or without a destructor:

| Pointee | Statement |
|---|---|
| a class, with a destructor | `HirStmtKind::DropOwnedObject`: call `__dtor`, then `free` |
| a class, no destructor | `HirStmtKind::DropOwnedObject` with the dtor call absent, then `free` |
| not a class | `HirStmtKind::Free`, a plain null-safe `free` |

**Alias safety.** `outer.inner = new Inner()` is sound: the escape pass force-marks the object frame-escaping (`is_heap_owned_object` calls `mark_frame`), so it is a real heap allocation, and the source local is skipped by drop insertion (`moved_out`). Exactly one `free` fires, through the container's destructor.

## Constructor arguments

`new Class(args)` is a call like any other: a parameter the constructor parks in a field outlives the call, and the object's teardown releases it.

### What moves and what is only lent

- `collect_moved_out` asks `OwnershipFacts::allocation_ctor_args` about each allocation node (`HeapAlloc`, `StackAlloc`, `ArenaAlloc`, `SharedAlloc`) and moves a retained source local out. It does so only when the class has a destructor and the declaring local is not rebound, else the release would be suppressed and the buffer would leak.
- All four tiers answer alike. The question is what the constructor does with
  the argument, not where the object it builds lives.
- A retained argument is a **door** ([`drop-flags.md`](../../sema/transforms/drop-insertion/drop-flags.md#the-doors)), as is the field store a spliced constructor leaves. A local parked on some paths only carries a drop flag, set at the argument, and its scope releases it on the others. A door into an object bound under a rebound local moves nothing and refuses the name a flag.
- An argument the constructor only **reads** is lent. `allocation_ctor_args(..).retains()` names what the object keeps, and an `own` parameter counts as kept.
- A strong-counted argument is **co-owned, not moved**: the field store raises a `RefcountInc` and the source keeps its scope-exit decrement, as with an `EnumCtor` payload.

### `super(…)` gives and lends like `new`

A derived constructor hands its arguments to the one of its base. Each pass that reads the
arguments of an allocation reads those of `HirStmtKind::SuperCall` by the same door,
`OwnershipFacts::constructor_args`.

```text
                       constructor_args(constructor, arguments)
                                      │
          ┌───────────────────────────┴───────────────────────────┐
     the base keeps it                                    the base only reads it
          │                                                       │
 escape      outlives this frame                          stays where it is
 moved_out   this scope does not release it               released at this scope's end
 flow        a later use is E0501                         may be read or dropped after
```

| | `new Base(own v)` | `super(own v)` |
|---|---|---|
| Who releases `v` | the object's teardown, when it runs | the object's teardown: the object outlives the derived constructor in every case |
| A name given on some paths only | carries a drop flag | carries none, and may leak on the others: the doors are listed on expressions |

Guards: `a_variable_given_to_super_is_released_by_the_object.axle`,
`an_argument_of_super_is_released_like_one_of_new.axle` (`compile_pass/memory/`) and
`a_variable_dropped_after_super_took_it.axle` (`compile_fail/ownership/`).

### Temporaries bound by `own_arg_temps`

An unnamed value handed to a position that only reads it gets a name, so `drop_insertion` can release it at the caller's scope exit.

| Shape | What happens |
|---|---|
| `new Holder(new Tag())`, `new Holder(make())`, argument only read | bound |
| `make().surface` (the receiver of a field read) | bound; the read is a view into the name. A `Shared` receiver binds the handle |
| value of a store to a place reached without acting (`n = n + make().size`, `n += make().size` unless `n`'s address is taken, `h.tag = make().tag`) | walked the same way |
| store through a pointer, or a computed place | the names are made [inside the value](../../sema/transforms/own-arg-temps.md#where-it-names-in-place) |
| a struct value owning storage, read through a field (`makeSB(k).n`) | bound; its release is the struct's destructor. Handed to a constructor it belongs to the object |
| a cast of a name (`h as Holder`, inside `if (h != null)`) | not bound: a second binding would file a second release |
| a cast of an unbound call result (`make() as T \| null`), a `T \| null` result over an owning `T` | owes the release like the call |
| a call result that is a view of an argument (an accessor returning a field) | not named (`OwnershipFacts::result_names_an_argument`); a leak at worst for an unnarrowed callee. A strong `Shared` result is the exception |

### When the constructor is spliced into its caller

`ctor_inline` splices a constructor whose body is only `self.field = rhs`, one per field, under `ctor_is_inlinable`: a base-less class with a synthesised destructor, every field written once, owned fields built by `new Leaf(pure args)` of a destructor-free class, plain fields by a pure leaf. Each store becomes an ordinary `Assign` to a `Field` lvalue, which the move collector recognises.

A constructor with any other statement is not spliced, so the allocation node survives with its arguments: the shape the constructor rule reads.

Guard: `tests/samples/compile_pass/memory/array_argument_parked_in_a_constructor_field.axle`. The `ctor_arg_tests` in `drop_insertion::bindings::moved_out` also assert that its `main` still carries an allocation node with arguments, so the sample cannot silently stop exercising the rule.

## Stores that outlive their source

**`place = value` is a transfer whenever the place outlives the binding the value came from**: a hand-written `h.w = mine`, or the `self.w = b` of a spliced constructor. The effect on the source is read from the value's type (`Keep::of_stored_type`, the rung the parameter table carries):

| Value type | Verdict | Effect on the source |
|---|---|---|
| buffer or class object | `Sole` | the store takes it, the binding moves |
| `Shared<T>` or `string` | `Retained` | the store only co-owns it |
| value type owning nothing | `Nothing` | the copy duplicates no resource, nothing moves |
| value type owning a resource | `Retained` | the copy names that resource, so the caller keeps it |

Only `Sole` moves the binding, and a later read is E0501.

The last row is why a struct holding an array or an object is never copied by a bare read: `Retained` keeps the source readable, so two bindings would name one resource. The line is refused (E0794) and the author writes `copy` or `own` ([`aggregates.md`](aggregates.md#what-let-b--a-does)).

Two drivers reach the verdict, each needed for a shape the other cannot see:

| Driver | Reads | Covers |
|---|---|---|
| `apply_store_consume` | the store itself | all that remains once `ctor_inline` spliced the constructor |
| `apply_alloc_consume` | the allocation node's argument list | an unspliced constructor, so a derived class (kept out of `ctor_inline`) |

Both resolve the source through `transfer_source` (`transfers.rs`): a binding, a field (the field is charged, so `new C(h.buf)` charges `h.buf`), or a field read through a step the lattice does not key (nothing is charged, the binding still answers the `own`-from-borrow test). An element, a tuple slot, `self` and a global are not charged. `apply_alloc_consume` also refuses a borrowed source for an `own` parameter.

### What a gift is charged to

A gift is charged to the **place the value came from**, whatever name it is written through. The relation in [`explicit-drop.md`](../runtime/explicit-drop.md#aliases) says what the name denotes at that point of the flow.

| Written | Charged | Then |
|---|---|---|
| `eat(own a)` | `a` | a later read of `a` is E0501 |
| `new Wrapper(h.buf)` | the field `h.buf` | `h` still releases it at teardown: **E0502** unless the field is refilled first |
| `let c = h.buf; eat(own c)`, `c = h.buf;` | `c` **and** `h.buf` | the same E0502, whichever spelling hands it on |
| `let c = h.buf; h.buf = fresh; eat(own c)` | `c` | accepted: the field holds another object, `c` is the only name of the old one |
| `let b = p; eat(own b)`, `p` borrowed | nothing | **E0504**, as `eat(own p)` is: the caller still owns the object |
| `var b = p; b = new Node(1); eat(own b)` | `b` | accepted: `b` holds an object of its own |

A field still charged at the end of its block, loop turn, `return` or function body raises E0502; one path is enough, since it releases the object twice.

An **element** is not charged: a per-slot teardown is emitted only when nothing outside the binding can reach the objects its slots hold, so `dst[0] = src[0]` abandons the object rather than releasing it twice.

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
