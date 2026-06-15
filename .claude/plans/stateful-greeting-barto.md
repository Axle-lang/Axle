# Plan — Clôture de l'audit sema↔codegen : recentrage du tier d'allocation

## Context

L'audit `.claude/audit/sprint-01/audit-axle-sema-codegen.md` (2026-05-25) décrivait un
recentrage « sema décide, codegen transcrit » en 16 étapes (G.1–G.16). La recherche
montre qu'il est **implémenté à ~90 %** : tous les champs HIR (`HirAllocStrategy`,
`LoopUnrollDirective`, `IndexSignedness`/`RangeSignedness`, `InlineHint` 3 niveaux,
`thrown_class`, `static_buf_count`, `unified_ty`, `LoadAbiAttrs`, `subclass_closure`,
`RefcountInc/Dec { class_id }`…), les analyses sema (`hir_analyses/`), les 7 watchdogs
CI et la quasi-totalité des suppressions codegen sont en place. Les « absences » de la
checklist sont des choix de design déjà livrés autrement (détaillés en §État des lieux).

**Il reste une seule vraie violation du contrat (S3-1 / B.2 de l'audit) :** le chemin
d'allocation de buffers de tableaux **re-dérive en codegen** le tier d'allocation que
sema a déjà arrêté et estampé sur `HirAllocStrategy`. C'est exactement le canal de drift
que CONV-001 interdit (deux endroits décident la même chose, au même seuil).

But : faire de codegen un transcripteur strict sur ce chemin, en honorant les 5 variantes
distinctes de `HirAllocStrategy`, et regrouper l'émission dans un `ArrayAllocEmitter`
(refactor F-P2 de l'audit). Comportement IR strictement préservé.

## État des lieux (vérifié)

**Déjà fait — ne rien toucher :**
- `hash_canonical_ty` / `tail_call_eligible` : superseded par `HirType::peel_hash_key()`
  (méthode de *type*, pas un walk de HIR → conforme) + le set `HirProgram.tail_call_sites`.
- analyse `throw_class` : estampée au lowering (`hir_builder/stmt/exceptions.rs:39`).
- analyse `range_signedness` : estampée dans la passe combinée
  `hir_analyses/index_signedness/stamp.rs`.
- `HirArrayFillStmt.lower_mode` : inutile — le fill émet toujours un `build_memset`
  runtime, aucun choix à faire (`loops/idiom.rs`).
- Splits de fichiers (G.15) : `check_file_lengths.sh` **passe** ; tous les fichiers de
  production sont ≤ 450 (577/505 gonflés par modules de tests inline).
- `alloc/heap.rs` (`new T()`) : route sur la *variante* (`AllocKind`), pas sur une taille
  → pas de re-dérivation, **pas** une violation.

**Le vrai reste (à corriger) :**
Sema (`crates/axle_sema/src/hir_analyses/alloc_routing/strategy.rs`) calcule déjà la
décision complète (`StackAlloca` / `LibcCalloc` / `HugeCalloc` / `LibcMalloc` /
`HugeAlloc`). Codegen l'ignore partiellement :
1. `aggregates/array/alloc.rs::should_use_huge_allocator` **duplique** `use_huge_allocator`
   de sema (même seuil `HUGE_PAGE_MIN_BYTES`).
2. `aggregates/array/repeat.rs` fusionne `LibcCalloc|HugeCalloc` et `LibcMalloc|HugeAlloc`
   et laisse `try_calloc_buffer` / `malloc_array_buffer` **re-décider** huge-vs-libc.
3. `try_stack_alloc_buffer` **re-valide** `total ≤ STACK_ALLOC_BYTES_MAX` (renvoie `None`
   → `internal_err` si le recheck échoue).
4. `mem/malloc_array.rs` **ignore `strategy`** : la variante `HugeAlloc` estampée sur
   `malloc<T>(n)` est morte (toujours `build_array_malloc` libc).

## Décisions de périmètre (validées avec l'utilisateur)

- **Fix CONV-001 + refactor `ArrayAllocEmitter` (F-P2).**
- **Rendre `HirMallocArray.strategy` honnête** : sema ne stampe plus `HugeAlloc` sur
  `malloc<T>(n)` (toujours `LibcMalloc`), conforme à ce que codegen émet réellement.
  (Pas d'implémentation huge-alloc + header `[cap|len]` sur ce chemin.)

`byte_replicable_fill_byte` **reste en codegen** : il matérialise le `i8` LLVM pour
`build_memset` (nécessité d'émission, opère sur la valeur lowered, pas sur le HIR). Seule
la *décision de tier* est dédupliquée. Le commentaire de lockstep avec sema est conservé.

## Plan d'exécution

### Commit 1 — Sema : rendre `decide_malloc_array` honnête
Fichier : `crates/axle_sema/src/hir_analyses/alloc_routing/strategy.rs`
- Dans `decide_malloc_array`, supprimer la branche `HugeAlloc` → renvoyer toujours
  `LibcMalloc` (le `runtime_check` est inchangé).
- Mettre à jour la cascade du doc-module (retirer le point 4 « `malloc<T>(N)` … ≥ huge »).
- Ajuster tout test de la passe qui asserterait `HugeAlloc` sur un `malloc<T>(n)`
  (`alloc_routing/tests.rs`).
- Vert : `cargo test -p axle_sema`.

### Commit 2 — Codegen : `ArrayAllocEmitter` + suppression de la re-dérivation
Fichiers : `crates/axle_codegen/src/hir_codegen/aggregates/array/{emitter.rs (NEW),
alloc.rs, repeat.rs, fill.rs, mod.rs}`, `error/msg/invariants.rs`.

- **NEW `aggregates/array/emitter.rs`** — `ArrayAllocEmitter` (modèle F-P2) :
  porte `cg`, `elem_storage_ty`, `count_v`, la valeur lowered + `fill_byte` optionnel,
  un drapeau `skip_fill` (= `uninit_ok`), et `strategy: HirAllocStrategy`. `emit()`
  dispatch **exhaustivement** sur les 8 variantes (5 émettent, 3 → `internal_err`).
  Chaque `emit_*` ≤ 40 LOC :
  - `StackAlloca` → alloca `[N x T]` + memset (le `byte_replicable_fill_byte` reste un
    `debug_assert!`/`ok_or internal_err` défensif, plus un *gate*).
  - `LibcCalloc` → `@calloc` ; `HugeCalloc` → `@__axle_runtime_huge_calloc` (chacun son
    bras, **plus** de `should_use_huge_allocator`).
  - `LibcMalloc` → `@malloc` + fill ; `HugeAlloc` → `@__axle_runtime_huge_alloc` + fill.
  - `SharedAlloc | ArenaBump | StdlibFfiHandle` → `internal_err` (inchangé).
- **`alloc.rs`** : conserver les helpers inkwell bas-niveau (build alloca, l'appel calloc,
  l'appel malloc, `attach_alloc_align`, `attach_dereferenceable`, `static_size_bytes`),
  scindés en émetteurs sans recheck de seuil. **Supprimer `should_use_huge_allocator`** et
  le gate `total ≤ STACK_ALLOC_BYTES_MAX` (sema l'a déjà décidé ; le const-fold de la
  taille pour l'émission reste, ce n'est pas une décision).
- **`repeat.rs`** : devient mince — construit l'`ArrayAllocEmitter` à partir de
  `strategy` + `uninit_ok` et appelle `emit()`. La court-circuit `uninit_ok` est routée
  via l'émetteur (`skip_fill = true`) au lieu d'appeler `malloc_array_buffer` en direct.
- **`error/msg/invariants.rs`** : ajuster les messages liés aux anciens bras fusionnés.
- Le `match strategy` n'est pas un `match &expr.kind` → `check_no_kind_match_outside_dispatcher.sh` non concerné.
- Vert : `cargo test -p axle_codegen` (les tests `aggregates::mod::tests` et `mem::tests`
  passent déjà `strategy` explicitement et verrouillent le mapping strategy→IR).

### Commit 3 — Tests de couverture des tiers huge (si absents)
Fichier : `crates/axle_codegen/src/hir_codegen/aggregates/mod.rs` (module tests).
- Les tests actuels couvrent `StackAlloca` et `LibcCalloc`. Ajouter deux tests IR
  `compile_repeat_ir(..., HugeCalloc)` → `@__axle_runtime_huge_calloc`, et `HugeAlloc`
  → `@__axle_runtime_huge_alloc`, pour verrouiller que le refactor route par variante.

## Fichiers critiques

| Rôle | Chemin |
|---|---|
| SSOT de la décision (référence) | `crates/axle_sema/src/hir_analyses/alloc_routing/strategy.rs` |
| Champ HIR (référence) | `crates/axle_hir/src/program/alloc_strategy.rs` |
| Seuils (SSOT, déjà centralisés) | `crates/axle_common/src/limits.rs` |
| Refactor émission | `crates/axle_codegen/src/hir_codegen/aggregates/array/{emitter.rs,alloc.rs,repeat.rs}` |
| Tests de verrouillage | `crates/axle_codegen/src/hir_codegen/aggregates/mod.rs` |

## Vérification

```bash
cargo test -p axle_sema
cargo test -p axle_codegen
cargo test --workspace
cargo clippy --workspace -- -D warnings
cargo fmt --check
bash tools/check_file_lengths.sh          # emitter.rs ≤ 450
bash tools/check_no_inline_threshold.sh   # un seuil consulté en moins côté codegen
bash tools/check_no_kind_match_outside_dispatcher.sh
```

- Les tests IR existants (`array_repeat_zero_init_small_uses_stack_alloca`,
  `..._large_uses_calloc`) doivent rester verts **à l'identique** : le refactor préserve
  bit-à-bit la décision (sema calcule déjà le même tier).
- Smoke end-to-end : compiler un `.axle` avec un grand tableau zéro-init et vérifier
  l'IR (`@calloc` / `@__axle_runtime_huge_calloc` selon la taille).

## Hors périmètre (observations, non actionnées)

- `HirAllocation.strategy` reste un champ d'uniformité non lu par le chemin `new T()`
  (instance unique, pas de choix de tier) — dette de champ mort mineure, laissée telle quelle.
- Consolidation `peel_to_class` (F.5) : non retenue.
