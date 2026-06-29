# Codegen — Operators, Casts & Numeric Audit

**Date:** 2026-06-29

**Scope (read fully):**
- `crates/axle_codegen/src/hir_codegen/ops/mod.rs` (bitwise + unary, 238 l)
- `crates/axle_codegen/src/hir_codegen/ops/arith.rs` (arith dispatch + div guards, 365 l)
- `crates/axle_codegen/src/hir_codegen/ops/cmp.rs` (comparison, 430 l)
- `crates/axle_codegen/src/hir_codegen/ops/float_intrinsic.rs` (libm `@llvm.*`, 66 l)
- `crates/axle_codegen/src/hir_codegen/ops/vector_div_guard.rs` (lane-wise div guard, 123 l)
- `crates/axle_codegen/src/hir_codegen/expr/casts.rs` (cast matrix, 463 l incl. ~217 l inline tests)
- `crates/axle_codegen/src/hir_codegen/expr/numeric.rs` (operand coercion, 142 l)
- `crates/axle_codegen/src/hir_codegen/expr/diamond.rs` (2-way phi diamond, 142 l)

Context read: `.claude/docs/codegen/types/type-mapping.md`, `.claude/docs/sema/transforms/arithmetic-folds.md`, `CONVENTIONS.md` (CONV-001/006/008/015/016/017/020..024).

Audit mode: consolidation only — no edits, no Bash, no branch switch. Read + report.

---

## Résumé

| Sévérité | Count | Verdict |
|---|---|---|
| **S1** (miscompile / memory) | **0** | aucun bug de correction actif trouvé |
| **S2** (logic / arch) | **1** | dette d'architecture latente sur la signedness scalaire |
| **S3** (convention / debt / dup / oversized) | **5** | duplication INT_MIN, messages de panic non centralisés, chemin d'import divergent, cmp.rs proche du cap |
| **S4** (naming / idiom) | **4** | labels réutilisés, stems inline, faux positif de taille casts.rs |

**Verdict global : APPROVED with debt.** La sélection d'instructions (signed vs unsigned `div`/`rem`/`shift`, prédicats de comparaison, matrice de casts, intrinsics float, fast-math) est **correcte et cohérente sous le système de types actuel** (Axle n'a que des entiers signés + `i1` + `char` non-négatif). Aucune miscompilation présente. Le point saillant est *architectural* : la signedness **scalaire** est une hypothèse codée en dur, pas un fait stampé lu depuis le HIR — alors que la signedness **vectorielle** est correctement stampée (`HirType::Vec { signed }`). Cette asymétrie est le seul levier de miscompilation silencieuse, et il ne se déclenche que le jour où un type entier non signé est ajouté.

Conformité hard-rules sur le périmètre : **0** `.unwrap()` prod (CONV-021 OK), **0** `panic!/unreachable!/todo!` prod (CONV-023 OK ; le seul `debug_assert_eq!` en `reinterpret` casts.rs:213 est autorisé), **0** `Span::dummy()` prod (CONV-024 OK), labels via `labels::*` (CONV-006 OK), pas de `format!` multi-ligne sur site de diagnostic `CodegenError` (CONV-008 OK).

---

## Findings

### S2 — Logique / Architecture

#### [S2-01] La signedness **scalaire** est une hypothèse codée en dur, pas un fait stampé (asymétrie avec le chemin vectoriel)

**Sites :**
- `ops/arith.rs:195-207` — `arith_int(...)` appelle `build_int_op(&cg.mcg.builder, op, l, r, true)` : le dernier argument `signed` est **littéralement `true`**, pas un champ lu sur le HIR.
- `ops/cmp.rs:118-124` — `scalar_cmp` choisit en dur `IntPredicate::SLT / SLE / SGT / SGE` pour les comparaisons d'ordre entières.
- `expr/casts.rs:75-106` — `match_int_width` n'émet jamais de `zext` sauf pour `i1` ; tout autre élargissement est `sext`. La même hypothèse « tout scalaire est signé, seul `i1` zero-extend ».
- `expr/numeric.rs:50-69` — `coerce_to_float` émet toujours `build_signed_int_to_float` (sitofp), jamais uitofp.

