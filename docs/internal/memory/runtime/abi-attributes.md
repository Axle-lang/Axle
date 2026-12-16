# Parameter ABI attributes: `ParamAbiAttrs`

**What.** Every function parameter carries six flags that describe what LLVM may
assume about the argument at the call boundary: `nonnull`, `noundef`, `noalias`,
`readonly`, `writeonly` and `nocapture`. It also carries the value window of an
integer parameter, which codegen spells as an LLVM `range`. Codegen spells each true
flag as the matching LLVM parameter attribute.

**Why.** Each flag removes an assumption LLVM would otherwise have to keep: that a
pointer may be null, that a value may be uninitialised, that two pointers may refer to
the same memory, that the callee may read or write through a pointer, or that a copy
of the pointer may outlive the call. A wrong flag is a silent miscompile (a deleted
store, a dropped load, a reused live allocation), so each flag is granted only when
sema can prove it.

**How to read it.** Two sema passes fill the flags, and codegen transcribes them.

- `hir_analyses::abi::param_abi_attrs` decides `nonnull`, `noundef` and `noalias`
  from the parameter's type, its ownership and the function's shape.
- `hir_analyses::abi::param_ref_attrs` decides `readonly`, `writeonly` and
  `nocapture` from one read-only walk of the function body.

Sema decides, codegen reads (CONV-001): codegen never re-derives a flag from
`HirType`. The flags live on `HirParameter::abi_attrs`. The struct is defined in the vocabulary
crate, next to the storage class of the same parameter:

```rust
// crates/0-base/axle_hir_core/src/verdict/abi/param_slot.rs
pub struct ParamAbiAttrs {
    pub nonnull: bool,    // pointer is non-null at every call site
    pub noundef: bool,    // value is fully initialised
    pub noalias: bool,    // pointer aliases no other parameter
    pub readonly: bool,   // the body never writes through it, and it never escapes
    pub writeonly: bool,  // the body writes through it, never reads it, it never escapes, and it is not passed by address
    pub nocapture: bool,  // no copy of the pointer outlives the call
    pub window: Option<SlotWindow>, // the window every caller was held to, stamped by window_claims
}
```

Related: [`destructors.md`](destructors.md) (index), [`allocator-routing.md`](allocator-routing.md)
(the other storage-class decision sema makes for codegen),
[`../../codegen/optimization/attrs-param.md`](../../codegen/optimization/attrs-param.md)
(the codegen side, per attribute).

## What each pass stamps

| Pass | Flags | Input it reads |
|---|---|---|
| `hir_analyses::abi::param_abi_attrs` | `nonnull`, `noundef`, `noalias` | the parameter type, its ownership keyword, `@noalias`, the function's other parameters |
| `hir_analyses::abi::param_ref_attrs` | `readonly`, `writeonly`, `nocapture` | a walk of the function body |

## `nonnull` and `noundef`

`nonnull` holds when `PointerNullability::admits_nonnull_attr` says the type cannot be
null: `HeapOwned`, `HeapWeak`, `Borrow` and `ArenaRef` qualify. A `Nullable<…>` type
does not. A `HeapShared` parameter qualifies only when its nullability is proven
non-null at the call site, because a zero-initialised `Shared<T>` slot can hand one
out as null.

`noundef` holds for every parameter. Axle has no uninitialised parameter surface, so
the caller always initialises one. A scalar such as `i32` gets `noundef` but not
`nonnull`, since it is not a pointer.

## `noalias`: two sources, one unique-owner condition

`noalias` is the OR of two sources, and both are decided in `param_abi_attrs`:

- **The explicit `@noalias` annotation**, carried into `abi_attrs.noalias` at
  parameter lowering. The author takes responsibility for it.
- **The structural rule.** A parameter earns `noalias` from the structure alone only
  when **both** hold:
  1. it is the function's only pointer parameter, so no sibling can alias it.
     "Pointer parameter" is taken over `param_carries_pointer`, which counts an
     aggregate passed by value that carries a pointer into memory the callee reaches
     (a tuple, a function value, a struct or enum with a pointer in one of its
     fields, nested ones included), not only a parameter that lowers to an LLVM
     pointer;
  2. it is a provable unique owner of what it reaches (`param_is_unique_owner`).

Neither condition suffices alone. Axle does not reject mutable aliasing: a caller can
pass the same buffer twice (`let b = a; f(a, b)`), and an aliasable pointer (`Shared`,
`Weak`, `ArenaRef`, `Ptr`, `Borrow`, or a `Nullable` of one) can reach an object still
reachable elsewhere. `noalias` is among the most miscompile-prone attributes LLVM
has, so a pointer that is not a unique owner earns it only from an explicit
annotation.

