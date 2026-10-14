# ABI attributes and call effects

Five stamps encode calling-convention attributes, access facts and call-site
behaviour.

## `param_abi_attrs`

Stamps the per-type / structural three of `abi_attrs: ParamAbiAttrs` —
`nonnull`, `noundef`, `noalias` — on every `HirParameter` (the other
three, `readonly` / `writeonly` / `nocapture`, are stamped by the
separate `param_ref_attrs` pass below). Codegen reads the booleans and
applies the matching LLVM `nonnull` / `noundef` / `noalias` parameter
attribute without re-inspecting the HIR type — `ParamAbiAttrs` is the
single ABI-attribute surface a parameter carries.

`nonnull` / `noundef` are type-derived (predicate
`PointerNullability::admits_nonnull_attr` over `HirType::is_nonnull_pointer`,
the single source of truth shared with the load-side analysis below; a
`Shared<T>` also needs the parameter's `nullability` proof, since a zeroed
slot hands one out as null; `noundef` holds universally). `noalias`
combines two sound sources, OR-ed, and this is the **only** place it is
decided:

- the explicit source `@noalias` annotation, carried into `abi_attrs`
  at parameter lowering and preserved by this pass;
- the **structural** rule: an `own<T>` pointer parameter that is the
  **lone pointer parameter** of its function. With no sibling pointer
  parameter there is nothing for it to alias, so `noalias` holds
  regardless of what the caller passes. A function with two or more
  pointer parameters gets no structural `noalias` — Axle does not reject
  mutable aliasing (`let b = a; f(a, b)` hands two parameters one
  buffer), so stamping every `own<T>` pointer would be a miscompile.

The lone-pointer count is computable here because the pass has the whole
function in hand; the pointer-ness predicate mirrors codegen's
`param_abi_type` lowering (pointer-like / `String` / `Array` / raw `Ptr` /
function pointer / non-handle `User(id)`). Which `User(id)` is a pointer is
the one door `HirTypeDef::param_abi_is_pointer`, read — not a local
`Class | Exception` list — so a class, an exception and a trait all count
(traits are reference types too), while stdlib handle classes lower to `i64`
and do not. Codegen reads the three booleans and applies the matching LLVM
attribute without re-inspecting `HirType`.

A **native** binding stamps these only when it speaks for its symbol alone:
it is the one native linking that symbol (`HirFunction::linked_symbol`) and
the runtime catalogue (`abi::runtime_fn`) does not declare it. Its claims are
read off its own Axle types but land on the symbol's single declaration, so
two bindings of one symbol (`cstr::strlen(string)` and
`mem::libc_strlen(ptr)`), or a binding of a catalogued one (`free`), leave
every parameter with no claim at all.

## `param_ref_attrs`

Stamps the body-walk three of `ParamAbiAttrs` — `readonly`, `writeonly`,
`nocapture` — from one read-only walk of each function body. These are
**not** derived from an ownership keyword (`OwnershipKind::Borrowed` is
the default and is *not* enforced read-only — every `self` is `Borrowed`
yet a method writes `this.field`), so reading them off the keyword would
be a miscompile. The walk is a conservative over-approximation of
"written-through", "read-through", and "escapes":

- **`readonly`** — no write lvalue roots at the parameter (`p.f = …`,
  `p[i] = …`, `*p = …`, `p.f++`, an `ArrayFill`/`ArrayCopy` into `p`)
  **and** the pointer never escapes (a captured copy could be written
  through an alias later).
- **`writeonly`** — the mirror: the body writes through the parameter,
  reads none of its pointee, and never captures it. A read `Field` /
  `Index` / `Deref` / `TupleAccess` receiver, a read-modify-write target,
  or an `ArrayCopy` source marks it `read` and kills the bit; only a
  direct store is read-free (a deep-projection write is conservatively a
  read). A **dynamic array `T[]`** is excluded outright — codegen's bounds
  guard loads the length header *through* the parameter, a read the HIR
  never carries. Mutually exclusive with `readonly`.