**Contraste (chemin correct) :** `ops/arith.rs:121-147` (`arith_vector`) et `ops/vector_div_guard.rs:21-89` lisent `signed: bool` propagé depuis `HirType::Vec { signed, .. }` (arith.rs:44). Le chemin vectoriel choisit `sdiv/srem` vs `udiv/urem` (arith.rs:105-108) **à partir d'un fait stampé** ; le chemin scalaire le choisit à partir d'un invariant global.

**Analyse :** ce n'est **pas** une violation de CONV-001 au sens du watchdog (aucune fonction codegen ne prend `&HirExpr` pour dériver un fait ; `arith_int`/`scalar_cmp` prennent des `IntValue`/`HirType`). Et ce n'est **pas** une miscompilation actuelle : le système de types Axle ne contient que des scalaires signés (`i8/i16/i32/i64`), plus `i1` (`zext`) et `char` (i32 codepoint, toujours `< 2^31`, donc `sext == zext` sur les valeurs valides). Sous cet invariant, `sdiv`/`SLT`/`sext`/`sitofp` sont tous corrects.

**Le risque :** le commentaire `numeric.rs:112-121` documente honnêtement la dette (« a new unsigned scalar would have to be carried as a stamped per-operand witness (as the index/range model already does) rather than re-derived from width here »). Mais les **vrais sites-mines** sont `arith.rs:206` (`signed=true`) et `cmp.rs:118-124` (prédicats signés), pas le commentaire. L'invariant de l'audit — « signedness/width toujours honorée depuis le stamp » — **tient pour les vecteurs, pas pour les scalaires**. Le jour où un `byte`/`u32` arrive, ces deux sites émettent silencieusement `sdiv`/`SLT` sur des valeurs non signées → miscompilation sans diagnostic (le cas le plus coûteux décrit par CONV-001).

**Fix (préventif, à activer le jour où un scalaire non signé est introduit) :** porter une signedness par-opérande stampée sur le nœud HIR arithmétique/comparaison (modèle déjà en place pour `idx_signedness`, cf. `mem/index/gep.rs` cité par CONV-001), et faire lire `arith_int` / `scalar_cmp` ce champ au lieu de `true` / des prédicats `S*` figés. Aligner le scalaire sur le vectoriel, pas l'inverse.

---

### S3 — Convention / Dette / Duplication / Taille

#### [S3-01] Duplication du calcul de la constante `INT_MIN` width-correcte

**Sites identiques :**
- `ops/arith.rs:271-276` :
  ```
  let int_min_u64: u64 = if width >= 64 { 1u64 << 63 } else { 1u64 << (width - 1) };
  ```
- `ops/vector_div_guard.rs:60-65` : exactement le même bloc (sur `width = elem.get_bit_width()`).

Les deux servent le même garde `INT_MIN / -1` (scalaire vs lane-wise). C'est la même règle bit-level dupliquée. Un changement (ex. support d'un width exotique) doit toucher deux endroits.

**Fix :** extraire un helper `fn int_min_u64(width: u32) -> u64` (dans un module partagé des gardes de division, p.ex. à côté de `emit_runtime_guard`, ou dans `axle_codegen::labels`/un util numérique). `arith_int` (scalaire) et `vector_div_guard` le consomment.

#### [S3-02] Messages de panic runtime non centralisés (pas de SSOT, phrasé quasi-dupliqué)

**Sites (string literals inline passés au dernier paramètre de `emit_runtime_guard`) :**
- `ops/arith.rs:296-297` — `"signed division: divisor is zero or operands trigger INT_MIN / -1 overflow"`
- `ops/arith.rs:362` — `"float division: divisor is zero"`
- `ops/vector_div_guard.rs:40` — `"vector float division: a lane divisor is zero"`
- `ops/vector_div_guard.rs:54-55` — `"vector unsigned division: a lane divisor is zero"`
- `ops/vector_div_guard.rs:85-86` — `"vector signed division: a lane divisor is zero or triggers INT_MIN / -1 overflow"`

Ce sont des messages **runtime** (gravés dans le binaire via `axle_panic_msg`), pas des `CodegenError` — donc strictement hors champ de CONV-008 (qui vise `error::msg::*` / `SemanticError::*`). Mais c'est exactement le type de drift que CONV-008 combat : 5 chaînes, phrasé scalaire/vectoriel quasi-dupliqué (« divisor is zero … INT_MIN / -1 overflow »), tracées par `track_hardcoded_strings.sh`. Un changement de wording oblige à chasser chaque copie.

