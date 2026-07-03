# Index — Campagne de consolidation `sema` / `codegen` / `hir` (sprint-08)

> **Date de la campagne** : 21 juin 2026
> **Périmètre** : `crates/axle_sema`, `crates/axle_codegen`, `crates/axle_hir` — audit **par sous-dossier**, un rapport par thématique.
> **Objectif** : consolidation de l'existant. **Aucune feature.** Les corrections sont **iso-sémantiques** : les tests unitaires, les `compile_pass` et les `compile_fail` restent respectivement verts et rouges au même code d'erreur.
> **Mode** : audit statique (lecture intégrale + `grep`). Chaque finding est sourcé `fichier:ligne`.

## État

- **Volume initial** : 74 rapports, ~439 findings (dont 9 à sévérité dominante S1).
- **Traités et retirés** : **58 rapports pleinement corrigés** (tous leurs findings clos — gardes, diagnostics, samples de régression et tests landés sur `dev-hard`).
- **Restants** : **16 rapports** conservés ci-dessous, chacun avec **au moins un finding encore ouvert** (un fix reverté pour cause de régression, un vrai fix déféré à `@architect` / la roadmap, ou une dette de test / SSOT résiduelle).

**Mise à jour 2026-07-03** :
- **4 findings résolus** depuis le 21 juin : la fuite d'unwind sur `await` (`AXLE_XCUT_SEMA_CODEGEN_EXCEPTION_MODEL`), la fuite FFI-string par itération (`AXLE_CODEGEN_CTX_EMITSTATE_CLEANUP`), le test de la garde d'overflow `malloc_array` (`AXLE_CODEGEN_AGGREGATES_ARRAY`), et le partage d'instance handle-erased (`AXLE_SEMA_HIR_BUILDER_STDLIB_CLASS_INSTANTIATE`). Preuves fichier:ligne dans les tables et les rapports individuels.
- **2 findings reclassés « ouvert par décision »** : `synth_dtor` (S1-latent, garde posée + précondition vérifiée) et `self_param` (S3, SSOT reverté sur régression réelle, doc rendue véridique).
- **Les autres lignes** (dettes de tests, `HirLoopMeta`, `module.verify()`, symétrie linker, narration `types.rs`, référence `initial_types` de CONVENTIONS.md) sont en **traitement en cours** — une passe de fermeture est en vérification.

Sévérités : **S1** crash / sûreté-mémoire · **S2** drift de contrat ou miscompile latent · **S3** convention / dette de test · **S4** info / cosmétique.

---

## Rapports restants (finding ouvert)

### `axle_codegen` (7)

| Rapport | Sév. | Finding — statut au 2026-07-03 |
|---|---|---|
| `AXLE_CODEGEN_COMPILER_ENTRY` | **S2** | **Traitement en cours** — `module.verify()` sur tous les chemins d'émission avait été reverté au chemin bitcode seul (IR invalide pré-existante : arité de l'appel `Exception::__ctor`). Une passe de fermeture est en vérification. |
| `AXLE_CODEGEN_CTX_EMITSTATE_CLEANUP` | **S2** | **RÉSOLU** — frees de fin d'itération émis avant la back-edge (`hir_codegen/loops/mod.rs:176`, `loops/range.rs:321`), plancher `ffi_string_depth` sur `LoopContext` (`ctx/emit_state.rs:53`), garde sema `hir_analyses/ffi_string_ownership.rs` (une string tendue à une méthode retenante perd le flag owned). |
| `AXLE_CODEGEN_AGGREGATES_ARRAY` | S3 | **RÉSOLU** — test `malloc_array_dynamic_count_emits_overflow_guard` landé (`hir_codegen/mem/tests.rs:312`) : count dynamique → intrinsics checked + trap. |
| `AXLE_CODEGEN_CONCURRENCY_SPAWN_CORO` | S3 | **Traitement en cours** — test de symétrie widen↔narrow du handle de concurrence ; une passe de fermeture est en vérification. |
| `AXLE_CODEGEN_EXCEPTIONS_UNWIND` | S3 | **Traitement en cours** — tests de régression nommés du clear-before-finally / union d'ids de catch ; une passe de fermeture est en vérification. |
| `AXLE_CODEGEN_FUNCTIONS_EMIT` | S3 | **Traitement en cours** — test du strip du `self` synthétique pour un ctor de classe-handle ; une passe de fermeture est en vérification. |
| `AXLE_CODEGEN_BINARY_EMISSION` | S4 | **Traitement en cours** — symétrie resolve-then-discard de `locate_windows_linker` (retour du `PathBuf` résolu, miroir de `locate_ld_lld`) ; fix appliqué, en vérification. |

