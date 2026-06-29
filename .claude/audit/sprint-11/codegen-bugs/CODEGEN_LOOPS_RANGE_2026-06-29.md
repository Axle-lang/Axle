# Codegen bugs — Loops & range

**Date:** 2026-06-29

**Lens:** Deep bug-hunt mémoire/UB sur le lowering boucle/range — `nuw`/`nsw` sur l'induction (poison → branch UB), borne supérieure inclusive vs exclusive, dépassement d'induction à `i64::MAX`, `for-of` array vs range, `arena_mark: None` codé en dur ignorant `arena_per_iteration` (fuite d'arène), idiomes memset/memcpy sur opérandes chevauchantes, correction des métadonnées de boucle. Sweep CONSOLIDATION : aucun code modifié, aucune commande exécutée. Cite `file:line` réels, marque l'incertitude « (à confirmer) ».

**Périmètre lu intégralement :**
- `crates/axle_codegen/src/hir_codegen/loops/range.rs` (419 l., 100 % prod.)
- `crates/axle_codegen/src/hir_codegen/loops/idiom.rs` (417 l., ~273 prod.)
- `crates/axle_codegen/src/hir_codegen/loops/mod.rs` (371 l.)
- `crates/axle_codegen/src/hir_codegen/loops/metadata.rs` (128 l.)
- contexte : `crates/axle_hir/src/stmt/payloads.rs:92-116` (`HirForOfStmt`), `.claude/docs/codegen/lowering/loops.md`.

**Relation à l'audit voisin :** `CODEGEN_LOOPS_MATCH_CONTROL_2026-06-29.md` a déjà levé **S1-001 (nuw négatif)** et **S2-002 (fragilité `arena_per_iteration`)**. Le présent audit **confirme** ces deux points sous une lentille UB plus serrée et ajoute **5 findings neufs** non couverts (poison `nsw` à `TYPE_MAX`, ré-évaluation de `hi` par itération, offset de départ négatif non clampé, chevauchement partiel memcpy, latch do-while erroné pour la métadonnée).

---

## Résumé

| Sévérité | Count | Définition (échelle bug-hunter) |
|---|---|---|
| **S1** 🔴 | **1** | crash compilateur / corruption mémoire / IR corrompu — bloquant |
| **S2** 🟠 | **4** | miscompilation, divergence sémantique, fuite mémoire latente — bloquant |
| **S3** 🟡 | **2** | edge case fatal sous charge / hint optim. silencieusement perdu |

**VERDICT : BLOCKED** — 1 S1 (UB poison sur range à borne basse négative, confirmé) + 4 S2 (deux familles de poison UB additionnelles, ré-évaluation de borne, fuite d'arène latente). La défense locale est par ailleurs solide : garde `is_same_buffer` sur memcpy identique, `clamp_count_nonneg` sur le count, dispatch `for-of` exhaustif sans `_`, et tous les chemins d'erreur passent par `internal_err(msg::…)` (aucun `.unwrap()`/`panic!` survivant dans la zone — seul `get_insert_block().unwrap_or(body_bb)` en `range.rs:399`, qui est un `unwrap_or` sûr).

---

## Findings

### 🔴 S1-001 — `for x of (lo..hi)` à borne basse négative : `nuw` inconditionnel sur l'incrément → poison → branch UB *(CONFIRMÉ)*

**Fichier :** `crates/axle_codegen/src/hir_codegen/loops/range.rs:37-56` (`build_induction_inc`), drapeau posé en `range.rs:50-54`.

`build_induction_inc` pose **toujours** `nsw` **et** `nuw` sur l'incrément d'induction, sans recevoir le moindre paramètre de signedness :

```rust
let next = cg.mcg.builder.build_int_nsw_add(i_int, one, labels::LL_LOOP_IND_INC)?;
unsafe { LLVMSetNUW(next.as_value_ref(), 1); }   // nuw posé inconditionnellement
```

Or `emit_range_compare` (`range.rs:252-257`) lit le fait stampé `range.signedness` et bascule sur des prédicats **signés** (`SLT`/`SLE`) dès que les bornes ne sont pas prouvées ≥ 0 :

```rust
let pred = match (inclusive, both_bounds_nonneg) {
    (true,  false) => inkwell::IntPredicate::SLE,   // borne potentiellement négative
    (false, false) => inkwell::IntPredicate::SLT,
    …
};
```

Le compilateur **admet donc** les ranges traversant zéro depuis le négatif (`for i of -5..5`). À `i == -1`, l'incrément est fatal :

- `-1` (i64) = `0xFFFF_FFFF_FFFF_FFFF` = `u64::MAX`.
- `add nuw (-1), 1` ⇒ **dépassement non-signé** (carry out) ⇒ résultat **poison**.
- Le `next` poison alimente le phi d'induction (`range.rs:200`) ; l'itération suivante calcule `build_int_compare(SLT, poison, hi)` (`range.rs:258`) puis `build_conditional_branch(poison, …)` (`range.rs:264-267`) — **brancher sur poison est un UB immédiat** LLVM.

La racine est l'**asymétrie** : la comparaison honore `range.signedness` (fait stampé, CONV-001), l'incrément l'ignore et re-suppose « toujours non-signé ». Le doc-comment (`range.rs:21-36`) ne raisonne que sur la borne haute (`hi == TYPE_MAX`) et **ne mentionne pas** le passage `-1 → 0`.

**Impact :** miscompilation silencieuse (UB) de toute boucle `for-of-range` à borne basse pouvant atteindre `-1`. Aucun diagnostic.

**FIX :** propager `both_bounds_nonneg` jusqu'à `build_induction_inc` (via `emit_latch` → `emit_range_update` / `emit_range_increment_in_body_tail`) et ne poser `nuw` **que** si `both_bounds_nonneg == true`. Garder `nsw` (valide sous la précondition `hi < TYPE_MAX`, cf. S2-001). Ajouter un `compile_pass` `for i of -3..3` exécuté qui vérifie la somme.

**Confiance :** élevée. (à confirmer : que sema route bien un range littéral négatif vers ce chemin SSA plutôt que de le rejeter — la présence des bras `SLT`/`SLE` et de `RangeSignedness::BothNonNeg` indique fortement que oui.)

---

### 🟠 S2-001 — Range inclusif dynamique atteignant `TYPE_MAX` : `nsw` sur l'incrément → poison → UB *(NEUF — famille poison distincte)*

**Fichier :** `crates/axle_codegen/src/hir_codegen/loops/range.rs:42-45` (`nsw`), structure compare-puis-incrément en `range.rs:167` (compare) → `range.rs:355` (`emit_latch` → `build_induction_inc`).

Même après le FIX de S1-001 (qui ne touche que `nuw`), le `nsw` reste **inconditionnel**. Le lowering est *condition-d'abord, incrément-ensuite* :

1. header : `i <= hi` (inclusif) → body / exit ;
2. body ;
3. latch : `next = i + 1` (nsw) → retour header.

Pour un range inclusif **dynamique** `for i of 0..=hi` où `hi == TYPE_MAX` de `elem_ty` (ex. `i32::MAX`, ou `for i of 0..=127` typé `i8`), quand `i == TYPE_MAX` : `i <= hi` est **vrai**, le body s'exécute, puis `add nsw (TYPE_MAX, 1)` ⇒ **dépassement signé** ⇒ `next` poison ⇒ phi poison ⇒ compare/branch poison à l'itération suivante ⇒ **UB**, alors que la boucle devrait simplement terminer après avoir traité `TYPE_MAX`.

Le doc-comment (`range.rs:26-35`) **reconnaît explicitement** ce cas et le délègue : « Sema's `range_check` … would reject a literal inclusive range reaching the type's max; for non-literal bounds the case is statically undecidable and the precondition is the caller's contract. » C'est donc une **lacune documentée** — mais elle reste un UB latent réel pour toute borne **non-littérale** atteignant le max (et l'élément étroit `i8`/`i16` rend le max facilement atteignable).

**Impact :** UB sur range inclusif dynamique saturant le type. Gated pour les littéraux (E0518, à confirmer), **non gated** pour les bornes dynamiques.

**FIX :** deux options — (a) émettre la comparaison de sortie **avant** l'incrément avec une garde « ne pas incrémenter si `i == hi` » (transformer l'inclusif en boucle à test post-incrément protégé) ; ou (b) abaisser `nsw` quand `inclusive == true` et la borne n'est pas un littéral prouvé `< TYPE_MAX` (perte d'optim mineure vs UB). Documenter dans `loops.md` que le contrat « caller » est, à ce jour, **non vérifié** pour les bornes dynamiques.

**Confiance :** moyenne-élevée sur le mécanisme ; (à confirmer : si `range_check`/E0518 couvre aussi le cas dynamique — le doc-comment dit explicitement que non).

---

### 🟠 S2-002 — La borne `hi` est ré-émise dans le header → ré-évaluée à **chaque itération** *(NEUF — divergence sémantique + perf)*

**Fichier :** `crates/axle_codegen/src/hir_codegen/loops/range.rs:240-270` (`emit_range_compare`), appelée une seule fois en `range.rs:167`.

`lo` est évalué **une fois** dans le préheader (`range.rs:120`, `lo_val` qui sème le phi). Mais `hi` est lowered **à l'intérieur** de `emit_range_compare`, dont les instructions sont émises dans `header_bb` (`range.rs:250-251`) :

```rust
let hi_val = cg.lower_expr(hi_expr)?;
let hi_val = crate::hir_codegen::numeric::coerce_numeric(cg, hi_val, elem_ty)?;
```

`header_bb` est ré-exécuté **à chaque itération** (c'est la cible de la back-edge). Donc l'expression `hi` est **recalculée à chaque tour**. Pour une borne pure simple (`0..n` avec `n` local SSA), c'est inoffensif (réutilisation / LICM le hisse à -O1+). Mais pour une borne **à effet de bord ou coûteuse** — `for x of 0..foo()`, `for i of 0..arr.length()` si `length()` n'est pas pur — l'expression est **appelée à chaque itération** : divergence sémantique (l'évaluation unique de borne est la convention attendue d'un range) **et** régression perf à -O0 (et à -O1+ si LICM ne peut prouver la pureté).

L'asymétrie `lo` (une fois) / `hi` (N fois) est elle-même le symptôme. À comparer avec `idiom.rs::compute_byte_extent` (`idiom.rs:179-180`) qui évalue `lo` **et** `hi` une seule fois — donc le chemin idiome et le chemin boucle divergent sur le nombre d'évaluations de la borne.

**Impact :** effets de bord multipliés / perf O(n) sur la borne ; potentiellement observable.

**FIX :** lowerer `hi` **une fois** dans le préheader (à côté de `lo`), le carrier dans un SSA, et comparer contre cette valeur figée dans le header. Aligne le range-loop sur le comportement de `compute_byte_extent` et sur la sémantique « bornes évaluées une fois ».

**Confiance :** élevée sur le fait structurel (les instructions de `hi` vivent dans le header ré-exécuté). (à confirmer : si une borne de range peut être impure côté langage, ou si sema normalise déjà la borne en un temporaire — auquel cas l'impact se réduit à la perf -O0.)

---

### 🟠 S2-003 — Idiome memset/memcpy : offset de départ **négatif** non clampé (asymétrie avec le clamp de count) → écriture OOB **avant** le buffer *(NEUF)*

**Fichier :** `crates/axle_codegen/src/hir_codegen/loops/idiom.rs:172-241` (`compute_byte_extent`), GEP en `idiom.rs:128-149` (`offset_buffer`).

`compute_byte_extent` défend correctement la **longueur** : `clamp_count_nonneg` (`idiom.rs:214`, `249-266`) plancher le `count` à 0 pour un range renversé, évitant l'« exabyte memset ». **Mais l'offset de départ n'est pas protégé contre un `lo` négatif** :

```rust
let start_offset_bytes =
    cg.mcg.builder.build_int_mul(lo_i64, elem_size, labels::LL_ARR_FILL_BYTES)?;   // lo_i64 signé, possiblement < 0
```

Le chemin **const-fold** (`idiom.rs:225`) garde bien `lo_const >= 0`. Mais le chemin **dynamique** (`idiom.rs:232-240`) multiplie `lo_i64` (sign-extended, donc négatif possible) par `elem_size` et le passe tel quel à `offset_buffer` → `build_in_bounds_gep(i8, buffer, [start_offset_bytes])` (`idiom.rs:140-147`) avec un offset **négatif** ⇒ `memset`/`memcpy` qui **écrit avant le début du buffer** (corruption tas). Le commentaire SAFETY de `offset_buffer` (`idiom.rs:137-139`) affirme « the offset stays within the array allocation — sema's `array_idioms` only rewrites loops whose bounds are in range » : la sûreté repose **entièrement** sur une garantie sema **non matérialisée ici**, et le clamp défensif présent sur le count n'a **pas** son pendant sur l'offset.

**Impact :** si la passe sema `array_idioms` ne prouve pas statiquement `lo >= 0` pour une borne basse dynamique, un `for i of lo..hi { arr[i] = … }` réécrit en bulk émet un GEP négatif → écriture hors-bornes en amont du buffer. La boucle originale `arr[lo]` avec `lo<0` était déjà OOB par élément, mais l'idiome change le rayon d'explosion (memset contigu `[lo, hi)` incluant la zone négative).

**FIX :** soit clamper l'offset de départ à `max(lo, 0)` (symétrique à `clamp_count_nonneg`) et ajuster le count en conséquence ; soit, mieux, ne réécrire en idiome que lorsque sema a stampé `lo >= 0` prouvé (et lever `internal_err` sinon, échec bruyant > OOB silencieux). Aligner la posture défensive count/offset.

**Confiance :** moyenne. (à confirmer : la garantie exacte de `hir_passes::array_idioms` sur la positivité d'une borne basse dynamique — si elle est garantie, ceci redescend en hygiène/dette défensive ; si elle ne l'est pas, c'est une corruption mémoire.)

---

### 🟠 S2-004 — `for_of_range` ne lit jamais le champ stampé `fo.arena_per_iteration` → reset d'arène silencieusement droppé *(EXTENSION de S2-002 voisin, angle CONV-001)*

**Fichiers :** `crates/axle_codegen/src/hir_codegen/loops/mod.rs:313-335` (`lower_for_of`), `range.rs:292-308` (`arena_mark: None` codé en dur), champ source `crates/axle_hir/src/stmt/payloads.rs:113` (`HirForOfStmt.arena_per_iteration`).

`HirForOfStmt` **porte** un champ `arena_per_iteration: bool` (payloads.rs:113), **peuplé par la même passe** `axle_sema::hir_analyses::loop_arena_scope::compute` que `while`/`do-while`/`for` (cf. doc du champ, payloads.rs:53-58). Or :

- `lower_for_of` (`mod.rs:313-335`) lit `fo.unroll_directive` et `fo.has_outer_continue` mais **jamais** `fo.arena_per_iteration` ;
- `for_of_range`/`emit_range_body` code en dur `arena_mark: None` (`range.rs:307`).

C'est une **inversion de CONV-001** : le contrat est « codegen lit le champ stampé ». Ici codegen **ignore** un champ stampé et s'appuie sur un invariant sema **non écrit** (« sema garde `arena_per_iteration = false` sur `ForOf` », commentaire `range.rs:299-307`). Le `HirLoopBuilder` honore ce même champ (`mod.rs:163-167`, `mod.rs:182-186`) ; le chemin range, non. Si une passe sema étend l'optim arène-par-itération aux ranges (le champ existe **déjà**, il suffit que `compute` renvoie `true`), `for_of_range` **droppe le reset promis** → croissance/fuite d'arène par itération (RSS non borné, OOM possible sur boucle longue), **sans aucun diagnostic** ni échec de compilation.

**Impact :** bombe à retardement mémoire. Rien ne casse à la compilation si l'invariant implicite est violé.

**FIX (court terme, défensif) :** dans `lower_for_of` ou en tête de `for_of_range`, lire `fo.arena_per_iteration` et renvoyer `internal_err(msg::…)` s'il vaut `true` (échec bruyant > fuite silencieuse). **FIX (cible) :** faire converger `for_of_range` vers `HirLoopBuilder` (un range est un `for` à init/cond/update synthétiques + induction phi), supprimant le second moteur. Escalader vers `@architect` pour la convergence.

**Confiance :** élevée sur le fait (champ présent + non lu). (à confirmer : que `loop_arena_scope::compute` force bien `false` pour `ForOf` aujourd'hui — c'est l'invariant entier sur lequel repose la correction actuelle.)

---

### 🟡 S3-001 — memcpy d'idiome : chevauchement **partiel** de deux buffers SSA distincts non détecté → UB `llvm.memcpy` *(NEUF)*

**Fichier :** `crates/axle_codegen/src/hir_codegen/loops/idiom.rs:96-101` (`is_same_buffer`), `idiom.rs:151-154`.

La garde anti-chevauchement ne couvre que l'**identité SSA** :

```rust
if is_same_buffer(dst_buffer, src_buffer) {   // a.as_value_ref() == b.as_value_ref()
    return Ok(());   // arr[i] = arr[i] : no-op
}
```

`llvm.memcpy` exige des plages **strictement disjointes** ; un chevauchement est UB. La garde n'attrape que le cas où `dst` et `src` sont **le même** `PointerValue`. Deux pointeurs SSA **distincts** désignant la **même allocation** ou des plages **partiellement chevauchantes** (ex. `dst` et `src` paramètres pointant le même tampon, ou deux vues alias d'un même buffer) passent la garde → `build_memcpy` sur plages chevauchantes ⇒ **UB / corruption**. La boucle source `dst[i] = src[i]` était, elle, bien définie élément-par-élément (sémantique de copie ordonnée) ; la réécriture en `memcpy` **change la sémantique** sur chevauchement. Le commentaire (`idiom.rs:42-44`) reconnaît que « sema can only filter on textual identity, not LLVM SSA identity » — la garde SSA est donc un backstop **incomplet**.

**Impact :** UB sur copie d'idiome entre buffers distincts mais aliasés/chevauchants. Probabilité dépend du gate sema (interdit-il `dst != src` textuels mais potentiellement aliasés ?).

**FIX :** restreindre la réécriture memcpy (côté sema) aux cas où la **non-aliasing** est prouvée (buffers d'allocations distinctes, ou `noalias`), sinon retomber sur `memmove` (`llvm.memmove`, défini sur chevauchement) ou conserver la boucle. Côté codegen, si la non-aliasing n'est pas garantie, préférer `build_memmove` à `build_memcpy`.

**Confiance :** moyenne. (à confirmer : le critère exact de `array_idioms` pour distinguer `dst`/`src` — s'il exige des bases d'allocation distinctes prouvées, le risque tombe.)

---

### 🟡 S3-002 — `do-while` `@vectorize` : la métadonnée `!llvm.loop` est posée sur la mauvaise branche (pas le latch) → hint silencieusement ignoré *(NEUF)*

**Fichier :** `crates/axle_codegen/src/hir_codegen/loops/mod.rs:124-150`, `mod.rs:193-215`.

Pour `LoopShape::DoWhile`, la structure CFG est `préheader → body (first) → header(cond) → body | exit`. Le **latch** (la branche dont la cible est l'en-tête de boucle et qui referme la back-edge) est la **branche conditionnelle du bloc cond** (`mod.rs:143-147`), qui rebranche vers `body_bb`. Or cette branche n'est **jamais** capturée dans `latch_br`. Le code ne capture comme latch que :

- la back-edge de fin de body vers `continue_target` (`mod.rs:194-200`), posée **seulement si `update_bb.is_none()`** — ce qui est le cas en do-while — donc `latch_br` = la branche `body → header(cond)` ;
- ou la branche de l'`update_bb` (for-loop uniquement, `mod.rs:204-211`).

En do-while, `body → cond` est une arête **avant** (forward) vers le bloc condition, **pas** la back-edge de boucle (la vraie back-edge est `cond → body`). La métadonnée est donc attachée au mauvais terminateur. Le doc de `metadata.rs:39-41` prévient : « attaching to any other terminator is silently honoured by LLVM but produces no useful effect ». Conséquence : `@vectorize` / `@unroll` sur un `do { … } while` est **silencieusement perdu**.

(Le chemin `while` est correct — `body → header(cond)` **est** la back-edge ; le chemin `for-of-range` est correct — `emit_latch` pose la métadonnée sur la branche vers `header_bb`, qui est bien la back-edge. Seul `do-while` est concerné.)

**Impact :** perte silencieuse d'optimisation (pas d'UB). Le hint utilisateur sur do-while ne produit aucun effet.

**FIX :** en do-while, capturer la branche conditionnelle construite en `mod.rs:143-147` comme `latch_br` (et ne PAS prendre la `body → cond` comme latch). Ajouter un test IR vérifiant que `!llvm.loop` apparaît sur la conditionnelle du bloc cond d'un do-while annoté.

**Confiance :** moyenne-élevée sur la sémantique LLVM du latch (à confirmer empiriquement via dump `--emit=llvm` d'un `do { } while` annoté `@vectorize`).

---

## Responsabilités mal placées

1. **Signedness lue pour le compare, re-supposée pour l'incrément (S1-001).** `range.signedness` est un fait stampé par sema (`index_signedness`) ; `emit_range_compare` le lit, `build_induction_inc` le re-dérive implicitement (« toujours non-signé donc `nuw` »). Le fait stampé doit traverser **jusqu'à** l'incrément. C'est le drift CONV-001 classique : un consommateur honore la sémantique vérifiée, l'autre non.

2. **Champ `arena_per_iteration` stampé mais non lu par le chemin range (S2-004).** La décision arène vit côté sema (`loop_arena_scope`), mais `for_of_range` ne la lit pas et la remplace par un littéral `None`. La responsabilité « honorer le reset par itération » est dupliquée entre deux moteurs dont l'un (`HirLoopBuilder`) la tient et l'autre (`for_of_range`) la jette. Soit un seul moteur (convergence, cible @architect), soit lecture+assert explicite.

3. **Sûreté de borne reposant sur un commentaire sema, pas sur un fait lu (S2-001, S2-003, S3-001).** Trois SAFETY/contrats (`hi < TYPE_MAX`, `lo >= 0`, `dst`/`src` non-aliasés) sont affirmés en prose dans codegen mais ni stampés ni vérifiés au point d'émission. Le bon placement : un champ HIR booléen prouvé par sema (`bounds_in_type_range`, `low_bound_nonneg`, `buffers_noalias`) que codegen **lit** — ou un `internal_err` défensif quand la précondition n'est pas garantie.

4. **Ré-évaluation de `hi` (S2-002).** Décider « une borne s'évalue une fois » est une sémantique de surface ; la matérialiser dans le préheader est une responsabilité de lowering que `compute_byte_extent` assume (eval unique) mais que `emit_range_compare` n'assume pas (eval header). Les deux chemins doivent partager la même politique d'évaluation des bornes.

---

## Doublons

| # | Doublon | Emplacements | Action |
|---|---|---|---|
| D-1 | Scaffolding complet de boucle (BB alloc + push `LoopContext` + latch + métadonnée) | `HirLoopBuilder::build` (`mod.rs:86-219`) vs `for_of_range` (`range.rs:88-211`) | Convergence des deux moteurs (S2-004 ; archi @architect). C'est la racine de S2-004 et S3-002. |
| D-2 | Évaluation des bornes `lo`/`hi` du range | `range.rs:120` + `emit_range_compare` (`range.rs:250`) vs `compute_byte_extent` (`idiom.rs:179-180`) | Politiques divergentes (N fois vs 1 fois) — unifier sur eval unique (S2-002). |
| D-3 | Émission `next = i + 1` + back-edge + `attach_loop_metadata` | `emit_latch` (`range.rs:347-361`) vs `HirLoopBuilder` (`mod.rs:193-215`) | Même intention, deux implémentations ; la divergence a déjà produit le bug latch S3-002. À mutualiser avec D-1. |
| D-4 | Garde sur range renversé / valeur négative | `clamp_count_nonneg` (count, `idiom.rs:249`) **présent** vs offset de départ (`idiom.rs:232`) **absent** | Symétriser la défense count/offset (S2-003). |
| D-5 | Pose des flags overflow sur l'add d'induction | `build_induction_inc` (`range.rs:37`, `nsw+nuw`) vs `compute_byte_extent` add count (`idiom.rs:198`, sans flag) | Cohérence des hypothèses d'overflow entre les deux chemins range. |

(Les doublons D-1/D-3 recoupent D-3/D-4 de l'audit `MATCH_CONTROL` — mêmes deux moteurs, lentille distincte.)

---

## Synthèse priorisée

| Ordre | Finding | Sév. | Action | Effort |
|---|---|---|---|---|
| 1 | **S1-001** `nuw` négatif → poison UB | 🔴 S1 | Threader `both_bounds_nonneg` → `build_induction_inc` ; `nuw` uniquement si non-nég. + sample `for i of -3..3` exécuté | faible (1 paramètre + 1 garde) |
| 2 | **S2-001** `nsw` à `TYPE_MAX` inclusif dynamique → poison UB | 🟠 S2 | Garder l'incrément du dernier tour (test pré-incrément) ou abaisser `nsw` sur inclusif non-littéral ; documenter le contrat dynamique | moyen |
| 3 | **S2-004** `arena_per_iteration` stampé non lu → fuite latente | 🟠 S2 | Court terme : lire `fo.arena_per_iteration`, `internal_err` si `true`. Cible : converger vers `HirLoopBuilder` (@architect) | faible (défensif) / élevé (convergence) |
| 4 | **S2-003** offset de départ négatif non clampé → OOB | 🟠 S2 | Clamp `max(lo,0)` symétrique au count, ou gate sema `lo>=0` prouvé + `internal_err` | faible |
| 5 | **S2-002** `hi` ré-évalué par itération | 🟠 S2 | Lowerer `hi` une fois dans le préheader, comparer contre le SSA figé | faible |
| 6 | **S3-001** chevauchement partiel memcpy → UB | 🟡 S3 | `memmove` si non-aliasing non prouvé, ou gate sema non-aliasing | moyen |
| 7 | **S3-002** latch do-while erroné → hint perdu | 🟡 S3 | Capturer la conditionnelle du bloc cond comme `latch_br` en do-while | faible |

**Note de couverture de tests :** `range.rs` n'a **aucun** module de test (419 l. 100 % prod.) ; le seul test de la zone (`idiom.rs:351-416`) couvre le clamp de count dynamique mais **ni** le range négatif (S1-001), **ni** l'inclusif à `TYPE_MAX` (S2-001), **ni** l'offset négatif (S2-003), **ni** la ré-évaluation de borne (S2-002), **ni** le hint do-while (S3-002). Chaque FIX ci-dessus doit s'accompagner d'un `compile_pass`/test IR dédié (le corpus actuel ne verrouille aucun de ces chemins).
