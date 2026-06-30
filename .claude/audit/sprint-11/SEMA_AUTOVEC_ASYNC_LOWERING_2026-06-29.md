# Sema — Auto-Vectorize & Async Lowering Audit

**Date:** 2026-06-29

**Scope:** consolidation audit (NO feature, NO edit) of the two sema HIR
passes:

- `crates/axle_sema/src/hir_passes/auto_vectorize/` — `mod.rs` (643 l.),
  `emit.rs` (686 l.).
- `crates/axle_sema/src/hir_passes/async_lowering/` — `mod.rs` (1044 l.),
  `segments.rs` (450 l.), `frame.rs` (137 l.), `normalize.rs` (199 l.),
  `rewrite.rs` (187 l.).

Focus per mandate: vectorisation legality (loop-carried dependence,
alignment & remainder, reduction correctness, bounds-guard preservation),
and async state-machine correctness (live-state capture across suspend,
drop/cleanup on every exit/suspend, exception across await, captured-state
layout & resume pointers). Findings cite real `file:line`; uncertain ones
are flagged `(à confirmer)`.

---

## Résumé

| Sévérité | Compte | Items |
|---|---|---|
| **S1** (miscompile / mémoire) | 1 | AV-1 |
| **S2** (logique / archi) | 4 | AV-2, AS-1, AS-2, ARCH-1 |
| **S3** (convention / dette / taille) | 5 | AV-3, AS-3, SSOT-1, SIZE-1, SIZE-2 |
| **S4** (nommage / idiome / perf mineure) | 4 | DUP-1, DUP-2, PERF-1, NIT-1 |

**Total : 14 findings.**

Verdict global : les deux passes sont **majoritairement saines et
remarquablement bien documentées** (les `//!` énoncent les invariants de
soundness explicitement). La légalité de la vectorisation est correcte sur
les axes classiques — pas de dépendance portée par la boucle (index
non-décalé obligatoire), pas de réduction vectorisée (seul `d[i] = …` est
admis, jamais `acc += …`), trap zéro-diviseur préservé (`Div` exclu). La
capture d'état async est correcte par construction (tous les params + tous
les locals sont hissés sur le frame → rien ne peut être perdu à travers un
suspend). **Deux trous de soundness restent** : (AV-1) le garde de bornes
n'est vérifié que sur la destination, jamais sur les **buffers source** ;
(AV-2) la neutralisation du span dégénéré runtime repose sur une division
**signée** mais le code n'impose pas la signedness. Côté async, le risque
principal est (AS-1) le teardown qui ne libère que les chaînes FFI.

Correction importante de la prémisse : sur les fichiers « trop longs »,
**les lignes de production sont sous le plafond CONV-017** — les comptes
1044 / 686 / 643 sont dominés par les modules de test (voir SIZE-1).

---

## Findings

### AV-1 — [S1] Le garde de bornes n'est prouvé que sur la **destination** ; les loads source perdent leur trap (heap over-read)

`auto_vectorize/mod.rs:247` n'appelle `dst_bounds_proven_safe` que sur la
**destination** `dst` :

```
if !dst_bounds_proven_safe(dst, &range.hi, range.inclusive, self.locals) {
    return None;
}
```

Or `emit.rs:34-51` (`build_vec` sur `HirExprKind::Index`) reconstruit
chaque load source `s[i]` en `VectorOp::Load`, qui est **intrinsèquement
non borné** (les builtins vectoriels n'ont pas de `BoundsCheckPolicy` ;
contrairement à `HirIndexExpr` ils ne portent aucun champ `check`). La
seule vérification de type sur la source est `src_elem != &ctx.elem_ty`
(`emit.rs:40`) — **aucune vérification de taille**.

Conséquence. Le `//!` de `mod.rs:23-36` justifie la préservation du garde
**uniquement pour le store de destination** : « vectorising it would
silently replace that trap with a heap overflow ». **Le même raisonnement
s'applique mot pour mot aux loads source, mais il n'est pas appliqué.**
Programme atteignable :

```
let d = malloc<i32>(100);   // static_buf_count = 100
let s = malloc<i32>(8);     // static_buf_count = 8
for i of 0..100 { d[i] = s[i]; }
```

- `dst_bounds_proven_safe(d, hi=100, exclusive)` → `100 <= 100` → **safe**,
  donc on vectorise.
