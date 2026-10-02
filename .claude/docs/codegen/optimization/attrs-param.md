# Parameter attributes — `noalias` / `nonnull` / `nocapture` / `readonly` / `writeonly` / `dereferenceable`

`hir_codegen/optimization/attrs/param_attrs/` — the parameter-position half of a function's [`FnAttrPlan`](../../overview/kernels/ir-builder.md).

The folder splits into sub-modules by the evidence each reads:

- `nullness.rs::attrs` — `abi_attrs.nonnull` / `abi_attrs.noundef`
- `annotated.rs::attrs` — `abi_attrs.noalias`
- `ref_attrs.rs::attrs` — `abi_attrs.readonly` / `abi_attrs.writeonly` / `abi_attrs.nocapture`
- `dereferenceable.rs::layout` — the pointee's `dereferenceable(n)` / `align(n)`, via `attrs::pointee::layout_of`
- `mod.rs` — `contribute`, the single walk

Each answers for **one slot** and answers with data: no LLVM context, no
attachment, nothing to sequence — so a derivation is testable by value
equality. `contribute` is the one place that asks LLVM what shape a slot is
(`SlotShape::Pointer` gates every pointer-only attribute) and files each
answer into the plan, so a parameter's whole attribute set is a single entry
rather than the residue of four independent passes. `functions::declare`
then attaches the plan once, through the kernel's `apply_fn_plan`, which
screens it whole before the first attribute lands.

Every derivation reads `HirParameter.abi_attrs` and never inspects `HirType` — the classification is decided in sema (CONV-001). The one exception is `dereferenceable.rs`, which reads the type to *size* a pointee sema already proved non-null.

## Attached attributes

| Attribute | When | Source |
|---|---|---|
| `noalias` | `@noalias`-annotated params, and the lone `own<T>` pointer param of a function | sema `param_abi_attrs` (via `ParamAbiAttrs.noalias`) |
| `nonnull` | params whose non-`Nullable` type is pointer-like | sema `param_abi_attrs` (via `ParamAbiAttrs.nonnull`) |
| `noundef` | params sema proves are always initialised | sema `param_abi_attrs` (via `ParamAbiAttrs.noundef`) |
| `nocapture` | escapable-ref pointer params whose pointer provably never escapes the call | sema `param_ref_attrs` (via `ParamAbiAttrs.nocapture`) |
| `dereferenceable(N)` | pointer params with known layout | type size lookup |
| `dereferenceable_or_null(N)` | nullable pointer params with known layout | type size + nullable check |
| `readonly` | pointer params the body never writes through **and** whose pointer never escapes | sema `param_ref_attrs` (via `ParamAbiAttrs.readonly`) |
| `writeonly` | pointer params the body writes through but never reads (no pointee load) **and** never captures (dynamic `T[]` excluded — hidden length-load) | sema `param_ref_attrs` (via `ParamAbiAttrs.writeonly`) |
| `align N` | pointer params with known alignment | datalayout lookup |

### Why `dereferenceable(N)` is sound only for `own` / `shared` / `borrow` / `arenaref` of a class

`dereferenceable(N)` promises `N` bytes at the pointer are always safe to read,
so an over-stated `N` is UB on a speculative load. It is stamped only for the
pointer wrappers whose pointee is a resolvable user class of statically-known
size **and** whose payload is guaranteed live for the callee's duration:

- `own<T>` — the callee owns a heap `T` (`malloc(size_of T)`);
- `shared<T>` — the caller holds a strong ref, so the payload is live, and the
  pointer addresses the `size_of(T)` payload (`alloc::transitions`' copy writes
  exactly that many bytes at it);
- `borrow<T>` — an immutable borrow of a live `T`;
- `arenaref<T>` — an arena-allocated live `T`.

The gate itself is sema's non-null stamp, projected; `dereferenceable.rs` only
*sizes* a pointee sema already proved non-null (CONV-001).

## The `nonnull` classification (sema-owned)

The predicate is `PointerNullability::admits_nonnull_attr(ty)` in
`axle_hir` — the single source of truth that sema's
`hir_analyses::param_abi_attrs` reads to stamp `abi_attrs.nonnull`, and the
return plan reads against `HirFunction::return_nullability`. It builds on
`HirType::is_nonnull_pointer()`, `true` for the five owning / borrowing
pointer wrappers:

- `HeapOwned<T>` (always non-null)
- `HeapShared<T>` — **only with a proof**. A zeroed `malloc<Shared<T>>(n)`
  slot hands one out as null (`keep(cells[1])`, `return cells[i]`), so a
  parameter needs `HirParameter::nullability` (every call site proves its
  argument, `hir_passes::nullability::param_nullability`) and a return needs
  `return_nullability` (every returned value proven,
  `hir_passes::local_nullability`). Declared `nonnull` without one, LLVM
  folds the refcount null guards the value's own operations keep, and the
  first null writes through address `-16`.
