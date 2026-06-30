# Codegen bugs — Nullable & null-coalesce

**Date:** 2026-06-29

**Lens:** Deep bug hunt sur le lowering codegen des `T | null` (représentation
tagguée `{ i1, T }`), du `??` (null-coalesce), des diamants de contrôle
(`Ternary` / if-expr) et de la valeur `Range<T>`. Focus : correction du test
de nullité, court-circuit et coercition de largeur au merge du `??` vs. la
voie `match`, lecture de slot à mauvaise largeur, layout du struct range.
Périmètre : `hir_codegen/nullable.rs`, `expr/diamond.rs`, `expr/range_value.rs`,
`expr/control.rs`. Aucune modification de code — consolidation/audit seul.

---

## Résumé

La représentation tagguée `{ i1 present, T value }` (nullable.rs +
`types.rs:179`) et la voie `??` (`control.rs::null_coalesce`) sont **saines** :
sema peyle exactement un `Nullable<T>` (`check_null_coalesce`,
`hir_builder/expr/mod.rs:261-262`) donc `result_ty == inner T`, et
`extract_value` rend déjà la bonne largeur côté `lhs` ; le `rhs` (élargissable)
est réconcilié par `coerce_numeric` (`control.rs:89`). L'asymétrie
`coerce_numeric(rhs)` sans `coerce_numeric(live_lhs)` est donc **justifiée**,
pas un bug.

Le vrai défaut est ailleurs et il est **structurel** : la réconciliation de
largeur numérique entre branches n'est faite **ni en sema ni en codegen** pour
`Ternary` (if-expr) et pour `match`-expression, alors qu'elle l'est partout
ailleurs (args d'appel, ctor, var-decl, `return`, `??`). Sema accepte des bras
de largeurs numériques différentes sans insérer de cast (`AssignContext::
TernaryBranch` / `MatchArm` = « both-numeric », cf.
`assignability/mod.rs:117-128` + test `ternary_accepts_loose_numeric_either_
direction:383`), et `lower_branch_expr` / `match_expr` n'appellent jamais
`coerce_numeric`. Conséquence :

- **Ternary** : `both_branches_phi` détecte le mismatch et renvoie un
  `internal_err` → le compilateur **refuse un programme accepté par sema** (S2).
- **match** : `build_store` d'une valeur d'une largeur dans une alloca d'une
  autre largeur (pointeurs opaques → **aucun contrôle de type LLVM**) →
  débordement de pile ou lecture des bits hauts non initialisés → **miscompile
  silencieuse / corruption de pile** (S1).

S'y ajoute une responsabilité mal placée en sema : le type résultat d'un
ternaire/`match` est `then.ty` / `arms[0].ty` et non la **promotion** des bras
(`promote_numeric`), si bien que même en ajoutant la coercition codegen, un
`cond ? i32 : f64` resterait sémantiquement faux (résultat typé `i32`).

---

## Findings

### [S1-001] `match_expr` stocke chaque corps de bras sans coercition de largeur → corruption de pile / lecture garbage
**Fichier :** `crates/axle_codegen/src/hir_codegen/expr/match_expr.rs:81-88`
(alloca `merge_alloca` ligne 36, type `llvm_result_ty` = `map(result_ty)`
ligne 24 ; `result_ty` = type du **premier** bras, cf. sema
`hir_builder/expr/ctrl/match_expr/mod.rs:66-69`).

```rust
let body_val = cg.lower_expr(&arm.body)?;
if !cg.current_block_is_terminated() {
    cg.mcg.builder.build_store(merge_alloca, body_val)?;   // ← aucune coercion
    cg.mcg.builder.build_unconditional_branch(merge_bb)?;
}
```

**Chaîne de déclenchement (confirmée) :**
- Sema accepte des bras de largeurs numériques distinctes sans normaliser :
  `AssignContext::MatchArm` est « both-numeric / User↔User / Unit » et
  **n'insère aucun cast** (`hir_builder/expr/ctrl/match_expr/mod.rs:73-78`,
  `assignability/mod.rs:125-128`). `wrap_implicit_widening` n'est jamais
  appelé sur un corps de bras (grep exhaustif : seuls args d'appel/ctor,
  var-decl/assign et `return` le reçoivent).