- En scalaire, `s[i]` est `BoundsCheckPolicy::Checked` (i non prouvé
  `< 8`) → trap `axle_panic_oob` à `i == 8`.
- Vectorisé, le `VectorLoad` sur `s` lit `[iv, iv+width)` jusqu'à
  `n_vec ≈ 100` → **lecture hors-bornes du tas** (UB, segfault possible)
  **et** écriture de garbage dans `d[8..100]` au lieu de trapper.

C'est une régression de mémoire **et** une divergence de comportement
(suppression silencieuse d'un trap déterministe) — exactement la classe de
bug que le garde destination existe pour prévenir.

**Fix proposé (sema, dans cette passe).** Étendre la légalité : collecter
tout receiver source apparaissant en `Index` dans `build_vec` et exiger
pour chacun la même preuve `hi ≤ static_buf_count(src)` (ou « pas de
`static_buf_count` » → load scalaire déjà non gardé). Idéalement factoriser
`dst_bounds_proven_safe` en `index_bounds_proven_safe(buf, hi, …)` et
l'appliquer à `{dst} ∪ {sources}`. À défaut de preuve sur **toutes** les
sources, laisser la boucle scalaire.

`(à confirmer)` : que le load scalaire source soit bien stampé `Checked`
dans la config décrite (dépend de la passe `index_signedness` /
bounds-policy, hors scope lu). Le raisonnement de symétrie avec le store
rend la chose hautement probable.

---

### AV-2 — [S2] La neutralisation du span dégénéré runtime repose sur une division **signée** non garantie

Le `//!` de `mod.rs:45-64` documente que pour un span runtime `hi < lo`, la
machine émise tourne zéro fois **parce que** la division `(hi - lo) / width`
est signée et tronque vers zéro → `n_vec ≤ lo` → garde `iv < n_vec` faux dès
la première itération. Il avertit même : « a future change that recomputed
the span as unsigned would break the degenerate case ».

Mais `emit.rs:241-256` (`build_n_vec`) construit ce calcul avec
`ty = plan.iv_ty` pour les `ArithOp::Sub/Div/Mul` :

```
let chunks = self.arith(ArithOp::Div, count, w_div, &ty, span);
```

La signedness de la division émise par codegen découle du type
`unified_ty = iv_ty`. Or `iv_ty` est pris tel quel de l'index
(`mod.rs:230 : let iv_ty = idx.ty.clone();`) **sans vérifier qu'il est
signé**. Le champ `range.signedness` existe (il est propagé au tail en
`emit.rs:219`) mais **n'est jamais consulté dans `build_n_vec`**.

Si un type d'index **non signé** atteint la passe : pour un span runtime
`hi < lo`, `hi - lo` wrappe en grand non signé, la division **non signée**
ne tronque pas vers le bas, `n_vec` devient énorme → la boucle vectorielle
écrit largement hors-bornes. Et comme `dst_bounds_proven_safe` ne
vectorise un `hi` runtime que lorsque la destination n'a **pas** de
`static_buf_count` (`mod.rs:345-353` → `return true`), le store est `Elided`
sur un buffer de taille inconnue → **débordement de tas**.

**Fix proposé.** Soit (a) forcer la division de `build_n_vec` en signée
indépendamment de `iv_ty` (un type d'arithmétique signé dédié pour le calcul
de `n_vec`), soit (b) refuser la vectorisation quand `iv_ty` /
`range.signedness` est non signé et `hi`/`lo` ne sont pas tous deux
littéraux prouvant `lo ≤ hi`. Le doc décrit l'invariant ; le code doit
l'imposer mécaniquement.

`(à confirmer)` : qu'un type d'index non signé puisse réellement atteindre
cette passe (les indices Axle sont peut-être toujours `i64`/signés ; le
champ séparé `idx_signedness` ailleurs le suggère). Si les indices sont
toujours signés, le risque tombe à S4 (dette de robustesse + doc qui décrit
un invariant non enforced).

---

### AS-1 — [S2] Le teardown async ne libère que `async_owned_string_fields` ; les locals heap-owned capturés sur le frame peuvent fuir à l'annulation

`frame.rs:100-113` hisse **tous** les locals sur le frame, et n'enregistre
pour le teardown que ceux flaggés `owns_ffi_string` :

```
if l.owns_ffi_string {
    owned_string_fields.push(field_index);
}
```

`mod.rs:106` propage cette unique liste : `f.async_owned_string_fields =
layout.owned_string_fields.clone();`. Le test en `mod.rs:884-888` confirme
le contrat : « That list is the *sole* contract codegen reads to free the
libc buffer on cancel / teardown ».

`frame.rs:114-128` fait délibérément du frame un `Struct` (pas un `Class`),
donc **sans header RTTI et sans dtor synthétisé**. Les cleanups normaux
(insérés par `drop_insertion`, transportés verbatim par `rewrite.rs`) ne
s'exécutent que sur le **chemin nominal**, dans les arms atteints. À
l'**annulation/teardown mi-suspend**, ces statements de drop des arms
ultérieurs ne tournent jamais, et libérer l'allocation du frame ne libère
pas ses champs pointeur.

Symétrie cassée : les chaînes FFI ont une liste de teardown
(`async_owned_string_fields`) précisément parce que le frame n'a pas de
dtor ; **un local heap-owned (objet de classe, array `malloc`) vivant à
travers un `await` aurait besoin du même mécanisme, qui n'existe que pour
les chaînes.** Résultat probable : fuite à l'annulation (pas de corruption,
car aucune liste ne pointe ces champs — donc pas de double-free non plus).