- `HeapWeak<T>` (always non-null — the weak handle itself, not its
  upgrade result)
- `Borrow<T>` (always non-null — an empty borrow is a typing error)
- `ArenaRef<T>` (always non-null)
- **Not** `Nullable<T>` (can be null), and not a non-pointer primitive

Codegen never calls this predicate: `nullness.rs::attrs` reads the
already-stamped `HirParameter.abi_attrs` (`ParamAbiAttrs`, populated by
`axle_sema::hir_analyses::param_abi_attrs::run`) and lowers each boolean
— `nonnull`, `noundef` — to the matching LLVM attribute on every
pointer-shaped slot. `annotated.rs::attrs` does the same for `noalias`,
which `param_abi_attrs::run` decides as the OR of the source `@noalias`
annotation and the structural lone-`own<T>`-pointer rule (a function
with one pointer parameter has nothing for it to alias; two-or-more-
pointer functions get no structural `noalias`, since Axle does not
reject mutable aliasing). `ParamAbiAttrs` is the single ABI-attribute
surface a parameter carries — "sema decides, codegen transcribes". See
[`../../memory/runtime/abi-attributes.md`](../../memory/runtime/abi-attributes.md).

## The `readonly` / `writeonly` / `nocapture` classification (sema-owned)

`readonly`, `writeonly` and `nocapture` are **not** derived from an ownership
keyword. `OwnershipKind::Borrowed` is the default and is *not* enforced
read-only — every `self` is `Borrowed`, yet a method writes `this.field` — so
reading these attributes off the keyword would be a miscompile. Instead
`axle_sema::hir_analyses::param_ref_attrs` walks each function body once and
stamps `ParamAbiAttrs.readonly` / `writeonly` / `nocapture`;
`ref_attrs.rs::attrs` answers the matching LLVM attributes for a pointer
slot, and nothing for a non-pointer one, where they are invalid.

The walk is a conservative over-approximation of "written-through",
"read-through" and "escapes":

- **`readonly`** — stamped only when *no* write lvalue in the body roots at
  the parameter (`p.f = …`, `p[i] = …`, `*p = …`, `p.f++`, an
  `ArrayFill`/`ArrayCopy` into `p`) **and** the pointer never escapes. The
  escape clause is load-bearing: a captured copy (`other.f = p`) could be
  written through an alias later (`other.f.x = …`), which *would* write
  through `p`, so a captured parameter is never `readonly`.
- **`writeonly`** — the mirror: stamped only when the body *does* write
  through the parameter, **never reads its pointee**, and never captures it.
  A read of the pointee (a read `Field`/`Index`/`Deref`/`TupleAccess`
  receiver, a read-modify-write target, an `ArrayCopy` source) marks it
  `read` and kills the bit. Only a **direct** store (`p.f = …`, `p[i] = …`,
  `*p = …`) is read-free; a deeper write (`p.a.b = …`) may load an
  intermediate pointer field/element and is conservatively counted as a
  read. A dynamic array `T[]` is **excluded outright**: codegen's `Checked`
  bounds guard loads the length header *through* the pointer (`a[-8]`) — a
  read the HIR never carries — so a `T[]` writer would be a false positive
  (static `T[N]` uses a compile-time length, no load, and stays eligible).
  The realistic wins are class out-params (`fn init(p: Pt){ p.x=1; }`) and
  static-array / `*p` writers. Mutually exclusive with `readonly`
  (`written` ⇒ not `readonly`).
- **`nocapture`** — stamped only when the pointer never reaches a capturing
  position (returned, thrown, stored into memory / an aggregate, passed to
  a call, spawned, captured by a closure, `&p`) **and** the type is an
  escapable-ref shape (`HirType::is_escapable_ref`): `Array` / `Function` / `Task` /
  `Future` / `Ptr` are excluded, their capture semantics the attribute
  would misstate.

The only parameter use that leaves a pointer provably clean is a load
*through* it (a read `Field`/`Index`/`Deref` receiver) or a comparison;
every other syntactic occurrence marks it captured (and, for a direct write
lvalue rooted at it, written). A parameter reaching the walk's generic
descent as a bare reference is captured by the backstop arm, so an
unmodelled leak defaults to "captured" — never to a false attribute. A
wrong `readonly` would let `-O2` delete a store, a wrong `writeonly` drop a
load, a wrong `nocapture` reuse a live allocation; the soundness lives
wholly in this sema proof.

## Return-position attributes (`nonnull` / `noundef` / `noalias` / `dereferenceable`)

`hir_codegen/optimization/attrs/return_attrs.rs` stamps the result slot,
the mirror of the parameter attributes above. It reads sema facts and
never inspects HIR shape:

