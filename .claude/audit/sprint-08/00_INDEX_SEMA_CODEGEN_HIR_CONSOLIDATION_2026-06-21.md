# Index — Campagne de consolidation `sema` / `codegen` / `hir` (sprint-08)

> **Date de la campagne** : 21 juin 2026
> **Périmètre** : `crates/axle_sema`, `crates/axle_codegen`, `crates/axle_hir` — audit **par sous-dossier**, un rapport par thématique.
> **Objectif** : consolidation de l'existant. **Aucune feature.** Les corrections sont **iso-sémantiques** : les tests unitaires, les `compile_pass` et les `compile_fail` restent respectivement verts et rouges au même code d'erreur.
> **Mode** : audit statique (lecture intégrale + `grep`). Chaque finding est sourcé `fichier:ligne`.

## État

- **Volume initial** : 74 rapports, ~439 findings (dont 9 à sévérité dominante S1).
- **Traités et retirés** : **58 rapports pleinement corrigés** (tous leurs findings clos — gardes, diagnostics, samples de régression et tests landés sur `dev-hard`).
- **Restants** : **16 rapports** conservés ci-dessous, chacun avec **au moins un finding encore ouvert** (un fix reverté pour cause de régression, un vrai fix déféré à `@architect` / la roadmap, ou une dette de test / SSOT résiduelle).

Sévérités : **S1** crash / sûreté-mémoire · **S2** drift de contrat ou miscompile latent · **S3** convention / dette de test · **S4** info / cosmétique.

---

## Rapports restants (finding ouvert)

### `axle_codegen` (7)

| Rapport | Sév. | Finding ouvert |
|---|---|---|
| `AXLE_CODEGEN_COMPILER_ENTRY` | **S2** | `module.verify()` sur tous les chemins d'émission a été volontairement reverté au chemin bitcode seul : l'activer révèle une IR invalide **pré-existante** (l'appel `Exception::__ctor` a une arité que le backend -O0 tolère mais que le vérifieur rejette). À corriger en amont avant de réactiver la vérif partout. |
| `AXLE_CODEGEN_CTX_EMITSTATE_CLEANUP` | **S2** | Fuite déterministe d'un slot owned-FFI-string libéré une fois par itération de boucle ; la garde sema correspondante n'est pas posée et aucune entrée roadmap n'a été créée. |
| `AXLE_CODEGEN_AGGREGATES_ARRAY` | S3 | Test unitaire de la garde d'overflow `malloc_array` absent (la garde elle-même est en place). |
| `AXLE_CODEGEN_CONCURRENCY_SPAWN_CORO` | S3 | Test de symétrie widen↔narrow du handle de concurrence non écrit. |
| `AXLE_CODEGEN_EXCEPTIONS_UNWIND` | S3 | Tests de régression nommés du clear-before-finally / union d'ids de catch absents. |
| `AXLE_CODEGEN_FUNCTIONS_EMIT` | S3 | Test du strip du `self` synthétique pour un ctor de classe-handle absent. |
| `AXLE_CODEGEN_BINARY_EMISSION` | S4 | `locate_windows_linker` : symétrie resolve-then-discard cosmétique non retouchée. |

### `axle_hir` + transversaux (4)

| Rapport | Sév. | Finding ouvert |
|---|---|---|
| `AXLE_XCUT_SEMA_CODEGEN_EXCEPTION_MODEL` | **S2** | Fuite des locals possédés sur l'edge d'unwind d'`await` (`await_op` passe `call_id: None`, le `CallIdCollector` ne stampe pas les nœuds `Await`). Déféré, suivi dans `remaining.md`. Le S1 de ce rapport (ctor-throw qui ne taint pas le caller) **est** clos. |
| `AXLE_HIR_STMT_MODEL` | S3 | Dédup des trois charges de boucle derrière un `HirLoopMeta` partagé — déféré (≈30 fichiers de rayon). Le reste du rapport (champ `base_class` mort retiré, `PartialEq`, tests `classify`) est clos. |
| `AXLE_HIR_STDLIB_METADATA_SERDE` | S4 | `types.rs` garde une narration historique (« was O(M × C) ») — drift CONV-031. Le S2 (`schema_version` vérifié au décodage) est clos. |
| `AXLE_HIR_PROGRAM_IDTABLE_FREEZE` | S4 | `CONVENTIONS.md:400` cite encore `initial_types` (référence pendante, CONV-036) — routé à `@coherence`. Le reste (`push_global`, accessors gardés, tests freeze) est clos. |

### `axle_sema/hir_builder` (4)

| Rapport | Sév. | Finding ouvert |
|---|---|---|
| `AXLE_SEMA_HIR_BUILDER_CORE_ORCHESTRATION` | **S1-latent** | `synth_dtor` libère aussi les champs **hérités** d'une sous-classe ; sûr seulement tant que codegen n'enchaîne pas les dtors de base. Le vrai fix (libérer les champs propres uniquement) est une décision d'architecture, laissé en commentaire-garde. |
| `AXLE_SEMA_HIR_BUILDER_STDLIB_CLASS_INSTANTIATE` | **S2** | L'effacement de dimension ABI fait partager une instance entre `ArrayList<File>` et `ArrayList<Socket>` ; le vrai fix (`method_substitution` sur les args réels du site d'appel) est `@architect`-scoped, seule la doc du contrat a été écrite. |
| `AXLE_SEMA_HIR_BUILDER_FUNCTION` | S3 | Le SSOT `self_param` proposé (défaut `HeapOwned<User>`) a été **reverté** cette session : il provoquait une régression de vérification LLVM sur les ctors d'exception async. `self_param` reste by-value `User(class)` + override par-site. |
| `AXLE_SEMA_HIR_BUILDER_EXPR_CTRL_MATCH_VALUEBLOCK` | S3 | Quatre tests error-path nommés (block trailing-result, match arm unreachable / mismatch / missing-variant) absents. Le reste (variant `If` vestigial retiré, helper d'irréfutabilité `Or`, consts catch) est clos. |

### `axle_sema` — divers (1)

| Rapport | Sév. | Finding ouvert |
|---|---|---|
| `AXLE_SEMA_TESTS_COVERAGE` | S4 | `materialize_temps.rs` et `return_widening.rs` n'ont toujours aucun test unitaire (priorité explicite du rapport non traitée). Le câblage `// EXPECT_ERROR:` au niveau sema et les autres findings sont clos. |