- `result_ty` (= type du 1er bras) fixe la largeur de l'alloca.
- Un bras ultérieur d'une autre largeur stocke une valeur de taille ≠ taille de
  l'alloca. Avec les **pointeurs opaques** (`types.rs` mappe tout pointeur en
  `ptr`), `build_store` ne vérifie pas le type du pointee → LLVM accepte.

**Deux issues, toutes deux fatales :**
- `match x { 0 => a_i64, _ => b_i32 }` : alloca `i64` (8 o), le bras `i32`
  stocke 4 o → bits hauts non initialisés → `build_load i64` (ligne 124) lit
  du **garbage** → valeur fausse silencieuse.
- `match x { 0 => a_i32, _ => b_i64 }` : alloca `i32` (4 o), le bras `i64`
  stocke 8 o → **débordement de 4 octets sur la pile** (clobber d'une slot
  adjacente) → corruption mémoire.

**Sévérité :** S1 — corruption de pile / miscompile silencieuse sur un
programme accepté par sema. Pire que la voie ternaire car non interceptée.

**FIX :** réconcilier la largeur avant le store, comme `??` le fait pour son
`rhs` :
```rust
let body_val = cg.lower_expr(&arm.body)?;
if !cg.current_block_is_terminated() {
    let body_val = super::numeric::coerce_numeric(cg, body_val, result_ty)?;
    cg.mcg.builder.build_store(merge_alloca, body_val)?;
    ...
}
```
**Mais** voir [RESP-001] : `result_ty` doit d'abord être la **promotion** des
bras côté sema, sinon `cond f64` se fait tronquer en `i32` (lossy).
*(à confirmer end-to-end via un sample `match` à bras de largeurs mixtes — la
chaîne sema↔codegen est tracée et cohérente, reste à matérialiser le `.axle`.)*

---

### [S2-001] `lower_branch_expr` n'applique pas `coerce_numeric` → ternaire à bras de largeurs différentes refusé par codegen
**Fichier :** `crates/axle_codegen/src/hir_codegen/expr/diamond.rs:120-142`
(spécifiquement ligne 138 : seul `coerce_nullable_boundary` est appliqué, jamais
`coerce_numeric`).

```rust
let val = cg.lower_expr(expr)?;
if cg.current_block_is_terminated() { return Ok((None, None)); }
// MANQUE : let val = numeric::coerce_numeric(cg, val, result_ty)?;
let val = nullable::coerce_nullable_boundary(cg, result_ty, val)?;   // ← seul
```

**Chaîne de déclenchement (confirmée) :**
- Sema `ternary` (`hir_builder/expr/ctrl/mod.rs:73-80`) accepte les deux bras
  via `is_assignable_in(t.ty, e.ty, TernaryBranch)` (« both-numeric », **les
  deux directions** — test `assignability/mod.rs:383` :
  `is_assignable(&I64, &I32, TernaryBranch)` == true), pose
  `result_ty = t.ty.clone()` et **n'insère aucun cast**.
