# DRY_HELPERS_AUDIT — Axle compiler

> **Périmètre** : duplications structurelles, helpers à introduire, builders manquants, boilerplate récurrent dans `axle_codegen/`, `axle_sema/`, `axle_hir/`, `axle_runtime/`.

---

## 1. Statut global

`MAINTENANCE`. Les helpers structurants sont landés ; reste 4 chantiers low-value sur lesquels le coût d'abstraction dépasse le gain.

---

## 2. Items fermés (référence)

### 2.1 Helpers (catégorie A)

- **A1 `typed_load`** + **A2 `typed_store`** : `ProgramCodegen::typed_load` / `typed_store` dans `ctx/llvm_helpers.rs` factorisent `build_load+tbaa.attach_load` / `build_store+tbaa.attach_store`. 10 sites externes (`assignment/assign.rs`, `stmt/var_decl.rs`, `mem/field.rs`, `mem/index.rs`) migrés.
- **A3 / C3 `ClassLowerCtx`** : N/A — les sites consomment des sous-ensembles distincts de fields (ctor, ty, st, field_count). Bundling n'éliminerait pas de duplication réelle.
- **A4 `current_function()`** : exposé sur `ProgramCodegen` (`hir_codegen/termination.rs:33`).
- **A5 `expect_pointer`** : `pointer_or_invariant()` en place (`alloc/refcount.rs:19-26`).
- **A6 args triplet** : obsolete — les fns `walk_args_for_errors` / `make_error_placeholder` n'existent plus.
- **A7 `iter_user_functions`** : ✅ `HirProgram::iter_user_functions(_mut)` (`program/mod.rs:169-175`).

### 2.2 Builders (catégorie D)

- **D1 `MergeAlloca`** : N/A — codegen utilise des `phi` partout. Seul `mem/field.rs::safe_field_op` reste sur alloca/store/load (slot null-init, justifié).
- **D2 `Diamond`** : ✅ `expr/diamond.rs` expose `pub(in crate::hir_codegen)` les helpers réutilisables (`seal_branches_with_phi`, `single_incoming_phi`, `require_branch_exit`, `lower_branch_expr`).
- **D3 `pretty_type`** : ✅ centralisé dans `axle_sema::pretty::pretty_type` ; consommé par sema diagnostics + LSP + codegen-side `LowerCtx::pretty_type` shim.

### 2.3 Annexe (§10 OPT_COMPLET)

- **4.1.5 `add_function_enum_attribute`** : ✅ centralisé via `attr::api::{add_fn_enum, add_param_enum, add_return_enum}` (`hir_codegen/ctx/attr/`).
- **§4.4.2 cmp_pointers ordering** : ✅ retourne `internal_err(CMP_POINTERS_ORDERED_UNSUPPORTED)` (plus de silent EQ).
- **R3 `RuntimeCall` builder** : ✅ `runtime/call_builder.rs`.
- **R7 `MAX_INHERITANCE_DEPTH`** : ✅ `axle_common::limits::MAX_INHERITANCE_DEPTH`.
- **R10 labels `LL_*`** : ✅ `axle_codegen::labels::*`.

---

## 3. OPEN ITEMS

### 3.1 B — Patterns visitor répétés

- **B1 `bottom_up_rewriter!` macro** — 5+ rewriters reproduisent `walk_hir_expr_mut(self, e); try_rewrite_in_place(e);`. Macro générant ce pattern. Bénéfice marginal.
- **B2 `ScopeGuard` RAII** — push/pop `bounds_scope` + `null_scope` autour de closures. RAII guard évite les leaks.
- **B3 `walk_all_blocks`** — 4 analyses ré-inventent le walker imbriqué.
- **B4 `CurrentFnTrackingVisitor`** — 3 visitors LSP maintiennent un `current_fn: Option<FunctionId>` ad-hoc.

### 3.2 C1 — `Slot<'ctx>` trait pour unifier LocalSlot / ParamSlot

Trois structs séparées avec méthodes similaires (`ptr()`, `ty()`, `load()`, `store()`). Trait unifiant à introduire si un nouveau slot kind apparaît ; sinon refactor coût > gain aujourd'hui.

### 3.3 R — Refactors larges (low-prio)

- **R2 SemanticError constructors** : passe systématique inline → factories (~200 sites). Partiellement fait au fil des touches.
- **R5 `LowerFnCtx` RAII** : guard qui appelle `leave_fn()` au Drop. 3 sites concernés.
- **R6 macro `impl_arraylist_for!`** : stdlib collections, ~5 types qui ré-implémentent push/pop/get/set/len.

### 3.4 Bugs latents (§4.4)

- **4.4.1 arith_cache ABA** : keys depuis `LLVMValueRef as u64` (`ops/arith.rs::arith_cache_key`). Si LLVM libère puis ré-alloue, 2 valeurs distinctes peuvent partager la clé. **Mitigation possible** : ajouter un `generation` counter sur le BB courant. Bénin en pratique (le cache est purgé entre BB).
- **4.4.3 `null_pointer_is_valid`** : aucune décision documentée. LLVM peut faire des optims qui assument NULL = invalide. À documenter dans `codegen/lowering/memory.md`.
- **4.4.5 `unwrap_or(0)` dans `numeric.rs:88`** : masque potentiellement un bug si f16/f128 arrivent. Retourner `Result` proprement.
- **4.4.6 `string_globals` HashMap** : `HashMap<u32, GlobalValue>` indexé par `StringId.0` ; un `Vec<Option<GlobalValue>>` serait plus rapide pour ids contigus.

### 3.5 Doublons résiduels (§10.4.1)

- **4.1.1 `is_pointer_type`** : centraliser sur `HirType::is_pointer_like` (existe déjà) + `BasicTypeEnum::is_pointer_type` (existe). Pass d'élimination des variantes ad-hoc.
- **4.1.2 numeric promotion** : `coerce_numeric` vs `promote_pair` vs `assignability::promote_numeric`. Unifier dans `axle_hir::numeric_promotion::promote`.
- **4.1.3 tag/discriminant** : `ops/arith::arith_cache_key::op_tag` — utiliser `std::mem::discriminant`.
- **4.1.6 `BasicMetadataValueEnum`** : construction à de multiples sites — helper dans `optimization/metadata/build.rs`.

### 3.6 Magic numbers (§10.4.3)

- `loops/idiom.rs` seuils memset → const dans `axle_common::limits`.
- `runtime/arena.rs` `64 KiB` chunk size : documenter + exposer.

---

## 4. Métriques

| Métrique | Avant | Maintenant |
|---|---:|---:|
| `tbaa.attach_load` / `tbaa.attach_store` inline sites | 10 | 0 (via `typed_load` / `typed_store`) |
| Helpers introduits / planifiés | 0 | 8 landed (A1, A2, A4, A5, A7, D2, D3, 4.1.5) |
| Bugs latents documentés | 0 | 4 (4.4.1 / 4.4.3 / 4.4.5 / 4.4.6) |