**Fix :** une petite table `guard_msg::{ SIGNED_DIV, FLOAT_DIV, VEC_FLOAT_DIV, VEC_UNSIGNED_DIV, VEC_SIGNED_DIV }` (ou des `const &'static str`) co-localisée avec `emit_runtime_guard`. Les sites passent la constante au lieu d'un littéral.

#### [S3-03] Chemin de module divergent pour le **même** `emit_runtime_guard`

- `ops/arith.rs:259` : `use crate::hir_codegen::runtime_call::emit_runtime_guard;`
- `ops/vector_div_guard.rs:27` : `use crate::hir_codegen::runtime::call_builder::emit_runtime_guard;`

Deux chemins d'import pour ce qui est, selon toute vraisemblance, la même fonction (re-export d'alias) **(à confirmer)**. Si c'est bien le même symbole, choisir **un** chemin canonique et l'utiliser partout (lisibilité, et évite l'impression qu'il existe deux émetteurs de garde). Si ce sont deux fonctions distinctes, c'est un drift réel sur la « forme d'abort » des gardes de division — à unifier.

#### [S3-04] `ops/cmp.rs` = 430 lignes **de production** (aucun module de test inline) — proche du cap CONV-017

Contrairement à `casts.rs` (cf. S4-03), `cmp.rs` n'a pas de `#[cfg(test)] mod tests` : les 430 lignes sont toutes de la production, à 20 du plafond de 450. Deux helpers forment une sous-responsabilité cohérente et auto-contenue :
- `cmp_nullable` (`cmp.rs:153-241`, ~88 l) — comparaison sur `Nullable<value-primitive>` tagué `{ i1, T }`.
- `cmp_string_nullable` (`cmp.rs:360-430`, ~70 l) — comparaison `string | null`.

**Fix (préventif) :** extraire ces deux (et `cmp_strings`/`string_equals`) vers `ops/cmp/nullable.rs` + `ops/cmp/strings.rs`, laissant `cmp.rs` sur le cœur numérique/pointeur/enum (le dispatcher `cmp` + `scalar_cmp` + `cmp_pointers`). Découpe par taxonomie de langage (CONV-018), avant de franchir le cap.

#### [S3-05] `match (&lhs.ty, &rhs.ty)` dans `cmp_nullable` re-dérive la nullabilité opérande par opérande

`ops/cmp.rs:164-172` matche sur `(&lhs.ty, &rhs.ty)` pour identifier le côté nullable, alors que le dispatcher dispose déjà de `unified_ty` (sema-stamped). Ce n'est **pas** une violation CONV-002 (le match porte sur `.ty`/`HirType`, pas `.kind`/`HirExprKind`), et lire le type est légitime (le type est autoritaire, pas un « fait de forme »). Noté pour cohérence : le reste de `cmp` lit `unified_ty` ; ces deux helpers lisent les types par-opérande. Acceptable en l'état ; à garder en tête si jamais `unified_ty` et les types par-opérande divergeaient (monomorphisation). **Sévérité basse — informational.**

---

### S4 — Naming / Idiome

#### [S4-01] Label `LL_NULLABLE_IS_NULL` réutilisé pour des SSA values distinctes

`ops/cmp.rs:213-239` : `build_and`, `build_or`, `build_not`, `build_select` (au moins 6 valeurs distinctes) portent **toutes** le label `labels::LL_NULLABLE_IS_NULL`. De même `labels::LL_NULLABLE_STREQ` est réutilisé pour `cmp_bb`, le phi et le bloc merge (`cmp.rs:400-422`). Aucune incidence de correction (les labels sont cosmétiques), mais les dumps IR (`--emit=llvm`) deviennent trompeurs (plusieurs valeurs « nullable.is_null »). Envisager des labels dédiés (`LL_NULLABLE_BOTH_PRESENT`, `LL_NULLABLE_NEITHER`, `LL_NULLABLE_SELECT`, …) via factories `labels::*`.

#### [S4-02] Stems d'intrinsics inline dans `float_intrinsic.rs`

