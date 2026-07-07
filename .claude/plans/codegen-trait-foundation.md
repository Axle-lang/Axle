# Codegen trait foundation — impl-Self dispatch + fat-pointer

Turnkey execution plan for the deferred codegen work that unblocks the
stdlib bounds rework. Grounded in a full reconnaissance of the current
dispatch (recorded inline below). Sequenced so every commit lands green.

## Current state (recon)

- A trait/trait lowers to `HirTypeDef::Trait`; both dispatch
  identically. **No fat pointer today**: a trait-typed receiver is a
  **thin `ptr`**.
- Dispatch is a **per-call-site `switch(rtti_tag)`** over known implementers:
  `crates/axle_codegen/src/hir_codegen/expr/trait_dispatch.rs` loads the
  i32 RTTI tag at offset 0 (`build_load`, ~line 64) and `build_switch`
  (~line 106), each case calling a concrete `FunctionId` from
  `HirProgram::trait_vtables[(trait, class)][method_index]`
  (populated by `axle_sema/src/hir_analyses/trait_vtables.rs`).
- **No global vtable arrays** are emitted (the table is an in-RAM `HashMap`).
- RTTI header: one i32 slot, class-only (`hir_codegen/rtti_tag.rs`,
  `class_has_rtti_header`). **Primitives carry no header** — which is why
  impl-Self dispatch on a primitive receiver cannot work yet.
- `impl Self { Type => body }` branches are parsed (`ImplSelfBranch` /
  `ImplSelfBody` in `axle_ast/declaration/trait_decl.rs`) but **only their
  resolved *types* are kept** (`LowerCtx::trait_impl_self:
  HashMap<TypeId, Vec<HirType>>`, filled by
  `type_def/trait_def.rs::resolve_impl_self_types`). **The bodies are
  discarded** — no HIR function exists for an impl-Self method.

## Key insight — two dispatch needs, two costs

1. **Monomorphised bounds (the actual stdlib goal)** — `HashMap<i32, V>`
   calling `key.hashCode()` with `key : i32` after substitution is a
   **static** call to the i32 impl-Self body. **No fat pointer needed.**
   This is the cheap path and unblocks `<K: Hashable>` for concrete keys.
2. **True heterogeneous `dyn`** — `dyn Hashable[]` mixing `i32` and `String`
   needs runtime dispatch over a primitive with no RTTI header → the
   **fat pointer** (`{ data, vtable }`). Rarer; strictly a layer on top.

Both need the **same prerequisite**: impl-Self bodies lowered to real HIR
functions. Build that first; static dispatch is then almost free, and the
fat pointer reuses the same function targets as vtable slots.

## Open design question (resolve before Commit 1)

`impl_self` is a **flat `Vec<ImplSelfBranch>`** — `Type => body` with no
per-method key. It models a **single-method trait** (`Hashable.hashCode`,
`Comparable.compareTo`): branch `i32 => expr` is the body of the trait's
sole method for `i32`. **Decision needed**: restrict impl-Self to
single-method traits (emit E06xx on a multi-method trait that declares an
`impl Self` table), or extend the grammar to
`i32 => { fn hashCode() {…} fn eq() {…} }`. Recommend **single-method
first** (covers Hashable/Comparable/Ord), defer multi-method.

## Commit sequence (each green)

### Commit 1 — lower impl-Self bodies to HIR functions
- New `HirProgram` field
  `impl_self_methods: HashMap<(TypeId /*trait*/, HirType /*receiver*/), FunctionId>`
  (single-method ⇒ no method index). **`#[serde(default)]`** — the
  stdlib-metadata tripwire: a new serialisable HIR field without it breaks
  `stdlib_meta.bin`.
- Pass 1 (`preregister_ids` `on_trait`): reserve a `FunctionId` per
  resolved impl-Self branch (skip `Wildcard` / `Unsupported`).
- Pass 3 (`type_def/trait_def.rs`): lower each branch body into the reserved
  slot as a `HirFunction` whose **first parameter is `self : <receiver>`**
  (the receiver type, e.g. `i32`); `Delegate(g)` → body `return g(self, …)`;
  `Expr`/`Block` → that body with `this` bound to the self param;
  `Unsupported` → not lowered (selecting it is a compile error).