A binding that is native (implemented in Rust) stamps its claims only when it speaks
for its symbol alone, meaning no other native links that symbol and the runtime
catalogue does not own it (`bindings_speaking_for_their_symbol`).

## `readonly`, `writeonly` and `nocapture`

These are **not** derived from the ownership keyword. `OwnershipKind::Borrowed` is the
default and is not enforced read-only: `self` is `Borrowed`, yet a method writes
`self.field`. Reading the attributes off the keyword would miscompile.

The walk (`param_ref_attrs`) is conservative. Any use it does not model counts as the
disqualifying case.

| Flag | Granted when | Refused when |
|---|---|---|
| `readonly` | no write lvalue roots at the parameter (`p.f = …`, `p[i] = …`, `*p = …`, `p.f++`, an array operation into `p`) **and** the pointer never escapes | a captured copy could later be written through an alias, which writes through `p` |
| `writeonly` | a write roots at the parameter, the pointee is never read, and the pointer never escapes. A direct store (`p.f = …`, `p[i] = …`, `*p = …`) is read-free; a deeper write (`p.a.b = …`) may load an intermediate pointer, so it counts as a read | a dynamic `T[]` parameter, always: codegen's bounds check loads the length header through the pointer, a read the HIR does not carry. A static `T[N]` has a compile-time length and stays eligible |
| `nocapture` | the pointer reaches no escaping position (returned, thrown, stored into memory or an aggregate, passed to a call, spawned, captured by a closure, address taken) **and** the type is an escapable reference | `Array`, `Function`, `Future` and `Ptr` types, whose capture semantics the attribute would misstate |

`readonly` and `writeonly` are mutually exclusive: a write rules out `readonly`.

The one parameter use that leaves a pointer provably clean is a load through it, or a
comparison. An interior address (`&p.f`, `&p[i]`) is not clean: it carries the
parameter's provenance to a write the walk never sees. The `super(args)` call is
included in the walk, since its base constructor writes through a `self` that the
argument list does not mention.

## Codegen

Each flag reaches LLVM through a slot-level answer. The applier for each group
(`nullness`, `annotated`, `ref_attrs` under
`axle_codegen_lowering/src/optimization/attrs/param_attrs/`) takes the parameter's stamps and the
slot's shape, and returns the attribute kinds that apply. The answer is data, so a
test compares values:

```rust
// axle_codegen_lowering/src/optimization/attrs/param_attrs/annotated.rs
attrs(&param(true), SlotShape::Pointer)  // == [AttrKind::Noalias]
attrs(&param(true), SlotShape::Other)    // == []: noalias needs a pointer slot
```

`contribute` in the same folder is the single walk that asks LLVM what shape a slot
has and files each answer into one plan for the parameter. The plan is attached once
to the function. The per-attribute mapping, including the pointee's
`dereferenceable` and `align`, is in
[`../../codegen/optimization/attrs-param.md`](../../codegen/optimization/attrs-param.md).

The `nocapture` flag is spelled `AttrKind::CapturesNone`: LLVM 21 replaced the
standalone `nocapture` with `captures(none)`.

Codegen holds no derivation logic. If a rule like "is this a pointer parameter" is
written inside codegen, it belongs in `param_abi_attrs` as a stamped boolean. Otherwise
the rule lives in two places and the two drift apart. `SlotClass` follows the same
pattern ([`../../sema/transforms/slot-class.md`](../../sema/transforms/slot-class.md)).

## Limits

| Item | State | Where it would plug in |
|---|---|---|
| Structural `noalias` for a parameter that is not a provable unique owner, or in a function with two or more pointer parameters | not granted. A per-call-site aliasing analysis could recover it for the non-aliased majority | an aliasing analysis in `hir_analyses::abi::param_abi_attrs` |

## See also

- [`destructors.md`](destructors.md): index of the runtime release mechanisms.
- [`allocator-routing.md`](allocator-routing.md): the sister decision of storage class.
- [`../../codegen/optimization/attrs-param.md`](../../codegen/optimization/attrs-param.md): what each attribute becomes in LLVM.
- [`../../sema/transforms/slot-class.md`](../../sema/transforms/slot-class.md): the slot-class annotate pass.

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| The lone-pointer count for structural `noalias` is taken over `param_carries_pointer` only | The count also includes every `ByAddress` parameter, so a `mut` struct parameter beside an `own` pointer denies it `noalias` | missing | `crates/2-sema/axle_sema_passes/src/hir_analyses/abi/param_abi_attrs/mod.rs` (`run`) |