**Fix proposé (selon la vérification).** Soit étendre la liste de teardown à
tous les champs heap-owned (généraliser `owned_string_fields` en
`owned_heap_fields` typés, codegen libère selon le tier), soit s'assurer
qu'`async_check` rejette explicitement un local heap-owned non-trivialement
droppable vivant à travers un suspend.

`(à confirmer)` :
1. Que `async_check` n'interdise pas déjà les objets heap-owned à travers un
   `await` (auquel cas finding caduc → S4 doc).
2. La note mémoire « own/shared parse-only » suggère que les objets
   heap-owned ne sont peut-être pas encore pleinement réalisés → sévérité
   réelle possiblement S3. À trancher contre `async-exceptions.md` /
   `memory/`.

---

### AS-2 — [S3] `normalize::rewrite_stmt` hisse les awaits de 5 kinds seulement, avec `_ => {}`

`normalize.rs:73-109` matche `&mut stmt.kind` et ne hisse les awaits que
pour `VariableDecl | Expression | Return | If | Throw`, le reste tombant en
`_ => {}` (l.108). C'est légal vis-à-vis des watchdogs (à l'intérieur d'un
`impl HirStmtRewrite`, descente déléguée à `walk_stmt_rewrite`), et les
têtes de boucle sont couvertes par `async_check` (awaits interdits dans les
boucles). Mais :

- Un `await` dans le **scrutateur d'un `match`** en position statement (si
  un tel `HirStmtKind` existe) ne serait pas hissé. Il resterait inline,
  atteindrait `segments::lower_compound`'s `other =>` (`segments.rs:306`) et
  serait gardé verbatim → suspension inline. Selon que codegen gère un await
  inline en scrutateur, c'est OK ou un miscompile.

`(à confirmer)` : si Axle modélise `match` comme expression (donc traité par
le bras `Expression` → `hoist_in_expr`), alors c'est `child_exprs_mut` qui
décide (voir AV-3/AS-3) ; si `match` est un statement à part entière, c'est
le `_ => {}` qui le rate. À vérifier contre le catalogue `HirStmtKind`.

---

### AV-3 / AS-3 — [S3] `child_exprs_mut` (`normalize.rs:171-198`) : `_ => Vec::new()` masque les nouveaux variants porteurs d'await

`child_exprs_mut` énumère à la main les enfants mutables d'une expression
pour la descente de hoisting, et termine par `_ => Vec::new()` (l.197). Un
**nouveau** `HirExprKind` capable d'héberger un `await` (p.ex. un futur
conteneur d'expressions) ne serait **pas descendu** → l'await imbriqué ne
serait pas hissé → le segmenter ne le verrait pas comme suspension → await
laissé inline ou perdu selon la position.

