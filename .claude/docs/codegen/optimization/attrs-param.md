# Parameter attributes — `noalias` / `nonnull` / `nocapture` / `readonly` / `writeonly` / `dereferenceable`

**What.** The attributes on each function parameter that describe what the callee may assume about the argument: whether it is non-null, whether it can alias, whether the callee reads or writes or captures through it, and how many bytes it may dereference.

**Why.** These facts let LLVM hoist loads out of loops, reorder stores and vectorise copies through a parameter. Without them LLVM must assume the worst.

**How.** Sema decides each classification and stamps it on `HirParameter.abi_attrs`. This folder reads those stamps and transcribes them to LLVM. The one exception is the pointee size and alignment, which codegen reads from the pointee's class layout and only when the non-null stamp holds.

`hir_codegen/optimization/attrs/param_attrs/` — the parameter-position half of a function's [`FnAttrPlan`](../../overview/kernels/ir-builder.md).

The folder splits into sub-modules by the evidence each reads:

- `nullness.rs::attrs` — `abi_attrs.nonnull` / `abi_attrs.noundef`
- `annotated.rs::attrs` — `abi_attrs.noalias`
- `ref_attrs.rs::attrs` — `abi_attrs.readonly` / `abi_attrs.writeonly` / `abi_attrs.nocapture`
- `dereferenceable.rs::promised_layout` — the pointee's `dereferenceable(n)` / `align(n)`, via `attrs/pointee.rs::layout_of`
- `attrs/value_window.rs::entry_range` — `range(iN lo, hi)` on a bounded integer, from `abi_attrs.window`
- `mod.rs` — `contribute`, the single walk

Each answers for **one slot** and answers with data: no LLVM context, no
attachment, nothing to sequence — so a derivation is testable by value
equality. `contribute` is the one place that asks LLVM what shape a slot is
(`SlotShape::Pointer` gates every pointer-only attribute) and files each
answer into the plan, so a parameter's whole attribute set is a single entry
rather than the residue of four independent passes. `functions::declare`
then attaches the plan once, through the kernel's `apply_fn_plan`, which
screens it whole before the first attribute lands.

```text
sema (HirParameter.abi_attrs)              codegen                                  LLVM
------------------------------             ------------------------------------     ----------------------------
nonnull, noundef, noalias         -->      nullness / annotated  (pointer slot)  --> nonnull, noundef, noalias
readonly, writeonly, nocapture    -->      ref_attrs             (pointer slot)  --> readonly, writeonly, captures(none)
nonnull (gate) + class layout     -->      dereferenceable::promised_layout   -->  dereferenceable(N), align(A)
window (window_claims)            -->      value_window::entry_range (int slot)  --> range(iN lo, hi)
                                                   |
                                                   v
                                   contribute() files one ParamAttrPlan per slot
                                                   |
                                                   v
                                   functions::declare -> apply_fn_plan (screened whole)
```

Every derivation reads `HirParameter.abi_attrs` and never inspects `HirType`,
with one exception: `dereferenceable.rs` reads the pointee's class layout to
*size* a pointee that sema already proved non-null (CONV-001).

## Fact table

| Attribute | Emitted on | Licensing fact | Stamped by | Read by |
|---|---|---|---|---|
| `noalias` | a pointer parameter | `ParamAbiAttrs.noalias`: the source `@noalias`, or the lone `own<T>` pointer rule | `hir_analyses::abi::param_abi_attrs::run` | `param_attrs/annotated.rs::attrs` |
| `nonnull` | a pointer parameter | `ParamAbiAttrs.nonnull`, from `admits_nonnull_attr` (a `shared<T>` also needs the call-site proof) | `param_abi_attrs::run` | `param_attrs/nullness.rs::attrs` |
| `noundef` | any parameter slot the stamp marks | `ParamAbiAttrs.noundef`: every Axle parameter is initialised at the call site | `param_abi_attrs::run` | `param_attrs/nullness.rs::attrs` |
| `readonly` / `writeonly` / `captures(none)` | a pointer parameter | `ParamAbiAttrs.readonly` / `writeonly` / `nocapture`, from the body walk | `hir_analyses::abi::param_ref_attrs` | `param_attrs/ref_attrs.rs::attrs` |
| `dereferenceable(N)`, `align A` | a pointer parameter whose pointee is a sized user class | the `nonnull` gate, then the pointee's class layout | the gate is sema's; the size is read by `pointee::layout_of` from the layout oracle | `param_attrs/dereferenceable.rs::promised_layout` |
| `range(iN lo, hi)` | a by-value integer parameter of a bounded type (`i32<0..28>`) in a definition private to the module | `ParamAbiAttrs.window`: every caller was held to the window and none outside the program reaches the function | `hir_analyses::abi::window_claims::run` | `attrs/value_window.rs::entry_range` |

