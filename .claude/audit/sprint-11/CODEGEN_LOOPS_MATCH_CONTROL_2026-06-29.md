# Codegen — Loops, Match & Control-Flow Audit

**Date:** 2026-06-29

**Scope (read in full):**
- `crates/axle_codegen/src/hir_codegen/loops/mod.rs` (371 l.)
- `crates/axle_codegen/src/hir_codegen/loops/range.rs` (419 l.)
- `crates/axle_codegen/src/hir_codegen/loops/idiom.rs` (417 l., ~273 prod.)
- `crates/axle_codegen/src/hir_codegen/loops/metadata.rs` (128 l.)
- `crates/axle_codegen/src/hir_codegen/expr/match_expr.rs` (479 l., ~401 prod.)
- `crates/axle_codegen/src/hir_codegen/expr/match_enum.rs` (117 l.)
- `crates/axle_codegen/src/hir_codegen/expr/control.rs` (311 l., ~172 prod.)
- `crates/axle_codegen/src/hir_codegen/expr/range_value.rs` (114 l.)
- `crates/axle_codegen/src/hir_codegen/stmt/if_stmt.rs` (68 l.)
- `crates/axle_codegen/src/hir_codegen/stmt/break_continue.rs` (74 l.)

**Context consulted:** `.claude/docs/codegen/lowering/loops.md`, `.claude/docs/codegen/lowering/control-flow.md`, `CONVENTIONS.md` (CONV-001/002/003/006/016/017/021/023/024).

This is a CONSOLIDATION audit: no code was modified, no commands were run. Findings cite real `file:line` and mark uncertainty as "(à confirmer)".

---

## Résumé

| Sévérité | Count | Définition |
|---|---|---|
| **S1** (mémoire / miscompile / BB non-terminé) | **1** | corruption mémoire, IR divergent, basic block sans terminateur unique |
| **S2** (logique / architecture) | **2** | bug logique probable, frontière de responsabilité fragile |
| **S3** (convention / dette / taille) | **3** | duplication, fichiers proches du cap, mirror de layout |
| **S4** (nommage / idiome) | **4** | label SSOT, réutilisation de label, panics sema-garantis, loads morts |

**Verdict global : NEEDS WORK** — 1 S1 bloquant (miscompile des ranges à borne négative), 2 S2. Le reste de la zone (terminaison des BB, exhaustivité du dispatch, émission d'idiomes memset/memcpy, restauration des bindings de match) est globalement **sain et bien défendu** : la garde `current_block_is_terminated()` est consultée à chaque point d'émission post-terminaison, le fall-through non-exhaustif de `match` route vers un `panic_msg`, et le clamp de count négatif dans l'idiome est correct.

---

## Findings

### 🔴 S1-001 — `for x of (lo..hi)` à borne négative : `nuw` inconditionnel sur l'incrément d'induction → poison → UB

**Fichier :** `crates/axle_codegen/src/hir_codegen/loops/range.rs:37-56` (`build_induction_inc`), drapeau posé en `range.rs:50-54`.

`build_induction_inc` émet **toujours** un `add nsw nuw` sur la variable d'induction du `for-of-range` :

```rust
let next = cg.mcg.builder.build_int_nsw_add(i_int, one, labels::LL_LOOP_IND_INC)?;
unsafe {
    LLVMSetNUW(next.as_value_ref(), 1);   // ← nuw posé inconditionnellement
}
```

Or `emit_range_compare` (`range.rs:252-257`) reconnaît explicitement, via le fait stampé `range.signedness`, le cas où les bornes **ne sont pas** prouvées ≥ 0 et bascule alors sur des prédicats **signés** (`SLT`/`SLE`) :

```rust
let pred = match (inclusive, both_bounds_nonneg) {
    (true,  true)  => ULE,
    (true,  false) => SLE,   // ← borne potentiellement négative supportée
    (false, true)  => ULT,
    (false, false) => SLT,
};
```

Le compilateur admet donc des ranges traversant zéro depuis le négatif (`for i of -5..5`, `for i of -1..2`). Pour de tels ranges l'incrément à `i == -1` est fatal :

- `-1` en complément à deux = `0xFFFF_FFFF` (= `UINT_MAX`).
- `add nuw (-1), 1` provoque un **dépassement non-signé** (carry out) → le résultat est **poison**.
- Le `next` poison alimente le phi d'induction (`range.rs:200`), puis l'itération suivante compare `poison < hi` (`range.rs:258`) et fait `build_conditional_branch(poison, …)` — **brancher sur poison est un UB immédiat** côté LLVM.

Le doc-comment de `build_induction_inc` (`range.rs:21-36`) ne raisonne QUE sur le cas `hi == TYPE_MAX` d'un range inclusif (délégué à `range_check`/E0518), et **ne mentionne pas** le passage `-1 → 0`. Le `nuw` est posé sans tenir compte de `both_bounds_nonneg`, alors que le prédicat de comparaison, lui, en tient compte : l'incohérence est la racine du bug.

**Impact :** miscompilation silencieuse (UB) de toute boucle `for-of-range` dont la borne basse peut être négative et atteindre/dépasser `-1`. Pas de diagnostic. C'est le drift le plus coûteux (CONV-001) : la comparaison honore la sémantique signée, l'incrément ne l'honore pas.

**FIX :** propager `both_bounds_nonneg` jusqu'à `build_induction_inc` et ne poser `nuw` **que** lorsque `both_bounds_nonneg == true` (induction prouvée non-négative). Garder `nsw` inconditionnel (l'incrément signé reste valide sous la précondition `hi < TYPE_MAX` déjà documentée). Ajouter un sample `compile_pass` `for i of -3..3 { … }` qui s'exécute et vérifie la somme attendue (le corpus actuel ne couvre pas le range négatif — cf. tests de `range.rs` inexistants).