`ops/float_intrinsic.rs:25-33` — `intrinsic_stem` mappe `IntrinsicLowering` → `"sqrt"/"fabs"/"floor"/"ceil"/"trunc"`. Ce sont les noms LLVM canoniques (mappés 1:1 depuis l'enum), passés ensuite à la factory `labels::ll_float_unary_intrinsic`. Acceptable, mais les stems eux-mêmes restent des littéraux ; ils pourraient être des `const` (ou la factory pourrait prendre l'enum directement). Idiome mineur.

#### [S4-03] Faux positif de taille sur `casts.rs` (463 ≠ production)

Le brief liste « casts 463 → review/split ». **Clarification :** `expr/casts.rs` fait 463 lignes *totales* mais les lignes ~246-463 (~217 l) sont un module `#[cfg(test)] mod tests`. CONV-017 exclut explicitement les modules de test inline ; la production ≈ 245 l, **bien sous** le cap de 450. **Aucun découpage requis.** (Le vrai candidat au découpage est `cmp.rs`, cf. S3-04, qui est 100 % production.)

#### [S4-04] Passthroughs tolérants dans `numeric.rs` (idiome défensif — OK, noté)

`coerce_numeric` (numeric.rs:42), `coerce_to_float` (numeric.rs:67), `coerce_to_int` (numeric.rs:85-87) renvoient `Ok(v)` inchangé sur opérande non numérique, en déléguant la détection du mismatch au `into_*_value` ultérieur. C'est documenté et intentionnel (chemins sema tolérants). Pas un bug ; à conserver, mais c'est le genre de filet qui peut masquer un mismatch en cas de régression sema. Informational.

---

## Doublons