## Attached attributes

| Attribute | When | Source |
|---|---|---|
| `noalias` | `@noalias`-annotated params, and the lone `own<T>` pointer param of a function | sema `hir_analyses::abi::param_abi_attrs` (via `ParamAbiAttrs.noalias`) |
| `nonnull` | pointer-shaped slots whose type admits `nonnull`: `HeapOwned`, `HeapWeak`, `Borrow`, `ArenaRef` always; `HeapShared` only with a call-site proof | sema `hir_analyses::abi::param_abi_attrs` (via `ParamAbiAttrs.nonnull`) |
| `noundef` | every parameter slot the sema stamp marks, whatever its shape (Axle initialises each one at the call site) | sema `hir_analyses::abi::param_abi_attrs` (via `ParamAbiAttrs.noundef`) |
| `captures(none)` (LLVM 21 spelling of the retired `nocapture`) | escapable-ref pointer params whose pointer provably never escapes the call | sema `hir_analyses::abi::param_ref_attrs` (via `ParamAbiAttrs.nocapture`) |
| `dereferenceable(N)` | pointer slot, `nonnull` stamped, pointee a live sized user class | `pointee::layout_of` (sized by codegen's `abi_layout` oracle) |
| `readonly` | pointer params the body never writes through **and** whose pointer never escapes | sema `hir_analyses::abi::param_ref_attrs` (via `ParamAbiAttrs.readonly`) |
| `writeonly` | pointer params the body writes through but never reads (no pointee load) **and** never captures (dynamic `T[]` excluded — hidden length-load) | sema `hir_analyses::abi::param_ref_attrs` (via `ParamAbiAttrs.writeonly`) |
| `align N` | pointer slot with a `dereferenceable` layout | `pointee::layout_of` (the pointee's ABI alignment) |
| `range(iN lo, hi)` | integer slot whose width matches the stamped window, in a private definition | sema `hir_analyses::abi::window_claims` (via `ParamAbiAttrs.window`) |

`dereferenceable_or_null` is not emitted on a parameter. Its only emitter is
the allocator call site (`axle_codegen_kernel` call-site attributes), where a
refusing `malloc` may return null. A nullable parameter earns no
`dereferenceable` at all, because `promised_layout` is gated on `nonnull`.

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

`weak<T>` is excluded: its payload may already have been freed. `pointee::layout_of`
returns `None` for a zero-sized class rather than promising zero bytes.

The gate itself is sema's non-null stamp, projected; `dereferenceable.rs` only
*sizes* a pointee sema already proved non-null (CONV-001).

## The `nonnull` classification (sema-owned)

The predicate is `PointerNullability::admits_nonnull_attr(ty)` in
`axle_hir` (`verdict/abi.rs`) — the single source of truth that sema's
`hir_analyses::abi::param_abi_attrs` reads to stamp `abi_attrs.nonnull`, and
`hir_analyses::abi::return_pointer_claim` reads against `HirFunction::return_nullability`
to stamp `HirFunction::return_pointer_claim`, which the return plan reads. It builds on
`HirType::is_nonnull_pointer()`, `true` for the five owning / borrowing
pointer wrappers:

- `HeapOwned<T>` (always non-null)
- `HeapShared<T>` — **only with a proof**. A zeroed `new Shared<T>[n]`
  slot hands one out as null (`keep(cells[1])`, `return cells[i]`), so a
  parameter needs `HirParameter::nullability` (every call site proves its
  argument, `hir_passes::nullability::param_nullability`) and a return needs
  `return_nullability` (every returned value proven,
  `hir_passes::nullability::local_nullability`). Declared `nonnull` without
  one, LLVM folds the refcount null guards the value's own operations keep,
  and the first null writes through address `-16`.
- `HeapWeak<T>` (always non-null — the weak handle itself, not its
  upgrade result)
- `Borrow<T>` (always non-null — an empty borrow is a typing error)
- `ArenaRef<T>` (always non-null)
- **Not** `Nullable<T>` (can be null), and not a non-pointer primitive

Codegen never calls this predicate: `nullness.rs::attrs` reads the
already-stamped `HirParameter.abi_attrs` (`ParamAbiAttrs`, populated by
`axle_sema`'s `hir_analyses::abi::param_abi_attrs::run`) and lowers each
boolean — `nonnull` — to the matching LLVM attribute on every
pointer-shaped slot, and `noundef` on every slot whatever its shape
(`nullness.rs`'s `noundef` rule, which a non-pointer slot earns too).
`annotated.rs::attrs` does the same for `noalias`.

`noalias` on a parameter is the OR of two sources, decided only in
`param_abi_attrs::run`:

1. the source `@noalias` annotation, which the author takes responsibility for;
2. the **structural** rule: an `own<T>` pointer parameter that is the **lone
   pointer parameter** of its function and a provably unique owner. A function
   with two or more pointer parameters gets no structural `noalias`, since Axle
   does not reject mutable aliasing (`let b = a; f(a, b)`).

`ParamAbiAttrs` is the single ABI-attribute surface a parameter carries —
"sema decides, codegen transcribes". See
[`../../memory/runtime/abi-attributes.md`](../../memory/runtime/abi-attributes.md).

## The `readonly` / `writeonly` / `nocapture` classification (sema-owned)

`readonly`, `writeonly` and `nocapture` are **not** derived from an ownership
keyword. `OwnershipKind::Borrowed` is the default and is *not* enforced
read-only — every `self` is `Borrowed`, yet a method writes `this.field` — so
reading these attributes off the keyword would be a miscompile. Instead
`axle_sema`'s `hir_analyses::abi::param_ref_attrs` (its walk is `ParamAccessWalk` in `param_ref_walk.rs`) walks each function body
once and stamps `ParamAbiAttrs.readonly` / `writeonly` / `nocapture`.
`ref_attrs.rs::attrs` answers the matching LLVM attributes for a pointer slot,
and nothing for a non-pointer one, where they are invalid.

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
  intermediate pointer field/element and is conservatively counted as a read.
  A dynamic array `T[]` is **excluded outright**: codegen's `Checked` bounds
  guard loads the length header *through* the pointer (`a[-8]`) — a read the
  HIR never carries — so a `T[]` writer would be a false positive. Static
  `T[N]` uses a compile-time length, no load, and stays eligible. The realistic
  wins are class out-params (`fn init(p: Pt){ p.x=1; }`) and static-array /
  `*p` writers. Mutually exclusive with `readonly` (`written` ⇒ not `readonly`).
- **`nocapture`** — stamped only when the pointer never reaches a capturing
  position (returned, thrown, stored into memory / an aggregate, passed to a
  call, spawned, captured by a closure, `&p`) **and** the type is an
  escapable-ref shape (`HirType::is_escapable_ref`): `Array` / `Function` /
  `Future` / `Ptr` are excluded, their capture semantics the attribute would
  misstate.

The only parameter use that leaves a pointer provably clean is a load
*through* it (a read `Field`/`Index`/`Deref` receiver) or a comparison; every
other syntactic occurrence marks it captured (and, for a direct write lvalue
rooted at it, written). An unmodelled leak defaults to "captured" — never to a
false attribute. A wrong `readonly` would let `-O2` delete a store, a wrong
`writeonly` drop a load, a wrong `nocapture` reuse a live allocation; the
soundness lives wholly in this sema proof.

## `range` on a bounded integer (sema-owned stamp, one linkage gate here)

A slot of a bounded integer type (`i32<0..28>`) holds only values of its window:
every store, an argument and a `return` included, passes the store check or the
program is refused (E0820). Inside the program a bounded parameter therefore
enters in its window and a bounded result leaves in it, and LLVM is told so with
`range(i32 0, 28)` on the parameter and on the return slot.

A wrong `range` is `poison` at every use of the value, so the claim is made only
where the proof's reach is the whole function. `hir_analyses::abi::window_claims`
stamps `ParamAbiAttrs.window` and `HirFunction.result_window` through
`HirFunction::windows_are_kept`, which refuses:

| Function | Why no window is stated |
|---|---|
| `main`, an `extern "C"` export, a native binding | something outside the program calls it, and a foreign caller is held to no window (E0822 refuses a bounded slot on the first two outright) |
| a function whose address is taken (dispatch row, `spawn` target, function value, lambda) | a switch, a thunk or the coroutine driver calls it, not an argument coercion the proof saw |
| an `async` function, a carried or unreached body | the declared result is not what the body returns, or the body is not one this program judged |
| a `mut` struct parameter passed by address | the slot is a pointer, not the integer |

A function that may raise states its parameters but not its result: its unwind
edge returns a value nothing stored.

Two things sema cannot see are asked in `attrs/value_window.rs`, because they are
properties of the build and of the emitted slot. `WindowClaim::of` withholds the
claim unless the definition has internal linkage (a relocatable blob, or an owned
body of a split build, is called through a declaration this unit does not
control) and is neither the entry, an export nor a native; `entry_range` states
it only on an LLVM integer slot of the window's width. The kernel door
(`ValueRange::of`) refuses what LLVM rejects: a reversed window, one reaching
outside its integer, and the whole type (the full set). A window ending at the
top of its type wraps, so `i64<..=MAX>` prints `range(i64 0, -9223372036854775808)`
and `u8<1..=255>` prints `range(i8 1, 0)`.

The call site needs nothing: LLVM reads a known callee's return `range` at each
direct call, so no `assume` follows a call of a function declaring a bounded
result (`expr/args.rs::announce_arg_range` announces *arguments* only, where the
callee is not necessarily visible).

## Return-position attributes (`nonnull` / `noundef` / `noalias` / `dereferenceable` / `range`)

`hir_codegen/optimization/attrs/return_attrs.rs` stamps the result slot, the
mirror of the parameter attributes above. It reads sema facts and never
inspects HIR shape:

| Attribute | When | Source |
|---|---|---|
| `nonnull` | `HirFunction::return_pointer_claim == NonNull`: sema concluded `return_nullability.admits_nonnull_attr(effective_return_type)` **and** `!may_throw()` — a non-null pointer wrapper (a `shared<T>` only when every returned value is proven) | `hir_analyses::abi::return_pointer_claim` over `PointerNullability::admits_nonnull_attr` + `hir_passes::nullability::local_nullability` + `hir_analyses::effects::may_throw` |
| `noundef` | same claim | as above |
| `noalias` | `HirFunction.returns_fresh_alloc` — every return path (and the body tail) provably yields a freshly-minted `new T()` owned object. Exempt from the `may_throw` gate | `returns_fresh_alloc` read by `return_attrs::plan` (its sema writer is the freshness proof shared with `drop_insertion`) |
| `dereferenceable(N)` | the `nonnull` predicate holds **and** `pointee::layout_of` resolves the pointee to a user class — the same derivation the parameter slots use | `pointee::layout_of` over the kernel layout oracle |
| `align(A)` | the same `nonnull` + layout proof: the pointee's ABI alignment, capped by the parameter door's claim ceiling | `pointee::layout_of` → `ProvenAlignment::from_abi_alignment` |
| `range(iN lo, hi)` | `HirFunction::result_window`: a bounded integer result whose every return was held to the window, in a private definition that cannot raise (see the section above) | `hir_analyses::abi::window_claims` → `value_window::result_range` |

`returns_fresh_alloc` has one write door, `HirFunction::set_returns_fresh_alloc`
(`axle_hir/src/program/model/function_methods.rs`). Three sites conclude it:

- `hir_passes::memory::drop_insertion` (`driver.rs`), from the return paths.
  This is the freshness proof it shares with the drop logic.
- `hir_passes::concurrency::async_lowering`, when it replaces the declared
  return.
- `hir_builder::stdlib_class::free_function`, from a stdlib export's stamp.

`dereferenceable` on the return rests on the same filter as the parameter
slots: `weak<T>` is excluded in both positions, because its payload may
already have been freed. The byte count comes from the layout oracle and is
never estimated — an over-stated `N` is UB on the caller's first speculative
load past the object. What it buys is at the *caller*: a factory's result
becomes a pointer LLVM may speculate loads through, so a field read after a
`new` can be hoisted out of the branch or loop that guards it.

A tagged declaration (a function whose failure travels in a return pair) earns
no return-position attributes at all: its return slot holds the pair, not the
value those facts describe, and LLVM rejects the pointer ones on an aggregate.

Native (`@link(symbol = …)`) declarations are excluded by the call site
(`functions/declare.rs`, gated `!is_native`): a foreign body's
return-nullness / freshness is the FFI author's contract.

`align` is stamped on the return slot from the same pointee layout as
`dereferenceable`, through the kernel's `apply_return_align`.

### Why the pointer wrappers never return null

- An out-of-memory `new` raises a catchable exception rather than answering null.
- An "absent" value is typed `Nullable<T>`, for which `is_nonnull_pointer` is false.
- A `shared<T>` can return null — a zeroed `new Shared<T>[n]` slot holds
  one — so it earns `nonnull` only when `return_pointer_claim` rests on the
  `return_nullability` proof.
- `noundef` holds because Axle exposes no uninitialised or `poison` value.

### `noalias` on the return

`noalias` on the return is the malloc-style contract: the returned pointer is
based on no pre-existing pointer and is not otherwise reachable to the caller.
It is stamped **only** on a proven-fresh allocation. A move-through return
(`return p;`), an interior projection (`return self.f;`), or any non-allocating
path classifies `returns_fresh_alloc = false`, so a pointer that may alias the
caller's own storage never earns `noalias`. A wrong stamp there would let LLVM
assume no aliasing and reorder illegally.

`noalias` rests on **two** facts:

- a **fresh origin** — `returns_fresh` proves every return path mints a
  `new T()`;
- **no second channel** — the fresh object must not also be reachable through
  another caller-visible path. `returns_fresh` performs no escape check; that
  half is the ownership model's: `own T` is move-only, E0513 forbids a borrow
  escaping into a field, a global or through a pointer, and E0707 gates
  interior address-of behind `unsafe`.

`noalias` is unaffected by `may_throw`: an `undef` return value aliases
nothing, so the malloc-style contract still holds on the unwind edge.

### The raise exclusion on `nonnull` / `noundef`

The checked-polling exception model has no landingpad. A `may_throw` function's
unwind edge terminates with `ret undef` for a frame without a failure slot
(`exceptions/unwind.rs`, `emit_unwind_terminator`). A tagged frame returns its
failure tag instead. The caller re-checks `axle_has_exception()` rather than
consulting the returned value.

Stamping `noundef` on such a function's return slot would be a contract its
own body breaks:

1. Reaching that `ret undef` is UB by LLVM's rules.
2. At `-O1` and above the optimiser may delete everything control-dependent
   on it, including the caller's catch dispatch.
3. A throwing constructor would then fault.

So sema grants `return_pointer_claim == NonNull` only to a function that cannot
raise (`!may_throw()`), and both `nonnull` and `noundef` are withheld unless that
claim is stamped, whatever the return type. Codegen reads the claim; it does not
ask `may_throw` itself.

## Why attach

`noalias` + `nonnull` + `dereferenceable` let LLVM hoist loads from these
params out of loops, CSE between loads and stores, and vectorise copies
through the param.

Without these attributes, LLVM assumes the worst (possible alias, null
pointer, unknown dereferenceable size) and emits much more defensive code.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `dereferenceable_or_null(N)` on a nullable parameter | Not emitted: `promised_layout` is gated on `nonnull`, so a nullable pointer parameter earns nothing | `dereferenceable::promised_layout`, behind a nullable-aware gate in sema's `ParamAbiAttrs` |
| Parameter claims on a native declaration | Withheld unless the binding speaks for its symbol alone (`bindings_speaking_for_their_symbol`); a shared `@strlen` gets none | sema `param_abi_attrs::run`, once a per-binding declaration of a shared symbol can carry its own plan |

## See also

- [`overview.md`](overview.md) — full catalogue
- [`../../memory/ownership/keywords.md`](../../memory/ownership/keywords.md) — own/shared/mut/borrow
- [`metadata.md`](metadata.md) — `!nonnull` MD on loads (complement to `nonnull` attrs on params)
- [`../../sema/analyses/lowering-stamps/abi.md`](../../sema/analyses/lowering-stamps/abi.md) — the `nonnull` / `readonly` / `writeonly` / `nocapture` classifications sema decides and this page transcribes

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| `returns_fresh_alloc` is concluded by `hir_passes::memory::drop_insertion` (`driver.rs`) | the only `drop_insertion` write of `set_returns_fresh_alloc(stamp)` sits in `program/program_facts.rs`; `driver.rs` makes no call to the write door | stale | `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/program/program_facts.rs` (`set_returns_fresh_alloc`); `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/driver.rs` |