- Donc `cond ? a_i32 : b_i64` (ou l'inverse) est accepté, `result_ty` = type du
  bras *then*, l'autre bras garde sa largeur native.
- Au merge, `both_branches_phi` (`diamond.rs:70-75`) détecte
  `tv.get_type() != ev.get_type()` et renvoie
  `internal_err(msg::diamond_type_mismatch(...))`.

**Effet :** le compilateur émet une erreur interne sur du code que sema a
validé — une **divergence sema↔codegen** (CONV-001 : la décision de largeur
n'est ni stampée par sema ni réconciliée par codegen). Non silencieux (erreur
typée, pas de panic), mais c'est un programme légal qui ne compile pas.

**Sévérité :** S2 — miscompilation au sens « refus de compiler un programme
accepté ». (Ne dégénère pas en corruption car le garde-fou
`diamond_type_mismatch` l'intercepte — c'est la voie ternaire qui « sauve » par
chance ce que la voie match laisse passer.)

**FIX :** insérer `coerce_numeric` avant `coerce_nullable_boundary` dans
`lower_branch_expr`, exactement comme `var_decl.rs:48-49` :
```rust
let val = crate::hir_codegen::numeric::coerce_numeric(cg, val, result_ty)?;
let val = crate::hir_codegen::nullable::coerce_nullable_boundary(cg, result_ty, val)?;
```
Sous réserve de [RESP-001] (promotion du `result_ty` en sema).

---

### [S3-001] `into_int_value()` panique-able sur la condition / le scrutinee
**Fichiers :**
- `diamond.rs` (via `control.rs::lower_diamond:123`) : `cg.lower_expr(cond)?.into_int_value()`.
- `match_expr.rs:74` (guard), `:314,:339,:375,:393` (`pattern_matches` /
  `match_int_eq` / `match_int_range` / `match_const_eq` / `coerce_to_int_type`)
  : `scrutinee.into_int_value()` / `lower_expr(...)?.into_int_value()`.

`into_int_value()` (inkwell) **panique** si la valeur n'est pas une `IntValue`.
La voie `null_coalesce` (`control.rs:49-54`) traite, elle, le cas non-pointeur
par un `match` + `internal_err(NULL_COALESCE_LHS_NOT_PTR)` (CONV-023 respecté) ;
les voies ternaire/match s'appuient sur un `into_*_value` nu.

**Atténuation :** sema garantit `cond : Bool` (`ternary_cond_not_bool`) et
`guard : Bool`, et une erreur sema **abort avant codegen**, donc en pratique
non atteignable. C'est néanmoins un point de panique latent (CONV-023) — une
régression sema (nœud `Ternary`/guard non-bool atteignant codegen) ferait
**paniquer le compilateur** plutôt que remonter un diagnostic typé.

**Sévérité :** S3 — défensif. **FIX :** remplacer par un `match` sur
`BasicValueEnum::IntValue(i) => i, _ => Err(internal_err(...))` (même patron que
`null_coalesce`).

---

### [S3-002] Double-nullable : `live_lhs` pointeur vs φ struct dans `null_coalesce`
**Fichier :** `control.rs:39-60` + `:94-107`.

Si `lhs.ty == Nullable(Nullable(T))` (T value-primitive), alors
`is_tagged_nullable(&lhs.ty)` est **false** (l'inner `Nullable(T)` n'est pas un
inner taggable — `classify.rs:289-291`), donc on prend la voie pointeur :
`live_lhs` = pointeur opaque. Mais `result_ty` = `Nullable(T)` (un cran peylé,
`hir_builder/expr/mod.rs:262`) = struct tagguée `{ i1, T }`, d'où
`ty = map(result_ty)` = struct. Le `phi.add_incoming(&[(&live_lhs=ptr, ...)])`
mêlerait un pointeur et un type struct → `verify()` rejette.

**Atténuation :** le double-`Nullable` (`T | null | null`) est très
probablement normalisé/interdit en amont par sema. **(à confirmer** — non
reproduit ; dépend de la politique d'absorption nullable de
`assignability`/`type_propagate`.) Si la normalisation existe, finding nul.

**Sévérité :** S3 — edge case, gated par une invariante sema non vérifiée ici.

---

### Vérifié sain (pas de bug)

- **`nullable::coerce_nullable_boundary`** (nullable.rs:46-85) — dispatch sur la
  forme LLVM : `StructValue` → identité, `PointerValue` → `null` littéral
  `{ false, undef }`, scalaire → `{ true, v }`. L'hypothèse « un pointeur ⇒
  c'est le littéral `null` » tient car l'inner taggable est forcément un
  value-primitive (`classify.rs:289`), donc un `T` non-null arrive en
  Int/Float, jamais en pointeur. Commentaire (l.34-45) cohérent avec le code.
- **`present_flag` / `extract_value`** (nullable.rs:91-121) — `extract_value`
  remonte un `internal_err(NULLABLE_TAGGED_NOT_STRUCT)` sur non-struct (CONV-023
  OK) ; `present_flag` rend `None` (le `??` le convertit en `internal_err`,
  control.rs:41).
- **`null_coalesce`** (control.rs:20-108) — voie tagguée et voie pointeur
  correctes ; `result_ty == inner T` ⇒ `live_lhs` (= `extract_value`) déjà à la
  bonne largeur ⇒ pas besoin de `coerce_numeric` côté lhs ; gestion de la mort
  du `rhs` (`branch_if_live`) correcte (régression couverte par le test
  `null_coalesce_rhs_returns_verifies`).
- **`range_value::range_binary` + `try_const_range`** (range_value.rs) — les
  deux bornes passent par `coerce_numeric(_, elem_ty)` (l.36/38) **avant** le
  test const-fold, donc `lo.get_type()/hi.get_type()` (l.100) valent `elem_ll` :
  le `const_named_struct` (l.103) reproduit bit-pour-bit le `struct_ty` runtime
  `[elem_ll, elem_ll, bool_ll]` (l.33). Layout `{ start, end, i1 inclusive }`
  cohérent ; échec de `build_load` remonté en `internal_err` (l.79). Sain.
- **`diamond::seal_branches_with_phi`** (diamond.rs:37-113) — gestion exhaustive
  des 4 combinaisons live/dead, `require_branch_exit` → `internal_err` au lieu
  d'un `expect` (CONV-023 OK). Le raccourci `tv == ev ⇒ return tv` (l.78) n'est
  vrai que pour une même valeur SSA (constantes / valeur dominante), donc sain.
- **`Span::dummy()`** n'apparaît que dans les `#[cfg(test)]` (diamond.rs /
  match_expr.rs / sema tests) — CONV-024 respecté (dummy réservé aux tests).