C'est le pendant exact de la philosophie CONV-003/028 (exhaustivité = le
compilateur garde l'invariant) appliquée à un walker manuel : ici le `_`
transforme un oubli en bug silencieux au lieu d'une erreur de compilation.
Atténuation partielle : `segments::stmt_contains_await` (`segments.rs:436`)
utilise, lui, un `HirVisit` **exhaustif** — il *détecterait* l'await et
router­ait vers `lower_compound`, dont le `other =>` le garde inline. Donc
pas de perte totale, mais incohérence de traitement (inline vs hissé) selon
le variant, fragile.

**Fix proposé.** Documenter que `child_exprs_mut` doit lister tout variant
porteur d'expressions, et idéalement ajouter un test-garde
(`assert_well_formed`-style) ou un commentaire pointant le risque ; à
minima, harmoniser avec la liste exhaustive du visiteur central.

---

### ARCH-1 — [S2] `segments.rs` est exactement au plafond CONV-017 (450 l. de production, 0 ligne de test) et porte 6 responsabilités

`segments.rs` n'a **aucun** module `#[cfg(test)]` (il finit à `l.450` sur
`stmt_contains_await`). Ses 450 lignes sont donc **toutes** de production,
**pile au plafond dur** de `check_file_lengths.sh` (CONV-017) : le prochain
ajout casse le watchdog. Et il mélange des responsabilités distinctes :

1. `build_machine` — assemblage du `while(true)` (l.34-74).
2. `Segmenter::lower_stmts` / `lower_compound` / `lower_branch` —
   segmentation & contrôle de flot (l.115-324).
3. `emit_suspension` — émission d'une suspension (pend store + state store +
   return + garde re-entry + await re-pointé) (l.139-266) : ~127 lignes, la
   plus grosse méthode.
4. `into_dispatch` + `state_eq` — assemblage de la chaîne `else-if` (l.327-383).
5. `try_extract_suspension` (l.389-433) + `stmt_contains_await` (l.436-450) —
   fonctions libres d'analyse.

**Découpage proposé** (par taxonomie du langage compilé, CONV-018) :

- `segments/suspension.rs` ← `emit_suspension` (+ helpers de pend slot).
- `segments/dispatch.rs` ← `into_dispatch` + `state_eq`.
- `segments/extract.rs` ← `try_extract_suspension` + `stmt_contains_await`.
- `segments/mod.rs` ← `build_machine` + le cœur `Segmenter` (lower_*),
  wiring + re-exports (CONV-019).

Cela ramène chaque fichier bien sous le cap et isole la machine de
suspension (la zone mémoire-sensible : pend slot layout, resume pointers)
dans son propre fichier testable.

---

## Doublons

### DUP-1 — [S4] `pend_store` reconstruit un `Assign → HirLValue::Field` inline au lieu d'un helper `RefRewriter`

`segments.rs:154-173` construit à la main l'expression
`frame.__pend_j = <fut>` (Assign vers `HirLValue::Field { receiver,
index, origin }`). Or `RefRewriter` expose déjà `field_read`
(`rewrite.rs:134`) et `state_store` (`rewrite.rs:101`) qui suivent
exactement le même patron (frame_receiver + Field). Le store de champ
générique manque : un `RefRewriter::field_store(index, value, span)
-> HirStmt` (miroir de `field_read`) supprimerait ce bloc dupliqué et
centraliserait la construction des accès frame (un seul endroit qui connaît
`origin = layout.type_id` et `frame_receiver`). `state_store` deviendrait
alors `field_store(0, int_lit(state), span)`.

### DUP-2 — [S4] `HirStmt::Return(None)` construit 4× à l'identique

`segments.rs` : suspend return (l.177), garde re-entry return (l.207),
function-end return (l.55), fallback `into_dispatch` (l.360). Quatre
`HirStmt::new(HirStmtKind::Return(None), span)` identiques → un helper local
`fn return_none(span) -> HirStmt` (ou méthode `Segmenter::yield_return`)
améliorerait la lisibilité et garantirait la cohérence du span synthétique.

---

## Fichiers trop longs / découpage

### SIZE-1 — [S3] Correction de prémisse : les fichiers « 1044 / 686 / 643 » sont dominés par les tests ; la **production** est sous CONV-017

CONV-017 mesure les **lignes de production** (hors `#[cfg(test)] mod`).
Mesures réelles :