### `axle_hir` + transversaux (4)

| Rapport | Sév. | Finding — statut au 2026-07-03 |
|---|---|---|
| `AXLE_XCUT_SEMA_CODEGEN_EXCEPTION_MODEL` | **S2** | **RÉSOLU** — le `CallIdCollector` de `drop_insertion` stampe aussi `Await` / `AwaitTimeout` (`crates/axle_sema/src/hir_passes/drop_insertion/walker_ops.rs:385-393`) et `await_op` passe `Some(node_id)` au poll (`await_op.rs:66/168/204`). Sample de régression : `tests/samples/compile_pass/memory/owned_locals_freed_on_await_unwind.axle`. Le S1 (ctor-throw qui ne taint pas le caller) était déjà clos. |
| `AXLE_HIR_STMT_MODEL` | S3 | **Traitement en cours** — dédup des trois charges de boucle derrière un `HirLoopMeta` partagé (≈30 fichiers de rayon) ; une passe de fermeture est en vérification. Le reste du rapport (champ `base_class` mort retiré, `PartialEq`, tests `classify`) est clos. |
| `AXLE_HIR_STDLIB_METADATA_SERDE` | S4 | **Traitement en cours** — narration historique de `types.rs` (« was O(M × C) », drift CONV-031) ; une passe de fermeture est en vérification. Le S2 (`schema_version` vérifié au décodage) est clos. |
| `AXLE_HIR_PROGRAM_IDTABLE_FREEZE` | S4 | **Traitement en cours** — la référence pendante `initial_types` de `CONVENTIONS.md` (CONV-036) est corrigée (CONV-025 pointe désormais `HirProgram::push_type` + la pré-registration `RegisterVisitor`) ; en vérification. Le reste (`push_global`, accessors gardés, tests freeze) est clos. |

### `axle_sema/hir_builder` (4)

| Rapport | Sév. | Finding — statut au 2026-07-03 |
|---|---|---|
| `AXLE_SEMA_HIR_BUILDER_CORE_ORCHESTRATION` | **S1-latent** | **Ouvert par décision** — `synth_dtor` libère les champs hérités via le layout flatten ; la garde documentant la précondition est posée (`hir_builder/synth_dtor.rs:255-262`) et la précondition est vérifiée (aucun site de chaînage base-dtor dans `axle_codegen`). À réouvrir si le chaînage OO des dtors est introduit. |
| `AXLE_SEMA_HIR_BUILDER_STDLIB_CLASS_INSTANTIATE` | **S2** | **RÉSOLU** — le cache d'instanciation clé sur les arguments CONCRETS (`instantiate/mod.rs:303`, `instantiation_key`), plus l'effacement de dimension ABI ; `method_substitution` retourne les `type_args` exacts de l'instance (`instantiate/queries.rs:19-28`). `ArrayList<File>` et `ArrayList<Socket>` sont des instances distinctes. |
| `AXLE_SEMA_HIR_BUILDER_FUNCTION` | S3 | **Ouvert par décision** — le SSOT `self_param` (défaut `HeapOwned<User>`) est resté reverté : régression de vérification LLVM sur les ctors d'exception async. La doc du constructeur décrit véridiquement le contrat actuel (défaut by-value `User(class)` + override par-site, `crates/axle_hir/src/program/binding.rs:90-96`). Re-tentable une fois `module.verify()` actif sur tous les chemins. |
| `AXLE_SEMA_HIR_BUILDER_EXPR_CTRL_MATCH_VALUEBLOCK` | S3 | **Traitement en cours** — quatre tests error-path nommés (block trailing-result, match arm unreachable / mismatch / missing-variant) ; une passe de fermeture est en vérification. Le reste (variant `If` vestigial retiré, helper d'irréfutabilité `Or`, consts catch) est clos. |

### `axle_sema` — divers (1)

| Rapport | Sév. | Finding — statut au 2026-07-03 |
|---|---|---|
| `AXLE_SEMA_TESTS_COVERAGE` | S4 | **Traitement en cours** — tests unitaires de `materialize_temps.rs` et `return_widening.rs` ; une passe de fermeture est en vérification. Le câblage `// EXPECT_ERROR:` au niveau sema et les autres findings sont clos. |
