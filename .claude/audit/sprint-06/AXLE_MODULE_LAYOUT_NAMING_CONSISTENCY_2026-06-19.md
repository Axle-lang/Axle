# Organisation des modules & cohérence de nommage — `sema` / `codegen`

> **Date** : 19 juin 2026
> **Thématique** : convention `mod.rs` (glue vs logique), profondeur d'arborescence, cohérence des noms de fichiers/modules.
> **Sévérité** : maintenabilité / navigation — basse à moyenne (**impact lisibilité pour contributeurs externes**).
> **Risque de régression** : faible (renommages/déplacements mécaniques ; pas de changement de logique).

---

## 1. Volumétrie

**Mesures** (sema + codegen) :
- **83** fichiers `mod.rs`.
- Profondeur d'arborescence max (sema) : **7** niveaux (`hir_builder/expr/dispatch/calls/vector_builtins/...`).
- Plusieurs `mod.rs` portent la **logique principale** de leur sous-module, pas seulement la glue.

---

## 2. Constat principal : `mod.rs` porteurs de logique

**`mod.rs` les plus lourds** (lignes totales, tests inclus) :

| Lignes | Fichier | Contenu |
|--------|---------|---------|
| 616 | `hir_passes/drop_insertion/mod.rs` | `run()` + `rewrite_function` (logique cœur) |
| 531 | `assignability/mod.rs` | `is_assignable_*` (logique cœur) |
| 490 | `hir_passes/async_lowering/mod.rs` | orchestration async (logique cœur) |
| 441 | `hir_passes/auto_vectorize/mod.rs` | logique cœur |
| 434 | `hir_builder/types/mod.rs` | logique cœur |
| 429 | `…/calls/vector_builtins/mod.rs` | logique cœur |
| 428 | `hir_passes/uninit_alloc/mod.rs` | logique cœur |
| 416 | `hir_passes/inline_trivial/mod.rs` | logique cœur |

### Le problème de navigation

Convention répandue (et la plus lisible) : **`mod.rs` = glue** (déclarations `mod`, `pub use`, doc du module) ; **la logique vit dans un fichier nommé** (`run.rs`, `rewrite.rs`, `lower.rs`). Ici, un contributeur qui ouvre `drop_insertion/mod.rs` en s'attendant à « la carte du sous-module » tombe sur 600 lignes de `rewrite_function`. Le **point d'entrée `run()`** est noyé.

> **Nuance** : ces fichiers passent le watchdog `check_file_lengths` (qui ne compte que les lignes **non-test** ; `drop_insertion/mod.rs` ≈ 400 prod < 450). Ce n'est donc **pas** une violation de règle — c'est un **smell de convention** : « logique dans `mod.rs` ».

### Recommandation (cosmétique mais payante)

Adopter et **documenter** une convention :
> *« Un `mod.rs` ne contient que : le doc-module, les `mod`/`pub use`, et au plus le point d'entrée `pub fn run(...)` qui délègue. La logique substantielle vit dans des fichiers nommés sémantiquement. »*

Application minimale (pas un grand remaniement) : pour les `mod.rs` > ~300 lignes de prod, déplacer le gros de la logique dans un sibling nommé (`drop_insertion/rewrite.rs` existe déjà partiellement via `walker_ops.rs` — finir le mouvement en sortant `rewrite_function` de `mod.rs`). Le `mod.rs` garde `run()` + la doc.

Bénéfice : **navigabilité** — ouvrir `mod.rs` donne la carte, ouvrir `rewrite.rs` donne la mécanique. Aligne sema/codegen sur une convention unique.

---

## 3. Profondeur d'arborescence : 7 niveaux

`hir_builder/expr/dispatch/calls/vector_builtins/mod.rs` est à **7 niveaux** sous `src/`. C'est profond. Avantage : forte cohésion thématique. Inconvénient : chemins longs, `use super::super::super::…` fragiles, navigation IDE plus lourde.

### Lecture