- Tous les fichiers du périmètre sont < 450 lignes prod (CONV-017 OK).

---

## Responsabilités mal placées

### [RESP-001] Le type résultat de ternaire/`match` devrait être la *promotion* des bras, pas `then`/`arms[0]`
**Fichiers sema :** `hir_builder/expr/ctrl/mod.rs:80` (`let ty = t.ty.clone();`),
`hir_builder/expr/ctrl/match_expr/mod.rs:66-69` (`ty = arms[0].body.ty`).

La règle d'assignabilité « both-numeric » accepte `i32`↔`f64`, `i64`↔`i32`,
etc. (les deux directions), mais le **type résultat** est figé au bras `then`
/ premier bras. Pour `cond ? i32 : f64`, le résultat *devrait* être `f64`
(promotion, comme `promote_numeric` l'impose déjà pour l'arithmétique,
`assignability/mod.rs:194`), or il est typé `i32`. Conséquence : même après
correction codegen [S1-001]/[S2-001], coercer le bras `f64` vers `result_ty=i32`
serait une **troncature lossy silencieuse**, et `is_assignable(F64→I32)` est
pourtant rejeté ailleurs (test `float_to_int_rejected_in_every_context:391`) —
incohérence : la voie ternaire/match laisse passer une perte que tous les autres
contextes interdisent.

**Bon placement :** sema devrait (a) calculer `result_ty = promote_numeric(bras)`
puis (b) `wrap_implicit_widening` chaque bras vers ce type promu — exactement le
patron de `return_widening.rs`. Codegen redeviendrait un pur transcripteur
(CONV-001) et `lower_branch_expr` / `match_expr` n'auraient **rien** à coercer.
C'est l'option conforme au contrat « sema decides, codegen transcribes ».
L'alternative (coercion codegen, [S1-001]/[S2-001]) ne corrige que le cas
même-famille (int↔int) et laisse le cas int↔float faux.

### [RESP-002] La réconciliation de largeur de branche est éparpillée et incohérente
La largeur numérique au franchissement d'une frontière de flux est traitée par
**trois mécanismes** différents selon le site :
- cast sema stampé (`wrap_implicit_widening`) : args d'appel/ctor, var-decl,
  assign, `return` (+ tail).
- coercion codegen (`coerce_numeric`) : `??` rhs (`control.rs:89`), bornes de
  range (`range_value.rs:36/38`, `loops/range.rs`), opérandes arith/cmp,
  assign (`assignment/assign.rs`), patterns de range/const (`match_expr.rs`
  `coerce_to_int_type` — mais **pas** le corps de bras).
- **rien** : corps de bras `match`, bras de ternaire.

Cette dispersion est précisément le canal de drift que CONV-001 cherche à
fermer. Les deux trous (`match` body, ternaire arm) sont les seuls sites de
« valeur de branche » non couverts. Idéalement : un **unique** point — la passe
sema de widening étendue aux bras de ternaire/match (RESP-001) — au lieu de
rajouter un 2e `coerce_numeric` codegen qui perpétue la dispersion.

