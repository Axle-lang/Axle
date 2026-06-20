# Index — Campagne de maintenance `sema` / `codegen`

> **Date de la campagne** : vendredi 19 juin 2026
> **Périmètre** : `crates/axle_sema`, `crates/axle_codegen`, et leur dépendance directe `crates/axle_hir`.
> **Objectif** : consolidation de l'existant. **Aucune feature.** Aucune régression de comportement attendue : les tests unitaires, les programmes `.axle` valides, et les programmes `.axle` volontairement défectueux attendus `result.is_failed` doivent rester verts.
> **Mode** : audit statique (la toolchain Rust/LLVM n'était pas disponible dans l'environnement d'analyse ; aucun `cargo build`/`test` n'a été exécuté, toutes les constatations sont sourcées par lecture du code et `grep`).

---

## Comment lire ces rapports

Chaque rapport est **autonome**, nommé par **thématique + action**, et daté. Ils sont volontairement séparés pour pouvoir être traités, assignés et fermés indépendamment.

| # | Fichier | Thématique | Sévérité dominante |
|---|---------|------------|--------------------|
| 01 | `AXLE_DOC_DRIFT_PIPELINE_SEMA_CODEGEN_2026-06-19.md` | Dérive documentaire (docs ↔ code) | Maintenabilité (projet public) |
| 02 | `AXLE_DUPLICATION_HELPER_EXTRACTION_2026-06-19.md` | Duplication & extraction de helpers/macros | Dette technique |
| 03 | `AXLE_DATA_MODEL_ILLEGAL_STATES_2026-06-19.md` | Modèle de données & états illégaux représentables | Prévention de bugs |
| 04 | `AXLE_ALGO_RECOMPUTATION_COMPLEXITY_2026-06-19.md` | Recomputation & complexité algorithmique | Performance / stabilité |
| 05 | `AXLE_MEMORY_SAFETY_INVARIANT_HARDENING_2026-06-19.md` | Sûreté mémoire & durcissement d'invariants | Correction (haute priorité) |
| 06 | `AXLE_DEAD_CODE_SPECULATIVE_GENERALITY_2026-06-19.md` | Code mort & généralité spéculative | Dette technique |
| 07 | `AXLE_ARCHITECTURE_RESPONSIBILITY_CORRECTION_2026-06-19.md` | **Correction d'architecture** (schémas ASCII) | Livrable structurel |
| 08 | `AXLE_ALGORITHMIC_CALLTREE_SEMA_CODEGEN_2026-06-19.md` | **Plan algorithmique** (arbre d'appel complet) | Livrable structurel |

### Revues thématiques ciblées (correction / robustesse / maintenabilité)

Second lot de rapports, chacun cadré sur un sous-domaine précis de `sema`/`codegen`/`hir`. Mêmes principes directeurs (iso-sémantique, durcissement, tests).

| # | Fichier | Thématique | Sévérité dominante |
|---|---------|------------|--------------------|
| 09 | `AXLE_EXCEPTION_UNWIND_ASYNC_TEARDOWN_REVIEW_2026-06-19.md` | Exceptions / unwind / teardown async (modèle par polling, nettoyage sur throw/annulation) | Correction (sûreté mémoire chemin d'erreur) — **haute** |
| 10 | `AXLE_CONCURRENCY_LOWERING_REVIEW_2026-06-19.md` | Lowering concurrence (`spawn` / thunk / coro / `await`, cycle de vie mémoire) | Correction (sûreté mémoire cross-thread) — **haute** |
| 11 | `AXLE_TYPE_COERCION_CAST_WIDENING_REVIEW_2026-06-19.md` | Coercion de types / casts / widening (`CastKind`, bascule signé/non-signé) | Correction (cast erroné = valeur fausse) — moyenne à haute |
| 12 | `AXLE_RAW_CAST_INTEGER_CONVERSION_HYGIENE_2026-06-19.md` | Hygiène des casts Rust & conversions entières (`id ↔ index`, robustesse 32-bit) | Robustesse (troncation silencieuse) — basse à moyenne |
| 13 | `AXLE_UNSAFE_BLOCK_SAFETY_DISCIPLINE_CODEGEN_2026-06-19.md` | Discipline des blocs `unsafe` (couverture des `// SAFETY:`) | Robustesse + maintenabilité — basse (signal de rigueur public) |
| 14 | `AXLE_HIR_TRAVERSAL_VISITOR_DISCIPLINE_2026-06-19.md` | Discipline de traversée HIR & visitor (`HirVisit`/`walk_*` vs `match …kind`, exhaustivité) | Prévention de bugs (walk partiel silencieux) — moyenne |
| 15 | `AXLE_DIAGNOSTICS_QUALITY_ERRORCODE_COVERAGE_2026-06-19.md` | Qualité des diagnostics & couverture du catalogue `Exxxx` (hints, spans) | Ergonomie compilateur — **structurante (projet public)** |
| 16 | `AXLE_TEST_COVERAGE_GAPS_FIXTURE_ARCHITECTURE_2026-06-19.md` | Lacunes de couverture de tests & architecture des fixtures | Assurance non-régression — **haute** |
| 17 | `AXLE_PIPELINE_CONFIG_OPTLEVEL_LSP_PARITY_2026-06-19.md` | Configuration du pipeline, opt-level & parité LSP (`PipelineConfig` / `for_lsp()`) | Maintenabilité + bug LSP silencieux — moyenne |
| 18 | `AXLE_MODULE_LAYOUT_NAMING_CONSISTENCY_2026-06-19.md` | Organisation des modules & cohérence de nommage (`mod.rs`, profondeur, noms) | Maintenabilité / navigation — basse à moyenne |

---

## Verdict global

La codebase est, dans l'ensemble, **de très bonne facture industrielle** :

- `0` `.unwrap()` / `0` `panic!`/`unreachable!`/`todo!`/`unimplemented!` dans le code de production de `sema` + `codegen` (vérifié avec le détecteur de frontière de test `tools/lib/test_boundary.sh`).
- Centralisation effective des chaînes : labels LLVM dans `axle_codegen::labels`, symboles ABI dans `axle_common::abi`, messages d'erreur dans `error::msg::*` (sema) et `error::msg::*` (codegen).
- Règle « ≤ 450 lignes de production par fichier » globalement respectée.
- Dispatchers `HirExprKind` / `HirStmtKind` **exhaustifs sans bras `_`** : ajouter une variante casse la compilation jusqu'à traitement.
- `0` `TODO`/`FIXME`/`XXX`/`HACK` résiduel dans sema/codegen/hir.
- Famille de watchdogs CI (`tools/check_*.sh`) qui verrouille la plupart des invariants structurels.

Les rapports ci-dessous ne contestent **pas** cette qualité de fond. Ils ciblent la **strate suivante** de dette : la dérive entre la documentation interne et le code, les patterns dupliqués qui n'ont pas encore de helper, deux choix de modélisation de données qui forcent du code défensif répété, quelques recomputations évitables, et un petit ensemble d'invariants implicites qui mériteraient d'être rendus explicites pour blinder l'avenir.

## Principe directeur des corrections proposées

1. **Aucune feature, aucun changement de comportement observable.** Toute refonte proposée est *iso-sémantique*.
2. **Chaque refonte doit réduire la surface où un futur bug peut naître** (rendre les états illégaux non représentables, transformer un oubli silencieux en erreur de compilation).
3. **Faciliter l'optimisation du HIR avant LLVM** : centraliser les analyses recalculées, clarifier les frontières de phase.
4. **Respect des responsabilités** : chaque tâche dans le module qui en a la charge.

## Ordre de traitement recommandé

1. **05 (Sûreté mémoire / invariants)**, **09 (Exceptions / unwind / teardown async)** et **10 (Lowering concurrence)** d'abord — c'est la priorité explicite « aucune merde mémoire/pointeur ». 09 et 10 cartographient les invariants load-bearing des chemins d'erreur et cross-thread (aucun bug actif prouvé). Surtout du durcissement défensif, peu de risque.
2. **16 (Lacunes de tests)** en parallèle — verrouiller les passes critiques avant tout refactor protège les lots suivants (risque nul, on ajoute des tests).
3. **03 (Modèle de données)** — gains de prévention de bugs les plus structurants (`If`/`Ternary`, `else_block`/`else_if`).
4. **11 (Coercion / cast / widening)** & **12 (Hygiène casts Rust)** — correction des bascules signé/non-signé et des troncations entières silencieuses.
5. **02 (Duplication)** & **14 (Discipline traversée HIR)** — gros volume de boilerplate supprimable + exhaustivité des walks, à risque nul.
6. **04 (Recomputation)** — perf + clarté de phase.
7. **13 (Blocs `unsafe`)** & **15 (Qualité diagnostics)** — signaux de rigueur pour un projet public (hints, `// SAFETY:`).
8. **01 (Doc drift)**, **06 (Code mort)**, **17 (Config pipeline / parité LSP)** & **18 (Layout / nommage)** — nettoyage et navigation, idéal avant ouverture publique.
9. **07 / 08** sont les livrables de référence à conserver comme documentation cible.
