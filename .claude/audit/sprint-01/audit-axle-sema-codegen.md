# Rapport d'audit — Axle compiler : recentrage sema↔codegen

**Cible** : `axle_sema`, `axle_codegen`, `axle_hir`.
**Date** : 2026-05-25.
**Cadre** : application du prompt « maintenance + responsabilité sema/codegen », pas de nouvelle feature, préservation comportementale, zéro régression mémoire.

Le rapport est organisé en huit sections :

- **A.** Audit par sévérité (S1–S4).
- **B.** Inventaire exhaustif des violations de responsabilité sema↔codegen.
- **C.** Architecture cible (schémas ASCII).
- **D.** Plan algorithmique — arbres d'appel.
- **E.** Nouveaux champs HIR à introduire (déclarations Rust complètes).
- **F.** Refactors structurels (split de fichiers, centralisation, dédoublonnage).
- **G.** Plan de migration ordonné, étape par étape.
- **H.** Garde-fous CI à ajouter.

L'audit a couvert :

- **24 143 LOC** dans `axle_codegen/src`
- **33 449 LOC** dans `axle_sema/src`
- **6 080 LOC** dans `axle_hir/src`
- 12 scripts `tools/check_*.sh` (invariants CI déjà en place)
- Le pipeline sema complet (14 analyses + 8 transforms post-check)
- Les sous-systèmes critiques : ownership (E0281, E0501-E0508), escape (collector + promoter + arena promoter), bounds, exception propagation polling, refcount drop insertion, slot_class.

---

## A. Audit par sévérité

Échelle :

- **S1 — Critique.** UB mémoire potentiel, panic en production, double-free, use-after-free, fuite, deadlock.
- **S2 — Correctness.** Bug fonctionnel observable par le programme utilisateur, ou décision compiler dépendante de l'ordre / de l'état non-déterministe.
- **S3 — Architecture / responsabilité.** Logique placée au mauvais étage du pipeline (cœur du mandat). Violation du contrat « codegen = transcripteur pur ».
- **S4 — Hygiène.** Doublons, fichiers trop longs, nommage, magic numbers, helpers manquants.

### A.1 Tableau S1 — Critique

| # | Fichier:ligne | Description | Conséquence |
|---|---|---|---|
| S1-1 | `axle_sema/src/hir_builder/transforms/drop_insertion.rs:119,140` | `self.scopes.pop().expect("scope stack is non-empty")` et `last_mut().expect(...)` à deux sites symétriques. Un déséquilibre push/pop introduit par un futur refactor du driver block déclenche un panic release. | Panic compilateur sur input arbitraire si la pile devient incohérente (peu probable aujourd'hui, mais aucun garde-fou). À convertir en `Result` + diag interne. |
| S1-2 | `axle_sema/src/hir_builder/ctx/lower_ctx.rs:383` | `.expect("StringConcat must resolve from injected metadata")` — si la stdlib metadata n'est pas injectée (chemin LSP partiel, test bring-up), panic release. | Panic release sur LSP avec une stdlib non-chargée. |
| S1-3 | `axle_sema/src/hir_builder/type_def/mod.rs:110` | `ctx.naming.sigs.field_layouts.get(&id).unwrap()` — aucun garde-fou si l'index est absent. | Panic release sur HIR mal-formé (le validateur s'exécute APRÈS, ce qui ne sauve pas). |
| S1-4 | `axle_sema/src/hir_builder/expr/access_grp/pointer_ops.rs:92` | `addr.ty.peel_pointer().cloned().unwrap()` — peel sur un non-pointer. | Panic release. |
| S1-5 | `axle_codegen/src/hir_codegen/aggregates/array/alloc.rs:104` | `should_use_huge_allocator(total_bytes)` opère sur `total_bytes = count_const.saturating_mul(elem_size)` après `saturating_mul`. Saturation silencieuse à `u64::MAX` route systématiquement vers `HUGE_CALLOC` pour une multiplication débordée. **Symptôme** : un `calloc(2³⁰, 2³⁰)` (impossible mais accepté par sema) finit en huge-alloc. La saturation devrait être un **error sema** prévenu, pas un fallback codegen. | Faux positif huge-page allocator dans des cas pathologiques, mais surtout : la décision tier-alloc ne devrait jamais être prise dans codegen (cf. S3-1). |
| S1-6 | `axle_codegen/src/hir_codegen/loops/idiom.rs:39` | `lower_array_copy` se repose sur un commentaire (« Sema guarantees both receivers are pointer-like and share the same element type ») mais n'a aucun assert / check release. Le « same-SSA-pointer guard » mentionné est un garde-fou, pas une vérification de pré-condition. Si sema garantit mal (bug futur), memcpy avec dst==src ou avec types divergents passe. | UB silencieux (memcpy overlapping). À convertir en `internal_err` explicite. |
| S1-7 | `axle_codegen/src/hir_codegen/concurrency/spawn.rs:resolve_target` | Rejet de `spawn native_fn`, `spawn handle_class.method`, `spawn handle_class()` au codegen via `Unsupported`. Le diag n'a pas de span. | UX dégradée + risque de manquer un cas que sema aurait dû fermer. À pousser dans `checks::unsupported_features` côté sema avec span + E07xx. |
| S1-8 | `axle_codegen/src/hir_codegen/mem/index.rs:idx_is_nonneg` | Tracking `nonneg_locals` via `HashSet<u32>` peuplé pendant `for_of_range`, retiré à la sortie. **Risque** : un goto / continue à travers un nested loop qui crée son propre induction local avec le **même LocalId.0** (collision possible si l'allocateur recycle un id) pollue le `HashSet`. Aujourd'hui les LocalIds sont monotones donc safe — mais c'est un invariant non vérifié et fragile. | Si le bug ne se manifeste pas aujourd'hui, il se manifestera au premier refactor du recycleur d'ids. |

### A.2 Tableau S2 — Correctness

| # | Fichier:ligne | Description | Conséquence |
|---|---|---|---|
| S2-1 | `axle_codegen/src/hir_codegen/expr/numeric.rs:129-145` | `promote_pair` est un **mirror manuel** de `axle_sema::assignability::promote_numeric`. Commentaire explicite : « Mirrors `axle_sema::assignability::promote_numeric` without pulling the `axle_sema` dependency across the layer boundary. ». Toute divergence entre les deux implémentations produit silencieusement une coercion wrong-width. | Bug de coercion latent à chaque évolution de l'un des deux côtés. **À éliminer** : sema stamp le type promu sur `HirArithBinary` / `HirCmpBinary`. |
| S2-2 | `axle_codegen/src/hir_codegen/optimization/attrs/fn_attrs.rs:59-83` + `optimization/inline_hint.rs::is_trivial` | Commentaire : « Mirror of `inline_hint::is_trivial`'s shape detector — kept local to avoid pulling that whole module into a public surface for one predicate. The two heuristics MUST agree on what 'trivial' means so we don't both stamp `alwaysinline` and `inlinehint` on the same fn. » Double détection, contrat verbal, aucune garantie syntaxique. | Stamp redondant `alwaysinline + inlinehint` si les heuristiques divergent — LLVM cost-model lit le mauvais signal. |
| S2-3 | `axle_codegen/src/hir_codegen/optimization/metadata/nonnull_md.rs:22` | `pointer_is_nonnull` est un doublon explicite de `param_attrs::nullness::pointer_is_nonnull`. Commentaire : « duplicated here to keep the optimisation modules independent ». | Même classe de bug que S2-2 / S2-1 : tout ajout d'un nouveau type pointer-like (`Box<T>`, `Rc<T>` futur) doit être propagé manuellement à N sites. |
| S2-4 | `axle_codegen/src/hir_codegen/exceptions/mod.rs:75-83` | `catch_id_set(program, expected)` recalcule la fermeture transitive d'`extends` à **chaque** clause catch émise. O(N×K) global pour N types et K catches dans le programme. | Perf : compilations larges (axle_stdlib réflexion) recalculent inutilement. À cacher sur `HirProgram::subclass_closure: HashMap<TypeId, Vec<u32>>` rempli par sema une fois. |
| S2-5 | `axle_codegen/src/hir_codegen/loops/auto_hint/strided.rs` (373 LOC) | Détection d'idiome `is_strided_scatter` qui walke récursivement le HIR. Sema effectue déjà des analyses similaires (cf. `transforms/strength_reduce`, `transforms/array_idioms`). | Double analyse de la même structure. Risque de désynchronisation entre l'idiome reconnu par sema (qui transforme) et celui reconnu par codegen (qui ne transforme pas mais stamp un hint LLVM). |
| S2-6 | `axle_codegen/src/hir_codegen/stmt/dispatcher.rs:99-148` | Le `for-of`/`for-in` dispatcher calcule `effective_hint` en chaînant 3 détecteurs HIR (`contains_heavy_inner_loop`, `has_non_affine_indexed_read`, `small_const_zero_to_n`). Décision logiquement non-déterministe si les 3 retournent vrai (le code couvre le cas mais la priorité est implicite). | Décision encodée dans le code de dispatch au lieu de l'être dans un champ HIR — non auditable. |
| S2-7 | `axle_codegen/src/hir_codegen/stmt/var_decl.rs:122-135` | `static_array_count(init)` est appelé **deux fois** dans la même fonction (branche Direct + branche Alloca). Refactor manqué. | Pas critique mais signal d'organisation. À factoriser en early-binding. |
| S2-8 | `axle_codegen/src/hir_codegen/loops/range.rs:142,186` | `nonneg_locals.insert(local_id.0)` + `.remove(&local_id.0)` au push/pop du scope. Si l'induction est shadowée par un `let` dans le body (sema l'interdit via `ScopeEnv`), la remove enlève la mauvaise entrée. **Test absent**. | Latent : devient un bug le jour où le shadow check est relaxé. |
| S2-9 | `axle_codegen/src/hir_codegen/loops/idiom.rs:byte_replicable_value` | Lit `value.kind` (IntLiteral / BoolLiteral / FloatLiteral) pour extraire l'octet de fill. Sema connaît déjà cette valeur via `axle_hir::array_fill::extract_fill_byte` (utilisé par `transforms::array_idioms` qui CRÉE le `HirArrayFillStmt`). | Le `HirArrayFillStmt` ne porte pas l'octet pré-extrait, donc codegen re-fait le calcul. Stamp manquant. |

### A.3 Tableau S3 — Architecture / responsabilité (cœur du mandat)

C'est la section la plus dense. Voir aussi **B** pour le mapping violation → champ HIR cible.

