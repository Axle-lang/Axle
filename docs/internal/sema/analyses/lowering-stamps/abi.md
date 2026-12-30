# ABI attributes and call effects

**What.** The stamps that tell codegen which LLVM attributes a parameter, a load
or a call site may carry, and what the bytes of a field or index access may claim.

**Why.** Each LLVM attribute is a *proof* the optimiser acts on. A `readonly`
that is not true lets `-O2` delete a store. A `nonnull` that is not true lets it
fold a null check away.

Sema holds the proof, and codegen only transcribes it (CONV-001).

**How.** Each stamp is written by one sema pass onto a field of the HIR, and read
back by one codegen function. The flow for every row is the same:

```text
sema pass  ──writes──▶  HIR field  ──read by──▶  codegen function  ──emits──▶  LLVM attribute
```

| Question | Section |
|---|---|
| Why does a parameter lack `nonnull` / `noalias`? | [`param_abi_attrs`](#param_abi_attrs) |
| Why no `readonly` / `writeonly` / `nocapture`? | [`param_ref_attrs`](#param_ref_attrs) |
| Why no `!nonnull` on a load? | [`load_abi_attrs`](#load_abi_attrs) |
| Why no alias tag on an access? | [`access_bytes`](#access_bytes) |
| Why is a field read off the element? | [`field_receiver`](#field_receiver) |
| Why did a call clear the caches, or keep `tail`? | [`call_effects`](#call_effects) |

The files are under `crates/2-sema/axle_sema_passes/src/hir_analyses/` (`abi/`,
`effects/`, `layout/`) and the readers under `crates/3-codegen/axle_codegen_lowering/src/`.
When a stamp is absent, codegen emits nothing extra: no attribute, no metadata, and
every cache is cleared.

## The stamps at a glance

| Field | Type | Writer pass | Reader (codegen) |
|---|---|---|---|
| `HirParameter.abi_attrs` (`nonnull`, `noundef`, `noalias`) | `ParamAbiAttrs` | `hir_analyses::abi::param_abi_attrs` | `read/parameter.rs::abi_attrs`, `optimization/attrs/param_attrs/{nullness,annotated}.rs` |
| `HirParameter.abi_attrs` (`readonly`, `writeonly`, `nocapture`) | `ParamAbiAttrs` | `hir_analyses::abi::param_ref_attrs` | `optimization/attrs/param_attrs/ref_attrs.rs::attrs` |
| `CallSiteFacts.read_only_arg_sources` | `Vec<ReadOnlyArgSource>` | `hir_analyses::abi::read_only_forwarding` | `expr/args.rs`, `hir_analyses::effects::tail_call` |
| `HirParameter.passing` | `ParamPassing` | `hir_passes::param_passing` | `types/table.rs::param_abi_type`, `functions/bind_params.rs` |
| `HirFieldExpr.load_attrs` (`nonnull`, `dereferenceable`) | `LoadAbiAttrs` | `hir_analyses::abi::load_abi_attrs` | `mem/field.rs::field` |
| `HirLocal.load_nonnull` | `bool` | `hir_analyses::abi::load_abi_attrs` (from `HirLocal.nullability`) | `read/local.rs` |
| `HirFieldExpr.bytes`, `HirIndexExpr.bytes`, `HirLValue::{Field,Index}.bytes`, `CallEffect::buffer_bytes` | `AccessBytes` | `hir_analyses::layout::access_bytes` | `AliasTag::of` / `AliasTag::of_place` |
| `HirCallExpr.effect.tail_position` | `TailPosition` | `hir_analyses::effects::tail_call` (and its rerun `tail_call_post_fault`) | `expr/calls.rs` (LLVM `tail`) |
| `HirCallExpr.effect.preserves_caller_locals` | `bool` | `hir_analyses::effects::call_effects` | `expr/calls.rs` (cache clear after the call) |
| `CallEffect::caller_buffers()` (on `CallSiteFacts`) | `CallerBuffers` | `hir_analyses::effects::call_effects` | `expr/calls.rs` (which caches the clear takes) |
| `HirFieldExpr.receiver_storage` | `FieldReceiverStorage` | `hir_analyses::layout::field_receiver` | `mem/field.rs::field_read_base_ptr` |

What each stamp means, in the order of the table:

- `HirParameter.abi_attrs` (`nonnull`, `noundef`, `noalias`): per-type and
  structural facts about a pointer parameter.
- `HirParameter.abi_attrs` (`readonly`, `writeonly`, `nocapture`): body-walk facts
  about how the callee touches the pointer.
- `CallSiteFacts.read_only_arg_sources`: per argument of a call, whether a
  read-only parameter reads a copy made for the call or the caller's own incoming
  copy. Sema's readers judge it through `HirExpr::checked_read_only_source`;
  codegen reads it as stamped. Not persisted.
- `HirParameter.passing`: how the parameter crosses the call. Not persisted,
  recomputed from the signature and the body.
  - `ByAddress`: the caller's own address (a `mut` struct).
  - `ByReadOnlyAddress`: the address of a struct the body only reads, either a
    copy made for the call or the caller's own incoming copy passed on.
  - A value, otherwise.
- `HirFieldExpr.load_attrs` (`nonnull`, `dereferenceable`): the field load may be
  marked `!nonnull` and `!dereferenceable`.
- `HirLocal.load_nonnull`: a bare local read may be marked `!nonnull`.
- `HirFieldExpr.bytes`, `HirIndexExpr.bytes`, `HirLValue::{Field,Index}.bytes`,
  `CallEffect::buffer_bytes`: whether the bytes of an access hold the type the
  access names.
- `HirCallExpr.effect.tail_position`: the call may carry the LLVM `tail`
  qualifier.
- `HirCallExpr.effect.preserves_caller_locals`: the call cannot disturb the
  caller's cached loads.
- `CallEffect::caller_buffers()`: a call that disturbs the caller's loads still
  moves no buffer. Not persisted.
- `HirFieldExpr.receiver_storage`: the receiver is a struct held inline in an
  array element, addressed where it sits. Not persisted.

`ParamAbiAttrs` is the single ABI-attribute surface a parameter carries. Its six
booleans are filled by two passes that never write each other's bits. Its
`window` field (the `range` attribute) is written by `window_claims`, listed in the
[master table](../lowering-stamps.md#master-table-of-stamps). The master table also holds the
return-side claim, `HirFunction::return_pointer_claim`.

## `param_abi_attrs`

Stamps the per-type and structural three of `ParamAbiAttrs` on every
`HirParameter`: `nonnull`, `noundef`, `noalias`. Codegen applies the matching
LLVM attribute without looking at the HIR type again.

**`nonnull` and `noundef`** are type-derived. `nonnull` comes from
`PointerNullability::admits_nonnull_attr` over `HirType::is_nonnull_pointer`,
the same predicate the load side uses. A `Shared<T>` also needs the
parameter's `nullability` proof, because a zeroed slot hands one out as null.
`noundef` holds for every parameter, since Axle initialises every parameter
at the call site.

**`noalias`** is OR-ed from two sources, and this pass is the only place it
is decided:

1. the explicit `@noalias` annotation, carried into `abi_attrs` at parameter
   lowering and preserved here;
2. the **structural** rule: an `own<T>` pointer parameter that is the
   **lone pointer parameter** of its function has no sibling to alias.

Axle does not reject mutable aliasing (`let b = a; f(a, b)` hands two
parameters one buffer), so a function with two or more pointer parameters
gets no structural `noalias`. Stamping every `own<T>` pointer would be a
miscompile.

**Which `User(id)` counts as a pointer** is read from one door,
`HirTypeDef::param_abi_is_pointer`: a class, an exception and a trait are
reference types and count; a struct, an enum or an alias do not; stdlib
handle classes lower to `i64` and do not. A local `Class | Exception` list
would under-count traits, and an under-count is what would grant a false
`noalias`.

A **by-address** parameter (`HirParameter.passing`, a `mut` struct) is an LLVM
pointer whatever its HIR type says, so it counts as a pointer sibling here: a
lone `own` pointer beside it earns no structural `noalias`.

A **read-only address** parameter (`ParamPassing::ByReadOnlyAddress`) is a
pointer to a copy the caller made for the call, or to the caller's own incoming
copy (`ReadOnlyArgSource::CallersIncomingCopy`, see
[`calls.md`](../../../codegen/lowering/calls.md)). It does not count as a sibling
(nothing else can name the copy) and earns `noalias` on its passing alone.

**Native bindings** stamp these only when they speak for their symbol alone:
the one native linking that symbol (`HirFunction::linked_symbol`), and the
runtime catalogue (`abi::runtime_fn`) does not declare it. Two bindings of one
symbol (`cstr::strlen(string)` and `mem::libc_strlen(ptr)`), or a binding of a
catalogued symbol such as `free`, leave every parameter with no claim, because
the claim would land on the one declaration every call site shares.

## `param_ref_attrs`

Stamps `readonly`, `writeonly` and `nocapture` from one read-only walk of each
function body.

These bits are **not** derived from an ownership keyword.
`OwnershipKind::Borrowed` is the default and is *not* enforced read-only:
every `self` is `Borrowed`, yet a method writes `this.field`. Reading the bits
off the keyword would be a miscompile.

| Bit | Stamped when | Why it is a miscompile if wrong |
|---|---|---|
| `readonly` | no write lvalue roots at the parameter (`p.f = …`, `p[i] = …`, `*p = …`, `p.f++`, an array fill or copy into `p`) **and** the pointer never escapes | `-O2` deletes a store a caller can observe |
| `writeonly` | the body writes through the parameter, never reads its pointee, and never captures it | `-O2` drops a load of the pointee |
| `nocapture` | the pointer never reaches a capturing position (returned, thrown, stored, passed to a call, spawned, closure-captured, `&p`) **and** its type is an escapable-ref shape | `-O2` reuses memory a copy still points at |

Details that matter:

- A **by-address** parameter (`HirParameter.passing`) never earns `readonly` or
  `writeonly`: `mut` says the callee *may* write the caller's value, and a
  whole-value store `p = v` or a hand-over to another by-address callee is a
  write the walk does not see as one. `nocapture` follows the capture proof.
- A **read-only address** parameter earns `readonly` unless the write walk
  finds a write: `param_passing` admitted it only after proving the body never
  writes or lends the struct, and a bare use of the parameter, which the escape
  verdict reads as a leak, is a load of the whole value from the storage behind
  the pointer.
- `writeonly` is **excluded for a dynamic array `T[]`**. Codegen's bounds
  guard loads the length header *through* the parameter, a read the HIR does
  not carry. A static `T[N]` has a compile-time length and stays eligible.
- A **direct** store is read-free. A deeper write (`p.a.b = …`) may load an
  intermediate pointer, so it counts as a read.
- `nocapture` excludes `Array`, `Function`, `Future` and `Ptr`: their capture
  semantics would make the attribute misstate what happens.
- **Any unmodelled use defaults to the disqualifying case.** The walk is a
  conservative over-approximation.

**The journal.** Each pointer parameter files one `ParameterAbi` line per attribute
asked of it, at its function, with the parameter and the attribute in the detail.
The claims are one value (`RefClaims`,
`crates/2-sema/axle_sema_passes/src/hir_analyses/abi/param_ref_attrs/verdict.rs`) the
stamp and the lines both read. The first premise lacked is filed:

| Attribute | Applied | Declined (`Blocker`), in order |
|---|---|---|
| `readonly` | `NoWriteThroughAndNoEscape` | `ParameterPassedMutable`, `ParameterWrittenInBody`, `ParameterRetainsReference` |
| `writeonly` | `WriteOnlyNoRead` | `ParameterReadInBody`, `ParameterRetainsReference`, `DynamicArrayLengthHeaderIsRead` |
| `nocapture` | `ProvenNonEscaping` | `ParameterTypeHasNoCaptureGuarantee`, `ParameterRetainsReference` |

`ParameterRetainsReference` names the capture channel. `writeonly` is asked only of
a by-value pointer the body writes; a parameter that is not a pointer, and a native
or machine (never walked), file nothing. The tests are
`crates/2-sema/axle_sema_passes/src/hir_analyses/abi/param_ref_attrs/journal_tests.rs`.

The escape half is the shared walk `axle_sema_facts::ownership::param::capture`
(`captured_params`, whose channels `capture_channels` keeps from the same walk).
`hir_passes::param_rc_convention` also reads it, so the two passes cannot disagree
about what escapes. The read/write half is `hir_analyses::abi::param_ref_walk`,
driven by `param_ref_attrs`. Source:
[`capture/mod.rs`](/crates/2-sema/axle_sema_facts/src/ownership/param/capture/mod.rs).

**The `super(args)` case.** A `super(…)` call carries its arguments only. The
`self` pointer is synthesised by codegen at the call site, so no argument list
mentions it.

A constructor that delegates and stores nothing of its own would then look clean,
and it would be stamped `readonly` on the pointer the base constructor writes its
fields through. The walk therefore captures the receiver on the statement itself:
the fact is that the pointer reaches a callee.

**An interior address.** `&p.f` and `&p[i]` capture `p` under the default
policy. Nothing at the node bounds what the receiver of the pointer does with it,
and `nocapture`, `readonly` and the `Shared<T>` refcount convention rest on that
answer.

One consumer relaxes it. `drop_insertion`'s hand-off set
(`own_params::captured_by_body`) sets `CapturePolicy::interior_address` to
`InteriorAddress::FollowedByTheLedger`, under which the address is a read of its
place, wherever it goes.

The proof is the consumer's. A parameter the walk leaves clean is named through
an entry binding, so the pointer is an alias of that binding exactly as a
local's element address is, and the exit releases follow it:

| The pointer | The `own` parameter |
|---|---|
| read before the exit (`return *q`) | released after the read |
| handed out (`return base`, a call whose value may name it) | kept: never released, a leak |
| stored into a field or an element (`h.p = &xs[0]`) | released at the exit; the stored pointer dangles, as for a local |

`&p`, the address of the parameter's own slot, is taken under every policy.

## `load_abi_attrs`

Stamps the `!nonnull` and `!dereferenceable` facts for loads. Two load paths
carry the `nonnull` fact, and both use `HirType::is_nonnull_pointer`.

**Field loads** (`HirFieldExpr.load_attrs`, on `Field` and `SafeField`):

- `nonnull` is the predicate on the type the load **materialises**.
- For `SafeField` (`obj?.field`) the type tested is the field's **declared**
  type, read by `(origin, index)` on the type's own field list. `expr.ty` is
  `T | null` whether the field was declared `T` or `T | null`. Peeling it
  would stamp `!nonnull` on a load that reads a null slot, and LLVM would
  delete the branch that tests it.
- `dereferenceable` holds the **pointee class id** (`Option<TypeId>`) when the
  field is an `own`, `shared`, `borrow` or `arenaref` of a user class. A
  `weak` is excluded: its payload may already be freed.

The **size** `N` is deliberately not stamped. Codegen projects `abi_size`
from its own `TargetData` layout, so sema and codegen cannot disagree on a
size. An over-stated `N` would be a speculative read of UB.

**Local loads** (`HirLocal.load_nonnull`). A bare `Local(id)` read has no
access-node payload, so the fact lives on the binding. The type alone is not
enough. A pointer local bound from a zeroed slot (`let x = cells[i]`) can hold
a null its type denies. So the bit requires `HirLocal.nullability == NonNull`
for every pointer type. Parameters and returns ask that proof of a
`Shared<T>` only.

The proof is stamped by `hir_passes::local_nullability`. A value is proven
when it traces to a closed list of trusted producers: a fresh allocation,
another proven local, a `Cast` of one, or a runtime branch whose every arm
qualifies. A call result or a parameter read leaves the binding unproven.

The producers, the proof and the parameter slots it covers:
[`../../transforms/local-nullability.md`](../../transforms/local-nullability.md).

**The journal.** A field load that materialises a pointer wrapper, and a
pointer-typed local, each file a `LoadAssumption` line, from the verdict the stamp
is written from (`LoadVerdict`, `BindingVerdict`,
`crates/2-sema/axle_sema_passes/src/hir_analyses/abi/load_abi_attrs/verdict.rs`):

| Load | Applied | Declined |
|---|---|---|
| field load of an owning or borrowing pointer | `OwnedPointerLoadIsNonNull`; the detail says whether `!dereferenceable` is stamped (a weak handle or a class-less pointee earns `!nonnull` alone) | |
| field load of a nullable pointer slot | | `LoadedPointerMayBeNull` |
| the load a teardown or refcount statement makes | | `LoadReadsTheRawSlot` (nothing stamped) |
| local binding | `BindingProvenNonNull` | `BindingNullabilityNotProven` |

A field load filed against its access node, a binding at its function. A load of a
non-pointer type files nothing. The tests are
`crates/2-sema/axle_sema_passes/src/hir_analyses/abi/load_abi_attrs/journal_tests.rs`.

```text
field load:   HirFieldExpr.load_attrs ──▶ mem/field.rs::field ──▶ !nonnull, !dereferenceable(N)
local load:   HirLocal.load_nonnull   ──▶ read/local.rs       ──▶ !nonnull
```

## `access_bytes`

Stamps an `AccessBytes` verdict on every field and index access, read and
write, and on the vector builtins that address a buffer.

**Why.** An access through a raw pointer may read bytes under another type,
so an alias tag on it would be false. The tag must follow the program's
reinterpretation, not the field's declared type.

```rust
pub enum AccessBytes {
    Declared,                    // the address holds the type the access names
    Reinterpreted,               // reached through a raw pointer: claim nothing (default)
    ReinterpretedAligned(ProvenAlign), // as above, plus: the address is a multiple of N
}
```

| Verdict | Codegen consequence (`AliasTag`) |
|---|---|
| `Declared` | `AliasTag::FromType`: `!tbaa` for the named type, plus `!range`, `!nonnull`, `!dereferenceable` |
| `Reinterpreted` | `AliasTag::None`: no metadata at all, byte alignment |
| `ReinterpretedAligned(a)` | `AliasTag::Aligned(a)`: the alignment `a`, nothing else |

**The chain decides, not the leaf.** The verdict belongs to the addressing
chain, so the walk is post-order: a receiver's stamp answers for everything
beneath it, and one pass decides the read and the write of one place alike.

- `p[i]` is `*(p + i)`: a raw-pointer receiver, or a receiver reached through
  one, gives `Reinterpreted`.
- `(*p).f` is `Reinterpreted` whatever `f` was declared as. This is the FFI
  spelling (`extern "C" fn f(v : ptr<Vec3>)` reaches `(*v).x`).
- A deref of a borrow keeps its promise: `(*b).f` for a `Borrow` is `Declared`.
- `*p = v` carries no stamp of its own. `HirLValue::access_bytes` answers
  `Reinterpreted` for it whatever `p` is, which costs only an optimisation.
- A lane load or store (`VectorOp::addresses_buffer`: `load`, `store`,
  `storeCompressed`) takes the verdict of the index into its buffer. An op that
  addresses no buffer states nothing.

**Alignment.** `ReinterpretedAligned` is the one claim a raw access may still
make. Two sources prove an alignment without the target's record layout:
`HirType::loaded_pointer_alignment` (a `Shared<T>` handle) and a scalar
binding's own width. The proof travels the expression: a pointer
reinterpretation is the same address, and `&x` is `x`'s slot. An index narrows
it by the element's alignment, since `sizeof(T)` is a multiple of `alignof(T)`.
A field's byte offset comes from the target's layout, which sema does not own,
so a field through a raw pointer states no alignment.

**Default.** `AccessBytes` defaults to `Reinterpreted`. A node the pass never
reached states nothing, which is the safe direction.

Writer: `hir_analyses::layout::access_bytes`. The row runs after every
transform and analysis that builds an access. For the miscompile this rule
prevents, see [`../../../codegen/optimization/metadata.md`](../../../codegen/optimization/metadata.md).

## `field_receiver`

Stamps a `FieldReceiverStorage` verdict on every `Field` read: how the read
reaches its receiver's storage.

| Verdict | When | Codegen consequence |
|---|---|---|
| `InlineArrayElement` | the receiver is a `struct` and is `arr[i]`, or a field read stamped `InlineArrayElement` | the field is addressed off the element GEP (`place_base_ptr`) |
| `Value` (default) | every other receiver | the receiver is lowered, then spilled if it is an aggregate |

**Why.** Lowering `arr[i]` as a value loads the whole element and spills it
to read one member. A class element is a pointer, which the value path loads
before addressing through it, so every level above the index must be a struct.

**Default.** `Value` is correct for any receiver, so a node built after the
pass costs a copy and never a wrong address. The field is `#[serde(skip)]`
for the same reason: every build re-stamps the bodies it emits.

Writer: `hir_analyses::layout::field_receiver`, post-order, so a field chain
is answered one level at a time. The row runs beside `access_bytes`, after
every transform that builds a field read.

## `call_effects`

Stamps two per-call-site facts on `HirCallExpr.effect`. The third,
`tail_position`, is stamped by `tail_call` itself (and again by
`tail_call_post_fault`): `TailPosition::Tail` on a recognised site,
`TailPosition::No` on every other call, so the rerun clears a `Tail` a
rewrite made stale. The fact lives on the call it describes, so a rewrite
that re-mints a node id cannot separate them; codegen reads the field and
applies the LLVM `tail` qualifier.

**`preserves_caller_locals`.** Whether this specific call provably cannot
disturb the caller-visible state codegen caches: locals in `local_load_cache`,
heap pointers in `heap_ptr_cache`. It is `true` for:

- a `Function` target whose error mask lets nothing out and whose arguments
  are all by-value scalars (no pointer could alias a caller local); an id the
  program holds no mask for refuses;
- a `Function`, or a `Method` resolved through the method table, whose error
  mask lets nothing out and whose write summary
  (`HirFunction::writes_when_called`) is `Nothing`: it stores through no
  argument, so a pointer argument is harmless;
- a side-effect-free `Builtin`;
- a pure `VectorBuiltin`.

It is `false` for trait methods, constructors, throwing calls and calls with a
pointer argument to a callee the summary does not prove to write nothing.
Codegen clears the caches exactly when it is `false`
(`expr/calls.rs`), and `caller_buffers` says which.

**`caller_buffers`.** Whether a call may free, reallocate or re-point a buffer
the caller holds.

| Verdict | When | Codegen consequence |
|---|---|---|
| `Stay` | a non-preserving, non-throwing `Function` or resolved `Method` whose write summary is at most `ScalarStores` | the value caches go and the cached buffer pointers stay (`invalidate_loads_through_buffer`) |
| `MayMove` (default) | every other non-preserving call | every cache goes (`clear_local_load_cache`) |

A preserving call is given nothing: codegen keeps every cache across it and
never reads this verdict. The verdict rides the boxed `CallSiteFacts`, and only
a `Stay` allocates it: an inline byte would widen `CallEffect`, and with it
every `HirExpr`, past its pinned size.

The summary is the whole proof. A store into a by-address parameter, a store
through a pointer, a non-scalar stored anywhere, a release, a task launched,
an arena reset and a call the graph cannot follow (a closure, an open trait
slot) each raise it to `Anything`. A task launched over a borrowed buffer is
refused outright (E0509). At the optimisation floor the `callee_writes` row
does not run, so every callee reads `Anything` and every call `MayMove`.

This is a per-call fact, because it depends on *this* call's arguments. So it
lives on the node, not on the callee. Sema stamps it so codegen reads the
field instead of re-deriving the alias safety (CONV-001). The pass must run
after `tail_call` and `may_throw`, and writes the stamps through their doors,
`CallEffect::set_tail_position`, `CallEffect::set_preserves_caller_locals` and
`CallEffect::set_caller_buffers`.
The first run precedes the `callee_writes` row, so every callee reads
`Anything` and only the scalar-argument rule holds; `call_effects_post_fault`
reads the summary and requires the `callee_writes` row.

## See also

- [`../lowering-stamps.md`](../lowering-stamps.md): the master index of stamps
- [`../tail-call-inline.md`](../tail-call-inline.md): the full context of `call_effects`
- [`../../../codegen/optimization/attrs-param.md`](../../../codegen/optimization/attrs-param.md): codegen parameter ABI lowering
- [`../../../codegen/optimization/metadata.md`](../../../codegen/optimization/metadata.md): codegen load ABI lowering and `!tbaa`

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `LoadAbiAttrs` has no `noundef` field | not modelled: the struct carries `nonnull` and `dereferenceable` only | a `noundef` field on `axle_hir_core::verdict::LoadAbiAttrs`, stamped by `hir_analyses::abi::load_abi_attrs` |
