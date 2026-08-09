# Index — Campagne de maintenance `sema` / `codegen`

> **Campagne** : 19 juin 2026 — audit statique de `axle_sema`, `axle_codegen` et
> `axle_hir`, sans build (les constatations d'origine venaient de la lecture et de
> `grep`).
> **Élagage** : 9 août 2026 — chaque constat re-vérifié **contre l'arbre**, pas contre
> ce que le rapport en disait. Ce qui était livré est retiré ; ce qui reste ouvert
> reste, avec ce qui l'a rendu vérifiable entre-temps.

---

## Ce qui reste ouvert

| Rapport | Ce qui reste |
|---|---|
| [Sûreté mémoire & invariants](AXLE_MEMORY_SAFETY_INVARIANT_HARDENING_2026-06-19.md) | la dépendance escape → ownership n'est ni écrite ni testée ; pas d'assertion d'unicité du free ; une seule pile LIFO d'`EmitState` est gardée |
| [Exceptions / unwind / teardown async](AXLE_EXCEPTION_UNWIND_ASYNC_TEARDOWN_REVIEW_2026-06-19.md) | polarité anti-conservatrice de `may_throw` (un verdict absent fait sauter le poll) ; teardown de coroutine limité aux chaînes |
| [Lowering concurrence](AXLE_CONCURRENCY_LOWERING_REVIEW_2026-06-19.md) | propriétaire de la struct d'args sur échec de spawn ; `sext` vs `zext` du résultat widené ; cleanups de la cible dans le thunk |
| [Lacunes de tests & fixtures](AXLE_TEST_COVERAGE_GAPS_FIXTURE_ARCHITECTURE_2026-06-19.md) | la famille borrow/move et `E0511` sans programme défectueux ; contrat des sous-dossiers de `tests/samples/` |
| [Coercion / casts / widening](AXLE_TYPE_COERCION_CAST_WIDENING_REVIEW_2026-06-19.md) | la bascule `known_nonneg` n'a pas de test qui l'attrape en faux positif |
| [Config pipeline & parité LSP](AXLE_PIPELINE_CONFIG_OPTLEVEL_LSP_PARITY_2026-06-19.md) | `for_lsp()` est un opt-out manuel — une passe ajoutée sans exclusion casse le LSP en silence ; opt-level plat non assumé |
| [Discipline de traversée HIR](AXLE_HIR_TRAVERSAL_VISITOR_DISCIPLINE_2026-06-19.md) | fenêtre des walks à 3 variantes de boucle ; parité de descente visit / visit_mut / rewrite non testée |
| [Recomputation & complexité](AXLE_ALGO_RECOMPUTATION_COMPLEXITY_2026-06-19.md) | fallback nominal `O(C × F)` de `TypeIndices` ; trois recalculs sema de la même projection |
| [Hygiène des casts entiers](AXLE_RAW_CAST_INTEGER_CONVERSION_HYGIENE_2026-06-19.md) | tri des `len/count as iN` ; décider et verrouiller le support 64-bit uniquement |
| [Blocs `unsafe`](AXLE_UNSAFE_BLOCK_SAFETY_DISCIPLINE_CODEGEN_2026-06-19.md) | aucun watchdog n'exige un `// SAFETY:` ; GEP / malloc_array doivent nommer leur invariant amont |
| [Qualité des diagnostics](AXLE_DIAGNOSTICS_QUALITY_ERRORCODE_COVERAGE_2026-06-19.md) | plages de codes non documentées (des codes retirés y traînent) ; forme des messages non homogène |
| [Layout & nommage](AXLE_MODULE_LAYOUT_NAMING_CONSISTENCY_2026-06-19.md) | logique dans des `mod.rs` ; suffixe `_check` et `compute`/`run` à moitié conventionnels |
| [Duplication](AXLE_DUPLICATION_HELPER_EXTRACTION_2026-06-19.md) | quatre `too_many_arguments` restants — des data clumps qui méritent un type nommé |
| [Dérive documentaire](AXLE_DOC_DRIFT_PIPELINE_SEMA_CODEGEN_2026-06-19.md) | un commentaire « pending » qui a survécu au mécanisme qu'il justifiait |

## Ce qui a été retiré

**Trois rapports supprimés.**

- **Modèle de données & états illégaux** — livré intégralement : `HirIfStmt` porte un
  `else_arm: Option<HirElse>` (l'état `(Some, Some)` n'est plus représentable), `If` et
  `Ternary` sont fusionnés, et le `HashMap<TypeId, ()>` déguisé en ensemble a disparu.
- **Plan algorithmique (arbre d'appel)** et **Correction d'architecture** — les deux
  décrivaient un état et une cible que l'arbre a dépassés par une autre route : plus de
  `checks_run.rs` ni de `registry()`, plus d'`AbstractMethods` / `InterfaceConformance`,
  et l'ordre des passes est devenu une **table de données** exécutée par le scheduler L0
  `axle_sema_kernel::pass::Schedule` — ce que la macro `declare_checks!` visait, obtenu
  autrement. Une carte du pipeline qui ne correspond plus coûte plus qu'elle ne rend ;
  la carte vivante est `.claude/docs/sema/pipeline/overview.md`.

**Constats retirés des rapports conservés**, parce que l'arbre les a fermés : le
registre de checks et la table d'analyses devenus données (avec le test qui épingle
leur ordre) ; `build_lookup_tables` remplacé par `OwnershipFacts` ; `signed_range_of`
rendu exhaustif, donc gardé par le compilateur ; l'invariant « aucun `HirType::Error`
dans un programme accepté » devenu exécutable ; `CastKind` couvrant int↔float et les
largeurs flottantes ; le harness `compile_fail` épinglant le code exact au lieu d'un
simple échec ; `for_each_conditional_branch` devenu le classifieur unique ;
`return_widening` et `materialize_temps` testés ; les frontières de phase 2.5 / 3.5
documentées.

## Ce qui vit ailleurs

Plusieurs constats encore ouverts sont **aussi** inscrits au ledger vivant
`.claude/roadmap/remaining.md`, qui est l'endroit d'où le travail se prend. Ils sont
gardés ici pour l'argument — pourquoi c'est un risque, quelle forme de test le ferme —
avec un renvoi plutôt qu'une copie du plan : `may_throw` (polarité), le leak du thunk
de ctor, le teardown async, le découpage de `drop_insertion/mod.rs`, la convention
`compute`/`run`, le support 32-bit.