- **`nocapture`** — the pointer never reaches a capturing position
  (returned, thrown, stored, passed to a call, spawned, closure-captured,
  `&p`) **and** its type is an escapable-ref shape (`Array` / `Function` /
  `Future` / `Ptr` excluded).

A wrong `readonly` lets `-O2` delete a store, a wrong `writeonly` drop a
load, a wrong `nocapture` reuse a live allocation — all silent
miscompiles — so any unmodelled use defaults to the disqualifying case.

The escape half is the shared
[`axle_hir_facts::ownership::param::capture`](../../../../../crates/2-sema/axle_hir_facts/src/ownership/param/capture/mod.rs)
walk, which `hir_passes::param_rc_convention` also reads, so the two cannot
disagree about what escapes. It classifies *positions a parameter occurs in* —
and one call in the language occurs nowhere: `super(args)` carries the
arguments only, the `self` pointer being synthesised by codegen at the call
site. A constructor that delegates and stores nothing of its own therefore
contains no occurrence of `self` at all; read as clean, it would be stamped
`readonly` on the pointer the *base* constructor writes its fields through, and
LLVM would answer a later read of an inherited field with the zero-initialiser
at `-O2`. The walk captures the receiver on the statement itself, because the
fact is that the pointer reaches a callee, not that a `SelfExpr` node appears
in an argument list.

## `load_abi_attrs`

Stamps two load-ABI facts. The `nonnull` fact rides two load paths, both
via the `HirType::is_nonnull_pointer` predicate shared with
`param_abi_attrs`:

- **Field loads** — `load_attrs.nonnull` on every `HirFieldExpr`
  (`Field` and `SafeField`). For `SafeField` (`obj?.field`) the load
  codegen emits inside the receiver-non-null branch materialises the
  field's **declared** type, and that is the type tested — never
  `expr.ty` peeled. `x?.f` is `T | null` whether `f` was declared `T` or
  already `T | null`, so peeling the result would stamp `!nonnull` on a
  load that reads a null slot: LLVM then proves the path undefined and
  deletes it. The declaration is read by `(origin, index)` on the type's own
  field list, the same lookup codegen's `read::class::field_type` makes.
- **Local loads** — `HirLocal::load_nonnull: bool`. The bare `Local(id)`
  read carries no access-node payload, so the fact lives on the binding;
  codegen reads `cg.current_local(id).load_nonnull` and stamps `!nonnull`
  on the local-load instruction (mirror of the field-load path). The
  type alone is not the answer here either: a pointer local bound from a
  zeroed slot (`let x = cells[i]`) holds a null its type denies — a
  `Shared<T>` and an owned object alike, since a container read reaches both —
  so the bit requires `HirLocal::nullability == NonNull` for every pointer type,
  where a parameter or a return asks it of a `Shared<T>` only
  (`PointerNullability::admits_nonnull_attr`). The proof is stamped by
  `hir_passes::local_nullability` — the proof that every value the binding
  can hold traces to a closed list of trusted producers (a fresh allocation,
  another proven local, a `Cast` of one, or a runtime branch every arm of
  which qualifies). A call result, a parameter read or any other opaque
  value leaves the binding unproven, because this function's own body cannot
  see whether that value itself came from a container read.

The `dereferenceable` fact rides the field-load path only:
`load_attrs.dereferenceable: Option<TypeId>` holds the **pointee class
id** when the field materialises an `own` / `shared` / `borrow` /
`arenaref` of a user class (`weak` excluded — its payload may already be
freed). The eligibility mirrors the parameter-side
[`../../../codegen/optimization/attrs-param.md`](../../../codegen/optimization/attrs-param.md)
gate. The *size* `N` is deliberately **not** stamped here: codegen
projects `abi_size` off its authoritative `TargetData` layout, so sema
and codegen cannot drift on an over-stated `N` (which would be a UB
speculative read). Codegen attaches `!nonnull` / `!dereferenceable(N)`
from the stamps instead of testing the HIR type. The `noundef` slot
still needs a witness the load site doesn't always carry.

