# Revue coercion de types / casts / widening — `sema`

> **Date** : 19 juin 2026
> **Thématique** : assignabilité, coercion numérique, `return_widening`, `CastKind` — exhaustivité et points de bascule signé/non-signé.
> **Sévérité** : correction (un cast erroné = valeur fausse ou troncation silencieuse) — moyenne à haute.
> **Risque de régression** : faible (durcissement d'exhaustivité + tests).

---

## 1. `CastKind` : surface restreinte, à border

**Variants** (`axle_hir`) : `Upcast`, `Downcast`, `IntWidening`, `IntTruncation`.

### Observation

Quatre kinds couvrent : up/downcast de classes et widening/truncation entière. **Manquent visiblement de l'enum** (donc traités ailleurs, ou implicites) :
- conversions **int ↔ float** (`i32 → f64`, `f64 → i32`),
- conversions **float width** (`f32 ↔ f64`),
- conversion **char ↔ int**.

Soit ces conversions passent par un autre mécanisme (coercion numérique implicite dans `numeric::coerce_numeric` côté codegen, ou un `Cast` avec un kind réutilisé), soit elles sont rejetées. **Point à clarifier** : où vit la décision « comment lowerer un `i32 → f64` » ? Si c'est dispersé entre `casts::lower` (codegen) et `coerce_numeric`, il y a un risque de **règles dédoublées** (sema décide une chose, codegen une autre).

### Recommandation

Cartographier **tous** les couples `(from, to)` numériques et vérifier qu'un seul endroit décide du kind LLVM (`sext`/`zext`/`trunc`/`fptosi`/`sitofp`/`fptrunc`/`fpext`). Idéalement : sema stampe le kind exact sur le `Cast`, codegen transcrit (contrat « sema décide, codegen transcrit »). Si codegen *re-décide* via `coerce_numeric`, c'est une violation du contrat à corriger.

---

## 2. Signedness des casts : couplage à `index_signedness`

### Le fait

Axle n'a **pas de scalaire non signé** (cf. `AXLE_MEMORY_SAFETY_INVARIANT_HARDENING` §1) : la non-signature est un **fait de flot** (`index_signedness` stampe `known_nonneg`). Codegen lit ce fait pour choisir `zext` vs `sext` et `ULT` vs `SLT` (cf. `emit_range_compare` : `(inclusive, both_bounds_nonneg) → ULE/SLE/ULT/SLT`).

### Risque

La correction d'un `IntWidening` d'une valeur « logiquement non signée » (ex. une longueur de tableau, un index) dépend de `index_signedness` ayant **correctement** stampé `known_nonneg`. Un faux **positif** (`known_nonneg = true` sur une valeur qui peut être négative) ⇒ `zext` au lieu de `sext` ⇒ une valeur négative devient un grand positif ⇒ **index hors borne / comparaison fausse**. Un faux négatif est seulement sous-optimal (sext de qqch toujours positif).

### Recommandation

1. **`index_signedness` doit être conservateur** : `known_nonneg = true` **seulement** sur preuve (littéral ≥ 0, `.length`, résultat d'un masque, borne de range non-négative). Tout doute ⇒ `false` (signé). Vérifier par lecture de `nonneg.rs`.
2. **Test de bascule** : fixture où une valeur potentiellement négative est utilisée en index/comparaison non signée attendue ⇒ vérifier que codegen émet `sext`/`SLT` (pas `zext`/`ULT`). C'est le test qui attrape un faux-positif `known_nonneg`.

---

## 3. `return_widening` : transform sans test (rappel)

`return_widening` widen les `return` numériques après validation du type de retour. **Aucun test inline** (cf. `AXLE_TEST_COVERAGE_GAPS` §1). Comme c'est un transform `⟂` dans le bloc de checks qui insère un `Cast`, un bug = mismatch `ret`/return-type attrapé tard par `module.verify()`. → ajouter un test « `return i32_expr` dans fn `i64` ⇒ `Cast(IntWidening)` inséré ».

---

## 4. `is_assignable_dyn` : `Error` absorbe — vérifier qu'il n'avale pas de vrais bugs

**Fichier** : `assignability/rules.rs`.

```rust
if matches!(from, HirType::Error) || matches!(to, HirType::Error) { return true; }
```

`Error` absorbe inconditionnellement (« un diagnostic a déjà tiré en amont »). C'est la bonne politique **à condition** qu'un `HirType::Error` n'apparaisse **jamais** sur un chemin où aucun diagnostic n'a été émis. Sinon, une assignation invalide impliquant un `Error` « fantôme » passerait silencieusement, et le `Error` se propagerait jusqu'à codegen (où `HirExprKind::Error → internal_err`).

### Recommandation

`assert_well_formed` (debug) devrait déjà vérifier qu'aucun `HirType::Error` ne survit dans un programme **accepté**. Confirmer cette assertion existe ; sinon l'ajouter : « un programme retourné `Ok` ne contient aucun `Error` ni type ni expr ». C'est le filet qui garantit que l'absorption d'`Error` ne masque jamais un vrai défaut.

---

## 5. Politique de nullable / unit : bien cadrée

Points **positifs** observés dans `is_assignable_dyn` :
- `null` (typé `Nullable(Unit)`) ne flue **que** dans un `Nullable<T>` — plus de coercion `null → non-nullable` (respecte l'invariant non-null-by-default).
- `Unit` a une absorption **dépendante du contexte** (`unit_verdict`).

Ces règles sont **explicites et centralisées** — modèle à préserver. Recommandation : s'assurer que chaque branche (`nullable_absorbs`, `unit_verdict`, `numeric_rank`) a un test ciblé (le nullable a probablement déjà des tests via `nullable-narrowing.md`).

---

## 6. Synthèse

| # | Constat | Risque | Action | Priorité |
|---|---------|--------|--------|----------|
| 1 | `CastKind` ne couvre pas int↔float/float-width | règles dédoublées sema/codegen | unifier : sema stampe le kind, codegen transcrit | moyenne |
| 2 | widening dépend de `known_nonneg` | faux-positif ⇒ index hors borne | `index_signedness` conservateur + test bascule | **haute** |
| 3 | `return_widening` sans test | mismatch ret tardif | test widen | moyenne |
| 4 | `Error` absorbe l'assignabilité | masque un bug si Error fantôme | assert « pas d'Error dans un programme Ok » | moyenne |
| 5 | nullable/unit | — | conserver + tests ciblés | basse |

**Cœur** : le point 2 — la sûreté des casts non-signés repose sur la rigueur conservatrice de `index_signedness`. C'est le maillon à tester en priorité.