**Confiance :** élevée. (à confirmer uniquement : que sema route bien les ranges littéraux négatifs vers ce chemin SSA plutôt que de les rejeter — la présence du bras `SLT`/`SLE` et de `RangeSignedness::BothNonNeg` indique fortement que oui.)

---

### 🟠 S2-001 — `match` en position d'expression : le corps de bras est stocké sans coercion vers `result_ty`

**Fichier :** `crates/axle_codegen/src/hir_codegen/expr/match_expr.rs:81-88`.

```rust
let body_val = cg.lower_expr(&arm.body)?;
if !cg.current_block_is_terminated() {
    cg.mcg.builder.build_store(merge_alloca, body_val)?;   // ← pas de coerce_numeric
    cg.mcg.builder.build_unconditional_branch(merge_bb)?;
}
```

`merge_alloca` a le type `llvm_result_ty = map(result_ty)` (`match_expr.rs:24,36`). Le corps de bras est stocké **directement**, sans passer par `numeric::coerce_numeric`. Comparer avec le chemin jumeau `null_coalesce` (`control.rs:89`) qui, lui, coerce explicitement la branche `rhs` vers `result_ty` :

```rust
// control.rs:87-89
// Sema accepts a narrower fallback (`i64_null ?? -1`, the `-1` an i32) …
let rhs_val = super::numeric::coerce_numeric(cg, rhs_val, result_ty)?;
```

Cette asymétrie est suspecte. Si sema autorise pour un bras de `match` la même promotion de largeur qu'il autorise pour `??` (ex. `let x : i64 = match n { 0 => 1, _ => 2 };` où les littéraux sont `i32`), alors `build_store(merge_alloca /* i64 */, body_val /* i32 */)` produit une incompatibilité de type → erreur inkwell propagée / échec `verify()`. Des programmes valides échoueraient à la codegen.

Si au contraire sema unifie déjà chaque bras exactement à `result_ty` (insertion de nœuds de conversion en amont), il n'y a pas de bug — mais alors la coercion explicite de `null_coalesce` serait, elle, redondante. L'une des deux voies a tort.

**Impact :** échec de codegen (pas de corruption — `build_store` renvoie `Err`) sur les `match`-expression à bras de largeurs hétérogènes. Non couvert : le seul test (`match_expr.rs:425`) n'utilise que des bras `i32` avec résultat `i32`.