## `access_bytes`

Stamps an `AccessBytes` on every field and index access, read and write:
`HirFieldExpr.bytes` (`Field` and `SafeField`), `HirIndexExpr.bytes`, the
`bytes` of `HirLValue::Field` / `HirLValue::Index`, and
`CallEffect::buffer_bytes` on a vector builtin that addresses a buffer
(`VectorOp::addresses_buffer`: `load`, `store`, `storeCompressed`) — the lanes
at `buf[i .. i + L)` are the bytes an index into `buf` reaches, so they take
the verdict that index would. `Reinterpreted` says the
access reached its bytes through a raw pointer — `*p`, `p[i]`, `(*p).f`, and
any projection whose receiver's own stamp says so — and may state nothing
about them; `Declared` says the address holds the type the access names.

The verdict belongs to the addressing chain, not the leaf, so the walk is
post-order: a receiver's stamp is already the answer for everything beneath
it, and one pass decides the read and the write of one place alike. `*p = v`
carries no stamp of its own: `HirLValue::access_bytes` answers
`Reinterpreted` for it whatever `p` is, the direction that only costs an
optimisation.

`ReinterpretedAligned` is the one claim a raw access may still make: the
address is a multiple of the carried `ProvenAlign`, and nothing else is stated.
Two sources prove an alignment without the target's record layout —
`HirType::loaded_pointer_alignment` (a `Shared<T>` handle) and a scalar
binding's own width (its slot is laid out at that alignment). The proof travels
the expression (a pointer reinterpretation is the same address, `&x` is `x`'s
slot), and an index narrows it by the element's alignment: `p[i]` is
`p + i·sizeof(T)`, and `sizeof(T)` is a multiple of `alignof(T)`, so the step
lands on that boundary whatever `i` is. A field's byte offset is the target's
layout, which sema does not own, so a field access through a raw pointer states
no alignment. A local any write touches is given no alignment at all — the
demotion `index_signedness` rests on.

Codegen reads the stamp through `AliasTag` — no `!tbaa`, no `!range`, no
`!nonnull` under `Reinterpreted`, and byte alignment unless a `ProvenAlign` was
stamped. The default is `Reinterpreted`, so a node the pass never reached states
nothing. The row runs after every transform and analysis that builds an access; see
[`../../../codegen/optimization/metadata.md`](../../../codegen/optimization/metadata.md)
for the miscompile the rule exists for.

## `call_effects`

Stamps two per-call-site facts on `HirCallExpr.effect`:

- `tail_position` — a projection of `program.tail_call_sites` (computed
  by `tail_call`) onto the owning call node (`TailPosition::No` →
  `::Tail`). Codegen reads the local field to apply the LLVM `tail`
  qualifier rather than consulting the `HirNodeId`-keyed set per call.
- `preserves_caller_locals` — whether this specific call provably
  cannot clobber the caller-visible state codegen caches (locals via
  `local_load_cache`, heap pointers via `heap_ptr_cache`), so the
  caches survive across it. `true` for a non-throwing `Function` target
  whose args are all by-value scalars (no pointer could alias a caller
  local), a side-effect-free `Builtin`, or a pure `VectorBuiltin`;
  conservatively `false` for methods / ctors / throwing / pointer-arg
  calls. Codegen clears the caches exactly when this is `false`.

This is a per-call-site fact (it depends on *this* call's args), not a
per-function one — hence it belongs on the node, not the callee. Sema
stamps it so codegen reads the field instead of re-deriving the alias
safety (CONV-001). Must run after `tail_call` and `may_throw`.

## See also

- [`../lowering-stamps.md`](../lowering-stamps.md) — the master index
- [`../tail-call-inline.md`](../tail-call-inline.md) — full `call_effects` context
- [`../../../codegen/optimization/attrs-param.md`](../../../codegen/optimization/attrs-param.md) — codegen parameter ABI lowering
- [`../../../codegen/optimization/metadata.md`](../../../codegen/optimization/metadata.md) — codegen load ABI lowering
