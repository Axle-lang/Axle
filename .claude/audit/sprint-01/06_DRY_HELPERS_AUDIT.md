# DRY_HELPERS_AUDIT — Axle compiler

> **Périmètre** : duplications structurelles, helpers, builders, boilerplate dans `axle_codegen/` / `axle_sema/` / `axle_hir/` / `axle_runtime/`.

---

## 1. Statut global

`MAINTENANCE`. Tous les helpers structurants sont landés ; bugs latents documentés ou mitigés ; reste un sous-ensemble de refactors larges low-priorité (R2/R5/R6, B1-B4, C1).

---

## 2. Items fermés (référence)

### 2.1 Helpers (catégorie A) + Builders (catégorie D)

- **A1 `typed_load`** + **A2 `typed_store`** : `ProgramCodegen::{typed_load, typed_store}` dans `ctx/llvm_helpers.rs` factorisent `build_load+tbaa.attach_load` / `build_store+tbaa.attach_store`. 10 sites externes migrés.
- **A3 / C3 `ClassLowerCtx`** : N/A — sites consomment des sous-ensembles distincts de fields.
- **A4 `current_function()`** : exposé sur `ProgramCodegen`.
- **A5 `pointer_or_invariant()`** : `alloc/refcount.rs:19-26`.
- **A6 args triplet** : obsolete.
- **A7 `iter_user_functions`** : ✅ `HirProgram::iter_user_functions(_mut)`.
- **D1 `MergeAlloca`** : N/A — codegen utilise des `phi`.
- **D2 `Diamond`** : ✅ `expr/diamond.rs`.
- **D3 `pretty_type`** : ✅ `axle_sema::pretty::pretty_type`.

### 2.2 Centralisations / discipline (§F + annexe §10)

- **4.1.5 `add_function_enum_attribute`** : ✅ `attr::api::{add_fn_enum, add_param_enum, add_return_enum}`.
- **§4.4.2 cmp_pointers ordering** : ✅ `internal_err(CMP_POINTERS_ORDERED_UNSUPPORTED)`.
- **R3 `RuntimeCall`** : ✅ `runtime/call_builder.rs`.
- **R7 `MAX_INHERITANCE_DEPTH`** : ✅ `axle_common::limits::MAX_INHERITANCE_DEPTH`.
- **R10 labels `LL_*`** : ✅ `axle_codegen::labels::*`.

### 2.3 Bugs latents / doublons résiduels

- **4.4.5 `unwrap_or(0)` numeric.rs** : ✅ remplacé par `debug_assert!(false, ...)` + fallback. f16 / f128 / bfloat trap en dev ; release dégrade gracefully via le size_of fallback documenté.
- **4.4.6 `string_globals` HashMap → Vec** : ✅ `Vec<Option<GlobalValue>>` indexé par `StringId.0` (StringId monotone contigu) ; O(1) lookup sans probe.
- **4.4.1 arith_cache ABA** : ✅ documenté ; sound parce que `rotate_for_new_block` purge le cache à chaque rotation BB et LLVM ne recycle pas un `LLVMValueRef` dans un même BB. Tout cache cross-BB futur devra ajouter un generation counter.
- **4.4.3 `null_pointer_is_valid`** : ✅ documenté dans `codegen/lowering/memory.md` §"Null-pointer treatment" — Axle ne set jamais l'attribut, NULL = invalide par construction.
- **4.1.1 `is_pointer_type`** : ✅ seul ad-hoc restant (`type_ops.rs::is_reinterpretable_ptr`) renommé pour disambiguation et délègue à `HirType::is_pointer_like` + ajoute `Nullable` (justifié pour cast reinterpret).
- **4.1.3 `op_tag` → `std::mem::discriminant`** : ✅ `ArithCacheKey` utilise `Discriminant<ArithOp>` ; ajout d'une variante `ArithOp` génère un tag automatiquement.

---

## 3. OPEN ITEMS (low-prio, P3)

### 3.1 Patterns visitor / trait

- **B1 `bottom_up_rewriter!` macro** — 5 rewriters reproduisent `walk_hir_expr_mut + try_rewrite_in_place`. Bénéfice marginal.
- **B2 `ScopeGuard` RAII** — push/pop `bounds_scope` / `null_scope`. RAII guard évite les leaks.
- **B3 `walk_all_blocks`** — 4 analyses ré-inventent le walker imbriqué.
- **B4 `CurrentFnTrackingVisitor`** — 3 visitors LSP maintiennent un `current_fn: Option<FunctionId>` ad-hoc.
- **C1 `Slot<'ctx>` trait** — unifier `LocalSlot` / `ParamSlot` si un nouveau slot kind apparaît.

### 3.2 Refactors larges

- **R2 SemanticError constructors** : passe systématique inline → factories (~200 sites). Partiellement fait au fil des touches.
- **R5 `LowerFnCtx` RAII** : guard `leave_fn()` au Drop. 3 sites.
- **R6 macro `impl_arraylist_for!`** : stdlib collections, ~5 types reproduisent push/pop/get/set/len.

### 3.3 Doublons / magic numbers résiduels

- **4.1.2 numeric promotion 3-fold** : `coerce_numeric` vs `promote_pair` vs `assignability::promote_numeric`. Unifier dans `axle_hir::numeric_promotion::promote`.
- **4.1.6 `BasicMetadataValueEnum`** : construction à plusieurs sites — helper dans `optimization/metadata/build.rs`.
- **`loops/idiom.rs` seuils memset** → const dans `axle_common::limits`.
- **`runtime/arena.rs` 64 KiB chunk size** : documenter + exposer.

---

## 4. Métriques

| Métrique | Avant | Maintenant |
|---|---:|---:|
| `tbaa.attach_load` / `tbaa.attach_store` inline sites | 10 | 0 |
| Helpers / builders landed | 0 | 8 (A1, A2, A4, A5, A7, D2, D3, 4.1.5) |
| Bugs latents | 4 ouverts | 0 (3 fix code + 1 doc) |
| Hand-maintained op_tag tables | 1 | 0 (`std::mem::discriminant`) |
| `HashMap<u32, _>` indexé sur id contigu | 1 (`string_globals`) | 0 |
