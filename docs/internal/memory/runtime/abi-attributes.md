# Parameter ABI attributes: `ParamAbiAttrs`

**What.** Every function parameter carries flags stating what LLVM may assume about the argument at the call boundary (`nonnull`, `noundef`, `noalias`, `readonly`, `writeonly`, `nocapture`), plus the value window of an integer parameter, spelled as an LLVM `range`.

**Why.** Each flag removes an assumption LLVM would otherwise keep. A wrong one is a silent miscompile (a deleted store, a dropped load, a reused live allocation), so a flag is granted only when sema can prove it.

**How to read it.** Sema decides and codegen transcribes (CONV-001): the flags live on `HirParameter::abi_attrs` and codegen never re-derives one from `HirType`.

```text
 param_abi_attrs   type, ownership, @noalias, sibling params   ─► nonnull, noundef, noalias
 param_ref_attrs   one read-only walk of the body              ─► readonly, writeonly, nocapture
 window_claims     every caller held to a window               ─► window
                                │
                                ▼   HirParameter::abi_attrs
 codegen optimization/attrs/param_attrs/   one plan per parameter ─► LLVM attributes
```

## In the code

| Step | File | Entry point |
|---|---|---|
| The struct | `crates/0-base/axle_hir_core/src/verdict/abi/param_slot.rs` | `ParamAbiAttrs` |
| `nonnull`, `noundef`, `noalias` | `crates/2-sema/axle_sema_passes/src/hir_analyses/abi/param_abi_attrs/` | `run` |
| `readonly`, `writeonly`, `nocapture` | `crates/2-sema/axle_sema_passes/src/hir_analyses/abi/param_ref_attrs.rs` | `run` |
| Integer window | `crates/2-sema/axle_sema_passes/src/hir_analyses/abi/window_claims.rs` | `HirParameter::set_entry_window` |
| Emission | `crates/3-codegen/axle_codegen_lowering/src/optimization/attrs/param_attrs/` | `contribute` |

The per-attribute LLVM mapping (including `dereferenceable` and `align` of the pointee) is in [`attrs-param.md`](../../codegen/optimization/attrs-param.md).

## `nonnull` and `noundef`

- `nonnull` holds when `PointerNullability::admits_nonnull_attr` says the type cannot be null: `HeapOwned`, `HeapWeak`, `Borrow`, `ArenaRef`.
- A `Nullable<…>` never qualifies. A `HeapShared` parameter qualifies only when proven non-null at the call site, since a zero-initialised `Shared<T>` slot can hand one out as null.
- `noundef` holds for every parameter: Axle has no uninitialised parameter. An `i32` gets `noundef` but not `nonnull`.

## `noalias`: two sources

`noalias` is the **OR** of two sources, both decided in `param_abi_attrs`:

| Source | Condition |
|---|---|
| the explicit `@noalias` annotation | carried in at parameter lowering; the author takes responsibility |
| the structural rule | the only pointer parameter **and** a provable unique owner (`param_is_unique_owner`: `own` + `HeapOwned`) |

**Both halves of the structural rule are needed.** Axle does not reject mutable aliasing (`let b = a; f(a, b)`), and an aliasable pointer (`Shared`, `Weak`, `ArenaRef`, `Ptr`, `Borrow`, or a `Nullable` of one) can reach an object still reachable elsewhere.

**What counts as a pointer parameter** for the "only one" test:

- any parameter `param_carries_pointer` accepts, which includes an aggregate passed by value holding a pointer into memory the callee reaches (a tuple, a function value, a struct or enum with a pointer field, nested ones included);
- every `ByAddress` parameter, so a `mut` struct parameter beside an `own` pointer denies it `noalias`.

A **native** binding stamps its claims only when it speaks for its symbol alone: no other native links that symbol and the runtime catalogue does not own it (`bindings_speaking_for_their_symbol`). Otherwise its parameters get the default (nothing).

## `readonly`, `writeonly` and `nocapture`

**These come from the body, never from the ownership keyword.** `OwnershipKind::Borrowed` is not enforced read-only for LLVM's purposes: `self` is `Borrowed`, yet a method writes `self.field`.

The walk is conservative: any use it does not model counts as disqualifying.

| Flag | Granted when | Refused when |
|---|---|---|
| `readonly` | no write lvalue roots at the parameter (`p.f = …`, `p[i] = …`, `*p = …`, `p.f++`, an array operation into `p`) and the pointer never escapes | a captured copy could later be written through an alias |
| `writeonly` | a write roots at it, the pointee is never read, the pointer never escapes | the pointee is read; a dynamic `T[]` always |
| `nocapture` | the pointer reaches no escaping position and the type is an escapable reference | `Array`, `Function`, `Future`, `Ptr` (the attribute would misstate their capture) |

Details:

- `readonly` and `writeonly` are mutually exclusive: a write rules out `readonly`.
- For `writeonly`, a direct store (`p.f = …`, `p[i] = …`, `*p = …`) is read-free; a deeper write (`p.a.b = …`) may load an intermediate pointer, so it counts as a read.
- A dynamic `T[]` is never `writeonly`: codegen's bounds check loads the length header through the pointer, a read the HIR does not carry. A static `T[N]` has a compile-time length and stays eligible.
- **Escaping positions**: returned, thrown, stored into memory or an aggregate, passed to a call, spawned, captured by a closure, address taken.
- A pointer stays clean only through a load or a comparison. An interior address (`&p.f`, `&p[i]`) is not clean: it carries provenance to a write the walk never sees.
- The `super(args)` call is walked, since its base constructor writes through a `self` the argument list does not mention.

A parameter passed by read-only address is `readonly` and `noalias` on its slot ([`aggregates.md`](../ownership/aggregates.md#a-struct-only-read-the-read-only-address)).

## The integer window

`window` is the range every call hands an integer parameter, when sema proved that every caller was held to it: each call stores the argument through the window check, and no caller outside the program can reach the function. `None` states nothing, which costs an optimisation and never a poison value. It is not persisted: it rests on one compilation's address-taken set.

## What codegen does with the flags

Each group has an applier (`nullness`, `annotated`, `ref_attrs` under `optimization/attrs/param_attrs/`) taking the parameter's stamps and the slot's shape and returning the attribute kinds that apply. The answer is data, so a test compares values:

```rust
attrs(&param(true), SlotShape::Pointer)  // == [AttrKind::Noalias]
attrs(&param(true), SlotShape::Other)    // == []: noalias needs a pointer slot
```

`contribute` is the single walk that asks LLVM what shape a slot has and files each answer into one plan, attached once to the function.

- `nocapture` is spelled `AttrKind::CapturesNone`: LLVM 21 replaced `nocapture` with `captures(none)`.
- Codegen holds no derivation logic. A rule like "is this a pointer parameter" belongs in sema as a stamped boolean, or it lives in two places that drift. `SlotClass` follows the same pattern ([`slot-class.md`](../../sema/transforms/slot-class.md)).

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Structural `noalias` for a non-unique owner, or a function with two or more pointer parameters | Not granted; a per-call-site analysis could recover it for the unaliased majority | an aliasing analysis in `hir_analyses::abi::param_abi_attrs` |

## See also

- [`destructors.md`](destructors.md) — index of the runtime release mechanisms
- [`allocator-routing.md`](allocator-routing.md) — the sister decision of storage class
- [`attrs-param.md`](../../codegen/optimization/attrs-param.md) — what each attribute becomes in LLVM
- [`slot-class.md`](../../sema/transforms/slot-class.md) — the slot-class pass