| Fichier | Lignes physiques | Début `mod tests` | **Production** | Statut CONV-017 |
|---|---|---|---|---|
| `async_lowering/mod.rs` | 1044 | l.153 | **~152** | ✅ très en dessous |
| `auto_vectorize/emit.rs` | 686 | l.360 | **~359** | ✅ |
| `auto_vectorize/mod.rs` | 643 | l.386 | **~385** | ✅ |
| `async_lowering/segments.rs` | 450 | (aucun) | **450** | ⚠️ pile au cap (ARCH-1) |
| `async_lowering/normalize.rs` | 199 | (aucun) | 199 | ✅ |
| `async_lowering/rewrite.rs` | 187 | (aucun) | 187 | ✅ |
| `async_lowering/frame.rs` | 137 | (aucun) | 137 | ✅ |

Donc **aucun découpage de production n'est requis pour mod.rs/emit.rs** ; le
seul vrai sujet de taille est `segments.rs` (ARCH-1). La prémisse « mod.rs
1044 lignes → MUST split » ne tient pas au sens CONV-017.

### SIZE-2 — [S3] Le module de test de `async_lowering/mod.rs` (l.153-1044, ~890 lignes) gagnerait à être extrait

Même si CONV-017 ne le compte pas, un module de test de ~890 lignes dans le
`mod.rs` d'entrée nuit à la lisibilité du wiring (CONV-019 veut un `mod.rs`
léger). Proposition : déplacer les tests vers
`async_lowering/tests.rs` (`#[cfg(test)] mod tests;` + `#[path]` ou
sous-module fichier), laissant `mod.rs` à ses ~152 lignes de production
(`run`, `lower_one`, `CallSites`, `synth`). Idem (moindre) pour `emit.rs`
(359 prod / 327 test) et `auto_vectorize/mod.rs` (385 / 258).

---

## Centralisation / SSOT

### SSOT-1 — [S3] L'index `0` du champ `__state` est un littéral magique répété

L'invariant « `__state` est le champ 0 du frame » est codé en dur comme
littéral `0` à trois endroits sémantiquement liés :

- `frame.rs:86-90` — `__state` poussé en premier (implicitement index 0).
- `rewrite.rs:113-115` — `state_store` écrit `index: 0`.
- `segments.rs:365` — `state_eq` lit `field_read(0, HirType::I64, span)`.

Le **nom** du champ est déjà SSOT (`ASYNC_STATE_FIELD`,
`naming.rs`), mais pas son **index**. Un `const ASYNC_STATE_FIELD_INDEX:
u32 = 0` (dans `axle_hir::naming` ou `axle_common::abi`, à côté de
`ASYNC_STATE_DONE`) supprimerait le drift potentiel : si un jour le layout
préfixe un autre mot avant `__state`, les trois sites doivent changer
ensemble — aujourd'hui rien ne le garantit (CONV-007 esprit). Sévérité
modérée car le frame est synthétisé par cette même passe (drift intra-passe),
mais le contrat est lu par codegen (`coro_create`, pump runtime) → la
constante mérite d'être nommée et partagée.

Note positive SSOT : `SIMD_BASELINE_LANE_BITS`, `AUTOVEC_MIN_TRIP_COUNT`
(limits), `ASYNC_STATE_DONE` (abi), `async_frame_name` /
`async_pend_field_name` / `async_await_temp_name` / `ASYNC_FRAME_PARAM_NAME`
(naming) sont tous correctement centralisés. `AUTOVEC_IV_NAME`
(`emit.rs:20`) est un nom local non partagé → acceptable.

---

## Autres observations (perf / robustesse mineures)

### PERF-1 — [S4] `stmt_contains_await` re-scanne les sous-arbres à chaque statement