**FIX :** soit miroir de `??` — insérer `let body_val = super::numeric::coerce_numeric(cg, body_val, result_ty)?;` avant le `build_store` ; soit confirmer que sema unifie les bras et documenter que la coercion est inutile ici. Ajouter un `compile_pass` avec un `match`-expression à bras de largeurs mixtes. (à confirmer : politique de sema sur l'unification des types de bras.)

---

### 🟠 S2-002 — Deux moteurs de lowering de boucle ; `for_of_range` ne peut pas honorer `arena_per_iteration` (invariant cross-module fragile)

**Fichiers :** `crates/axle_codegen/src/hir_codegen/loops/mod.rs:86-219` (`HirLoopBuilder::build`) vs `crates/axle_codegen/src/hir_codegen/loops/range.rs:88-211` (`for_of_range`).

Le `while`/`do-while`/`for` classique passe par `HirLoopBuilder`, qui gère le reset d'arène par itération (`mod.rs:163-167`, `mod.rs:182-186` : `emit_arena_mark` + `emit_arena_reset_to_mark`). Le `for-of-range` réimplémente **intégralement** sa propre tuyauterie de boucle (allocation des BB, push du `LoopContext`, latch, métadonnée) et code en dur `arena_mark: None` (`range.rs:307`).

La correction repose entièrement sur une coordination implicite avec sema, documentée seulement en commentaire (`range.rs:299-307`) :

> Sema's `loop_arena_scope` keeps `arena_per_iteration = false` on `ForOf` precisely because this lowering can't honour it…

C'est un invariant non vérifié mécaniquement : si une passe sema future stampe `arena_per_iteration = true` sur un `ForOf` (optimisation arène par itération étendue aux ranges), `for_of_range` **droppera silencieusement le reset promis** → fuite/croissance d'arène par itération, sans aucun diagnostic. Le `LoopContext` poussé en `range.rs:292-308` n'a pas de champ qui matérialiserait l'attente d'un reset, donc rien ne casse à la compilation.

**Impact :** dette architecturale + bombe à retardement. Deux chemins de vérité pour « comment on lower une boucle », l'un strictement moins capable que l'autre, reliés par un commentaire.

**FIX :** à terme, faire converger `for_of_range` vers `HirLoopBuilder` (le range n'est qu'un `for` à init/cond/update synthétiques avec induction phi). À court terme : faire lire à `for_of_range` le champ `fo.arena_per_iteration` et renvoyer `internal_err` si `true` (échec bruyant > fuite silencieuse), plutôt que d'ignorer la possibilité. Escalader vers `@architect` pour la convergence des deux moteurs.

---

### 🟡 S3-001 — Bloc de push du `LoopContext` dupliqué entre les deux moteurs

**Fichiers :** `loops/mod.rs:159-176` et `loops/range.rs:288-308`.

Le calcul des quatre profondeurs (`cleanup_depth`, `defer_depth`, `ffi_string_depth`, `finally_depth`) puis le `loop_stack.push(LoopContext { … })` est copié à l'identique aux deux endroits (seul `arena_mark` diffère). Une divergence (oubli d'un champ de profondeur dans l'un des deux) casserait silencieusement le cleanup de `break`/`continue` pour une seule famille de boucles.

**FIX :** extraire un helper `cg.push_loop_context(continue_block, break_block, arena_mark)` qui snapshot les quatre profondeurs en un seul point. Les deux appelants deviennent une ligne. Réduit aussi la surface de `range.rs` (cf. S3-003).

### 🟡 S3-002 — Layout du struct `Range` (`{T, T, i1}`) construit en deux endroits dans `range_value.rs`

**Fichier :** `crates/axle_codegen/src/hir_codegen/expr/range_value.rs:33` (chemin runtime) et `range_value.rs:99-102` (chemin const-fold `try_const_range`).

Le chemin runtime construit `struct_type(&[elem_ll, elem_ll, bool_ll])` ; le chemin const-fold reconstruit `struct_type(&[lo.get_type(), hi.get_type(), inc.get_type()])`. Le commentaire affirme « mirrors the runtime path bit-for-bit » (`range_value.rs:84-85`) — c'est vrai aujourd'hui parce que LLVM unique les types structurels anonymes, mais le layout `{start, end, inclusive}` est désormais une connaissance dédoublée. Tout changement d'ordre/de padding doit être fait aux deux endroits.

**FIX :** un seul helper `range_struct_ty(cg, elem_ll) -> StructType` consommé par les deux chemins, ou passer le `struct_ty` déjà construit (ligne 33) à `try_const_range` plutôt que de le reconstruire.

### 🟡 S3-003 — Fichiers proches du cap CONV-017 (≤450 lignes de production)

Aucun fichier ne **dépasse** le cap, mais deux s'en approchent et méritent un découpage proactif :
- `loops/range.rs` — **419 lignes, intégralement de la production** (pas de module de test). C'est le plus proche du cap de toute la zone. Découpage naturel : `range.rs` (orchestration `for_of_range`) + `range_induction.rs` (`build_induction_inc`, `emit_latch`, `emit_range_update`, `emit_range_increment_in_body_tail`). Le fix S1-001 va de toute façon toucher `build_induction_inc`.
- `expr/match_expr.rs` — ~401 lignes de production (tests 403-479). Découpage possible : dispatcher `pattern_matches` d'un côté, helpers de comparaison de littéraux/ranges (`match_int_eq`, `match_int_range`, `match_const_eq`, `coerce_to_int_type`) dans un `match_literals.rs`, à côté du déjà-extrait `match_enum.rs`.

Informational : surveiller via `tools/report_large_files.sh`.

---

## Doublons

| # | Doublon | Emplacements | Action |
|---|---|---|---|
| D-1 | Push `LoopContext` + snapshot des 4 profondeurs | `loops/mod.rs:159-176`, `loops/range.rs:288-308` | Helper `push_loop_context` (S3-001) |
| D-2 | Construction du struct `{T,T,i1}` Range | `range_value.rs:33`, `range_value.rs:99-102` | Helper `range_struct_ty` (S3-002) |
| D-3 | Scaffolding complet de boucle (BB alloc + latch + métadonnée) | `HirLoopBuilder::build` vs `for_of_range` | Convergence des moteurs (S2-002, archi) |
| D-4 | Gestion de la latch + attache `attach_loop_metadata` | `mod.rs:193-215` et `range.rs:347-361` (`emit_latch`) | Même intention, deux implémentations — à mutualiser avec D-3 |
| D-5 | Garde fall-through `branch_if_live` / `current_block_is_terminated` répétée à chaque bras/branche | `match_expr.rs:86`, `control.rs:91/161`, `if_stmt.rs:47/56`, `diamond.rs` (hors scope) | Pattern déjà centralisé via `branch_if_live` — OK, pas d'action (mention seulement) |

---

## Fichiers trop longs / découpage

Cf. S3-003. Récapitulatif des longueurs **production** (hors `#[cfg(test)]`) :

| Fichier | Total | Prod. | vs cap 450 | Verdict |
|---|---|---|---|---|
| `loops/range.rs` | 419 | **419** | -31 | ⚠️ surveiller / découper proactivement |
| `expr/match_expr.rs` | 479 | ~401 | -49 | ⚠️ découpe possible (`match_literals.rs`) |
| `loops/idiom.rs` | 417 | ~273 | -177 | ✅ OK (gros bloc de tests) |
| `loops/mod.rs` | 371 | 371 | -79 | ✅ OK |
| `expr/control.rs` | 311 | ~172 | -278 | ✅ OK |
| `loops/metadata.rs` | 128 | 128 | — | ✅ |
| `match_enum.rs` | 117 | 117 | — | ✅ |
| `range_value.rs` | 114 | 114 | — | ✅ |
| `stmt/break_continue.rs` | 74 | 74 | — | ✅ |
| `stmt/if_stmt.rs` | 68 | 68 | — | ✅ |

Aucune violation dure de CONV-017. `range.rs` est l'unique fichier 100 % production proche du cap.

---

## Centralisation / SSOT

### 🟡 S4-001 — Placeholder de métadonnée `"axle.loop.id"` codé en dur hors SSOT labels

**Fichier :** `crates/axle_codegen/src/hir_codegen/loops/metadata.rs:68`.

```rust
let placeholder = ctx.metadata_string("axle.loop.id");
```

CONV-006 veut tout nom/label passé à inkwell via une `const LL_*` / factory de `labels.rs`. Ici c'est une chaîne magique inline. Atténuation : le contenu du slot 0 est immédiatement écrasé par `patch_self_reference` (`metadata.rs:81`), donc la valeur est jetable et sans effet observable. Reste un littéral hors SSOT.

**FIX :** `labels::LL_LOOP_ID_PLACEHOLDER` (ou un `const` dans `axle_common::abi::loop_hints`, où vivent déjà `VECTORIZE_ENABLE`, `KIND_LLVM_LOOP`, etc.).

### 🟡 S4-002 — `LL_MATCH_EQ` réutilisé pour des opérations sémantiquement distinctes

**Fichier :** `match_expr.rs` — `LL_MATCH_EQ` sert d'étiquette pour `icmp eq` (318, 379), `build_and` (251, 360), `build_or` (280), `build_is_null` (300) et `build_int_cast_sign_flag` (399) ; idem `match_enum.rs:40`.

Le label est correctement centralisé (CONV-006 respecté sur le fond), mais nommer une conjonction (`and`), une disjonction (`or`), un test de nullité et un cast « …_EQ » rend l'IR lisible difficilement reliable à sa source. Purement cosmétique (LLVM suffixe numériquement, aucune collision).

**FIX :** introduire `LL_MATCH_AND` / `LL_MATCH_OR` / `LL_MATCH_IS_NULL` / `LL_MATCH_COERCE` dans `labels.rs` et les utiliser au bon endroit.

### Constantes/labels OK

- Les bornes d'idiome passent par `axle_common::limits::MEMCPY_INLINE_MAX_BYTES` (lu côté sema, cf. doc `loops.md:39`) — pas de seuil codé en dur côté codegen. ✅
- Les labels de boucle (`LL_FOR_HEADER`, `LL_WHILE_*`, `LL_DO_*`, `LL_FOR_UPDATE_DEAD`) et de hints (`loop_hints::*`) viennent des SSOT. ✅
- Les messages d'erreur passent tous par `error::msg::*` (`internal_err(msg::…)`, `unsupported(msg::…)`) — aucun `format!` multi-ligne inline. ✅
- `Span::dummy()` n'apparaît que dans les modules `#[cfg(test)]`. ✅ (CONV-024 respecté)

---

## Observations de robustesse (non-findings — bonne hygiène constatée)

Pour mémoire, les points suivants ont été vérifiés et sont **corrects** :

- **Terminaison unique des BB.** Chaque site post-corps consulte `current_block_is_terminated()` avant d'émettre : `match_expr.rs:86`, `control.rs:161`, `if_stmt.rs:47/56` (via `branch_if_live`), `break_continue.rs:33/60`, `loops/mod.rs:182/194`. Le `if_stmt.rs:64-66` insère un `unreachable` dans un `merge_bb` sans prédécesseur, et la garde de `lower_block` empêche d'émettre après (le `unreachable` est un terminateur ⇒ la garde bail). Pas de double-terminateur observé.
- **Dispatch `for-of` exhaustif.** `loops/mod.rs:336-363` énumère explicitement tous les `HirType` non-Range (pas de `_`), conforme au principe CONV-003 : un nouveau type itérable cassera la compilation.
- **Fall-through non-exhaustif de `match`** routé vers `call_builder::emit_panic_msg` (`match_expr.rs:115-119`) plutôt qu'un load d'alloca non initialisé — bonne défense (à confirmer seulement que `emit_panic_msg` termine bien le bloc par un `unreachable`).
- **Clamp de count négatif** dans l'idiome (`idiom.rs:214`, `clamp_count_nonneg` + garde const-fold `count_const > 0` ligne 225) : un range inversé `hi < lo` lower vers un bulk-op de longueur 0, préservant la sémantique « zéro itération » et évitant le `memset` multi-exaoctets OOB. Solide, testé (`idiom.rs:351`).
- **Garde même-buffer memcpy** (`idiom.rs:96-101`) : `arr[i] = arr[i]` n'émet rien — évite le `llvm.memcpy` sur plages chevauchantes (UB).
- **`unsafe` documentés.** `range.rs:46-49` (LLVMSetNUW) et `idiom.rs:137-139` (in-bounds GEP) portent un `// SAFETY:` concret. ✅ (CONV-030)
- **Restauration scopée des bindings de match** (`match_expr.rs:90-101`, ordre inverse) : chaque binding (top-level ou imbriqué) est restauré à son slot antérieur après le corps du bras.
- **Induction `for-of-range` portée en phi SSA** sans alloca (`range.rs:155-163`) — correct car sema marque l'induction `Const` ; le `remove` défensif (`range.rs:206-208`) renvoie `internal_err` au lieu de paniquer.

### Notes mineures (S4)

- **S4-003** — `into_int_value()` (panique si non-int) est utilisé partout (`match_expr.rs:314,339,375,393`, `match_enum.rs:34`, `range.rs:262,353`, `mod.rs:127,143`). C'est le pattern sema-garanti accepté du codegen (non couvert par `check_no_unwrap.sh`). Pas d'action, mention pour transparence.
- **S4-004** — `bind_enum_payload` (`match_enum.rs:42-44`) lit le payload de la variante **avant** que le résultat du test de tag soit utilisé pour brancher : les loads sont inconditionnels (valeurs mortes si la variante ne matche pas). Aucun OOB (le stockage union est dimensionné pour la plus grande variante, `range.rs`/`match_enum` GEP restent in-bounds), mais loads gaspillés à -O0. Bénin.
- **`coerce_to_int_type` (`match_expr.rs:388-401`)** sign-extend toujours (`build_int_cast_sign_flag(…, true, …)`). Pour un pattern constant non-signé large comparé à un scrutinee plus étroit, l'extension signée pourrait diverger d'une extension non-signée. Le commentaire affirme que sema valide la plage. (à confirmer ; bénin si la garantie sema tient.)
- **`null_coalesce` (`control.rs:39-60`)** ne coerce pas `live_lhs` vers `result_ty` (seul `rhs` l'est, ligne 89). Sûr tant que sema garantit que le type non-null du lhs égale exactement `result_ty` ; sinon le phi (ligne 101) aurait un incoming de mauvaise largeur. (à confirmer ; cohérent avec l'hypothèse inverse de S2-001 — l'un des deux chemins documente mal la garantie sema.)

---

## Synthèse priorisée

| Priorité | ID | Fichier:ligne | Résumé | Effort |
|---|---|---|---|---|
| **1 — BLOQUANT** | S1-001 | `loops/range.rs:37-56` | `nuw` inconditionnel sur l'induction → poison/UB pour `for-of-range` à borne négative. Gater `nuw` sur `both_bounds_nonneg`. | faible |
| **2** | S2-001 | `expr/match_expr.rs:81-88` | Corps de bras stocké sans `coerce_numeric` (asymétrie vs `null_coalesce`). Coercer ou confirmer l'unification sema. | faible |
| **3** | S2-002 | `loops/range.rs:307` vs `loops/mod.rs:163-186` | `for_of_range` ignore silencieusement `arena_per_iteration` ; invariant sema non vérifié → fuite future. Échec bruyant + convergence des moteurs (@architect). | moyen→élevé |
| 4 | S3-001 | `mod.rs:159-176` / `range.rs:288-308` | Push `LoopContext` dupliqué → helper. | faible |
| 5 | S3-002 | `range_value.rs:33,99-102` | Layout struct Range dédoublé → helper. | faible |
| 6 | S3-003 | `range.rs` (419 prod.) / `match_expr.rs` | Découpage proactif avant le cap CONV-017. | faible |
| 7 | S4-001 | `loops/metadata.rs:68` | `"axle.loop.id"` hors SSOT labels. | trivial |
| 8 | S4-002 | `match_expr.rs` (LL_MATCH_EQ) | Label réutilisé pour and/or/is_null/cast. | trivial |
| 9 | S4-003/004 + notes | divers | `into_int_value`, loads payload morts, sign-extend, lhs non coercé. | n/a (mention) |

**Recommandation de séquençage :** traiter S1-001 immédiatement (corrige une miscompilation, touche `build_induction_inc` que le découpage S3-003 réorganisera de toute façon) ; trancher S2-001/S4(notes) ensemble car ils dépendent tous de la même question — *quelle est la politique sema d'unification de largeur des bras/branches ?* — à poser à `@architect`/sema avant d'éditer. S2-002 est un sujet d'architecture à part entière (convergence des deux moteurs de boucle).