| # | Fichier | Logique mal placée | Localisation cible |
|---|---|---|---|
| S3-1 | `axle_codegen/src/hir_codegen/aggregates/array/alloc.rs::should_use_huge_allocator` + `STACK_ALLOC_BYTES_THRESHOLD` | Décision tier-allocator (Stack ≤32 KiB / LibcCalloc / HugeCalloc / LibcMalloc / HugeAlloc) | `axle_sema::hir_builder::analysis::alloc_routing` → champ `HirAllocStrategy` sur `HirArrayRepeat` / `HirMallocArray` / `HirAllocation`. |
| S3-2 | `axle_codegen/src/hir_codegen/loops/auto_hint/` (4 fichiers, ~700 LOC) | `contains_heavy_inner_loop`, `has_non_affine_indexed_read`, `small_const_zero_to_n`, `is_strided_scatter` + combinateur dans `stmt/dispatcher.rs:99-148` | `axle_sema::hir_builder::analysis::loop_unroll` → champ `unroll_directive: LoopUnrollDirective` sur `HirForOfStmt` / `HirForInStmt`. |
| S3-3 | `axle_codegen/src/hir_codegen/mem/index.rs:109-138` | `idx_is_nonneg` calculé via match `IntLiteral(v) where v>=0` ou consultation de `nonneg_locals` repeuplé par codegen | `axle_sema::hir_builder::analysis::index_signedness` → champ `idx_signedness: IndexSignedness` sur `HirIndexExpr`. |
| S3-4 | `axle_codegen/src/hir_codegen/mem/index.rs:157-160` + `stmt/var_decl.rs:49-50,68-70` | `heap_buf_sizes: HashMap<u32, u64>` reconstruit pendant l'émission de `var_decl` | Champ direct sur `HirLocal::static_buf_count: Option<u64>` rempli au lowering. |
| S3-5 | `axle_codegen/src/hir_codegen/mem/index.rs:289-327::receiver_base_ptr` | Match sur `receiver.kind == Local|Param|other` pour choisir la voie alloca-aware vs `lower_expr+pointer-or-spill`. Le besoin de cette branche-arrière est dérivable du HIR. | Le dispatch reste codegen (c'est un choix d'émission), mais le **cache_key** (`HeapPtrSlot::Local(id) | Param(id)`) devrait être calculé par sema sur `HirIndexExpr` pour que codegen le lise sans match. |
| S3-6 | `axle_codegen/src/hir_codegen/loops/range.rs:literal_nonneg` + `both_bounds_nonneg` | Calcul de la signedness des bornes de range pour choisir `ULT/SLT/ULE/SLE` | `HirRangeBinary.signedness: RangeSignedness` calculée en sema (réutilise `bounds/`). |
| S3-7 | `axle_codegen/src/hir_codegen/loops/idiom.rs::byte_replicable_value` | Re-extraction de l'octet de fill depuis `HirArrayFillStmt.value` | Stamper `HirArrayFillStmt.fill_byte: u8` au moment où `transforms::array_idioms` crée le stmt. |
| S3-8 | `axle_codegen/src/hir_codegen/loops/idiom.rs:158-163` | Gate inline-memcpy : `n > 0 && n <= MEMCPY_INLINE_MAX_BYTES` calculé pendant l'émission | `HirArrayCopyStmt.lower_mode: ArrayBulkMode` + `HirArrayFillStmt.lower_mode: ArrayBulkMode`. |
| S3-9 | `axle_codegen/src/hir_codegen/mem/malloc_array.rs::count_is_provably_positive` | Décision « émettre ou non un runtime guard `count > 0` » | `HirMallocArray.runtime_check: MallocRuntimeCheck` ({ `None`, `RequireNonZero` }). |
| S3-10 | `axle_codegen/src/hir_codegen/optimization/attrs/fn_attrs.rs::apply` (et son seuil `INLINE_HINT_STMT_THRESHOLD = 5`) | Décision « stamper `inlinehint` ou non » + détection `is_trivial_single_return` | Étendre `axle_hir::InlineHint` en `InlineHint::{None, Hint, Always}` et étendre `analysis::inline_decision::run` pour stamper la valeur exacte. |
| S3-11 | `axle_codegen/src/hir_codegen/expr/calls.rs::tail_call_safe_for_args` | Décision « args pointer-like → unsafe pour `tail` qualifier » | Stamper `HirCallExpr.tail_call_eligible: bool` (ou ajouter aux `HirProgram.tail_call_sites` la précondition `args by-value` côté sema). |
| S3-12 | `axle_codegen/src/hir_codegen/exceptions/mod.rs::catch_id_set` | Fermeture transitive de la chaîne extends à chaque catch | `HirProgram.subclass_closure: HashMap<TypeId, Vec<TypeId>>` rempli une fois en sema. |
| S3-13 | `axle_codegen/src/hir_codegen/exceptions/mod.rs::static_class_id` | Peeling récursif sur `HeapOwned/HeapShared/Borrow/ArenaRef/Nullable` | Stamper `HirThrowStmt.thrown_class: Option<TypeId>` au moment du lowering. |
| S3-14 | `axle_codegen/src/hir_codegen/expr/numeric.rs::promote_pair` | Coercion numeric symétrique | Stamper `HirArithBinary.unified_ty: HirType` + `HirCmpBinary.unified_ty: HirType` par sema. |
| S3-15 | `axle_codegen/src/hir_codegen/optimization/metadata/nonnull_md.rs::pointer_is_nonnull` | Test si un type pointer est non-null | Le booléen vit déjà sur `HirParameter.abi_attrs.nonnull`. Pour les **loads** : stamper `HirFieldExpr.load_attrs: LoadAbiAttrs { nonnull, noundef, dereferenceable }`. |
| S3-16 | `axle_codegen/src/hir_codegen/builtins/hash.rs::peel_for_hash` | Peel récursif des wrappers pour le hash builtin | Stamper `HirCallExpr.hash_canonical_ty: Option<HirType>` quand `target == Builtin(HASH)`. |
| S3-17 | `axle_codegen/src/hir_codegen/alloc/refcount.rs::peel_class` | Peel récursif pour récupérer `TypeId` d'une op refcount | Stamper sur `HirExprKind::RefcountInc/RefcountDec` directement le `class_id: TypeId` au lieu d'un `Box<HirExpr>` opaque. |
| S3-18 | `axle_codegen/src/hir_codegen/aggregates/array/init.rs::array_element_hir` | Peel pour récupérer le type élément | Stamper sur `HirExprKind::ArrayInit/ArrayRepeat` un `elem_ty: HirType` (l'info est déjà dans `expr.ty` mais peel non trivial). |
| S3-19 | `axle_codegen/src/hir_codegen/concurrency/spawn.rs::resolve_target` (rejets multiples) | Rejet de native_fn, handle_class_method, handle_class_ctor, lambda, import | À déplacer dans `axle_sema/src/hir_builder/checks/unsupported_features.rs` (E0710 nouveaux codes), avec spans. |
| S3-20 | `axle_codegen/src/hir_codegen/optimization/intrinsics/memcpy_inline.rs::MEMCPY_INLINE_MAX_BYTES` | Seuil compilateur de routage memcpy inline vs runtime | Constante centralisée dans `axle_common::limits::MEMCPY_INLINE_MAX_BYTES`, lue par sema pour stamper `ArrayBulkMode::MemcpyInline`. |
| S3-21 | `axle_codegen/src/hir_codegen/aggregates/array/alloc.rs::STACK_ALLOC_BYTES_THRESHOLD = 32*1024` | Idem ci-dessus pour le stack | `axle_common::limits::STACK_ALLOC_BYTES_MAX`. |

### A.4 Tableau S4 — Hygiène

| # | Fichier:ligne | Problème |
|---|---|---|
| S4-1 | `axle_codegen/src/hir_codegen/optimization/attrs/runtime_attrs.rs` | 491 lignes — dépasse la limite CI de 450 (`check_file_lengths.sh`). À splitter. |
| S4-2 | `axle_sema/src/hir_builder/types/mod.rs` | 480 lignes — dépasse 450. À splitter par sous-thématique (resolve, register, peel, well_formed). |
| S4-3 | `axle_sema/src/hir_builder/checks/flow/reachable_return.rs` | 478 lignes — dépasse 450. À splitter par variante terminator. |
| S4-4 | `axle_codegen/src/labels.rs` | 469 lignes (dans l'allowlist CI mais quand même hors gabarit). À splitter par thème (loop labels, alloc labels, exception labels, control labels). |
| S4-5 | `axle_codegen/src/hir_codegen/ctx/emit_state.rs` | 445 lignes, à peine sous le seuil. **Très** chargé en champs (24+ HashMaps / DenseMaps / HashSets). À reorganiser : extract `BindingsState`, `CachesState`, `ScopeStacks` en fichiers séparés (déjà à moitié fait). |
| S4-6 | `axle_codegen/src/hir_codegen/compiler.rs` | 407 lignes — pas critique mais très central, lisibilité à améliorer. |
| S4-7 | `axle_codegen/src/hir_codegen/expr/numeric.rs:type_width_bits` | `.unwrap_or(0) as u32 * 8` — width 0 silencieux sur un type unsized. Ne devrait pas advenir mais le swallow rend le bug invisible. |
| S4-8 | Multiples `match &expr.kind` hors dispatcher | 18 occurrences identifiées (cf. section B). Aucun garde-fou CI n'en interdit l'introduction. |
| S4-9 | Constantes magiques dispersées | `INLINE_HINT_STMT_THRESHOLD = 5`, `STACK_ALLOC_BYTES_THRESHOLD = 32*1024`, `MEMCPY_INLINE_MAX_BYTES = 64`, `HUGE_PAGE_MIN_BYTES`. Trois sont locales à un fichier, une centralisée dans `axle_common`. Disparité de placement. |
| S4-10 | `axle_codegen/src/hir_codegen/ctx/emit_state.rs::nonneg_locals` | Champ qui ne devrait pas exister (cf. S3-3). |
| S4-11 | `axle_codegen/src/hir_codegen/ctx/emit_state.rs::heap_buf_sizes` | Idem (cf. S3-4). |
| S4-12 | `axle_codegen/src/hir_codegen/ctx/emit_state.rs::local_slot_classes` | Champ HashMap qui mirror `HirLocal.slot_class` pendant `emit_body`. Donnée déjà disponible directement sur le HIR. Inutile. |
| S4-13 | `axle_codegen/src/hir_codegen/ctx/emit_state.rs::owned_ffi_string_locals` | Idem : mirror de `HirLocal.owns_ffi_string`. |

---

## B. Inventaire exhaustif des violations sema↔codegen

Référence rapide : « *codegen lit le HIR, sema décide* ». Toute fonction dans codegen qui calcule un fait dérivable du HIR est une violation.

### B.1 Détecteurs d'idiomes / heuristiques boucles

| Symbole | Fichier | Type | Verdict |
|---|---|---|---|
| `contains_heavy_inner_loop(body: &HirBlock) -> bool` | `loops/auto_hint/nested.rs` | walker récursif | **VIOLATION** |
| `has_non_affine_indexed_read(body, induction) -> bool` | `loops/auto_hint/random_access.rs` (230 LOC) | walker récursif + 2 `HashSet<u32>` | **VIOLATION** |
| `small_const_zero_to_n(iter: &HirExpr) -> Option<u32>` | `loops/auto_hint/small_unroll.rs` | matching sur Range littérale | **VIOLATION** |
| `is_strided_scatter(body: &HirBlock) -> bool` | `loops/auto_hint/strided.rs` (373 LOC) | walker + classifier | **VIOLATION** |
| `walk_expr_children` | `loops/auto_hint/random_access.rs:162` | walker générique fait main | **VIOLATION** du watchdog `check_no_hir_visit_in_codegen.sh` (contourné par dispatch manuel — l'intention de la règle est violée même si la regex ne match pas `HirVisit`) |

**Cible HIR** : champ `unroll_directive: LoopUnrollDirective` sur `HirForOfStmt` / `HirForInStmt`. Voir Section E.

### B.2 Décisions tier-allocator

| Symbole | Fichier | Verdict |
|---|---|---|
| `should_use_huge_allocator(total_bytes) -> bool` | `aggregates/array/alloc.rs:168` | **VIOLATION** |
| `try_stack_alloc_buffer` + seuil `STACK_ALLOC_BYTES_THRESHOLD` | `aggregates/array/alloc.rs:24,32` | **VIOLATION** (le routage stack/heap = décision sema) |
| `try_calloc_buffer` (decision calloc vs malloc+memset) | `aggregates/array/alloc.rs:78` | **VIOLATION** (décide entre 2 stratégies d'init) |
| `malloc_array_buffer` (fallback) | `aggregates/array/alloc.rs:188` | OK pour l'émission, mais la **décision** d'y atterrir doit venir de sema |

**Cible HIR** : `HirAllocStrategy` enum + champ sur chaque variante d'alloc. Voir Section E.

### B.3 Décisions signedness / GEP

| Symbole | Fichier | Verdict |
|---|---|---|
| `idx_is_nonneg = match &idx.kind { Local => nonneg_locals.contains, IntLiteral => v>=0, _ => false }` | `mem/index.rs:109` | **VIOLATION** |
| `nonneg_locals: HashSet<u32>` (peuplé par codegen) | `ctx/emit_state.rs:215` + `loops/range.rs:142,186` | **VIOLATION structurelle** |
| `literal_nonneg(expr: &HirExpr) -> bool` | `loops/range.rs:221` | **VIOLATION** |
| `both_bounds_nonneg` flow vers `ULE/SLE/ULT/SLT` | `loops/range.rs:241-245` | **VIOLATION** (résultat de la décision, pas l'émission) |
| `static_buf_count` lookup via `heap_buf_sizes` peuplé pendant `var_decl` | `mem/index.rs:157` + `stmt/var_decl.rs:49,68` | **VIOLATION** |
| `static_array_count(init) -> Option<u64>` (lit init.kind) | `stmt/var_decl.rs:122` | **VIOLATION** |

**Cible HIR** : `HirIndexExpr.idx_signedness`, `HirRangeBinary.signedness`, `HirLocal.static_buf_count`. Voir Section E.

### B.4 Décisions inline / tail-call / attributes

| Symbole | Fichier | Verdict |
|---|---|---|
| `is_trivial_single_return(body) -> bool` | `optimization/attrs/fn_attrs.rs:64` | **VIOLATION** (doublon explicite de `inline_hint::is_trivial`) |
| `body_stmt_count(body) -> usize` + seuil 5 | `optimization/attrs/fn_attrs.rs:81,30` | **VIOLATION** |
| `tail_call_safe_for_args(args) -> bool` (pointer-vs-scalar) | `expr/calls.rs:148` | **VIOLATION** |
| `pointer_is_nonnull(ty: &HirType) -> bool` | `optimization/metadata/nonnull_md.rs:22` | **VIOLATION** (et doublon explicite) |

**Cible HIR** : étendre `InlineHint` (`None | Hint | Always`), stamper `HirCallExpr.tail_call_eligible`, stamper `HirFieldExpr.load_attrs`. Voir Section E.

### B.5 Calculs sur types / peeling

| Symbole | Fichier | Verdict |
|---|---|---|
| `promote_pair(a, b)` | `expr/numeric.rs:129` | **VIOLATION (doublon)** |
| `static_class_id(ty) -> Option<u32>` (peel récursif sur 5 wrappers) | `exceptions/mod.rs:59` | **VIOLATION** (à stamper sur `HirThrowStmt`) |
| `peel_class(ty) -> Option<TypeId>` | `alloc/refcount.rs:69` | **VIOLATION** (à stamper sur `RefcountInc/Dec`) |
| `peel_for_hash(ty)` | `builtins/hash.rs:105` | **VIOLATION** (à stamper sur `HirCallExpr` quand target==Builtin(HASH)) |
| `array_element_hir(ty) -> Option<&HirType>` | `aggregates/array/init.rs:50` | **VIOLATION** (info dans `expr.ty` mais peel non-trivial) |
| `catch_id_set(program, expected) -> Vec<u32>` (fermeture transitive) | `exceptions/mod.rs:75` | **VIOLATION** (à cacher dans `HirProgram::subclass_closure`) |

### B.6 Décisions array_fill / array_copy / malloc_array

| Symbole | Fichier | Verdict |
|---|---|---|
| `byte_replicable_value` (re-extrait l'octet) | `loops/idiom.rs:57` | **VIOLATION** |
| Gate `n > 0 && n <= MEMCPY_INLINE_MAX_BYTES` | `loops/idiom.rs:161` | **VIOLATION** (décision inline vs runtime memcpy) |
| `count_is_provably_positive(count) -> bool` | `mem/malloc_array.rs:55` | **VIOLATION** |

### B.7 Match sur `&expr.kind` hors dispatcher déclaré (18 sites)

Tous identifiés via grep. Excluant les dispatchers déclarés (`expr/dispatcher.rs`, `stmt/dispatcher.rs`, `aggregates/mod.rs`), il reste 15 sites dans `codegen/` qui matchent sur `HirExprKind` pour décider de quelque chose. Chacun = une violation S3 ou un wrappeur d'une violation déjà listée plus haut.

### B.8 Synthèse — couverture des violations

- **20 violations distinctes** (S3-1 à S3-21, avec S3-20 et S3-21 grupées en « constantes hardcodées »).
- **~750 LOC** côté codegen sont du code d'analyse à déplacer vers sema.
- **8 nouveaux champs HIR** à introduire (Section E).
- **5 nouvelles analyses sema** à introduire ou étendre (Section D).
- **3 champs HIR existants** à étendre (`InlineHint`, `HirRangeBinary`, `HirThrowStmt`).
- **3 champs `EmitState`** à supprimer (`nonneg_locals`, `heap_buf_sizes`, `local_slot_classes`, `owned_ffi_string_locals` — 4 en fait).

---

## C. Architecture cible

### C.1 Diagramme global du pipeline

```
┌──────────────────────────────────────────────────────────────────────────────┐
│                                  PIPELINE                                    │
└──────────────────────────────────────────────────────────────────────────────┘

     ┌──────────┐    ┌──────────┐    ┌──────────┐    ┌─────────────────────┐
     │  LEXER   │───▶│  PARSER  │───▶│   AST    │───▶│        SEMA         │
     └──────────┘    └──────────┘    └──────────┘    │  (axle_sema)        │
                                                     │                     │
                                                     │  ┌──────────────┐   │
                                                     │  │ AST→HIR      │   │
                                                     │  │ lowering     │   │
                                                     │  └──────┬───────┘   │
                                                     │         ▼           │
                                                     │  ┌──────────────┐   │
                                                     │  │ pre-check    │   │
                                                     │  │ transforms   │   │
                                                     │  │ (const_fold, │   │
                                                     │  │  escape,     │   │
                                                     │  │  array_idiom)│   │
                                                     │  └──────┬───────┘   │
                                                     │         ▼           │
                                                     │  ┌──────────────┐   │
                                                     │  │ blocking     │   │
                                                     │  │ checks       │   │
                                                     │  │ (ownership,  │   │
                                                     │  │  exception,  │   │
                                                     │  │  flow, …)    │   │
                                                     │  └──────┬───────┘   │
                                                     │         ▼           │
                                                     │  ┌──────────────┐   │
                                                     │  │ post-check   │   │
                                                     │  │ transforms   │   │
                                                     │  │ (inline,     │   │
                                                     │  │  slot_class) │   │
                                                     │  └──────┬───────┘   │
                                                     │         ▼           │
                                                     │  ┌──────────────┐   │
                                                     │  │ ANALYSES     │◀──┼── NEW: alloc_routing
                                                     │  │ (stampées    │   │   NEW: loop_unroll
                                                     │  │  sur HIR)    │   │   NEW: index_signedness
                                                     │  │              │   │   NEW: throw_class
                                                     │  │              │   │   NEW: subclass_closure
                                                     │  │              │   │   NEW: arith_unified_ty
                                                     │  │              │   │   ext: inline_decision
                                                     │  │              │   │   ext: tail_call
                                                     │  └──────┬───────┘   │
                                                     └─────────┼───────────┘
                                                               │
                                                               ▼
                                              ┌────────────────────────────────────┐
                                              │      HirProgram (annoté)           │
                                              │  ─────────────────────────────     │
                                              │  • HirFunction.inline_hint         │
                                              │  • HirFunction.may_throw           │
                                              │  • HirFunction.uses_arena          │
                                              │  • HirFunction.purity              │
                                              │  • HirParameter.abi_attrs          │
                                              │  • HirLocal.slot_class             │
                                              │  • HirLocal.static_buf_count NEW   │
                                              │  • HirIndexExpr.idx_signedness NEW │
                                              │  • HirArithBinary.unified_ty   NEW │
                                              │  • HirRangeBinary.signedness   NEW │
                                              │  • HirForOfStmt.unroll_directive NEW│
                                              │  • HirArrayFillStmt.fill_byte  NEW │
                                              │  • HirArrayFillStmt.lower_mode NEW │
                                              │  • HirArrayCopyStmt.lower_mode NEW │
                                              │  • HirMallocArray.runtime_check NEW│
                                              │  • HirCallExpr.tail_eligible   NEW │
                                              │  • HirCallExpr.hash_canon_ty   NEW │
                                              │  • HirThrowStmt.thrown_class   NEW │
                                              │  • HirAllocation.strategy      NEW │
                                              │  • HirArrayRepeat.strategy     NEW │
                                              │  • HirArenaAllocation.strategy NEW │
                                              │  • HirProgram.subclass_closure NEW │
                                              └────────────────┬───────────────────┘
                                                               ▼
     ┌─────────────────────────────────────────────────────────────────────────┐
     │                        CODEGEN (axle_codegen)                           │
     │                                                                         │
     │  STRICTEMENT TRANSCRIPTEUR — ne calcule plus aucun fait dérivable       │
     │                                                                         │
     │     ┌──────────────────┐                                                │
     │     │ program_codegen  │  ◀── HirProgram                                │
     │     └────────┬─────────┘                                                │
     │              ▼                                                          │
     │     ┌──────────────────┐                                                │
     │     │ declare_fns      │  lit HirFunction.inline_hint                   │
     │     └────────┬─────────┘     HirParameter.abi_attrs                     │
     │              ▼                                                          │
     │     ┌──────────────────┐                                                │
     │     │ emit_body        │  pour chaque fn                                │
     │     └────────┬─────────┘                                                │
     │              ▼                                                          │
     │     ┌──────────────────┐                                                │
     │     │ stmt::dispatcher │  match HirStmtKind exhaustif                   │
     │     └────────┬─────────┘                                                │
     │              ▼                                                          │
     │     ┌──────────────────┐                                                │
     │     │ expr::dispatcher │  match HirExprKind exhaustif                   │
     │     └────────┬─────────┘                                                │
     │              ▼                                                          │
     │     ┌──────────────────┐                                                │
     │     │ inkwell ::build_*│  émission directe, jamais d'analyse            │
     │     └──────────────────┘                                                │
     └─────────────────────────────────────────────────────────────────────────┘
                                                               │
                                                               ▼
                                                        LLVM IR → lld → .exe
```

### C.2 Arborescence cible — `axle_sema/src/hir_builder/`

```
axle_sema/src/hir_builder/
├── mod.rs                          (orchestrateur 6-stages, ≤ 250 L)
├── ctx/                            (contextes lowering)
│   ├── mod.rs
│   ├── callable.rs
│   ├── function_ctx.rs
│   ├── lower_ctx.rs                (≤ 250 L — split si > 300)
│   └── snapshot.rs
├── passes/                         (pré-passes id-allocation)
│   ├── mod.rs
│   ├── preregister_ids.rs
│   ├── preregister_signatures.rs
│   └── lower_decls.rs
├── expr/                           (lowering AST→HIR par variante)
│   ├── mod.rs                      (router)
│   ├── leaves/                     (literals, locals, paths)
│   ├── binary/                     (arith, cmp, bit, logic)
│   ├── coerce/                     (numeric, type_ops, cast)
│   ├── ctrl/                       (if, ternary, match, block)
│   ├── mem/                        (field, index, struct_init)
│   ├── dispatch/                   (call resolution, method dispatch)
│   ├── access_grp/                 (access patterns)
│   ├── assignment.rs               (=, +=, ++, &, *)
│   └── tests.rs
├── stmt/                           (lowering par variante stmt)
│   ├── mod.rs
│   ├── block.rs
│   ├── if_stmt.rs
│   ├── loops.rs
│   ├── switch.rs
│   ├── return_stmt.rs
│   ├── exceptions.rs
│   ├── var_decl.rs
│   └── misc.rs
├── function/                       (lowering function-level)
│   ├── mod.rs
│   ├── builder.rs
│   └── lower_param.rs
├── type_def/                       (registration types user)
│   ├── mod.rs
│   ├── alias.rs
│   ├── class.rs
│   ├── enum_.rs
│   ├── interface.rs
│   └── struct_.rs
├── types/                          (résolution HirType)
│   ├── mod.rs                      (≤ 200 L — actuellement 480 L À SPLIT)
│   ├── resolve.rs                  NEW — résolution name → HirType
│   ├── peel.rs                     NEW — peel_pointer, peel_array
│   ├── well_formed.rs              NEW — validation
│   └── tests.rs
├── stdlib_class/                   (classes stdlib synthétisées)
│   ├── mod.rs
│   ├── free_function.rs
│   ├── instantiate/
│   ├── native_fn.rs
│   ├── register.rs
│   ├── synthesize.rs
│   ├── synthesize_interface.rs
│   └── type_ref.rs
├── bounds/                         (inférence de bornes)
│   ├── mod.rs
│   ├── infer.rs
│   └── propagate.rs
├── int_eval/                       (évaluation entière compile-time)
│   ├── mod.rs
│   └── limits.rs
├── scope.rs
├── tables.rs
├── synthesis.rs
├── declaration_visitor.rs
├── null_propagate.rs
├── null_scope.rs
│
├── transforms/                     (réécritures HIR)
│   ├── mod.rs
│   ├── pipeline.rs                 (orchestrateur des passes)
│   ├── const_fold.rs
│   ├── peephole.rs
│   ├── dce.rs
│   ├── strength_reduce.rs
│   ├── abs_idiom.rs
│   ├── array_idioms/               (≤ 1 fichier 350 L aujourd'hui)
│   │   ├── mod.rs                  (router)
│   │   ├── fill.rs                 NEW — extract fill_byte + stamp lower_mode
│   │   ├── copy.rs                 NEW — stamp lower_mode (memcpy_inline | runtime | loop)
│   │   └── tests.rs
│   ├── escape/                     (alloc tier)
│   │   ├── mod.rs
│   │   ├── collector.rs
│   │   ├── promoter.rs
│   │   ├── arena/
│   │   └── tests.rs
│   ├── inline_trivial/
│   ├── monotonic_break/
│   ├── slot_class/
│   ├── drop_insertion.rs
│   └── uninit_alloc/
│
├── checks/                         (diagnostics bloquants)
│   ├── mod.rs
│   ├── closeable_check.rs
│   ├── double_await.rs
│   ├── exception_check.rs
│   ├── main_present.rs
│   ├── range_check.rs
│   ├── return_type.rs
│   ├── unsupported_features.rs     (étendu — voir migration G.6)
│   ├── ownership/
│   │   ├── mod.rs
│   │   ├── mutate.rs
│   │   └── flow/
│   │       ├── mod.rs
│   │       ├── diagnostics.rs
│   │       ├── state.rs
│   │       ├── tracker.rs
│   │       └── walk/
│   └── flow/
│       ├── mod.rs
│       ├── bare_return.rs
│       ├── bool_condition.rs
│       ├── break_continue.rs
│       └── reachable_return/       NEW — split de 478 L
│           ├── mod.rs              (router)
│           ├── terminator.rs       NEW — classification d'un stmt
│           ├── block_reachable.rs  NEW — analyse bloc
│           └── tests.rs
│
└── analysis/                       (analyses read-only stampées sur HIR)
    ├── mod.rs
    ├── arena_usage.rs
    ├── ctor_init.rs
    ├── ffi_string_ownership.rs
    ├── inline_decision.rs          (étendu — InlineHint::Hint en plus de Always)
    ├── loop_shape.rs               (existant — has_outer_continue)
    ├── main_signature.rs
    ├── may_throw.rs
    ├── param_abi_attrs.rs          (étendu — load_abi_attrs pour Field)
    ├── purity.rs
    ├── tail_call.rs                (étendu — précondition by-value args)
    ├── termination.rs
    │
    │  ── NOUVELLES ANALYSES ──
    │
    ├── alloc_routing/              NEW
    │   ├── mod.rs                  (entry: run(program))
    │   ├── strategy.rs             NEW — enum HirAllocStrategy + classifier
    │   ├── thresholds.rs           NEW — re-export depuis axle_common::limits
    │   └── tests.rs
    ├── loop_unroll/                NEW
    │   ├── mod.rs                  (entry: run(program))
    │   ├── nested.rs               NEW — detect heavy inner (déplacé depuis codegen)
    │   ├── small_unroll.rs         NEW — detect short trip-count
    │   ├── random_access.rs        NEW — non-affine indexed read
    │   ├── strided.rs              NEW — strided scatter
    │   ├── decide.rs               NEW — combinateur final → LoopUnrollDirective
    │   └── tests.rs
    ├── index_signedness/           NEW
    │   ├── mod.rs                  (entry: run(program))
    │   ├── propagate.rs            NEW — fixpoint sur LocalId → KnownNonNeg
    │   └── tests.rs
    ├── range_signedness.rs         NEW — léger, single-pass sur HirRangeBinary
    ├── arith_unified_ty.rs         NEW — promote_pair côté sema
    ├── throw_class.rs              NEW — peel + stamp thrown_class sur HirThrowStmt
    ├── subclass_closure.rs         NEW — fermeture transitive extends, une fois
    └── builtin_type_peel.rs        NEW — peel_class / peel_for_hash → stamp sur HirCallExpr / HirExprKind::Refcount*
```

### C.3 Arborescence cible — `axle_codegen/src/hir_codegen/`

Le codegen ne contient **plus aucun fichier de détection / analyse**. Chaque dossier `loops/auto_hint/`, chaque fonction `*::is_*`, `*::has_*`, `*::should_*`, `*::contains_*` est supprimée.

```
axle_codegen/src/hir_codegen/
├── mod.rs
├── ctx/
│   ├── mod.rs
│   ├── attr/
│   ├── block_caches.rs
│   ├── cache_api.rs
│   ├── cleanup/
│   ├── cleanup_chain.rs
│   ├── emit_fn_ctx.rs
│   ├── emit_state/                 NEW — split du fichier 445 L
│   │   ├── mod.rs                  (rassemble les types)
│   │   ├── bindings.rs             NEW — DenseMap<LocalSlot|ParamSlot> + heap_ptr_caches
│   │   │                                 (PLUS de heap_buf_sizes, nonneg_locals,
│   │   │                                  local_slot_classes, owned_ffi_string_locals)
│   │   ├── caches.rs               NEW — gep_cache, arith_cache, cast_cache, load_cache
│   │   ├── scope_stacks.rs         NEW — defer_stack, loop_stack, try_stack
│   │   └── tests.rs
│   ├── llvm_helpers.rs
│   ├── program_codegen.rs
│   ├── resolve.rs
│   └── runtime_attrs.rs
├── decl_types.rs
├── functions/
│   ├── mod.rs
│   ├── arena_reset.rs
│   ├── bind_params.rs              (lit HirParameter.slot_class + abi_attrs)
│   ├── declare.rs                  (lit HirFunction.inline_hint étendu)
│   ├── emit_body.rs
│   ├── main_prologue.rs
│   └── return_policy.rs            (lit HirFunction.effective_return_type)
├── stmt/
│   ├── mod.rs
│   ├── dispatcher.rs               (exhaustif, ne calcule plus effective_hint !)
│   ├── break_continue.rs
│   ├── if_stmt.rs
│   ├── return_stmt.rs
│   ├── switch_stmt.rs
│   ├── var_decl.rs                 (lit HirLocal.static_buf_count + slot_class)
│   └── tests.rs
├── expr/
│   ├── mod.rs
│   ├── dispatcher.rs               (exhaustif, déjà OK)
│   ├── args.rs
│   ├── calls.rs                    (lit HirCallExpr.tail_call_eligible)
│   ├── casts.rs
│   ├── control.rs
│   ├── diamond.rs
│   ├── leaves/
│   ├── logic.rs
│   ├── match_expr.rs
│   ├── numeric.rs                  (PLUS de promote_pair — lit HirArithBinary.unified_ty)
│   ├── range_value.rs
│   ├── rtti.rs
│   ├── strings.rs
│   ├── stubs.rs
│   └── super_call.rs
├── ops/                            (arith, cmp, bit — pure émission)
├── mem/
│   ├── mod.rs
│   ├── field.rs
│   ├── index.rs                    (lit HirIndexExpr.idx_signedness — PLUS de match kind)
│   ├── malloc_array.rs             (lit HirMallocArray.runtime_check)
│   ├── struct_init.rs
│   └── tests.rs
├── aggregates/
│   ├── mod.rs
│   ├── array/
│   │   ├── alloc.rs                (lit HirArrayRepeat.strategy — PLUS de heuristique)
│   │   ├── fill.rs
│   │   ├── init.rs
│   │   ├── mod.rs
│   │   └── repeat.rs
│   ├── scoped_path.rs
│   ├── this_expr.rs
│   └── tuple.rs
├── alloc/
│   ├── mod.rs
│   ├── arena_inline.rs
│   ├── free.rs
│   ├── heap.rs                     (lit HirAllocation.strategy)
│   ├── refcount.rs                 (lit class_id depuis HirExprKind::Refcount*)
│   └── stack.rs
├── assignment/
│   ├── mod.rs
│   ├── assign.rs
│   ├── inc_dec.rs
│   ├── lvalue.rs
│   └── tests.rs
├── loops/
│   ├── mod.rs                      (builders communs)
│   ├── range.rs                    (PLUS de literal_nonneg — lit HirRangeBinary.signedness)
│   ├── metadata.rs                 (attache !llvm.loop depuis HirForOfStmt.unroll_directive)
│   ├── idiom.rs                    (PLUS de byte_replicable_value — lit HirArrayFillStmt.fill_byte)
│   └── tests.rs
│   ── SUPPRIMÉ : auto_hint/ (~700 LOC déplacées vers sema)
├── exceptions/
│   ├── mod.rs                      (PLUS de catch_id_set — lit HirProgram.subclass_closure)
│   ├── dispatch.rs
│   ├── post_call_check.rs
│   ├── throw.rs                    (lit HirThrowStmt.thrown_class)
│   ├── try_catch.rs
│   ├── try_layout.rs
│   └── unwind.rs
├── concurrency/
│   ├── mod.rs
│   ├── spawn.rs                    (PLUS de rejet — sema le fait avant)
│   ├── spawn_args_layout.rs
│   ├── thunk.rs
│   └── await_op.rs
├── builtins/
│   ├── mod.rs
│   ├── bits.rs
│   ├── hash.rs                     (lit HirCallExpr.hash_canonical_ty)
│   ├── print.rs
│   ├── simd.rs
│   └── strings.rs
├── runtime/
│   ├── mod.rs
│   ├── call_builder.rs
│   └── synchronized.rs
├── optimization/
│   ├── mod.rs
│   ├── attrs/
│   │   ├── mod.rs
│   │   ├── fn_attrs.rs             (PLUS de is_trivial_single_return + body_stmt_count —
│   │   │                            lit HirFunction.inline_hint étendu)
│   │   ├── inline_hint.rs          (lit HirFunction.inline_hint)
│   │   ├── param_attrs/
│   │   ├── runtime_attrs/          NEW — split du fichier 491 L
│   │   │   ├── mod.rs
│   │   │   ├── allocator.rs        NEW
│   │   │   ├── throw_handler.rs    NEW
│   │   │   └── refcount.rs         NEW
│   │   └── runtime_attrs.rs        SUPPRIMÉ
│   ├── intrinsics/
│   │   ├── mod.rs
│   │   ├── assume.rs
│   │   ├── fast_math.rs
│   │   ├── lifetime.rs
│   │   └── memcpy_inline.rs        (lit HirArrayCopyStmt.lower_mode)
│   └── metadata/
│       ├── mod.rs
│       ├── align_md.rs
│       ├── branch_weights.rs
│       ├── distinct_md.rs
│       ├── invariant_md.rs
│       ├── nonnull_md.rs           (PLUS de pointer_is_nonnull — lit HirFieldExpr.load_attrs)
│       ├── noundef_md.rs
│       ├── range_md.rs
│       └── tbaa.rs
├── exit.rs
├── slot.rs
├── spill.rs
├── simd.rs
├── array_storage.rs
└── termination.rs
```

### C.4 Flux de données détaillé — légende

```
Légende :
   [STAMP]  = sema écrit dans un champ HIR
   [READ]   = codegen lit un champ HIR
   [EMIT]   = codegen appelle inkwell
   [ANALY]  = analyse read-only stampante
   [TRANS]  = transform mutant (réécriture HIR)
   [CHECK]  = diagnostic bloquant
```

### C.5 Exemple détaillé — chemin d'un `for (i of lo..hi) { … }`

**AVANT (réparti entre sema + codegen)** :

```
   AST  ForOfStmt(pattern, iterable=RangeBinary(lo, hi), body, hint=None)
     │
     ▼  axle_sema::hir_builder::stmt::loops::lower
   HIR  HirForOfStmt { pattern, iterable, body, vectorize_hint=None,
                       has_outer_continue=? }
     │
     ▼  axle_sema::hir_builder::analysis::loop_shape::run
   HIR  HirForOfStmt { …, has_outer_continue=true|false }
     │
     ▼  axle_codegen::hir_codegen::stmt::dispatcher::lower_stmt
   ┌──────────────────────────────────────────────┐
   │ effective_hint = if vectorize_hint.is_some() │  ◀── ANALYSE EN CODEGEN
   │   { vectorize_hint }                         │
   │   else if small_const_zero_to_n(it)          │
   │     && contains_heavy_inner_loop(body)       │
   │       { Some(UnrollDisable) }                │
   │   else if matches!(pat, Identifier(ind))     │
   │     && has_non_affine_indexed_read(body,ind) │
   │       { Some(Unroll(8)) }                    │
   │   else                                       │
   │       { None }                               │
   └──────────────────────────────────────────────┘
   ┌──────────────────────────────────────────────┐
   │ lo_is_nonneg = literal_nonneg(&range.lo)     │  ◀── ANALYSE EN CODEGEN
   │ hi_is_nonneg = literal_nonneg(&range.hi)     │
   │ if lo_is_nonneg {                            │
   │   nonneg_locals.insert(local_id.0)           │  ◀── STATE EPHEMERE
   │ }                                            │
   │ pred = match (inclusive, both_bounds_nonneg){│
   │   (true,true)=>ULE, (true,false)=>SLE,       │
   │   (false,true)=>ULT, (false,false)=>SLT      │
   │ }                                            │
   └──────────────────────────────────────────────┘
     │
     ▼  inkwell ::build_phi, build_int_compare, build_br
   LLVM IR
```

**APRÈS (tout en sema)** :

```
   AST  ForOfStmt(pattern, iterable=RangeBinary(lo, hi), body, hint=None)
     │
     ▼  axle_sema::hir_builder::stmt::loops::lower
   HIR  HirForOfStmt { pattern, iterable, body,
                       source_vectorize_hint=None,
                       has_outer_continue=?,
                       unroll_directive=?,   ◀── tous initialisés à None / Inherit
                     }
        HirRangeBinary { lo, hi, inclusive, signedness=? }
     │
     ▼  axle_sema::hir_builder::analysis::loop_shape::run
   HIR  HirForOfStmt { …, has_outer_continue=true|false }
     │
     ▼  axle_sema::hir_builder::analysis::range_signedness::run
   HIR  HirRangeBinary { …, signedness = BothNonNeg|MixedSigned }
     │
     ▼  axle_sema::hir_builder::analysis::loop_unroll::run
        (combine nested + small_unroll + random_access + strided
         + lit le source_vectorize_hint pour respecter la priorité user)
   HIR  HirForOfStmt { …, unroll_directive = Source(VectorizeHint::…)
                                            | Disable
                                            | Boost(8)
                                            | Inherit }
     │
     ▼  axle_sema::hir_builder::analysis::index_signedness::run
        (propage IntRange depuis range.lo + bounds infer ;
         marque l'induction local et tout local prouvé ≥ 0)
   HIR  HirLocal { …, known_nonneg=true }
        HirIndexExpr { …, idx_signedness = KnownNonNeg|Signed }
     │
     ▼  axle_codegen::hir_codegen::stmt::dispatcher::lower_stmt
        match HirStmtKind::ForOf(s) => super::loops::for_of(cg, s)
     │
     ▼  axle_codegen::hir_codegen::loops::for_of_range
   ┌──────────────────────────────────────────────┐
   │ pred = match (range.inclusive,               │  ◀── PURE LECTURE
   │              range.signedness)               │
   │ // pas d'analyse, juste de la lecture        │
   │ metadata::attach(latch, unroll_directive)    │  ◀── PURE LECTURE
   └──────────────────────────────────────────────┘
     │
     ▼  inkwell ::build_phi, build_int_compare, build_br
   LLVM IR
```

### C.6 Avant / après — chiffres clés

| Métrique | Avant | Après | Delta |
|---|---|---|---|
| LOC codegen (analyse) | ~750 | 0 | –750 |
| LOC sema (analyses stampées) | ~400 (existant) | ~1100 | +700 |
| Champs HIR stampés | ~12 | ~24 | +12 |
| Champs ephémères `EmitState` (dérivables du HIR) | 4 | 0 | –4 |
| Fichiers codegen > 350 LOC | 7 | 2 | –5 |
| `match &expr.kind` hors dispatcher | 15 | 0 (interdit par CI nouveau) | –15 |
| Doublons sema↔codegen explicitement documentés | 3 | 0 | –3 |
| Watchdogs CI | 12 | 14 (+2 nouveaux) | +2 |
---

## D. Plan algorithmique — arbres d'appel complets

### D.1 Arbre d'appel du HIR-builder (sema), cible

```
analyze_with_opts(ast, opts)
└── build_hir_with_opts(ast, opts)                                    [orchestrateur public]
    └── build_with_ctx(ast, ctx)                                      [hir_builder/mod.rs]
        │
        ├── synthesize_prelude(ctx)                                   [pre-pass 0]
        ├── synthesize_imports(ctx, ast)
        ├── synthesize_user_class_bases(ctx, ast)
        │
        ├── passes::preregister_ids(ctx, ast)                         [pre-pass 1 : id allocation]
        ├── passes::preregister_signatures(ctx, ast)                  [pre-pass 2 : signatures]
        ├── passes::lower_declarations(ctx, ast)                      [pre-pass 3 : bodies]
        │   ├── lower_function(ast_fn) → HirFunction
        │   │   ├── lower_param(p) → HirParameter
        │   │   └── stmt::lower_block(body)
        │   │       └── stmt::dispatch_stmt(...)
        │   ├── lower_class(ast_cls)
        │   ├── lower_struct(ast_st)
        │   ├── lower_enum(ast_en)
        │   └── lower_interface(ast_int)
        │
        ├── ctx.naming.ids.freeze()                                   [verrou id-table]
        ├── ctx.program.next_node_id = ctx.next_hir_node_id()
        │
        ├── transforms::pipeline::run_pre_check(prog, cfg)            [phase A + B (alloc)]
        │   ├── const_fold::fold_program(prog)
        │   ├── peephole::run(prog)
        │   ├── abs_idiom::run(prog)
        │   ├── array_idioms::run(prog)
        │   │   ├── fill::detect_and_stamp(stmt) → HirArrayFillStmt
        │   │   │   └── extract_fill_byte(value, elem_ty) → u8     ◀── STAMP fill_byte
        │   │   └── copy::detect_and_stamp(stmt) → HirArrayCopyStmt
        │   └── escape::promote_stack_allocations(prog)
        │
        ├── checks::ownership::check(prog, errors)                    [CHECK E0281, E0501-E0508]
        ├── transforms::drop_insertion::run(prog)                     [refcount dec insertion]
        ├── checks::exception_check::check(prog, errors)              [CHECK E0005]
        ├── checks::flow::check(prog, errors)                         [CHECK E0001, E0008, E0009, E0013]
        ├── checks::return_type::check(prog, errors)                  [CHECK return assign]
        ├── checks::range_check::check(prog, errors)                  [CHECK E0517]
        ├── checks::double_await::check(prog, errors)                 [CHECK E0510]
        ├── checks::closeable_check::check(prog, errors)              [CHECK E0511]
        ├── checks::unsupported_features::check(prog, errors)         [CHECK E0700-E0706 +
        │                                                              E0710 spawn_native_fn,
        │                                                              E0711 spawn_handle_method,
        │                                                              E0712 spawn_handle_ctor,
        │                                                              E0713 spawn_target_indirect
        │                                                              (NEW — déplacés depuis codegen)]
        ├── if require_main { checks::main_present::check(prog) }
        │
        ├── transforms::pipeline::run_post_check(prog, cfg)           [phase B (inline) + C/D/E/F]
        │   ├── inline_trivial::run(prog)
        │   ├── strength_reduce::run(prog)
        │   ├── dce::run(prog)
        │   ├── uninit_alloc::run(prog)
        │   ├── monotonic_break::run(prog)
        │   └── slot_class::run(prog)
        │
        ├── analysis::may_throw::compute(prog)                        [ANALY → HirFunction.may_throw]
        ├── analysis::tail_call::compute(prog)                        [ANALY → HirProgram.tail_call_sites]
        │   └── pour chaque site : check args by-value-scalar         ◀── STAMP tail_call_eligible
        │                          → HirCallExpr.tail_call_eligible
        ├── analysis::purity::run(prog)                               [ANALY → HirProgram.purity]
        ├── analysis::termination::compute(prog)                      [ANALY → HirProgram.termination]
        ├── analysis::arena_usage::compute(prog)                      [ANALY → HirFunction.uses_arena]
        ├── analysis::ffi_string_ownership::compute(prog)             [ANALY → HirLocal.owns_ffi_string]
        ├── analysis::ctor_init::run(prog)                            [ANALY → HirFunction.ctor_inits_all]
        ├── analysis::loop_shape::run(prog)                           [ANALY → HirForOfStmt.has_outer_continue]
        ├── analysis::main_signature::run(prog)                       [ANALY → HirFunction.effective_return_type]
        ├── analysis::param_abi_attrs::run(prog)                      [ANALY → HirParameter.abi_attrs]
        │   └── pour chaque Field load : compute LoadAbiAttrs         ◀── STAMP HirFieldExpr.load_attrs
        │
        │  ── NOUVELLES ANALYSES (ordre canonique) ──
        │
        ├── analysis::arith_unified_ty::run(prog)                     NEW [ANALY → HirArithBinary.unified_ty]
        │   └── promote_numeric(lhs.ty, rhs.ty) → HirType
        │       (réutilise axle_sema::assignability::promote_numeric)
        │
        ├── analysis::range_signedness::run(prog)                     NEW [ANALY → HirRangeBinary.signedness]
        │   └── pour chaque HirRangeBinary :
        │       compute_signedness(lo, hi, bounds_scope) → RangeSignedness
        │
        ├── analysis::index_signedness::run(prog)                     NEW [ANALY → HirIndexExpr.idx_signedness,
        │   ├── propagate_nonneg_locals(fn_body) → HashSet<LocalId>      HirLocal.known_nonneg]
        │   │   (fixpoint : init Range.lo nonneg, IntLiteral ≥0,
        │   │    propagation via assign, += avec rhs nonneg, …)
        │   └── pour chaque HirIndexExpr :
        │       classify_idx(idx, nonneg_set) → IndexSignedness
        │
        ├── analysis::alloc_routing::run(prog)                        NEW [ANALY → HirAllocation.strategy,
        │   ├── decide_array_repeat(stmt) → HirAllocStrategy              HirArrayRepeat.strategy,
        │   │   (const count + size ≤ STACK_MAX → StackAlloca               HirArenaAllocation.strategy,
        │   │    const count + size ≥ HUGE_MIN → HugeCalloc                 HirMallocArray.runtime_check)
        │   │    const count → LibcCalloc
        │   │    dynamic → LibcMalloc + RuntimeGuard)
        │   ├── decide_malloc_array(expr) → MallocRuntimeCheck
        │   │   (literal nonzero → None, else → RequireNonZero)
        │   ├── decide_heap_alloc(expr) → HirAllocStrategy
        │   └── decide_arena_alloc(expr) → HirAllocStrategy
        │
        ├── analysis::loop_unroll::run(prog)                          NEW [ANALY → HirForOfStmt.unroll_directive,
        │   │                                                              HirForInStmt.unroll_directive,
        │   │                                                              HirWhileStmt.unroll_directive,
        │   │                                                              HirDoWhileStmt.unroll_directive,
        │   │                                                              HirForLoopStmt.unroll_directive]
        │   ├── decide_for_of(s) → LoopUnrollDirective
        │   │   ├── if s.source_vectorize_hint.is_some() → Source(…)
        │   │   ├── nested::is_heavy_inner(body) && small_unroll::is_short_trip(iter)
        │   │   │   → Disable
        │   │   ├── random_access::has_non_affine(body, induction) → Boost(8)
        │   │   ├── strided::is_scatter(body) → Scatter
        │   │   └── _ → Inherit
        │   ├── decide_for_in(s) → LoopUnrollDirective
        │   ├── decide_while(s) → LoopUnrollDirective
        │   ├── decide_do_while(s) → LoopUnrollDirective
        │   └── decide_for_loop(s) → LoopUnrollDirective
        │
        ├── analysis::throw_class::run(prog)                          NEW [ANALY → HirThrowStmt.thrown_class]
        │   └── pour chaque HirStmtKind::Throw(expr) :
        │       peel_to_class(expr.ty) → Option<TypeId>
        │
        ├── analysis::subclass_closure::run(prog)                     NEW [ANALY → HirProgram.subclass_closure]
        │   ├── construct adjacency [TypeId → bases]
        │   └── pour chaque TypeId Throwable-marked :
        │       transitive_closure → Vec<TypeId>
        │
        ├── analysis::builtin_type_peel::run(prog)                    NEW [ANALY → HirCallExpr.hash_canonical_ty,
        │   ├── pour chaque Call(Builtin(HASH), args) :                    + sur Refcount* ops, class_id stampé]
        │   │   peel_for_hash(args[0].ty) → HirType
        │   └── pour chaque HirExprKind::RefcountInc/Dec(inner) :
        │       peel_class(inner.ty) → TypeId
        │       (à terme : changer la variante pour porter `class_id: TypeId` direct)
        │
        ├── analysis::inline_decision::run(prog)                      EXT [ANALY → HirFunction.inline_hint]
        │   ├── is_trivial_single_return(body) → bool                   (le détecteur déplacé depuis codegen)
        │   ├── body_stmt_count(body) → usize
        │   └── classify_inline(fn) → InlineHint::{None, Hint, Always}
        │       (None : > 5 stmts, Hint : 2..=5, Always : trivial single return)
        │
        ├── #[cfg(debug_assertions)] prog.assert_well_formed()
        ├── #[cfg(debug_assertions)] prog.validate_references()
        │
        └── if errors.empty() → Ok(prog) else → Err(sorted(errors))
```

### D.2 Arbre d'appel du codegen, cible

```
Compiler::compile_hir_to_*(hir: &HirProgram) → Result<…, Vec<CodegenError>>
└── ProgramCodegen::compile(hir)                                   [program_codegen.rs]
    │
    ├── Pass 1 — declare types
    │   └── decl_types::declare_user_types(cg, hir.types)
    │       └── pour chaque HirTypeDef : map → inkwell::StructType
    │
    ├── Pass 2 — declare functions
    │   └── functions::declare::declare_all(cg, hir.functions)
    │       └── pour chaque HirFunction :
    │           ├── declare::build_fn_signature(f)
    │           │   ├── lit f.effective_return_type             ◀── READ
    │           │   └── lit f.parameters[i].abi_attrs           ◀── READ (nonnull, noundef)
    │           ├── optimization::attrs::fn_attrs::apply(f)
    │           │   ├── match f.inline_hint                    ◀── READ
    │           │   │   ├── Always → add_attr(alwaysinline)
    │           │   │   ├── Hint   → add_attr(inlinehint)
    │           │   │   └── None   → (nothing)
    │           │   ├── lit f.purity → memory(…)               ◀── READ
    │           │   ├── lit f.termination → willreturn/mustprogress
    │           │   └── lit f.escape_params, f.param_mutation
    │           └── functions::declare::stamp_link_name(f)
    │
    ├── Pass 3 — emit bodies
    │   └── pour chaque HirFunction non-native :
    │       └── functions::emit_body::emit(cg, f)
    │           ├── EmitFnCtx::new(cg, f)                       [RAII guard]
    │           │   ├── bind_parameters(cg, f.parameters)
    │           │   │   └── lit f.parameters[i].slot_class      ◀── READ
    │           │   └── reset emit_state
    │           ├── stmt::dispatcher::lower_block(cg, &f.body)
    │           └── exit::emit_function_exit(cg, f.effective_return_type)
    │
    └── Pass 4 — finalize
        └── verify + emit IR/bitcode/object/binary

stmt::dispatcher::lower_stmt(cg, stmt)                          [stmt/dispatcher.rs]
└── match &stmt.kind {
    HirStmtKind::Expression(e)  => expr::dispatcher::lower(cg, e).map(|_| ())
    HirStmtKind::VariableDecl(d)=> stmt::var_decl::lower(cg, d)
    │   └── lit d.local.slot_class                              ◀── READ
    │       lit d.local.static_buf_count                        ◀── READ (PLUS de static_array_count !)
    │       lit d.local.owns_ffi_string                         ◀── READ
    │       expr::dispatcher::lower(cg, &d.init)
    │       build_entry_alloca / direct bind
    HirStmtKind::If(s)          => stmt::if_stmt::lower(cg, s)
    HirStmtKind::While(s)       => loops::while_loop(cg, s)
    HirStmtKind::DoWhile(s)     => loops::do_while_loop(cg, s)
    HirStmtKind::ForLoop(s)     => loops::for_loop(cg, s)
    HirStmtKind::ForOf(s)       => loops::for_of(cg, s)
    │   └── match s.iterable.ty {
    │         HirType::Range(elem) => loops::range::for_of_range(
    │           cg, s.pattern, s.iterable, elem, s.body,
    │           s.unroll_directive,        ◀── READ (PLUS de calcul effective_hint !)
    │           s.has_outer_continue       ◀── READ
    │         )
    │         _ => Err(Unsupported(FOR_OVER_NON_RANGE))
    │           — note : sema doit rejeter ce cas via range_check
    │   }
    HirStmtKind::ForIn(s)       => loops::for_in(cg, s)
    HirStmtKind::Switch(s)      => stmt::switch_stmt::lower(cg, s)
    HirStmtKind::Return(e)      => stmt::return_stmt::lower(cg, e)
    HirStmtKind::Break          => stmt::break_continue::lower_break(cg)
    HirStmtKind::Continue       => stmt::break_continue::lower_continue(cg)
    HirStmtKind::Throw(t)       => exceptions::lower_throw(cg, t)
    │   └── lit t.thrown_class                                  ◀── READ (PLUS de static_class_id récursif !)
    HirStmtKind::TryCatch(s)    => exceptions::lower_try_catch(cg, s)
    │   └── pour chaque catch :
    │       lit hir.subclass_closure[catch.exception_type]      ◀── READ (PLUS de catch_id_set !)
    HirStmtKind::TryResources(_)=> Err(Unsupported(TRY_RESOURCES))
    │                              — note : déjà rejeté par sema
    HirStmtKind::Synchronized(s)=> runtime::synchronized::lower(cg, s)
    HirStmtKind::Defer(s)       => stmt::misc::lower_defer(cg, s)
    HirStmtKind::SuperCall(s)   => expr::super_call::lower(cg, s)
    HirStmtKind::ArrayFill(s)   => loops::idiom::lower_array_fill(cg, s)
    │   └── lit s.fill_byte                                     ◀── READ (PLUS de byte_replicable_value !)
    │       lit s.lower_mode                                    ◀── READ
    │       match s.lower_mode {
    │         MemsetInline   → emit memset(dst, byte, n, align)
    │         MemsetRuntime  → emit call @memset(...)
    │         LoopFallback   → emit while loop body
    │         Skip           → noop (size 0)
    │       }
    HirStmtKind::ArrayCopy(s)   => loops::idiom::lower_array_copy(cg, s)
    │   └── lit s.lower_mode                                    ◀── READ
    │       match s.lower_mode {
    │         MemcpyInline { bytes } → emit_memcpy_inline(...)
    │         MemcpyRuntime          → emit call @memcpy(...)
    │         LoopFallback           → emit while loop body
    │         Skip                   → noop
    │       }
    HirStmtKind::NestedItem(_)  => Ok(())  // nested decls handled at program level
}

expr::dispatcher::lower(cg, expr) → BasicValueEnum                [expr/dispatcher.rs]
└── match &expr.kind {
    HirExprKind::IntLiteral(v)         => leaves::lower_int(cg, *v, &expr.ty)
    HirExprKind::FloatLiteral(v)       => leaves::lower_float(cg, *v, &expr.ty)
    HirExprKind::BoolLiteral(b)        => emit const_bool
    HirExprKind::CharLiteral(c)        => emit const_i32
    HirExprKind::StringLiteral(id)     => leaves::string_literal::lower(cg, id.0)
    HirExprKind::NullLiteral           => emit null
    HirExprKind::Local(id)             => leaves::locals::load_local(cg, id, &expr.ty)
    HirExprKind::Param(id)             => leaves::locals::load_param(cg, id, &expr.ty)
    HirExprKind::Global(id)            => Err(Unsupported(top_level_global))
    │                                     — note : doit migrer en CHECK sema E0707
    HirExprKind::ArithBinary(b)        => ops::arith(cg, b, &expr.ty)
    │   └── lit b.unified_ty                                    ◀── READ (PLUS de promote_pair !)
    HirExprKind::CmpBinary(b)          => ops::cmp(cg, b)
    │   └── lit b.unified_ty                                    ◀── READ
    HirExprKind::BitBinary(b)          => ops::bit(cg, b)
    HirExprKind::LogicBinary(b)        => logic::logic(cg, b)
    HirExprKind::Unary(u)              => ops::unary(cg, u, &expr.ty)
    HirExprKind::Call(c)               => calls::lower_call(cg, c, &expr.ty, expr.id)
    │   └── lit c.tail_call_eligible                            ◀── READ
    │       lit c.hash_canonical_ty (si Builtin(HASH))          ◀── READ
    │       lit hir.may_throw[callee_id]                        ◀── READ
    HirExprKind::Assign(a)             => assignment::assign(cg, a, &expr.ty)
    HirExprKind::Compound(c)           => assignment::compound(cg, c, &expr.ty)
    HirExprKind::IncDec(d)             => assignment::inc_dec(cg, d, &expr.ty)
    HirExprKind::AddrOf(inner)         => assignment::addr_of(cg, inner)
    HirExprKind::Deref(inner)          => assignment::deref(cg, inner, &expr.ty)
    HirExprKind::Ternary(c)            => control::lower_diamond(cg, c, &expr.ty)
    HirExprKind::If(c)                 => control::lower_diamond(cg, c, &expr.ty)
    HirExprKind::Block(b)              => control::block_expr(cg, b)
    HirExprKind::Cast(c)               => casts::lower(cg, c)
    HirExprKind::TupleInit(elems)      => aggregates::tuple_init(cg, elems, &expr.ty)
    HirExprKind::TupleAccess{base,idx} => aggregates::tuple_access(cg, base, *idx)
    HirExprKind::ArrayInit(elems)      => aggregates::array_init(cg, elems, &expr.ty)
    HirExprKind::ArrayRepeat{val, count, uninit_ok, strategy} =>
        aggregates::array_repeat(cg, val, count, *uninit_ok, *strategy)
    │   └── lit strategy (HirAllocStrategy)                     ◀── READ
    │       match strategy {
    │         StackAlloca           → emit entry-block alloca + memset
    │         LibcCalloc            → emit call @calloc + maybe memset overwrite
    │         HugeCalloc            → emit call @__axle_runtime_huge_calloc
    │         LibcMalloc            → emit call @malloc + memset
    │         HugeAlloc             → emit call @__axle_runtime_huge_alloc + memset
    │         ArenaBump             → emit arena_inline / call @axle_arena_allocate
    │       }
    HirExprKind::This                  => aggregates::this_expr(cg, &expr.ty)
    HirExprKind::ScopedPath{..}        => aggregates::scoped_path(cg, ...)
    HirExprKind::Field(f)              => mem::field(cg, f, &expr.ty)
    │   └── lit f.load_attrs                                    ◀── READ (PLUS de pointer_is_nonnull !)
    │       attache !nonnull / !noundef / !dereferenceable depuis le stamp
    HirExprKind::SafeField(f)          => mem::safe_field(cg, f, &expr.ty)
    HirExprKind::Index(i)              => mem::index(cg, i, &expr.ty)
    │   └── lit i.idx_signedness                                ◀── READ (PLUS de match idx.kind !)
    │       match i.idx_signedness {
    │         KnownNonNeg → emit zext i32→i64
    │         Signed      → emit sext i32→i64
    │       }
    │       lit receiver-local-static_buf_count (via HirLocal)  ◀── READ
    HirExprKind::StructInit(s)         => mem::struct_init(cg, s)
    HirExprKind::HeapAlloc(a)          => allocation::heap_alloc(cg, a)
    │   └── lit a.strategy                                      ◀── READ
    HirExprKind::StackAlloc(a)         => allocation::stack_alloc(cg, a)
    HirExprKind::ArenaAlloc(a)         => allocation::arena_alloc(cg, a)
    HirExprKind::SharedAlloc(a)        => allocation::shared_alloc(cg, a)
    HirExprKind::MallocArray(m)        => mem::malloc_array(cg, m)
    │   └── lit m.runtime_check                                 ◀── READ (PLUS de count_is_provably_positive !)
    │       match m.runtime_check {
    │         None            → emit @build_array_malloc direct
    │         RequireNonZero  → emit if (count <= 0) panic; else malloc
    │       }
    HirExprKind::RefcountInc(class_id, inner) => refcount::refcount_inc(cg, *class_id, inner)
    │   └── PLUS de peel_class — class_id direct depuis la variante
    HirExprKind::RefcountDec(class_id, inner) => refcount::refcount_dec(cg, *class_id, inner)
    HirExprKind::RangeBinary(r)        =>
        range_value::range_binary(cg, r, expr.ty.peel_range())
    HirExprKind::StringConcat{parts}   => strings::string_concat(cg, parts)
    HirExprKind::Spawn(inner)          => concurrency::spawn_expr(cg, inner)
    │   └── PLUS de rejets — sema a déjà validé via E0710-E0713
    HirExprKind::AsyncBlock(_)         => Err(Unsupported)
    │                                     — note : sema rejette déjà
    HirExprKind::Await(a)              => concurrency::await_expr(cg, a, &expr.ty)
    HirExprKind::TypeCheck(t)          => rtti::type_check(cg, t)
    HirExprKind::Match(m)              => match_expr::match_expr(cg, m, &expr.ty)
    HirExprKind::Lambda(_)             => Err(Unsupported)
    │                                     — note : sema rejette déjà
    HirExprKind::NullCoalesce(nc)      => control::null_coalesce(cg, nc, &expr.ty)
    HirExprKind::Error                 => Err(internal_err)
}
```

### D.3 Invariants à vérifier au build

À chaque étage, des **assertions runtime** (debug-only) gardent le contrat :

```
[POST sema]
   assert ∀ HirArithBinary.unified_ty != HirType::Unresolved
   assert ∀ HirCmpBinary.unified_ty   != HirType::Unresolved
   assert ∀ HirIndexExpr.idx_signedness ∈ { KnownNonNeg, Signed }
   assert ∀ HirRangeBinary.signedness  ∈ { BothNonNeg, MixedSigned }
   assert ∀ HirForOfStmt.unroll_directive != UndecidedSentinel
   assert ∀ HirAllocation.strategy        != UndecidedSentinel
   assert ∀ HirArrayRepeat.strategy       != UndecidedSentinel
   assert ∀ HirArenaAllocation.strategy   != UndecidedSentinel
   assert ∀ HirMallocArray.runtime_check  != UndecidedSentinel
   assert ∀ HirArrayFillStmt.lower_mode   != UndecidedSentinel
   assert ∀ HirArrayCopyStmt.lower_mode   != UndecidedSentinel
   assert ∀ HirThrowStmt(_).thrown_class  is Some(_)  // ou Throw of non-class explicit
   assert ∀ HirCallExpr.tail_call_eligible is bool   // déjà default false
   assert subclass_closure couvre tous les Throwable

[POST codegen, hors test]
   No HirVisit / HirVisitMut import (existant)
   No walk_*_children (existant — à renforcer)
   No fn taking &HirExpr / &HirBlock / &HirStmt returning bool/Option/u64 (NEW)
   No match &expr.kind hors dispatcher déclaré (NEW)
   No HashMap/HashSet<LocalId, …> dans EmitState (NEW — vérification structurelle)
```

---

## E. Nouveaux champs HIR à introduire

Chaque déclaration est donnée en Rust complet, dans son fichier cible, avec doc-comment, motivation, fonction sema qui l'assigne, fonction codegen qui le lit.

### E.1 `HirAllocStrategy` — stratégie d'allocation arrêtée par sema

**Fichier cible** : `axle_hir/src/program/alloc_strategy.rs` (NEW).

```rust
//! Stratégie de routage d'allocation arrêtée par sema, lue par codegen.
//!
//! Sema décide *où* l'objet est alloué (stack / arena / heap / huge-page
//! / refcount / stdlib-FFI) en combinant escape analysis, taille statique
//! et tier requis. Codegen lit la variante et émet le call/intrinsic
//! correspondant — il n'inspecte plus la taille pour choisir.

/// Mode d'allocation finalisé. Chaque variante est mutuellement exclusive
/// et code 1:1 sur une séquence d'instructions LLVM précise — pas de
/// fallback codegen-side, pas d'inférence post-hoc.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HirAllocStrategy {
    /// Entry-block `alloca [N x T]` + memset. Réservé aux arrays
    /// `T[N](v)` dont N est constant et `N * sizeof(T) <= STACK_ALLOC_BYTES_MAX`.
    /// Inéligible quand l'objet échappe (escape analysis a déjà
    /// rejeté ce cas avant que cette stratégie soit candidate).
    StackAlloca,

    /// `calloc(count, size)` libc. Implique zéro-initialisation
    /// gratuite. Réservé aux arrays dont les deux opérandes sont
    /// constants. Si `uninit_alloc::run` a prouvé que le `let arr = T[N];`
    /// suivant écrit chaque élément, sema downgrade vers `LibcMalloc`.
    LibcCalloc,

    /// `__axle_runtime_huge_calloc(count, size)` — mmap + MADV_HUGEPAGE
    /// + zéro-init. Sélectionné quand `count * size >= HUGE_PAGE_MIN_BYTES`
    /// ET les deux sont constants.
    HugeCalloc,

    /// `malloc(N)` libc. Sélectionné pour les arrays à taille dynamique
    /// ou les arrays constants au-dessus du seuil stack et en-dessous
    /// du seuil huge-page.
    LibcMalloc,

    /// `__axle_runtime_huge_alloc(size)` — variante allocation seule
    /// sans zéro-fill (init explicite à la suite).
    HugeAlloc,

    /// Bump-allocation dans l'arena de la fonction courante. Sélectionné
    /// par `transforms::escape::arena` quand l'escape ne sort pas du
    /// scope arena-ancré.
    ArenaBump,

    /// `axle_shared_alloc(size)` — header refcount 16 octets +
    /// payload. Pour `Shared<T>` à durée de vie threadée.
    SharedAlloc,

    /// Construction stdlib via FFI : `__axle_stdlib_<Class>_new(args)`
    /// retourne un i32 / i64 handle. Pas d'alloca/malloc côté Axle.
    /// Sélectionné automatiquement pour les classes stdlib enregistrées
    /// dans `HirProgram.stdlib_handle_classes`.
    StdlibFfiHandle,
}

impl Default for HirAllocStrategy {
    /// Par défaut, `LibcMalloc` — la stratégie la plus conservative
    /// (toujours correcte, pas la plus rapide). L'analyse
    /// `alloc_routing::run` override systématiquement le défaut.
    fn default() -> Self { Self::LibcMalloc }
}
```

**Sémantique de stamp** :

| Variante HIR | Champ nouveau | Renseigné par |
|---|---|---|
| `HirAllocation` (HeapAlloc, StackAlloc, SharedAlloc) | `pub strategy: HirAllocStrategy` | `analysis::alloc_routing::decide_heap_alloc` |
| `HirArenaAllocation` (ArenaAlloc) | `pub strategy: HirAllocStrategy` (toujours `ArenaBump`, le champ est là pour uniformité de lecture) | `analysis::alloc_routing::decide_arena_alloc` |
| `HirExprKind::ArrayRepeat { strategy, … }` | nouveau champ | `analysis::alloc_routing::decide_array_repeat` |
| `HirMallocArray` | `pub strategy: HirAllocStrategy` | `analysis::alloc_routing::decide_malloc_array` |

**Lieu de lecture codegen** : `aggregates/array/repeat.rs`, `aggregates/array/alloc.rs`, `alloc/heap.rs`, `mem/malloc_array.rs`. Aucun `should_use_huge_allocator`, aucun seuil dans codegen.

### E.2 `LoopUnrollDirective` — décision d'unrolling/vectorize finalisée

**Fichier cible** : `axle_hir/src/stmt/loop_unroll.rs` (NEW).

```rust
//! Directive d'unroll / vectorize résolue par sema. Combine la
//! `@vectorize(...)` source-level et les détections heuristiques en
//! une seule décision atomique que codegen attache au latch.

use axle_common::VectorizeHint;

/// Directive finale stampée sur chaque loop (for-of, for-in, for-loop,
/// while, do-while). Codegen attache le metadata LLVM correspondant
/// sans inspection complémentaire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LoopUnrollDirective {
    /// Aucune directive — l'UnrollPass LLVM décide librement.
    #[default]
    Inherit,

    /// Hint source-level explicite. Priorité absolue sur les
    /// heuristiques compilateur.
    Source(VectorizeHint),

    /// `llvm.loop.unroll.disable` — la boucle ne doit pas être
    /// dépliée (typiquement : outer loop court avec inner heavy).
    Disable,

    /// `llvm.loop.unroll.count = N` — facteur explicite.
    /// Utilisé par la détection random-access (8×).
    Boost(std::num::NonZeroU32),

    /// `llvm.loop.vectorize.enable = false` + unroll.disable — pour les
    /// patterns scatter prouvés contre-productifs en SIMD.
    Scatter,
}
```

**Lieu de stamp** : `axle_sema::hir_builder::analysis::loop_unroll::run` (NEW). Combine les 4 sous-détecteurs déplacés depuis codegen.

**Lieu de lecture codegen** : `loops/metadata.rs` (existant — module dédié à l'attache `!llvm.loop`).

### E.3 `IndexSignedness` — signedness d'index pour GEP

**Fichier cible** : `axle_hir/src/expr/index_signedness.rs` (NEW).

```rust
//! Signedness arrêtée d'un index d'array, pour décider entre `zext`
//! et `sext` lors de la promotion i32 → i64 du GEP.

/// Sema garantit que la valeur de l'index respecte la variante.
/// Codegen émet l'opcode correspondant sans inspection du HirExpr.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IndexSignedness {
    /// Index prouvé ≥ 0 (literal positif, induction de Range.lo nonneg,
    /// résultat d'une opération préservant la non-négativité). Codegen
    /// émet `zext` pour garder le bit MSB à 0 — facilite SCEV /
    /// IndVarSimplify.
    KnownNonNeg,

    /// Pas prouvé non-négatif — codegen émet `sext` pour préserver
    /// le signe sur i32 négatif (ce qui produirait un GEP UB, mais
    /// LLVM accepte l'opcode ; un check runtime peut être inséré).
    #[default]
    Signed,
}
```

**Sémantique de stamp** :

| Variante HIR | Champ nouveau | Renseigné par |
|---|---|---|
| `HirIndexExpr` | `pub idx_signedness: IndexSignedness` | `analysis::index_signedness::run` |
| `HirLocal` | `pub known_nonneg: bool` (default false) | idem (info auxiliaire, fixpoint sur fn) |

**Lieu de lecture codegen** : `mem/index.rs::compute_index_gep`. Suppression de `nonneg_locals` dans `EmitState`.

### E.4 `RangeSignedness` — signedness des bornes d'un range

**Fichier cible** : `axle_hir/src/expr/range_signedness.rs` (NEW).

```rust
//! Signedness combinée des bornes d'un `lo..hi` / `lo..=hi`. Décide
//! le predicate IntPredicate LLVM pour la comparaison de boucle.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RangeSignedness {
    /// Les deux bornes prouvées ≥ 0. Codegen émet ULT / ULE.
    BothNonNeg,

    /// Au moins une borne potentiellement négative. Codegen émet
    /// SLT / SLE.
    #[default]
    MixedSigned,
}
```

**Lieu de stamp** : `analysis::range_signedness::run` (NEW), single-pass simple.

**Lieu de lecture codegen** : `loops/range.rs::emit_range_compare`. Suppression de `literal_nonneg` et de l'argument `both_bounds_nonneg` (lu depuis le champ).

### E.5 `ArrayBulkMode` — stratégie de lowering memset/memcpy

**Fichier cible** : `axle_hir/src/stmt/array_bulk_mode.rs` (NEW).

```rust
//! Stratégie de lowering pour les statements `ArrayFill` / `ArrayCopy`
//! synthétisés par `transforms::array_idioms`.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrayBulkMode {
    /// Émission inline via `@llvm.memset.inline` / `@llvm.memcpy.inline`.
    /// Réservé aux longueurs constantes ≤ `axle_common::limits::MEMCPY_INLINE_MAX_BYTES`.
    /// Le champ `bytes` reproduit la longueur statique pour que codegen
    /// n'ait pas à reconstituer l'expression.
    Inline { bytes: u64 },

    /// Émission via l'intrinsic non-inline (LLVM décide à son tour).
    Runtime,

    /// Fallback boucle scalaire — typiquement quand sema ne peut pas
    /// prouver l'alignement / la non-overlap ou que le type élément
    /// est trop complexe pour memset/memcpy.
    LoopFallback,

    /// Longueur prouvée nulle — codegen n'émet rien.
    Skip,
}

impl Default for ArrayBulkMode {
    /// Par défaut, `Runtime` — l'intrinsic non-inline est toujours sûr
    /// quoique non optimal. `array_idioms::run` override.
    fn default() -> Self { Self::Runtime }
}
```

**Sémantique de stamp** :

| Variante HIR | Champ nouveau | Renseigné par |
|---|---|---|
| `HirArrayFillStmt` | `pub lower_mode: ArrayBulkMode` + `pub fill_byte: u8` | `transforms::array_idioms::fill::run` |
| `HirArrayCopyStmt` | `pub lower_mode: ArrayBulkMode` | `transforms::array_idioms::copy::run` |

**Lieu de lecture codegen** : `loops/idiom.rs`. Suppression de `byte_replicable_value` et de la gate `n > 0 && n <= MEMCPY_INLINE_MAX_BYTES`.

### E.6 `MallocRuntimeCheck` — garde runtime pour `malloc<T>(count)`

**Fichier cible** : `axle_hir/src/expr/payloads.rs` (étendu).

```rust
/// Mode de garde runtime pour `malloc<T>(count)`. Sema décide si une
/// vérification dynamique `count > 0` est nécessaire ; codegen lit
/// le champ.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MallocRuntimeCheck {
    /// Aucun guard runtime — sema a prouvé la non-nullité de `count`.
    None,
    /// Guard requis — émettre `if count <= 0 { panic }`.
    #[default]
    RequireNonZero,
}

#[derive(Debug, Clone)]
pub struct HirMallocArray {
    pub elem: HirType,
    pub count: Box<HirExpr>,
    /// Stratégie d'allocation arrêtée par
    /// `axle_sema::hir_builder::analysis::alloc_routing::decide_malloc_array`.
    /// Codegen route vers `malloc` / `huge_alloc` / `huge_calloc` sans
    /// re-décider.
    pub strategy: HirAllocStrategy,
    /// Garde runtime sur `count`. Renseigné par sema d'après la
    /// constance de `count`. Codegen lit ce champ et omet le guard
    /// quand sema l'a marqué `None`.
    pub runtime_check: MallocRuntimeCheck,
}
```

**Lieu de stamp** : `analysis::alloc_routing::decide_malloc_array`.

**Lieu de lecture codegen** : `mem/malloc_array.rs`. Suppression de `count_is_provably_positive`.

### E.7 Extension `InlineHint` — trois niveaux

**Fichier cible** : `axle_hir/src/program/function.rs` (modifié).

```rust
/// Inline hint LLVM stampé par sema, lu par codegen sans inspection
/// du body. Trois niveaux mutuellement exclusifs.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum InlineHint {
    /// Aucune directive — l'inliner décide librement.
    #[default]
    None,

    /// `inlinehint` — soft suggestion, relève le seuil de l'inliner.
    /// Sélectionné par sema pour les fonctions courtes (body_stmt_count
    /// ≤ INLINE_HINT_STMT_THRESHOLD).
    Hint,

    /// `alwaysinline` — strict inline. Sélectionné par sema pour les
    /// bodies single-return-leaf (getter / one-liner).
    Always,
}
```

**Lieu de stamp** : `analysis::inline_decision::run` (étendu — accepte `is_trivial_single_return` + `body_stmt_count`, déplacés depuis codegen).

**Lieu de lecture codegen** : `optimization/attrs/fn_attrs.rs` et `optimization/attrs/inline_hint.rs` — match exhaustif sur les 3 variantes, plus aucun calcul.

### E.8 `HirCallExpr.tail_call_eligible` et `HirCallExpr.hash_canonical_ty`

**Fichier cible** : `axle_hir/src/expr/payloads.rs` (modifié).

```rust
#[derive(Debug, Clone)]
pub struct HirCallExpr {
    pub target: HirCallTarget,
    pub args: Vec<HirExpr>,
    /// `true` si tous les args sont by-value-scalar — précondition
    /// LLVM pour le `tail` qualifier. Calculé par sema dans
    /// `analysis::tail_call::compute`, lu par codegen côte à côte
    /// avec `HirProgram.tail_call_sites` (les deux doivent être vrai).
    pub tail_call_eligible: bool,
    /// Pour `Builtin(BuiltinId::Hash)` uniquement : le type
    /// canonicalisé (wrappers `HeapOwned/HeapShared/Borrow/ArenaRef/Nullable`
    /// peelés) que codegen passe au shim de hash. None pour tous les
    /// autres targets.
    pub hash_canonical_ty: Option<HirType>,
}
```

**Lieu de stamp** : `analysis::tail_call::compute` (étendu) + `analysis::builtin_type_peel::run` (NEW).

**Lieu de lecture codegen** : `expr/calls.rs`. Suppression de `tail_call_safe_for_args`. `builtins/hash.rs` lit `hash_canonical_ty` au lieu de `peel_for_hash`.

### E.9 `HirThrowStmt.thrown_class` — classe finale d'un throw

**Fichier cible** : `axle_hir/src/stmt/payloads.rs` (modifié — variante `Throw`).

Le HirStmtKind actuel a probablement `Throw(HirExpr)`. À reformuler :

```rust
/// `throw expr` payload. La classe résolue est stampée par sema pour
/// que codegen n'ait plus à peel les wrappers.
#[derive(Debug, Clone)]
pub struct HirThrowStmt {
    pub value: HirExpr,
    /// `Some(class_id)` pour `throw new Foo(...)` / `throw foo` où
    /// `foo : HeapOwned<Foo>` / `Borrow<Foo>` / etc. `None` pour les
    /// throws non-class (rejetés par sema E0005, mais HIR bien formé).
    /// Renseigné par `analysis::throw_class::run`.
    pub thrown_class: Option<axle_hir::TypeId>,
}
```

**Lieu de stamp** : `analysis::throw_class::run` (NEW).

**Lieu de lecture codegen** : `exceptions/throw.rs`. Suppression de `static_class_id`.

### E.10 `HirLocal.static_buf_count` — taille statique d'un buffer

**Fichier cible** : `axle_hir/src/program/binding.rs` (modifié).

```rust
#[derive(Debug, Clone)]
pub struct HirLocal {
    pub id: LocalId,
    pub name: String,
    pub ty: HirType,
    pub span: Span,
    pub slot_class: SlotClass,
    pub owns_ffi_string: bool,
    /// `Some(N)` quand le local a été initialisé par `T[N]` /
    /// `T[N](v)` / `malloc<T>(N)` avec N constant. Codegen utilise
    /// cette info pour émettre un GEP typé `[N x T]` (au lieu du GEP
    /// flat `T`) qui préserve la size info pour SCEV / IndVarSimplify.
    /// Renseigné par `axle_sema::hir_builder::stmt::var_decl::lower`
    /// au moment où il pose le binding.
    pub static_buf_count: Option<u64>,
    /// `true` quand sema a prouvé que toute valeur que le local
    /// porte est ≥ 0 (typiquement : initialisé par un IntLiteral
    /// nonneg ou par `Range.lo` nonneg dans une induction).
    /// Renseigné par `analysis::index_signedness::run`. Codegen
    /// le lit via `HirIndexExpr.idx_signedness` pour le choix
    /// zext / sext.
    pub known_nonneg: bool,
}
```

**Lieu de stamp** : `stmt::var_decl::lower` (extension simple — il sait déjà reconnaître les inits `T[N]` / `MallocArray`).

**Lieu de lecture codegen** : `stmt/var_decl.rs` (suppression de `static_array_count`), `mem/index.rs` (suppression du lookup `heap_buf_sizes`).

### E.11 `HirArithBinary.unified_ty` et `HirCmpBinary.unified_ty`

**Fichier cible** : `axle_hir/src/expr/payloads.rs` (modifié).

```rust
#[derive(Debug, Clone)]
pub struct HirArithBinary {
    pub op: ArithOp,
    pub lhs: Box<HirExpr>,
    pub rhs: Box<HirExpr>,
    /// Type promu unifié sur lequel les deux opérandes doivent être
    /// coerced avant l'opcode. Égal au plus large de `lhs.ty` /
    /// `rhs.ty`. Codegen lit `unified_ty` au lieu de re-faire la
    /// promotion via `promote_pair`.
    pub unified_ty: HirType,
}

#[derive(Debug, Clone)]
pub struct HirCmpBinary {
    pub op: CmpOp,
    pub lhs: Box<HirExpr>,
    pub rhs: Box<HirExpr>,
    pub unified_ty: HirType,
}
```

**Lieu de stamp** : `analysis::arith_unified_ty::run` (NEW — léger). Ou plus naturellement, **directement au lowering** dans `expr/binary/` (sema connaît déjà les deux types à ce moment-là — c'est même là qu'il les promeut pour le typage du `HirExpr` parent). Préférence : stamp **au lowering**, pas en analyse post-hoc, pour éviter une passe supplémentaire.

**Lieu de lecture codegen** : `ops/arith.rs`, `ops/cmp.rs`. Suppression de `promote_pair`.

### E.12 `HirFieldExpr.load_attrs` — attributes pour le load instruction

**Fichier cible** : `axle_hir/src/expr/payloads.rs` (modifié).

```rust
/// Attributes LLVM stampés sur le `load` qui matérialise un access
/// `receiver.field`. Sema décide ; codegen attache les `!nonnull`,
/// `!noundef`, `!dereferenceable` correspondants.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct LoadAbiAttrs {
    /// `!nonnull` — vrai pour HeapOwned/HeapShared/Borrow/ArenaRef.
    pub nonnull: bool,
    /// `!noundef` — toujours vrai en Axle (init obligatoire).
    pub noundef: bool,
    /// `!dereferenceable(N)` — N bytes derrière le pointeur.
    /// 0 quand inconnu.
    pub dereferenceable_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct HirFieldExpr {
    pub receiver: Box<HirExpr>,
    pub index: u32,
    pub origin: TypeId,
    pub load_attrs: LoadAbiAttrs,
}
```

**Lieu de stamp** : `analysis::param_abi_attrs::run` étendu (renommé `analysis::load_abi_attrs::run` ou intégré).

**Lieu de lecture codegen** : `mem/field.rs`. Suppression de `pointer_is_nonnull` dans `optimization/metadata/nonnull_md.rs`.

### E.13 `HirProgram.subclass_closure` — fermeture transitive extends

**Fichier cible** : `axle_hir/src/program/mod.rs` (modifié).

```rust
pub struct HirProgram {
    // … champs existants …

    /// Fermeture transitive `class → [classes incluses dans la chaîne
    /// extends ascendante]`, restreinte aux classes Throwable.
    /// Construite une fois par `analysis::subclass_closure::run`,
    /// consommée par chaque `catch(Foo e)` côté codegen pour matcher
    /// les sous-classes via leur TypeId.
    pub subclass_closure: std::collections::HashMap<TypeId, Vec<TypeId>>,
}
```

**Lieu de stamp** : `analysis::subclass_closure::run` (NEW).

**Lieu de lecture codegen** : `exceptions/try_catch.rs`. Suppression de `catch_id_set`.

### E.14 Reformulation `HirExprKind::RefcountInc` / `RefcountDec`

**Fichier cible** : `axle_hir/src/expr/mod.rs` (variante de `HirExprKind`).

Aujourd'hui : `RefcountInc(Box<HirExpr>)` / `RefcountDec(Box<HirExpr>)`.
Cible :

```rust
pub enum HirExprKind {
    // …
    /// `refcount_inc(ptr)` — incrémente le refcount de la classe
    /// `class_id`. Sema garantit `inner.ty` peel jusqu'à `User(class_id)`
    /// et que la classe est Shared / a un header refcount.
    RefcountInc { class_id: TypeId, inner: Box<HirExpr> },
    RefcountDec { class_id: TypeId, inner: Box<HirExpr> },
    // …
}
```

**Lieu de stamp** : au lowering dans `expr/access_grp/` (sema connaît déjà le type lors de l'insertion).

**Lieu de lecture codegen** : `alloc/refcount.rs`. Suppression de `peel_class`.

### E.15 Récapitulatif tabulaire

| # | Champ | Localisation | Sema (qui stamp) | Codegen (qui lit) |
|---|---|---|---|---|
| E.1 | `HirAllocStrategy` | `axle_hir/src/program/alloc_strategy.rs` | `analysis::alloc_routing` | `aggregates/array/{alloc,repeat}`, `alloc/{heap,arena}`, `mem/malloc_array` |
| E.2 | `LoopUnrollDirective` | `axle_hir/src/stmt/loop_unroll.rs` | `analysis::loop_unroll` | `loops/metadata`, `stmt/dispatcher` |
| E.3 | `IndexSignedness` | `axle_hir/src/expr/index_signedness.rs` | `analysis::index_signedness` | `mem/index` |
| E.4 | `RangeSignedness` | `axle_hir/src/expr/range_signedness.rs` | `analysis::range_signedness` | `loops/range` |
| E.5 | `ArrayBulkMode` + `fill_byte` | `axle_hir/src/stmt/array_bulk_mode.rs` + `payloads.rs` | `transforms::array_idioms` | `loops/idiom` |
| E.6 | `MallocRuntimeCheck` | `axle_hir/src/expr/payloads.rs` | `analysis::alloc_routing` | `mem/malloc_array` |
| E.7 | `InlineHint` étendu | `axle_hir/src/program/function.rs` | `analysis::inline_decision` | `optimization/attrs/{fn_attrs,inline_hint}` |
| E.8 | `tail_call_eligible` + `hash_canonical_ty` | `axle_hir/src/expr/payloads.rs` | `analysis::tail_call` + `analysis::builtin_type_peel` | `expr/calls`, `builtins/hash` |
| E.9 | `HirThrowStmt.thrown_class` | `axle_hir/src/stmt/payloads.rs` | `analysis::throw_class` | `exceptions/throw` |
| E.10 | `HirLocal.static_buf_count` + `known_nonneg` | `axle_hir/src/program/binding.rs` | `stmt::var_decl::lower` + `analysis::index_signedness` | `stmt/var_decl`, `mem/index` |
| E.11 | `unified_ty` | `axle_hir/src/expr/payloads.rs` | lowering binary (pas une passe à part) | `ops/arith`, `ops/cmp` |
| E.12 | `LoadAbiAttrs` | `axle_hir/src/expr/payloads.rs` | `analysis::load_abi_attrs` (param_abi_attrs étendu) | `mem/field`, `optimization/metadata/nonnull_md` |
| E.13 | `HirProgram.subclass_closure` | `axle_hir/src/program/mod.rs` | `analysis::subclass_closure` | `exceptions/try_catch` |
| E.14 | `RefcountInc/Dec { class_id, inner }` | `axle_hir/src/expr/mod.rs` | lowering insertion refcount | `alloc/refcount` |
---

## F. Refactors structurels recommandés

### F.1 Splits de fichiers dépassant ou flirtant avec 450 LOC

| Fichier | Lignes | Split proposé |
|---|---|---|
| `axle_codegen/src/hir_codegen/optimization/attrs/runtime_attrs.rs` | 491 | Split en sous-dossier `runtime_attrs/` : `mod.rs` (router), `allocator.rs` (malloc/free/calloc/huge_alloc attrs), `refcount.rs` (refcount_inc/dec), `throw_handler.rs` (throw/take_exception). |
| `axle_sema/src/hir_builder/types/mod.rs` | 480 | Split : `mod.rs` (router), `resolve.rs` (name → HirType), `peel.rs` (peel_pointer / peel_array / peel_indexable / peel_range), `well_formed.rs` (validation). |
| `axle_sema/src/hir_builder/checks/flow/reachable_return.rs` | 478 | Split en sous-dossier `reachable_return/` : `mod.rs`, `terminator.rs` (classification d'un terminateur), `block_reachable.rs` (analyse bloc), `expr_reachable.rs` (analyse expr-position), `tests.rs`. |
| `axle_codegen/src/labels.rs` | 469 | Allowlist CI (data-table), mais bénéficierait d'un split en `labels/{loop, alloc, exception, control, mem, fp}.rs` pour faciliter la recherche. |
| `axle_codegen/src/hir_codegen/ctx/emit_state.rs` | 445 | Déjà mentionné Section C. Split en `emit_state/{mod, bindings, caches, scope_stacks}.rs`. Suppression simultanée des 4 champs dérivables du HIR. |
| `axle_codegen/src/hir_codegen/compiler.rs` | 407 | Split en `compiler/{mod, builder, emitters, link}.rs`. |
| `axle_hir/src/expr/mod.rs` | 442 | Si `HirExprKind` continue de grossir, split en `mod.rs` (enum + impls de base) + `inspect.rs` (méthodes d'inspection comme `peel_*`). |

### F.2 Centralisation des constantes hardcodées

Centraliser tous les seuils numériques compilateur dans `axle_common::limits` :

**Fichier cible** : `axle_common/src/limits.rs` (étendu).

```rust
//! Seuils numériques du compilateur — un seul point de vérité.
//! Tout code qui consulte un seuil l'importe d'ici.

/// Taille max (octets) d'un array `T[N](v)` qui peut vivre sur le stack
/// via entry-block alloca. Au-dessus, sema route vers heap.
pub const STACK_ALLOC_BYTES_MAX: u64 = 32 * 1024;

/// Seuil (octets) au-dessus duquel sema route vers le huge-page
/// allocator (`__axle_runtime_huge_alloc` / `_huge_calloc`).
/// Aligné sur la taille de page Linux 2 MiB.
pub const HUGE_PAGE_MIN_BYTES: u64 = 2 * 1024 * 1024;

/// Longueur max (octets) en-dessous de laquelle un memcpy / memset
/// constant est émis inline (`@llvm.memcpy.inline`) plutôt que via
/// l'intrinsic non-inline. Au-dessus, l'intrinsic non-inline laisse
/// LLVM choisir entre une boucle inline et un call libc.
pub const MEMCPY_INLINE_MAX_BYTES: u64 = 64;

/// Nombre max de stmts top-level dans un body pour stamper
/// `inlinehint`. Au-dessus, on laisse le cost model LLVM décider.
pub const INLINE_HINT_STMT_THRESHOLD: usize = 5;

/// Profondeur max de la chaîne extends parcourable par les walkers
/// RTTI. Déjà présent.
pub const MAX_INHERITANCE_DEPTH: u32 = 64;

/// Nombre max de params (déjà présent).
pub const MAX_FUNCTION_PARAMS: u32 = 256;
```

**Sites consommateurs à refactorer** :

- `axle_codegen/src/hir_codegen/aggregates/array/alloc.rs::STACK_ALLOC_BYTES_THRESHOLD` → supprimer, importer depuis `limits`.
- `axle_codegen/src/hir_codegen/optimization/intrinsics/memcpy_inline.rs::MEMCPY_INLINE_MAX_BYTES` → idem.
- `axle_codegen/src/hir_codegen/optimization/attrs/fn_attrs.rs::INLINE_HINT_STMT_THRESHOLD` → idem.
- `axle_common::abi::symbol::HUGE_PAGE_MIN_BYTES` → reste là (c'est sa place ABI), mais re-exporter depuis `limits` pour cohérence.

### F.3 Dédoublonnages identifiés

| # | Doublon | Action |
|---|---|---|
| F-D1 | `axle_codegen::expr::numeric::promote_pair` vs `axle_sema::assignability::promote_numeric` | Supprimer la version codegen, stamper `HirArithBinary.unified_ty` au lowering binary (E.11). |
| F-D2 | `axle_codegen::optimization::attrs::fn_attrs::is_trivial_single_return` vs `axle_codegen::optimization::inline_hint::is_trivial` | Supprimer les deux, stamper `InlineHint::{None, Hint, Always}` en sema (E.7). |
| F-D3 | `axle_codegen::optimization::metadata::nonnull_md::pointer_is_nonnull` vs `axle_codegen::optimization::attrs::param_attrs::nullness::pointer_is_nonnull` | Supprimer les deux, stamper `LoadAbiAttrs` sur les loads (E.12). |
| F-D4 | `static_array_count` appelé 2× dans la même fn (`var_decl.rs:49,68`) | Factoriser en early-binding `let count = static_array_count(init);` une seule fois. (Ce refactor disparaît avec E.10 — le champ HirLocal porte directement la valeur.) |
| F-D5 | `peel_*` répété (peel_class, peel_for_hash, static_class_id, array_element_hir, peel_pointer) à 5+ sites | Concentrer dans `axle_hir::ty::peel::*` (déjà partiel), exposer les helpers, et **stamper le résultat directement quand pertinent** (E.9, E.14). |
| F-D6 | Détection de range littérale nonneg dans `loops/range.rs::literal_nonneg` vs détection int-literal nonneg dans `mem/index.rs:111` | Unifier via `HirIndexExpr.idx_signedness` / `HirRangeBinary.signedness` (E.3, E.4). |

### F.4 Promotion en `struct` / classe portant l'état

Plusieurs zones du codegen utilisent des chaînes de fonctions libres prenant 6-8 paramètres alors qu'une struct porteuse serait plus lisible.

**F-P1 : `range::for_of_range`** (loops/range.rs, ~150 LOC).
Passe `pattern, iterable, elem_ty, body, vectorize_hint, has_outer_continue` comme arguments séparés.

Cible :

```rust
pub(in crate::hir_codegen) struct RangeLoopEmitter<'r, 'ctx, 'hir> {
    cg: &'r mut ProgramCodegen<'ctx, 'hir>,
    stmt: &'r HirForOfStmt,  // ou HirForInStmt — generic over loop kind via enum interne
    elem_ty: &'r HirType,
}

impl<'r, 'ctx, 'hir> RangeLoopEmitter<'r, 'ctx, 'hir> {
    pub fn new(cg: ..., stmt: &'r HirForOfStmt, elem_ty: &'r HirType) -> Self { ... }
    pub fn emit(self) -> Result<(), CodegenError> {
        self.unpack_pattern()?;
        self.emit_preheader()?;
        self.emit_header()?;
        self.emit_body()?;
        self.emit_latch()?;
        self.attach_loop_metadata()?;  // lit stmt.unroll_directive
        Ok(())
    }
}
```

Lecture chainée naturelle. Pas de paramètre `both_bounds_nonneg` à traîner — lu depuis `stmt.iterable.range_signedness()`.

**F-P2 : `aggregates::array::AllocCodegen`** (regrouper `try_stack_alloc_buffer`, `try_calloc_buffer`, `malloc_array_buffer`).

```rust
pub(in crate::hir_codegen) struct ArrayAllocEmitter<'r, 'ctx, 'hir> {
    cg: &'r mut ProgramCodegen<'ctx, 'hir>,
    elem_ty: BasicTypeEnum<'ctx>,
    count_v: IntValue<'ctx>,
    strategy: HirAllocStrategy,
}

impl<'r, 'ctx, 'hir> ArrayAllocEmitter<'r, 'ctx, 'hir> {
    pub fn emit(self) -> Result<PointerValue<'ctx>, CodegenError> {
        match self.strategy {
            HirAllocStrategy::StackAlloca   => self.emit_stack_alloca(),
            HirAllocStrategy::LibcCalloc    => self.emit_libc_calloc(),
            HirAllocStrategy::HugeCalloc    => self.emit_huge_calloc(),
            HirAllocStrategy::LibcMalloc    => self.emit_libc_malloc(),
            HirAllocStrategy::HugeAlloc     => self.emit_huge_alloc(),
            HirAllocStrategy::ArenaBump     => self.emit_arena_bump(),
            HirAllocStrategy::SharedAlloc   => self.emit_shared_alloc(),
            HirAllocStrategy::StdlibFfiHandle=> self.emit_stdlib_handle(),
        }
    }
    // chaque emit_* ≤ 40 LOC
}
```

Dispatcher exhaustif sur la stratégie. Aucune détection, aucun seuil consulté.

**F-P3 : `ArrayBulkEmitter`** pour `loops/idiom.rs`.

```rust
pub(in crate::hir_codegen) struct ArrayBulkEmitter<'r, 'ctx, 'hir> {
    cg: &'r mut ProgramCodegen<'ctx, 'hir>,
    mode: ArrayBulkMode,
    // + receivers / type comme nécessaire
}

impl<'r, 'ctx, 'hir> ArrayBulkEmitter<'r, 'ctx, 'hir> {
    pub fn emit_fill(self, byte: u8) -> Result<(), CodegenError> {
        match self.mode {
            ArrayBulkMode::Inline { bytes } => self.emit_memset_inline(byte, bytes),
            ArrayBulkMode::Runtime          => self.emit_memset_runtime(byte),
            ArrayBulkMode::LoopFallback     => self.emit_fill_loop(byte),
            ArrayBulkMode::Skip             => Ok(()),
        }
    }
    pub fn emit_copy(self) -> Result<(), CodegenError> { ... }
}
```

### F.5 Helpers à factoriser

| Helper proposé | Sites de duplication absorbés |
|---|---|
| `axle_hir::ty::peel::peel_to_class(ty)` → `Option<TypeId>` | `static_class_id` (codegen), `peel_class` (codegen refcount), `peel_for_hash` (codegen builtins). Devient le moteur sema, codegen ne l'appelle plus jamais. |
| `axle_hir::ty::peel::peel_indexable(ty)` → `Option<&HirType>` | `array_element_hir` (codegen) + sites sema équivalents. |
| `axle_codegen::ctx::cache_api::with_cast_cache(cg, key, op, build)` | Le pattern `if let Some(cached) = cg.cached_cast(key) { ... } else { let v = build()?; cg.record_cast(key, v); v }` est répliqué à 4+ endroits. Factoriser en helper. |
| `axle_codegen::runtime::call_builder::declare_and_call(symbol, args, label)` | Les 6-8 sites qui font `let fn_ty = ...; let f = cg.declare_runtime_fn(SYMBOL, fn_ty); let site = cg.mcg.builder.build_call(f, &args, LABEL)?;` peuvent passer par un builder commun. |
| `axle_sema::hir_builder::analysis::peel_type::peel_to_class(ty)` (= même fn que ci-dessus, mais c'est le **lieu de l'appel** côté sema) | À utiliser par toutes les analyses qui peelent (throw_class, builtin_type_peel, alloc_routing, …). |

### F.6 Champs `EmitState` à supprimer

| Champ | Pourquoi il existe aujourd'hui | Remplacement |
|---|---|---|
| `nonneg_locals: HashSet<u32>` | Tracking ad-hoc pendant `for_of_range` | Lu sur `HirIndexExpr.idx_signedness` (E.3) |
| `heap_buf_sizes: HashMap<u32, u64>` | Renseigné dans `var_decl`, lu dans `mem/index` | Lu sur `HirLocal.static_buf_count` (E.10) |
| `local_slot_classes: HashMap<u32, SlotClass>` | Mirror de `HirLocal.slot_class` pendant emit_body | Lu directement sur `HirLocal.slot_class` via `cg.hir.current_fn().locals[id]` |
| `owned_ffi_string_locals: HashSet<u32>` | Mirror de `HirLocal.owns_ffi_string` | Idem — lu directement |

Effet : `EmitState` perd 4 champs, devient plus lisible. La règle « les copies de champs HIR vivantes pendant emit_body sont interdites » devient un nouveau watchdog (cf. Section H).

### F.7 Centralisation des messages d'erreur

Vérifié : la convention `axle_codegen::error::msg::*` et `SemanticError::*` est bien respectée. Aucun `format!(...)` inline détecté dans les call-sites de diagnostic (les watchdogs `check_no_format_in_diag.sh`, `check_no_debug_format_in_diag.sh` passent).

**Action** : ajouter au catalogue les nouveaux codes E0710-E0713 (cf. G.6) — fichier `axle_sema/src/error/msg/unsupported.rs`.

### F.8 Suppression du dossier `loops/auto_hint/`

C'est le refactor à plus fort impact LOC : **~700 LOC supprimées** côté codegen, **~600 LOC ajoutées** côté sema dans `analysis/loop_unroll/`. Net : –100 LOC + sortie d'une zone interdite par le contrat « codegen sans walk ».

Détail du déplacement :

```
SUPPRIMÉ : axle_codegen/src/hir_codegen/loops/auto_hint/
   ├── mod.rs              23  LOC
   ├── nested.rs           44  LOC
   ├── random_access.rs   229  LOC
   ├── small_unroll.rs     30  LOC
   └── strided.rs         373  LOC
                          ─────
                          699  LOC

CRÉÉ   : axle_sema/src/hir_builder/analysis/loop_unroll/
   ├── mod.rs              ~80 LOC (entry: run(program))
   ├── nested.rs           ~40 LOC (logique préservée — devient analyse pure)
   ├── small_unroll.rs     ~30 LOC
   ├── random_access.rs   ~200 LOC (le HashSet machinery devient locale)
   ├── strided.rs         ~250 LOC (le classifier devient privée à l'analyse)
   ├── decide.rs           ~60 LOC (combinateur final → LoopUnrollDirective)
   └── tests.rs           ~150 LOC (tests reproduits avec le bon trigger)
                          ─────
                          ~810 LOC
```

Net : +100 LOC en sema, –700 en codegen, mais surtout : la responsabilité passe au bon étage.

### F.9 Suppression du dossier `loops/auto_hint/` — note d'invariant

Le watchdog `check_no_hir_visit_in_codegen.sh` cherche `HirVisit` / `HirVisitMut` (imports + impls). Les walkers ad-hoc style `walk_expr_children` dans `loops/auto_hint/random_access.rs` **contournent la regex** (pas de mention `HirVisit`). Avec leur suppression, la dette implicite disparaît ; et **le nouveau watchdog H.1** (Section H) ferme cette porte définitivement.

---

## G. Plan de migration ordonné

Principe : à chaque étape, **le projet reste compilable et la suite de tests passe**. On ne sort jamais d'un commit avec un état rouge. Les étapes sont conçues pour être petites, indépendantes, et testées séparément.

Chaque étape précise :
- **fichiers touchés**,
- **ce qui passe en vert**,
- **ce qu'on peut supprimer après**.

### G.0 Étape préparatoire — convention de nommage

- Décider le nom canonique des nouvelles analyses : `<thématique>_<verbe ou substantif>` (ex : `alloc_routing`, `loop_unroll`, `index_signedness`, `range_signedness`, `arith_unified_ty`, `throw_class`, `subclass_closure`, `builtin_type_peel`, `load_abi_attrs`).
- Décider la convention de modules : sous-dossier si > 1 fichier, fichier plat sinon.
- Ouvrir un suivi `.claude/roadmap/sema-codegen-recentering.md` avec les checkboxes par étape.

**Fichiers touchés** : roadmap uniquement.

### G.1 Étape 1 — Centraliser les seuils dans `axle_common::limits`

**But** : avoir un seul lieu de définition pour `STACK_ALLOC_BYTES_MAX`, `HUGE_PAGE_MIN_BYTES`, `MEMCPY_INLINE_MAX_BYTES`, `INLINE_HINT_STMT_THRESHOLD`.

**Fichiers touchés** :
- `axle_common/src/limits.rs` — ajouter les 4 constantes.
- `axle_codegen/src/hir_codegen/aggregates/array/alloc.rs` — `use axle_common::limits::STACK_ALLOC_BYTES_MAX;` + supprimer la constante locale.
- `axle_codegen/src/hir_codegen/optimization/intrinsics/memcpy_inline.rs` — idem.
- `axle_codegen/src/hir_codegen/optimization/attrs/fn_attrs.rs` — idem.

**Tests** : aucun cassé. Effectif identique.

**Suppression possible après** : les 3 constantes locales.

### G.2 Étape 2 — Introduire `HirAllocStrategy` (champs, défauts neutres)

**But** : ajouter le type + le champ sur les 4 variantes d'alloc, sans changer la décision (défaut `LibcMalloc` / `LibcCalloc` selon le contexte préservant l'émission actuelle).

**Fichiers touchés** :
- `axle_hir/src/program/alloc_strategy.rs` — NEW (déclaration de l'enum E.1).
- `axle_hir/src/program/mod.rs` — `pub mod alloc_strategy; pub use alloc_strategy::HirAllocStrategy;`.
- `axle_hir/src/expr/payloads.rs` — ajouter `pub strategy: HirAllocStrategy` à `HirAllocation`, `HirArenaAllocation`, `HirMallocArray`. Ajouter le champ à `HirExprKind::ArrayRepeat`.
- `axle_hir/src/visitor/visit.rs` + `visit_mut.rs` — pas de modif (le champ est non-récursif).
- Sites de construction HIR existants — pas de modif si le champ a un `#[derive(Default)]` cohérent avec le comportement actuel. Sinon : `HirAllocation { …, strategy: HirAllocStrategy::default() }`.

**Tests** : tous passent (le champ existe, jamais lu).

**Suppression possible après** : rien encore.

### G.3 Étape 3 — Implémenter `analysis::alloc_routing`, sans encore le brancher

**But** : écrire la passe qui décide la stratégie, sans modifier codegen ni l'attacher à la pipeline.

**Fichiers touchés** :
- `axle_sema/src/hir_builder/analysis/alloc_routing/mod.rs` — NEW (`run(program)` + visit_mut).
- `axle_sema/src/hir_builder/analysis/alloc_routing/strategy.rs` — NEW (classifier).
- `axle_sema/src/hir_builder/analysis/alloc_routing/thresholds.rs` — NEW (re-export).
- `axle_sema/src/hir_builder/analysis/mod.rs` — `pub mod alloc_routing;`.
- Tests unitaires de la nouvelle passe (sans HIR build complet, fixtures isolées).

**Tests** : tests unitaires de la passe passent. Le programme reste inchangé.

**Suppression possible après** : rien (encore).

### G.4 Étape 4 — Brancher `alloc_routing` dans la pipeline + adapter codegen

**But** : codegen lit `strategy` au lieu de calculer. Sema décide.

**Fichiers touchés** :
- `axle_sema/src/hir_builder/mod.rs` — ajouter l'appel `analysis::alloc_routing::run(&mut ctx.program);` après `loop_shape`.
- `axle_codegen/src/hir_codegen/aggregates/array/alloc.rs` — supprimer `should_use_huge_allocator`. Routage via `match strategy`.
- `axle_codegen/src/hir_codegen/aggregates/array/repeat.rs` — idem.
- `axle_codegen/src/hir_codegen/alloc/heap.rs` — lire la stratégie.
- `axle_codegen/src/hir_codegen/mem/malloc_array.rs` — lire la stratégie + le `runtime_check`.

**Tests** : tous passent (sema reproduit la décision codegen précédente). Snapshot tests d'IR peuvent diverger d'un nom de symbole si l'ordre changeait, mais le séquencement préserve.

**Suppression possible après** :
- `axle_codegen::aggregates::array::alloc::should_use_huge_allocator`
- la constante locale `STACK_ALLOC_BYTES_THRESHOLD` (déjà déplacée à G.1)
- `count_is_provably_positive` (à condition que la stratégie carry le `runtime_check`).

### G.5 Étape 5 — Introduire `LoopUnrollDirective` + `analysis::loop_unroll`

**But** : déplacer les 4 détecteurs `auto_hint/` vers sema. **C'est l'étape la plus visible.**

**Sous-étapes** :

5.1. Créer `axle_hir/src/stmt/loop_unroll.rs` (NEW enum E.2).
5.2. Ajouter `pub unroll_directive: LoopUnrollDirective` à `HirForOfStmt`, `HirForInStmt`, `HirWhileStmt`, `HirDoWhileStmt`, `HirForLoopStmt` (default `Inherit`).
5.3. Créer `axle_sema/src/hir_builder/analysis/loop_unroll/` (NEW dossier — `mod.rs`, `nested.rs`, `random_access.rs`, `small_unroll.rs`, `strided.rs`, `decide.rs`, `tests.rs`).
    - **Copier-coller le code** depuis `axle_codegen/.../auto_hint/`.
    - Adapter les imports : `use axle_hir::{HirBlock, HirExpr, HirStmt, …}`.
    - Cap : chaque sous-fichier doit rester ≤ 250 LOC. Splitter random_access en 2 si besoin.
    - Coller la combinaison finale dans `decide.rs::decide_for_of(s) -> LoopUnrollDirective`.
5.4. Brancher `analysis::loop_unroll::run` dans `hir_builder/mod.rs` après `loop_shape`.
5.5. Adapter `axle_codegen/src/hir_codegen/stmt/dispatcher.rs` : suppression du bloc `effective_hint = …`. Pass `s.unroll_directive` à `loops::for_of_range`.
5.6. Adapter `axle_codegen/src/hir_codegen/loops/range.rs` : nouveau signature qui prend `LoopUnrollDirective` au lieu de `Option<VectorizeHint>`.
5.7. Adapter `axle_codegen/src/hir_codegen/loops/metadata.rs` : `attach_loop_directive(latch, directive)`.
5.8. Vérifier que tous les tests passent (snapshot IR identique vu que les heuristiques sont préservées).
5.9. **Supprimer** le dossier `axle_codegen/src/hir_codegen/loops/auto_hint/`.

**Tests** : tests existants passent. Les tests de codegen sur les boucles peuvent voir leur snapshot inchangé si la décision est préservée bit-à-bit.

**Risque** : Étape la plus large. Mitigation : faire un commit séparé par sous-étape 5.1-5.4, puis 5.5-5.7, puis 5.9. Bisect facile en cas de régression.

**Suppression possible après** :
- Tout le dossier `axle_codegen/.../loops/auto_hint/`
- `contains_heavy_inner_loop`, `has_non_affine_indexed_read`, `small_const_zero_to_n`, `is_strided_scatter` (dans codegen)
- Le calcul `effective_hint` dans `stmt/dispatcher.rs`

### G.6 Étape 6 — Déplacer les rejets `spawn` vers `unsupported_features`

**But** : push les `Err(Unsupported(SPAWN_NATIVE_FN | SPAWN_HANDLE_CLASS_METHOD | SPAWN_HANDLE_CLASS_CTOR | SPAWN_TARGET_NOT_DIRECT))` vers sema avec spans.

**Fichiers touchés** :
- `axle_sema/src/hir_builder/checks/unsupported_features.rs` — ajouter le walker `spawn`.
- `axle_sema/src/error/msg/unsupported.rs` — ajouter les 4 nouveaux codes (E0710, E0711, E0712, E0713).
- `axle_codegen/src/hir_codegen/concurrency/spawn.rs::resolve_target` — supprimer les 4 rejets ; ajouter `debug_assert!(...)` à la place (sema garantit).

**Tests** : ajouter des tests négatifs sema (`spawn native_fn` doit produire E0710 avec span).

**Suppression possible après** : les messages codegen `SPAWN_*` (à conserver comme internal_err defensive si on ne met que `debug_assert`).

### G.7 Étape 7 — Stamper `idx_signedness` + `range_signedness`

**Sous-étapes** :

7.1. Créer `axle_hir/src/expr/index_signedness.rs` + `range_signedness.rs` (E.3, E.4).
7.2. Ajouter les champs sur `HirIndexExpr` et `HirRangeBinary` (default `Signed` / `MixedSigned`).
7.3. Ajouter `known_nonneg: bool` à `HirLocal` (default false).
7.4. Créer `axle_sema/src/hir_builder/analysis/index_signedness/` (NEW dossier — `mod.rs` + `propagate.rs` + `tests.rs`).
    - Le fixpoint `propagate_nonneg_locals` fait la propagation par fonction : init avec les for-of dont `range.lo` est nonneg + IntLiteral ≥0 + assigns dont rhs est nonneg.
7.5. Créer `axle_sema/src/hir_builder/analysis/range_signedness.rs` (NEW — léger, single-pass).
7.6. Brancher les deux dans `hir_builder/mod.rs`.
7.7. Adapter `axle_codegen/src/hir_codegen/mem/index.rs` : suppression de `idx_is_nonneg` match. Lecture directe via `i.idx_signedness`.
7.8. Adapter `axle_codegen/src/hir_codegen/loops/range.rs` : suppression de `literal_nonneg`. Lecture via `range.signedness`. Suppression de la mutation `nonneg_locals.insert/remove`.
7.9. **Supprimer** le champ `nonneg_locals` de `EmitState`.

**Tests** : tests existants passent. Snapshot tests d'IR identiques (zext vs sext choisis identiquement).

**Suppression possible après** :
- `EmitState::nonneg_locals`
- `literal_nonneg` (loops/range.rs)
- `idx_is_nonneg` match (mem/index.rs)

### G.8 Étape 8 — Stamper `HirLocal.static_buf_count` et supprimer `EmitState::heap_buf_sizes`

**Fichiers touchés** :
- `axle_hir/src/program/binding.rs` — ajouter `pub static_buf_count: Option<u64>` à `HirLocal`.
- `axle_sema/src/hir_builder/stmt/var_decl.rs` — peupler le champ lors du lowering, en utilisant la même logique que le `static_array_count` codegen.
- `axle_codegen/src/hir_codegen/stmt/var_decl.rs` — supprimer `static_array_count` ; supprimer les `cg.state.bindings.heap_buf_sizes.insert(...)`.
- `axle_codegen/src/hir_codegen/mem/index.rs` — lire `local.static_buf_count` au lieu de `cg.state.bindings.heap_buf_sizes.get(...)`.
- `axle_codegen/src/hir_codegen/ctx/emit_state.rs` — supprimer le champ.

**Suppression possible après** :
- `EmitState::heap_buf_sizes`
- `static_array_count` (var_decl.rs)

### G.9 Étape 9 — Stamp `fill_byte` + `lower_mode` pour array_fill / array_copy

**Fichiers touchés** :
- `axle_hir/src/stmt/array_bulk_mode.rs` — NEW (E.5).
- `axle_hir/src/stmt/payloads.rs` — ajouter `fill_byte: u8` à `HirArrayFillStmt` ; `lower_mode: ArrayBulkMode` à `HirArrayFillStmt` + `HirArrayCopyStmt`.
- `axle_sema/src/hir_builder/transforms/array_idioms.rs` — au moment de la synthèse, stamper le byte (calculé via `axle_hir::array_fill::extract_fill_byte` qui existe déjà côté HIR) et le mode (`Inline { bytes }` / `Runtime` / `LoopFallback` / `Skip` selon la longueur statique vs `MEMCPY_INLINE_MAX_BYTES`).
- Split éventuel de `array_idioms.rs` en sous-dossier `array_idioms/{mod, fill, copy, tests}.rs` (Section F.1).
- `axle_codegen/src/hir_codegen/loops/idiom.rs` — suppression de `byte_replicable_value` et de la gate `MEMCPY_INLINE_MAX_BYTES`. Lecture `s.fill_byte` + `s.lower_mode`. Dispatcher exhaustif sur les 4 variantes.

**Suppression possible après** :
- `byte_replicable_value` (loops/idiom.rs)
- Gate inline `MEMCPY_INLINE_MAX_BYTES` (loops/idiom.rs)

### G.10 Étape 10 — Étendre `InlineHint` à 3 niveaux

**Fichiers touchés** :
- `axle_hir/src/program/function.rs` — ajouter variante `Hint` (entre None et Always).
- `axle_sema/src/hir_builder/analysis/inline_decision.rs` — étendre pour distinguer `Always` (single return leaf) vs `Hint` (≤ 5 stmts) vs `None`.
- `axle_codegen/src/hir_codegen/optimization/attrs/fn_attrs.rs` — supprimer `is_trivial_single_return` + `body_stmt_count`. Match exhaustif sur la variante.
- `axle_codegen/src/hir_codegen/optimization/attrs/inline_hint.rs` — supprimer `is_trivial`. Match exhaustif.

**Suppression possible après** :
- `is_trivial_single_return` + `body_stmt_count` (fn_attrs.rs)
- `is_trivial` (inline_hint.rs)
- Constante `INLINE_HINT_STMT_THRESHOLD` (déjà déplacée à G.1)
- Le doublon S2-2.

### G.11 Étape 11 — Stamp `unified_ty` sur les binary ops + `tail_call_eligible`

**Fichiers touchés** :
- `axle_hir/src/expr/payloads.rs` — ajouter `unified_ty: HirType` à `HirArithBinary`, `HirCmpBinary`. Ajouter `tail_call_eligible: bool` + `hash_canonical_ty: Option<HirType>` à `HirCallExpr`.
- `axle_sema/src/hir_builder/expr/binary/` — au moment du lowering, stamper `unified_ty` directement (sema connaît déjà les deux types ; utilise `assignability::promote_numeric` qui est sa source de vérité).
- `axle_sema/src/hir_builder/analysis/tail_call.rs` — étendre pour stamper `tail_call_eligible` sur chaque `HirCallExpr` qui satisfait by-value-scalar args ET est en position tail.
- `axle_sema/src/hir_builder/analysis/builtin_type_peel.rs` — NEW (stamp `hash_canonical_ty` pour Builtin(HASH)).
- `axle_codegen/src/hir_codegen/expr/numeric.rs` — **supprimer** `promote_pair`.
- `axle_codegen/src/hir_codegen/ops/arith.rs`, `ops/cmp.rs` — lire `b.unified_ty`.
- `axle_codegen/src/hir_codegen/expr/calls.rs` — supprimer `tail_call_safe_for_args`. Lire `c.tail_call_eligible`.
- `axle_codegen/src/hir_codegen/builtins/hash.rs` — supprimer `peel_for_hash`. Lire `c.hash_canonical_ty`.

**Suppression possible après** : F-D1 (doublon `promote_pair`), `tail_call_safe_for_args`, `peel_for_hash`.

### G.12 Étape 12 — Reformuler `RefcountInc/Dec` + stamp `thrown_class` + `subclass_closure`

**Fichiers touchés** :
- `axle_hir/src/expr/mod.rs` — reformuler les variantes `RefcountInc/Dec` en `{ class_id, inner }` (E.14).
- `axle_sema/src/hir_builder/transforms/drop_insertion.rs` — adapter la synthèse des nodes refcount pour porter `class_id`.
- `axle_hir/src/stmt/payloads.rs` — modifier la variante `Throw` en `HirThrowStmt { value, thrown_class }`.
- `axle_sema/src/hir_builder/analysis/throw_class.rs` — NEW (stamp `thrown_class`).
- `axle_sema/src/hir_builder/analysis/subclass_closure.rs` — NEW (rempli `HirProgram.subclass_closure`).
- `axle_codegen/src/hir_codegen/alloc/refcount.rs` — supprimer `peel_class`. Lire la variante directement.
- `axle_codegen/src/hir_codegen/exceptions/throw.rs` — supprimer `static_class_id`. Lire `thrown_class`.
- `axle_codegen/src/hir_codegen/exceptions/mod.rs` + `try_catch.rs` — supprimer `catch_id_set`. Lire `hir.subclass_closure`.

**Suppression possible après** : `peel_class`, `static_class_id`, `catch_id_set`.

### G.13 Étape 13 — Stamp `LoadAbiAttrs` sur HirFieldExpr

**Fichiers touchés** :
- `axle_hir/src/expr/payloads.rs` — `LoadAbiAttrs` (E.12) + `load_attrs: LoadAbiAttrs` sur `HirFieldExpr`.
- `axle_sema/src/hir_builder/analysis/load_abi_attrs.rs` — NEW (peuple `load_attrs` selon la HirType du field).
- `axle_codegen/src/hir_codegen/optimization/metadata/nonnull_md.rs` — supprimer `pointer_is_nonnull`. Lire `f.load_attrs.nonnull`.
- `axle_codegen/src/hir_codegen/mem/field.rs` — attacher les `!nonnull` / `!noundef` depuis le stamp.

**Suppression possible après** : `pointer_is_nonnull` (les 2 doublons).

### G.14 Étape 14 — Suppression `EmitState::local_slot_classes` + `owned_ffi_string_locals`

**Fichiers touchés** :
- `axle_codegen/src/hir_codegen/ctx/emit_state.rs` — supprimer les 2 champs.
- `axle_codegen/src/hir_codegen/functions/emit_body.rs` — supprimer le mirror peuplé à l'entrée du body.
- Sites consommateurs (`var_decl.rs`) — lire directement `cg.hir.functions[cg.current_fn].locals[id].slot_class` / `.owns_ffi_string`.

**Tests** : tous passent.

### G.15 Étape 15 — Splits de fichiers > 450 LOC

Faire les splits identifiés en F.1, un par commit :
- `optimization/attrs/runtime_attrs.rs` → sous-dossier (4 sous-fichiers).
- `hir_builder/types/mod.rs` → sous-dossier.
- `hir_builder/checks/flow/reachable_return.rs` → sous-dossier.
- `ctx/emit_state.rs` → sous-dossier (déjà préparé par G.7, G.8, G.14).

Chaque split = un commit indépendant, ré-exécution complète des tests.

### G.16 Étape 16 — Activer les nouveaux watchdogs CI

Voir Section H. Activer **après** que les 15 étapes précédentes sont vertes.

### G.17 Récapitulatif d'ordre

```
G.1 — Constantes centralisées            (1 commit, low risk)
G.2 — HirAllocStrategy déclaration       (1 commit, neutre)
G.3 — alloc_routing implémentation       (1 commit, neutre, tests isolés)
G.4 — alloc_routing branché + codegen    (1-2 commits, snapshot vérification)
G.5 — LoopUnrollDirective + analysis     (3 commits, plus large)
G.6 — Rejets spawn → sema                (1 commit, ajoute des E07xx)
G.7 — idx_signedness + range_signedness  (2 commits)
G.8 — HirLocal.static_buf_count          (1 commit)
G.9 — array_bulk_mode + fill_byte        (1 commit)
G.10 — InlineHint::Hint                  (1 commit)
G.11 — unified_ty + tail_call_eligible   (2 commits)
G.12 — Refcount + Throw + subclass       (2 commits)
G.13 — LoadAbiAttrs                      (1 commit)
G.14 — Supprimer mirrors EmitState       (1 commit)
G.15 — Splits de fichiers                (4 commits)
G.16 — Activer watchdogs CI              (1 commit, fail-fast)
```

Total : ~24 commits étalés sur autant de revues, chacun indépendamment testable.

---

## H. Garde-fous CI à ajouter

Les watchdogs déjà en place fonctionnent. Cette section décrit **les ajouts** pour empêcher la régression des nouveaux invariants.

### H.1 `tools/check_no_hir_walker_in_codegen.sh` — extension du watchdog HirVisit

**Cible** : interdire toute **fonction qui prend `&HirExpr` / `&HirBlock` / `&HirStmt` et retourne `bool` / `Option<…>` / `u64` / `u32`** dans `axle_codegen/src` hors test, tools déclarés, et helpers passthrough.

```bash
#!/usr/bin/env bash
# Reject HIR-walkers in axle_codegen production code.
#
# Beyond the HirVisit/HirVisitMut import check, this script catches
# the ad-hoc walkers (`walk_*_children`, `fn collect_*`, `fn analyse_*`,
# `fn classify_*`) that contour the existing watchdog by hand-rolling
# the walk machinery.
#
# Pattern matched : `fn name(... &HirExpr ... ) -> {bool|Option|u64|u32|usize}`
#                   `fn name(... &HirBlock ... ) -> {bool|Option|u64|u32|usize}`
#                   `fn name(... &HirStmt ... ) -> {bool|Option|u64|u32|usize}`
#                   any `fn walk_*_children`, `fn collect_*_into`, …
#
# Tolerated locations :
#   * `#[cfg(test)]` modules
#   * top-level `tests/` directories
#   * `expr/dispatcher.rs`, `stmt/dispatcher.rs` (canonical dispatchers)

set -uo pipefail

ROOT="${1:-$(pwd)}"
TARGET_DIR="${ROOT}/crates/axle_codegen/src"

PATTERN_FN_BOOL='fn [a-zA-Z_][a-zA-Z0-9_]*\([^)]*&Hir(Expr|Block|Stmt)[^)]*\) *->'
PATTERN_WALKER='fn (walk_|collect_|classify_|analyse_)[a-zA-Z_]*'

# … grep + skip dispatcher whitelist + report
```

### H.2 `tools/check_no_kind_match_outside_dispatcher.sh`

**Cible** : interdire `match &expr.kind` et `matches!(&...kind, …)` hors des fichiers déclarés comme dispatchers.

```bash
#!/usr/bin/env bash
# Match on HirExprKind / HirStmtKind / HirCallTarget belongs in
# a declared dispatcher only. Anywhere else, that's codegen taking
# a decision based on HIR shape — which is a sema responsibility.
#
# Whitelist :
#   crates/axle_codegen/src/hir_codegen/expr/dispatcher.rs
#   crates/axle_codegen/src/hir_codegen/stmt/dispatcher.rs
#   crates/axle_codegen/src/hir_codegen/aggregates/mod.rs    # aggregates dispatcher
#   crates/axle_codegen/src/hir_codegen/assignment/mod.rs    # lvalue dispatcher
#   crates/axle_codegen/src/hir_codegen/exceptions/dispatch.rs

PATTERN='match &[a-z][a-zA-Z0-9_]*\.kind\b|matches!\(&[a-z][a-zA-Z0-9_]*\.kind\b'
# grep with skip on whitelisted files
```

### H.3 `tools/check_no_state_mirror_in_emit_state.sh`

**Cible** : interdire dans `axle_codegen::ctx::emit_state` tout champ `HashMap<u32, …>` ou `HashSet<u32>` dont la valeur est aussi présente sur `HirLocal` / `HirParameter` / `HirFunction`.

C'est plus délicat à scripter purement (analyse statique nécessaire). Approche pragmatique :

```bash
# Forbid fields named after a HirLocal / HirParameter / HirFunction
# field that's already stamped.
#
# Maintained ban-list (manual sync) :
#   nonneg_locals        → HirIndexExpr.idx_signedness / HirLocal.known_nonneg
#   heap_buf_sizes       → HirLocal.static_buf_count
#   local_slot_classes   → HirLocal.slot_class
#   owned_ffi_string_locals → HirLocal.owns_ffi_string
#
# Failing match in EmitState::* signals a regression.
```

### H.4 `tools/check_no_inline_threshold.sh`

**Cible** : interdire les constantes magiques de seuils compilateur hors de `axle_common::limits`.

```bash
# Reject local `const FOO_THRESHOLD: ... = ...;`, `const MAX_BYTES: ... = ...;`
# patterns in crates/axle_codegen and crates/axle_sema, except in :
#   crates/axle_common/src/limits.rs (canonical home)
```

### H.5 Watchdog comportemental — assert post-sema des champs stampés

Ajouter à `HirProgram::assert_well_formed()` (déjà appelé en debug_assertions) une vérification que **tous** les champs stampés sont renseignés à des valeurs non-default-sentinel après sema. Ex :

```rust
#[cfg(debug_assertions)]
pub fn assert_all_strategies_stamped(&self) {
    for f in &self.functions {
        visit_exprs(&f.body, |e| {
            match &e.kind {
                HirExprKind::HeapAlloc(a) => {
                    assert!(a.strategy != HirAllocStrategy::default(),
                        "heap alloc strategy not stamped at {:?}", e.span);
                }
                HirExprKind::MallocArray(m) => {
                    assert!(m.runtime_check.is_decided(),
                        "malloc runtime_check not decided at {:?}", e.span);
                }
                HirExprKind::Index(i) => {
                    assert!(i.idx_signedness.is_decided(),
                        "index_signedness not decided at {:?}", e.span);
                }
                HirExprKind::ArithBinary(b) => {
                    assert!(!matches!(b.unified_ty, HirType::Unresolved),
                        "arith unified_ty not set at {:?}", e.span);
                }
                _ => {}
            }
        });
        visit_stmts(&f.body, |s| {
            match &s.kind {
                HirStmtKind::ArrayFill(f) => {
                    assert!(f.lower_mode.is_decided(),
                        "ArrayFill lower_mode not stamped at {:?}", s.span);
                }
                HirStmtKind::ArrayCopy(c) => {
                    assert!(c.lower_mode.is_decided(),
                        "ArrayCopy lower_mode not stamped at {:?}", s.span);
                }
                HirStmtKind::ForOf(f) => {
                    // unroll_directive a un default sain (Inherit), pas besoin
                }
                HirStmtKind::Throw(t) => {
                    // thrown_class peut être None pour throw of non-class
                }
                _ => {}
            }
        });
    }
}
```

### H.6 Synthèse des watchdogs

| Script | Cible | Existant ? |
|---|---|---|
| `check_no_hir_visit_in_codegen.sh` | imports/impls HirVisit | ✓ existant |
| `check_no_hir_walker_in_codegen.sh` | fonctions ad-hoc qui walk HIR | **NEW H.1** |
| `check_no_kind_match_outside_dispatcher.sh` | `match &expr.kind` | **NEW H.2** |
| `check_no_state_mirror_in_emit_state.sh` | mirror de champs HIR dans EmitState | **NEW H.3** |
| `check_no_inline_threshold.sh` | seuils numériques locaux | **NEW H.4** |
| `check_layers.sh` | L1-L4 architectural | ✓ existant |
| `check_file_lengths.sh` | 450 LOC max | ✓ existant |
| `check_no_inline_abi_symbol.sh` | symboles ABI inline | ✓ existant |
| `check_no_inline_ll_label.sh` | labels LLVM inline | ✓ existant |
| `check_no_debug_format_in_diag.sh` | `{:?}` dans diag | ✓ existant |
| `check_no_format_in_diag.sh` | multi-line format dans diag | ✓ existant |
| `check_no_dummy_span.sh` | `Span::dummy()` hors test | ✓ existant |
| `check_no_handwritten_hir_function_literal.sh` | reset des analyses-stampées dans default | ✓ existant |
| `check_no_unwrap.sh` | unwrap en prod | ✓ existant |
| `check_no_typeid_zero.sh` | sentinel TypeId(0) | ✓ existant |
| `check_static_fn_dispatch.sh` | dummy `self` static-call | ✓ existant |
| `check_unsupported_in_codegen.sh` | `Unsupported` non-sema-claimed | ✓ existant |

---

## Annexe — métriques avant/après

| Mesure | Avant | Après |
|---|---|---|
| `axle_codegen` LOC (analyse) | ~750 | **0** |
| `axle_codegen` LOC (émission) | ~23 400 | ~23 600 |
| `axle_sema` LOC (analyses stampées) | ~400 | ~1100 |
| `axle_sema` LOC total | 33 449 | ~34 200 |
| `axle_hir` champs stampés post-sema | 12 | 24 |
| Fichiers `> 450 LOC` (production) | 3 | 0 |
| Watchdogs CI | 12 | 16 |
| Doublons sema↔codegen documentés | 3 | 0 |
| `match &expr.kind` hors dispatcher | 15 | 0 |
| Champs `EmitState` dérivables du HIR | 4 | 0 |
| Walkers HIR dans codegen | 6+ | 0 |
| Heuristiques compilateur dans codegen | 8 fonctions, ~700 LOC | 0 |

---

## Fin du rapport

Ce rapport est **actionnable étape par étape** via la Section G. Chaque commit est isolé et préserve la suite de tests. À aucun moment le compilateur n'est laissé dans un état où sema et codegen divergent : les analyses sema sont introduites **avant** que codegen lise leur résultat ; les anciennes décisions codegen sont **supprimées** uniquement après que sema reproduit bit-à-bit la décision.

Les **gains principaux** :

1. Le contrat « codegen = transcripteur HIR → LLVM » devient enfin vrai. Chaque pass codegen peut être lu sans avoir à comprendre la sémantique de la décision — uniquement comment elle s'émet en IR.
2. Les optimisations futures se font **dans sema**, sur le HIR. Le coût d'ajout d'une nouvelle analyse n'inclut plus de modifications codegen — c'est un champ HIR + une fonction de stamp + un `match` exhaustif côté codegen.
3. Les bugs de désynchronisation entre sema et codegen (les 3 doublons documentés, plus tous ceux non-documentés) deviennent **inexprimables** : il n'y a plus deux endroits qui décident la même chose.
4. La détection de violations futures est automatisée par les 4 nouveaux watchdogs CI.
5. L'arena, l'ownership (mut/own/Shared), et toutes les analyses memory-safety restent intactes — aucune modification de leur logique, juste un déplacement de leur consommation côté codegen depuis « walk-and-decide » vers « read-and-emit ».