`segments.rs:436-450` (`stmt_contains_await`) lance un `HirVisit` complet
par statement non-suspension dans `lower_stmts` (`segments.rs:121`). Combiné
à la récursion `lower_compound → lower_stmts`, un corps profondément imbriqué
est re-scanné à chaque niveau → coût ~`O(profondeur · taille)`. Sans impact
correctness ; pour des corps async réalistes (peu d'awaits) c'est négligeable,
mais un calcul unique « contient-await » mémoïsé par sous-arbre l'éliminerait
si jamais ça devient chaud.

### NIT-1 — [S4] `add_pend_slot` fait croître les champs d'un `Struct` déjà `push_type`'d

`frame.rs:37-63` mute la liste `fields` d'un type déjà inséré
(`frame_fields_mut` → `program.types.get_mut`). C'est correct (intra-passe,
avant codegen, aucun consommateur n'a caché la taille), et la croissance est
contiguë & cohérente avec `next_index`. Simple note de vigilance : tout futur
consommateur qui lirait la taille/layout du frame **entre** `build_for` et la
fin de `async_lowering::run` verrait un struct incomplet. À garder en tête si
l'ordre des passes change (CONV-027 en esprit — ici non violé).

---

## Synthèse priorisée

| # | Sév. | Fichier:ligne | Essence | Action |
|---|---|---|---|---|
| **AV-1** | **S1** | `auto_vectorize/mod.rs:247` ; `emit.rs:36-51` | Garde de bornes prouvé sur la **dst** seule ; loads **source** non bornés → heap over-read + trap supprimé | Étendre `*_bounds_proven_safe` à toutes les sources ; sinon scalaire |
| **AV-2** | **S2** | `auto_vectorize/emit.rs:241-256` | `build_n_vec` divise en `iv_ty` ; span dégénéré runtime `hi<lo` casse si `iv_ty` non signé → OOB | Forcer division signée OU refuser `iv_ty` non signé `(à confirmer)` |
| **AS-1** | **S2** | `async_lowering/frame.rs:100-113` ; `mod.rs:106` | Teardown ne libère que `async_owned_string_fields` ; autres locals heap-owned du frame fuient à l'annulation (frame = Struct sans dtor) | Généraliser la liste de teardown OU vérifier le rejet par `async_check` `(à confirmer)` |
| **ARCH-1** | **S2** | `async_lowering/segments.rs` (450/450) | Pile au cap CONV-017, 6 responsabilités | Scinder en `suspension.rs` / `dispatch.rs` / `extract.rs` / `mod.rs` |
| **AS-2** | **S3** | `async_lowering/normalize.rs:108` | `_ => {}` : awaits en tête de stmts non listés non hissés (match-scrutinee ?) | Vérifier vs catalogue `HirStmtKind` `(à confirmer)` |
| **AV-3/AS-3** | **S3** | `async_lowering/normalize.rs:197` | `child_exprs_mut` `_ => Vec::new()` masque les nouveaux variants porteurs d'await | Harmoniser avec le visiteur exhaustif + test-garde |
| **SSOT-1** | **S3** | `frame.rs:86`, `rewrite.rs:113`, `segments.rs:365` | Index `0` du `__state` en dur (3 sites) | `const ASYNC_STATE_FIELD_INDEX` partagé |
| **SIZE-1** | **S3** | mod.rs/emit.rs | « Oversized » = tests ; production sous cap | Pas de split production requis (sauf segments) |
| **SIZE-2** | **S3** | `async_lowering/mod.rs:153-1044` | Module de test ~890 l. dans le `mod.rs` d'entrée | Extraire vers `tests.rs` |
| **DUP-1** | **S4** | `segments.rs:154-173` | `pend_store` inline vs helper | `RefRewriter::field_store` |
| **DUP-2** | **S4** | `segments.rs:55,177,207,360` | `Return(None)` ×4 | helper `return_none(span)` |
| **PERF-1** | **S4** | `segments.rs:436` | re-scan await O(prof·n) | mémoïsation si chaud |
| **NIT-1** | **S4** | `frame.rs:37-63` | croissance d'un struct post-`push_type` | note de vigilance (non violé) |

**Recommandation d'ordre de traitement** : AV-1 (mémoire, atteignable) →
AS-1 (fuite, vérifier le scope) → AV-2 (robustesse signedness) → ARCH-1
(débloque les futurs ajouts à `segments.rs`) → S3/S4.

**À préserver (contrat de test).** Aucun finding ne propose de modifier les
samples ou invariants. Les samples nommés dans les docs des passes —
`vectorize_degenerate_runtime_range` (AV-2), `try_catch_*`, et les tests
unitaires de `dst_bounds_proven_safe` / `add_pend_slot` / pend contigus /
owned-string — doivent rester verts ; un fix d'AV-1 doit **ajouter** un
sample (source plus petite que la dst) sans toucher l'existant.