- Verify: bodies emit (codegen already handles ordinary functions); no
  regression. Sample: a one-method trait with `impl Self for i32` whose
  function is *called directly* (not yet via a receiver) → exit check.

### Commit 2 — static impl-Self dispatch (unblocks monomorphised bounds)
- Sema method-call resolution: when the receiver type is concrete and
  appears in `impl_self_methods` for the called trait method, resolve to
  `HirCallTarget::Function(fid)` passing the receiver as the self arg
  (mirrors `CONV-012`'s static-call shape — no synthetic `SelfExpr`).
- Verify: a generic class `Box<K: Hashable>` instantiated at `i32` calling
  `k.hashCode()` runs; the monomorphised `HashMap` key path works.

### Commit 3 — global vtables (fat-pointer foundation, thin-ptr dispatch)
- New `hir_codegen/vtables.rs`: emit, per `(trait, class)`, a constant
  global `[fn-ptr × M]` from `trait_vtables`. Optionally a per-trait
  tag-indexed `[vtable-ptr × maxTypeId]` so the call site replaces the
  `switch` with `gep tag → load vtable → gep method → indirect call`.
- Keep the **thin pointer** representation; dispatch result identical.
- Verify: `trait_dispatch.axle` stays exit 42; all stdlib trait params
  (io/collections/concurrent) stay green.

### Commit 4 — fat pointer for `dyn Trait`
- Reverse the U4 synonym: introduce a distinct `dyn` representation
  `{ data_ptr, vtable_ptr }` (a `HirType::DynTrait(TypeId)` or a
  representation flag — the ripple U4 deferred). Plain trait-typed
  receivers **stay** on the thin-ptr + Commit-3 path; only `dyn Trait`
  becomes fat, so the green trait path is undisturbed.
- Upcast (concrete → `dyn`): build `{ &obj, &vtable.Iface.Class }`.
  Primitive → `dyn`: box the scalar + point at its impl-Self vtable.
- Dispatch on a `dyn` value: load vtable ptr from the fat pointer, index
  method, indirect-call. No tag, so primitives work.
- Verify: `dyn_trait_dispatch.axle` still 42; a new `dyn Hashable[]` mixing
  `i32` and a class runs.

### Commit 5 — wire stdlib bounds (E17/E18)
- Add `Hashable` / `Comparable` traits with primitive `impl Self`; bound
  `HashMap<K: Hashable, V>` / ordered collections; replace any built-in
  hashing cheat with the dispatched `hashCode`.

## Touch list (files)

- HIR: `program/mod.rs` (`impl_self_methods` + serde default),
  `program/function.rs` (no change — reuse `HirFunction`).
- Sema: `hir_builder/passes/preregister_ids.rs` (`on_trait` id reservation),
  `type_def/trait_def.rs` (body lowering), method-call resolution in
  `hir_builder/expr/dispatch/calls/method.rs`, `call_target.rs`.
- Codegen: new `hir_codegen/vtables.rs`, `expr/trait_dispatch.rs`
  (indirect dispatch), `types.rs` + `decl_types.rs` (fat-pointer mapping for
  `dyn`), `alloc/heap.rs` (upcast wrap).
- E-codes: E06xx for "impl Self on a multi-method trait" (if single-method
  restriction chosen).
- Docs: extend `sema/typing/traits-and-generics.md` (deferred-milestone
  paragraphs become shipped); a codegen dispatch doc under
  `.claude/docs/codegen/`.

## Risk notes

- Serde schema bump (Commit 1) is the highest-risk tripwire — gate with the
  stdlib `build.rs` run (`cargo build --workspace`) before committing.
- Commits 3–4 must keep `trait_dispatch.axle` / `dyn_trait_dispatch.axle`
  green at every step; they are the dispatch contract.
- The `check_hash_seed_before_use` watchdog forbids pre-main static
  initialisers — vtable globals are **constant** fn-ptr arrays (no runtime
  init), so they're clear, but keep them constant.