| # | Doublon | Sites | Action |
|---|---|---|---|
| 1 | Calcul `INT_MIN` width-correct (`if width>=64 {1<<63} else {1<<(width-1)}`) | `arith.rs:271-276` ≡ `vector_div_guard.rs:60-65` | helper `int_min_u64(width)` partagé (S3-01) |
| 2 | Phrasé des messages de garde de division (`"… divisor is zero … INT_MIN / -1 overflow"`) | `arith.rs:296-297` & `vector_div_guard.rs:85-86` (+ variantes float/unsigned) | table `guard_msg::*` (S3-02) |
| 3 | Forme du garde `INT_MIN/-1` : compare `r==-1` ∧ `l==INT_MIN`, OR avec `r==0` | scalaire `arith.rs:278-285` vs lane-wise `vector_div_guard.rs:69-82` | structurellement parallèle (intentionnel : scalaire vs vectoriel). **Pas** à fusionner — les types diffèrent (`IntValue` vs `VectorValue`). Garder, mais factoriser la constante (doublon #1). |
| 4 | Table op→builder int/float | `arith.rs:72-110` (`build_float_op`/`build_int_op`) | **Déjà** correctement centralisée : scalaire et vectoriel passent par la même table générique sur `IntMathValue`/`FloatMathValue`. **Exemplaire** — aucune action. |
| 5 | Réconciliation de width int | `casts.rs:86-106` (`match_int_width`) lue par casts **et** `numeric.rs:88` (`coerce_to_int`) | **Déjà** centralisée en un seul point (`ProgramCodegen::match_int_width`). **Exemplaire** — aucune action. |

Note positive : les tables d'opcodes (`build_int_op`/`build_float_op`) et la réconciliation de width (`match_int_width`) sont **déjà** des SSOT propres partagés scalaire/vectoriel/cast — exactement le modèle attendu. La duplication restante est mineure (constante INT_MIN, messages).

---

## Fichiers trop longs / découpage

| Fichier | Lignes totales | Lignes production | vs cap 450 | Verdict |
|---|---|---|---|---|
| `expr/casts.rs` | 463 | ~245 (tests inline ~217) | OK | **Pas de découpage** (faux positif, S4-03) |
| `ops/cmp.rs` | 430 | **430 (100 % prod)** | 20 sous le cap | **Découpe préventive** : extraire `cmp_nullable` + `cmp_string_nullable` + `cmp_strings`/`string_equals` vers `ops/cmp/{nullable,strings}.rs` (S3-04) |
| `ops/arith.rs` | 365 | ~365 | OK | RAS (cohérent : dispatch + tables + gardes div) |
| `ops/mod.rs` | 238 | ~236 | OK | RAS |
| `expr/numeric.rs` | 142 | ~122 | OK | RAS |
| `expr/diamond.rs` | 142 | 142 | OK | RAS — propre, bien commenté, gestion exhaustive des 3 formes de phi |
| `ops/vector_div_guard.rs` | 123 | 123 | OK | RAS |
| `ops/float_intrinsic.rs` | 66 | 66 | OK | RAS |

Seul `cmp.rs` justifie une action (préventive). `casts.rs` est un faux positif du comptage brut.

---

## Centralisation / SSOT

**Conforme :**
- **Labels LLVM (CONV-006)** : tous via `labels::LL_*` / `labels::ll_*()` — `ll_fptosi_sat_intrinsic` (casts.rs:149), `ll_float_unary_intrinsic` (float_intrinsic.rs:46), `ll_reduce_or_i1_intrinsic` (vector_div_guard.rs:92). Aucun `format!("label.{}", …)` inline trouvé.
- **Symboles ABI (CONV-005)** : `cmp.rs:332` passe par `stdlib_symbol::mangle(mod_path::TEXT, stdlib_text::STRING_EQUALS)` — aucun littéral `__axle_*` inline.
- **Messages de diagnostic codegen (CONV-008)** : `msg::DOWNCAST_NEEDS_RTTI`, `msg::FPTOSI_SAT_*`, `msg::reinterpret_type_mismatch`, `msg::diamond_*`, `msg::CMP_POINTERS_ORDERED_UNSUPPORTED`, `msg::float_intrinsic_*`, etc. — tous via factories `error::msg::*`. Aucun `format!` multi-ligne sur site.
- **Mapping op→instruction** : table unique `build_int_op`/`build_float_op` (arith.rs), réconciliation width unique `match_int_width` (casts.rs). SSOT exemplaire.

**À centraliser :**
- **Messages de panic runtime** (S3-02) — 5 littéraux inline, pas de factory. *Seul* trou SSOT réel du périmètre.
- **Constante INT_MIN** (S3-01) — dupliquée 2×.
- **Chemin d'import `emit_runtime_guard`** (S3-03) — deux chemins de module pour un seul helper.

---

## Synthèse priorisée

| Prio | ID | Sévérité | Titre | Effort |
|---|---|---|---|---|
| 1 | S2-01 | S2 (latent) | Signedness scalaire = hypothèse codée en dur (`arith.rs:206`, `cmp.rs:118-124`), pas un stamp ; asymétrie avec le vectoriel. Pas de bug actuel, mais point unique de miscompilation silencieuse dès l'introduction d'un scalaire non signé. | Moyen (le jour J) |
| 2 | S3-02 | S3 | Centraliser les 5 messages de garde de division dans une table `guard_msg::*` | Faible |
| 3 | S3-01 | S3 | Extraire `int_min_u64(width)` (dédup arith ↔ vector_div_guard) | Faible |
| 4 | S3-04 | S3 | Découper `cmp.rs` (430 l, 100 % prod) → `ops/cmp/{nullable,strings}.rs` | Faible |
| 5 | S3-03 | S3 | Unifier le chemin d'import de `emit_runtime_guard` (à confirmer : même fn) | Trivial |
| 6 | S4-01 | S4 | Labels dédiés au lieu de réutiliser `LL_NULLABLE_IS_NULL`/`LL_NULLABLE_STREQ` | Faible |
| 7 | S4-02 | S4 | Stems d'intrinsics float en `const` (float_intrinsic.rs) | Trivial |
| — | S4-03 | S4 | (Info) `casts.rs` 463 l = faux positif (tests inline) — aucune action | — |

**Conclusion.** Le périmètre opérateurs/casts/numérique est **sain en correction** : sélection signed/unsigned, prédicats de comparaison, matrice de casts (`width_match`/`sitofp`/`fptosi`-saturant/`fpext`/`fptrunc`/`reinterpret`/`enum→int`/nullable wrap-unwrap), intrinsics libm, gardes de division (scalaire + lane-wise, zero + `INT_MIN/-1`), et stamping fast-math (`FpMode`) sont tous cohérents et corrects sous le système de types actuel. Aucun S1. La seule dette structurante (S2-01) est que la signedness **scalaire** n'est pas lue depuis un stamp — invariant correct aujourd'hui, mine silencieuse demain — exactement l'axe que cet audit devait vérifier. Le reste est de la consolidation à faible effort (dédup INT_MIN, table de messages runtime, découpe préventive de `cmp.rs`).