| Attribute | When | Source |
|---|---|---|
| `nonnull` | `return_nullability.admits_nonnull_attr(effective_return_type)` **and** `!may_throw` — a non-null pointer wrapper (a `shared<T>` only when every returned value is proven), on a function that cannot throw | `PointerNullability::admits_nonnull_attr` (same SSOT as the param `nonnull`) + `hir_passes::local_nullability` + `hir_analyses::may_throw` |
| `noundef` | same predicate, same `!may_throw` gate | as above |
| `noalias` | `HirFunction.returns_fresh_alloc` — every return path (and the body tail) provably yields a freshly-minted `new T()` owned object | sema `hir_passes::drop_insertion` (from the `returns_fresh` proof) |
| `dereferenceable(N)` | the `nonnull` predicate holds **and** `attrs::pointee::layout_of` resolves the pointee to a user class — the same derivation the parameter slots use | `pointee::layout_of` over the kernel layout oracle |

`dereferenceable` on the return is the result-slot half of the same
projection the parameter slots make, resting on the same filter:
`weak<T>` is excluded in both positions because its payload may already
have been freed, so its bytes are not guaranteed readable. The byte
count comes from the layout oracle and is never estimated — an
over-stated `N` is UB on the caller's first speculative load past the
object. What it buys is at the *caller*: a factory's result becomes a
pointer LLVM may speculate loads through, so a field read after a `new`
can be hoisted out of the branch or loop that guards it.

The `align` counterpart is **not** stamped on the return slot: the kernel's
parameter plan carries `align`, and `ReturnAttrPlan` carries no alignment
field (only `attrs` and `dereferenceable`).

Why the pointer wrappers never return null: an out-of-memory `new` raises a
catchable exception rather than answering null, and an "absent" value is typed
`Nullable<T>`, for which `is_nonnull_pointer` is false. A `shared<T>` can
return null — a zeroed `malloc<Shared<T>>(n)` slot holds one — so it earns
`nonnull` only from the `return_nullability` proof. `noundef` holds because
Axle exposes no uninitialised or `poison` value.

`noalias` on the return is the malloc-style contract: the returned
pointer is based on no pre-existing pointer and is not otherwise reachable
to the caller. It is stamped **only** on a proven-fresh allocation. A
move-through return (`return p;`), an interior projection
(`return self.f;`), or any non-allocating path classifies
`returns_fresh_alloc = false`, so a pointer that may alias the caller's
own storage never earns `noalias` — a wrong stamp there would let LLVM
assume no aliasing and reorder illegally (a miscompile). The stamp rides
the same freshness proof `drop_insertion` uses to decide `Call`-init
ownership teardown: one proof, two readers. `noalias` is unaffected by
`may_throw`: an `undef` return value aliases nothing, so the malloc-style
contract still holds on the unwind edge.

`noalias` rests on **two** facts, not on the freshness proof alone. A **fresh
origin** — `returns_fresh` proves every return path mints a `new T()`, while a
move-through return (`return p;`), an interior projection (`return self.f;`)
or any non-allocating path classifies false. And **no second channel**: the
fresh object must not also be reachable through another caller-visible path.
`returns_fresh` performs no escape check; that half is the ownership model's —
`own T` is move-only, E0513 forbids a borrow escaping into a field, a global or
through a pointer, and E0707 gates interior address-of behind `unsafe`.

**The `may_throw` exclusion on `nonnull`/`noundef`.** The checked-polling
exception model has no landingpad: a `may_throw` function's unwind edge
terminates with `ret undef` (`hir_codegen::…::exceptions::unwind::emit_unwind_terminator`)
and the caller re-checks `axle_has_exception()` instead of consulting the
returned value. Stamping `noundef` on such a function's return slot would
be a contract its own body breaks — reaching that `ret undef` is then UB
by LLVM's rules, and at `-O1`+ the optimizer is entitled to delete
everything control-dependent on it, including the caller's catch dispatch
(observed as a `SIGSEGV` on a throwing constructor before this gate was
added). So both `nonnull` and `noundef` are withheld whenever
`may_throw` is true, regardless of the return type.

Native (`@link(symbol = …)`) declarations are excluded by the call site
(`functions/declare.rs`, gated `!is_native`): a foreign body's
return-nullness / freshness is the FFI author's contract, and `returns_fresh`
leaves a bodyless native decl `false` regardless.

## Why attach

`noalias` + `nonnull` + `dereferenceable` let LLVM hoist loads from these params out of loops, CSE between loads/stores, and vectorise copies through the param.

Without these attributes, LLVM assumes the worst (possible alias, null pointer, unknown dereferenceable size) and emits much more defensive code.

## See also

- [`overview.md`](overview.md) — full catalog
- [`../../memory/ownership/keywords.md`](../../memory/ownership/keywords.md) — own/shared/mut/borrow
- [`metadata.md`](metadata.md) — `!nonnull` MD on loads (complement to `nonnull` attrs on params)
- [`../../sema/analyses/lowering-stamps/abi.md`](../../sema/analyses/lowering-stamps/abi.md) — the `nonnull` / `readonly` / `writeonly` / `nocapture` classifications sema decides and this page transcribes