La profondeur est **justifiée** par le découpage thématique (la consigne du mandat l'encourage : « on doit pouvoir encore ranger dans des sous-dossiers »). Ce n'est **pas** un défaut en soi. Deux points de vigilance :

1. **`use super::super::…` en cascade** : un `grep` de `super::super::super` révélerait les modules qui « remontent » beaucoup → candidats à un ré-export intermédiaire (le projet le fait déjà avec la glue `pub(crate) use super::{…}` du rapport 06). Vérifier qu'aucun chemin n'utilise ≥4 `super`.
2. **Cohérence du niveau de découpage** : éviter qu'une branche soit à 7 niveaux et une branche sœur de complexité comparable à 3. Un coup d'œil montre que `expr/` est très profond (dispatch/calls/vector_builtins) alors que `stmt/` est plat — possiblement justifié (expr a plus de cas), mais à confirmer.

---

## 4. Cohérence de nommage : points à vérifier

### 4.1 — `*_check` vs `check_*` vs `*_rules`

Les checks : `exception_check.rs`, `double_await.rs`, `closeable_check.rs`, `abstract_methods.rs`, `interface_conformance.rs`, `return_type.rs`, `range_check.rs`, `main_present.rs`, `unsupported_features.rs`. Le suffixe `_check` est **inconsistant** : certains l'ont (`exception_check`, `closeable_check`, `range_check`), d'autres non (`double_await`, `abstract_methods`, `flow`, `ownership`). Pour un module `hir_checks/`, soit **tous** portent `_check`, soit **aucun** (le dossier porte déjà la sémantique « check »). Recommandation : **retirer** le suffixe `_check` redondant (le dossier `hir_checks/` le dit déjà) → `exception.rs`, `closeable.rs`, `range.rs`. Uniformité.

### 4.2 — `compute` vs `run` vs `check` comme nom de point d'entrée

Les passes/analyses exposent tantôt `run(program)`, tantôt `compute(program)`, tantôt `check(program, errors)`. Patron observé :
- `check(p, e)` pour les checks bloquants (poussent des erreurs) — **cohérent**.
- `run(p)` / `compute(p)` pour transforms/analyses — **mélangé** (`may_throw::compute`, `purity::run`, `termination::compute`, `cold_fn::run`).

Recommandation : convention claire — `compute` pour une **analyse read-only qui stampe des facts**, `run` pour un **transform qui réécrit**. Aujourd'hui c'est ~à moitié respecté. Uniformiser réduit la charge cognitive (le nom dit si la passe mute ou non).

### 4.3 — `mod.rs` sans doc-module

Vérifier que **chaque** `mod.rs` a un `//!` décrivant la responsabilité du sous-arbre (la plupart l'ont, c'est une force du projet). Un `mod.rs` sans doc est une carte sans légende.

---

## 5. Ce qui est déjà bien (à préserver)

- Découpage **thématique** profond et cohérent (la consigne « split par thématique » est largement respectée).
- Doc-modules `//!` riches sur la plupart des fichiers.
- Séparation `error/msg/*` par famille, `hir_codegen/*` par responsabilité (alloc/mem/ops/exceptions/concurrency).

Ce rapport ne remet pas en cause l'organisation — il propose de **lisser** trois inconsistances (logique dans `mod.rs`, suffixe `_check`, `run`/`compute`) pour qu'un contributeur externe trouve un schéma **prévisible** partout.

---

## 6. Synthèse

| # | Constat | Action | Priorité |
|---|---------|--------|----------|
| 2 | logique dans `mod.rs` (≥300 prod) | convention « mod.rs = glue + run() » + sortir la logique | moyenne |
| 3 | profondeur 7 + `super::super` | audit `super::super::super`, ré-exports intermédiaires | basse |
| 4.1 | suffixe `_check` inconsistant | uniformiser (retirer, dossier le dit) | basse |
| 4.2 | `run`/`compute`/`check` mélangés | convention : `compute`=analyse, `run`=transform | basse |
| 4.3 | doc-module `//!` manquant ? | garantir 1 doc par `mod.rs` | basse |

**Cœur** : le point 2 (logique hors `mod.rs`) est le plus rentable pour la navigation. Les points de nommage (4.x) sont du polish à faire **avant** l'ouverture publique, quand renommer coûte peu (avant que des forks/PR externes ne référencent les chemins actuels).