---

## Doublons

- **Coercion nullable au boundary** : la séquence « `coerce_numeric` puis
  `coerce_nullable_boundary` » est dupliquée à l'identique dans
  `stmt/var_decl.rs:48-49` et `:63-64`. C'est le patron *correct* de référence ;
  `lower_branch_expr` (diamond.rs:138) en est une copie **incomplète** (il omet
  le `coerce_numeric`). À unifier : un helper `coerce_to_slot(cg, ty, v)` =
  `coerce_nullable_boundary(ty, coerce_numeric(v, ty))` réutilisé par var-decl,
  diamond, match, et la voie return — supprimerait l'asymétrie de [S1-001]/
  [S2-001] par construction.
- **`coerce_nullable_boundary`** est par ailleurs déjà le point unique appelé
  par var-decl (×2), `return` (exit.rs:209), `casts.rs:48` (`NullableWrap`) et
  diamond — pas de duplication de logique, seulement d'**ordonnancement** (le
  `coerce_numeric` qui doit le précéder est tantôt présent, tantôt absent).
- **`into_int_value()` nu** : motif répété (cond ternaire, scrutinee/guard/
  bornes match) là où `null_coalesce` utilise le motif sûr `match + internal_err`
  — voir [S3-001]. Candidat à un helper `as_int_or_internal(cg, v)`.
- Aucune duplication de constante/label/ABI détectée dans le périmètre (labels
  `LL_NULLABLE_*`, `LL_RANGE_*`, `LL_IFX_*`, `LL_MATCH_*` passent tous par
  `labels::` — CONV-006 OK ; messages via `error::msg::*` — CONV-008 OK).

---

## Synthèse priorisée

| # | Sév. | Fichier:ligne | Bug | Fix |
|---|------|---------------|-----|-----|
| S1-001 | 🔴 S1 | `match_expr.rs:81-88` | bras `match` de largeurs num. ≠ → store sans coercion dans une alloca d'autre taille (ptr opaque, non vérifié) → débordement de pile / lecture garbage | `coerce_numeric(body_val, result_ty)` avant store + RESP-001 |
| S2-001 | 🟠 S2 | `diamond.rs:138` | ternaire de largeurs num. ≠ → `coerce_nullable_boundary` sans `coerce_numeric` → `both_branches_phi` `internal_err` → refus d'un programme valide | ajouter `coerce_numeric(val, result_ty)` (patron var_decl) + RESP-001 |
| RESP-001 | 🟠 S2 | `ctrl/mod.rs:80`, `match_expr/mod.rs:66` | type résultat = bras then/0 au lieu de `promote_numeric` → int↔float toujours faux même après coercion | sema : `promote_numeric` + `wrap_implicit_widening` des bras (patron `return_widening`) |
| S3-001 | 🟡 S3 | `control.rs:123`, `match_expr.rs:74,314,339,375,393` | `into_int_value()` nu = panique latente (CONV-023) si nœud non-int atteint codegen | `match + internal_err` (patron `null_coalesce`) |
| S3-002 | 🟡 S3 | `control.rs:39-60` | double-nullable `T|null|null` : `live_lhs` ptr vs φ struct → `verify()` reject | (à confirmer normalisation sema ; sinon refuser en amont) |

**Verdict :** BLOCKED — 1 S1 (corruption/miscompile match) + 1 S2 (refus
ternaire) + 1 responsabilité mal placée S2 (type résultat). La voie `??` et la
représentation tagguée sont saines ; le défaut est la réconciliation de largeur
de **branche** absente pour ternaire et match, et mal placée (codegen au lieu de
sema). Correction recommandée : étendre la passe de widening sema aux bras de
ternaire/match (ferme le drift par construction, conforme CONV-001), plutôt que
de rajouter un `coerce_numeric` codegen qui ne couvre pas le cas int↔float.

**Confiance :** chaînes sema↔codegen tracées et confirmées sur le code
(assignabilité « both-numeric » testée `assignability/mod.rs:383`, absence de
`wrap_implicit_widening` sur les bras confirmée par grep exhaustif des sites
d'appel). Les `(à confirmer)` portent uniquement sur la matérialisation d'un
`.axle` reproducteur et sur la politique de double-nullable.
