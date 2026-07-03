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
- **Passe de fermeture landée (commits `2fa08b6f`…`a9c61517`)** : dettes de tests, `HirLoopMeta`, `module.verify()` sur tous les chemins (+ racine `Exception::__ctor` fermée côté sema), symétrie linker, narration `types.rs`, référence `initial_types` — tout est **RÉSOLU** et vérifié (fmt/clippy/tests/watchdogs/corpus).
- **Les 2 « ouverts par décision » sont RÉSOLUS (2026-07-03)** : `synth_dtor` — chaînage OO des destructeurs livré (champs propres + chaîne vers l'ancêtre, amputation du `drop()` de base fermée) ; `self_param` — SSOT livré sous la forme sûre `HirParameter::self_ptr` (le flip du défaut reste contre-indiqué : asymétrie `map()` vs `param_abi_type()` + frame async).
- **Le sprint-08 est intégralement clos.**

Sévérités : **S1** crash / sûreté-mémoire · **S2** drift de contrat ou miscompile latent · **S3** convention / dette de test · **S4** info / cosmétique.

---

## Rapports restants (finding ouvert)

### `axle_codegen` (7)

| Rapport | Sév. | Finding — statut au 2026-07-03 |
|---|---|---|
| `AXLE_CODEGEN_COMPILER_ENTRY` | **S2** | **RÉSOLU** — `prepare_user_module` appelle `verify_module` avant retour (`compiler/pipeline.rs`) : les 4 sorties binary/ir/object/asm sont vérifiées. La racine (arité `Exception::__ctor` sur `new Boom()` sans message) est fermée côté sema (`hir_builder/expr/mem/ctor_check.rs` : validation contre le ctor hérité + message par défaut). |
| `AXLE_CODEGEN_CTX_EMITSTATE_CLEANUP` | **S2** | **RÉSOLU** — frees de fin d'itération émis avant la back-edge (`hir_codegen/loops/mod.rs:176`, `loops/range.rs:321`), plancher `ffi_string_depth` sur `LoopContext` (`ctx/emit_state.rs:53`), garde sema `hir_analyses/ffi_string_ownership.rs` (une string tendue à une méthode retenante perd le flag owned). |
| `AXLE_CODEGEN_AGGREGATES_ARRAY` | S3 | **RÉSOLU** — test `malloc_array_dynamic_count_emits_overflow_guard` landé (`hir_codegen/mem/tests.rs:312`) : count dynamique → intrinsics checked + trap. |
| `AXLE_CODEGEN_CONCURRENCY_SPAWN_CORO` | S3 | **RÉSOLU** — tests de symétrie widen↔narrow landés (`hir_codegen/concurrency/tests.rs`) : round-trip des 16 types portés, void, handle brut, rejet symétrique des types non portés. |
| `AXLE_CODEGEN_EXCEPTIONS_UNWIND` | S3 | **RÉSOLU** — `test_post_call_unwind_no_try_scope_clears_exception_before_finally` et `test_match_any_id_unions_subclass_ids` landés (`hir_codegen/exceptions/tests.rs`). |
| `AXLE_CODEGEN_FUNCTIONS_EMIT` | S3 | **RÉSOLU** — `test_handle_ctor_strips_synthetic_self_param` + cas contrôle non-handle landés (`hir_codegen/functions/mod.rs`) ; le should_panic du freeze existait déjà (`ctx/program_codegen.rs`). |
| `AXLE_CODEGEN_BINARY_EMISSION` | S4 | **RÉSOLU** — `locate_windows_linker` retourne le `PathBuf` résolu (miroir de `locate_ld_lld`, `binary/linker.rs`) : le linker exécuté est exactement le binaire probé. |

### `axle_hir` + transversaux (4)

| Rapport | Sév. | Finding — statut au 2026-07-03 |
|---|---|---|
| `AXLE_XCUT_SEMA_CODEGEN_EXCEPTION_MODEL` | **S2** | **RÉSOLU** — le `CallIdCollector` de `drop_insertion` stampe aussi `Await` / `AwaitTimeout` (`crates/axle_sema/src/hir_passes/drop_insertion/walker_ops.rs:385-393`) et `await_op` passe `Some(node_id)` au poll (`await_op.rs:66/168/204`). Sample de régression : `tests/samples/compile_pass/memory/owned_locals_freed_on_await_unwind.axle`. Le S1 (ctor-throw qui ne taint pas le caller) était déjà clos. |
| `AXLE_HIR_STMT_MODEL` | S3 | **RÉSOLU** — `HirLoopMeta` partagé embarqué dans les 4 payloads de boucle (`stmt/payloads.rs`, 30 fichiers, schéma métadonnées v9). Le reste du rapport (champ `base_class` mort retiré, `PartialEq`, tests `classify`) était déjà clos. |
| `AXLE_HIR_STDLIB_METADATA_SERDE` | S4 | **RÉSOLU** — narration reformulée au présent intemporel (`stdlib_metadata/types.rs`, CONV-031). Le S2 (`schema_version` vérifié au décodage) était déjà clos. |
| `AXLE_HIR_PROGRAM_IDTABLE_FREEZE` | S4 | **RÉSOLU** — CONV-025 pointe le vrai mécanisme (`HirProgram::push_type` + pré-registration `RegisterVisitor`) ; le header de `check_no_typeid_zero.sh` est aligné. Le reste (`push_global`, accessors gardés, tests freeze) était déjà clos. |

### `axle_sema/hir_builder` (4)

| Rapport | Sév. | Finding — statut au 2026-07-03 |
|---|---|---|
| `AXLE_SEMA_HIR_BUILDER_CORE_ORCHESTRATION` | **S1-latent** | **RÉSOLU (2026-07-03)** — chaînage OO des destructeurs livré : chaque dtor (synthétisé ou explicite) libère les champs **propres** de sa classe (`plan_for_class` skippe le préfixe hérité) puis chaîne vers l'ancêtre le plus proche (`StackDtor { class: base }` en queue de corps, `hir_builder/synth_dtor/mod.rs`). Une sous-classe sans champ heap propre reçoit un dtor chain-only — l'amputation du `drop()` user d'une base est fermée. Verrous : `base_dtor_runs_for_subclass.axle` (le drop de base tourne 1×) + `inherited_owned_field_freed_once.axle` (anti-double-free) + 3 tests unitaires. |
| `AXLE_SEMA_HIR_BUILDER_STDLIB_CLASS_INSTANTIATE` | **S2** | **RÉSOLU** — le cache d'instanciation clé sur les arguments CONCRETS (`instantiate/mod.rs:303`, `instantiation_key`), plus l'effacement de dimension ABI ; `method_substitution` retourne les `type_args` exacts de l'instance (`instantiate/queries.rs:19-28`). `ArrayList<File>` et `ArrayList<Socket>` sont des instances distinctes. |
| `AXLE_SEMA_HIR_BUILDER_FUNCTION` | S3 | **RÉSOLU (2026-07-03)** — SSOT livré sous la forme sûre : `HirParameter::self_ptr` (`crates/axle_hir/src/program/binding.rs`) est l'unique producteur de la forme pointeur `HeapOwned<User>` ; les 4 sites inconditionnels (`function/builder.rs`, `synth_dtor`, `trait_box.rs` ×2) et la branche non-handle de `ctor_self_param` y délèguent. Le flip du défaut reste contre-indiqué — cause racine documentée : `map()` ne route pas `User(class)` en pointeur (contrairement à `param_abi_type()`) et le hoisting de frame async re-matérialise le ty du param en champ de struct ; le ty du self reste sémantiquement chargé pour ownership/drop. |
| `AXLE_SEMA_HIR_BUILDER_EXPR_CTRL_MATCH_VALUEBLOCK` | S3 | **RÉSOLU** — les 4 tests landés (`expr/ctrl/mod.rs`, `match_expr/mod.rs`) ; les tests ternary/pattern/catch demandés existaient déjà sur HEAD. Le reste était déjà clos. |

### `axle_sema` — divers (1)

| Rapport | Sév. | Finding — statut au 2026-07-03 |
|---|---|---|
| `AXLE_SEMA_TESTS_COVERAGE` | S4 | **RÉSOLU** — premiers tests unitaires landés : `materialize_temps.rs` (hoist du call string imbriqué + non-hoist du let direct) et `return_widening.rs` (cast élargissant / retour intact / tail-expression). Le reste était déjà clos. |
