# Perf codegen — Intrinsics LLVM

**Date:** 2026-06-29
**Lens:** perf

> Audit de consolidation, lentille **perf** : intrinsèques LLVM
> sous-exploitées dans
> `crates/axle_codegen/src/hir_codegen/optimization/intrinsics/`
> (`memcpy_inline`, `lifetime`, `assume`, `fast_math`). Aucune
> modification de code, aucune feature : on identifie l'intrinsèque
> manquante, le fait sema qui la débloquerait, le gain attendu, et on
> marque toute optimisation **non sûre**. Chaque finding cite un
> `fichier:ligne` réel.
>
> Règle d'or rappelée : un IR sous-optimal = un fait sema non stampé.
> Quand le fix vit en sema, c'est noté ; quand c'est une politique
> d'émission codegen « gratuite » (alignement, flag déjà disponible),
> c'est noté aussi.

---

## Résumé

Les quatre intrinsèques sont **présentes et correctement plombées**
là où elles sont câblées. Le sujet de cet audit n'est pas leur
correction mais leur **couverture** : plusieurs sites chauds émettent
encore l'IR « nu » alors qu'un fait connu (mode FP, layout du type,
guard franchi) autoriserait l'intrinsèque.

Constat de cadrage important (anti-faux-positif) :

- **`@llvm.assume` est, lui, bien exploité.** Il est émis sur le
  fast-path arène (`alloc/arena_inline.rs:295`) **et** dans le ok-block
  de *tous* les runtime guards (OOB, div-by-zero, float-div,
  vector-div, array-size) via `runtime/call_builder.rs:281`
  (`assume(!bad)`). Pas de gisement P1 ici — voir §F-7 pour le seul
  reliquat marginal.

| Prio | Finding | Intrinsèque | Nature du fix |
|---|---|---|---|
| **P1-hot** | F-1 — `FpMode::Fast` jamais stampé (`@fast`/`@strict` non câblés) → `reassoc`/`nnan`/`ninf`/`afn` indisponibles partout | fast_math | **sema** (gap) |
| **P1-hot** | F-2 — réductions vectorielles `llvm.vector.reduce.fadd` émises **sans** flag FP → réduction *ordonnée* (séquentielle), SIMD-reduce castré | fast_math | codegen (lit `fp_mode`) |
| **P2** | F-3 — copies de struct `Shared::wrap`/`try_unwrap` en `memcpy align 1` (allocateurs sur-alignés) | memcpy | codegen (layout) |
| **P2** | F-4 — lifetime function-scope only → pas de stack-coloring des bindings disjoints | lifetime | sema (scope tracker) |
| **P2** | F-5 — `llvm.fma` vectoriel émis sans flag FP (contract/reassoc) | fast_math | codegen (lit `fp_mode`) |
| **P3** | F-6 — pas d'émetteur `@llvm.memset.inline` pour petites tailles const | memcpy/memset | codegen (politique) |
| **P3** | F-7 — `IntRange` (bounds::infer) non publié sur HIR → pas de `!range`/`assume` sur les entiers généraux | assume/range | sema (publier le champ) |
| **P3** | F-8 — un alloca de boucle bypass `build_entry_alloca` (pas de lifetime marker) | lifetime | codegen |
| **P3** | F-9 — intrinsèques libm fidèles (`llvm.sqrt`/`fabs`/…) sans flag FP | fast_math | codegen (lit `fp_mode`) |
| note | F-10 — lifetime size operand `-1` (immarg) au lieu de la taille réelle | lifetime | bloqué LLVM (documenter) |

---

## Findings

### [P1-hot] — **crates/axle_hir/src/program/function.rs:22-24, 215**
**Intrinsic manquant** : aucun (en amont) — c'est le **fait** qui manque.
`fast_math::flags_for` (`optimization/intrinsics/fast_math.rs:47-53`)
mappe `FpMode::{Strict→0, Contract→contract, Fast→tous}`. Mais
`HirFunction.fp_mode` **vaut toujours `Contract`** : le commentaire SSOT
le dit noir sur blanc — *« Today every HirFunction carries Contract by
default; the `@fast` / `@strict` / `@nnan` / `@ninf` annotations
parse-side will drive Fast / Strict in a follow-up »*
(`function.rs:22-24`).

**Fait sema** : la seule valeur jamais produite est `Contract`
(fusion `fma` autorisée, rien d'autre). Conséquence : `reassoc`,
`nnan`, `ninf`, `nsz`, `arcp`, `afn` ne sont **jamais** émis par tout
le compilateur. Or `reassoc` est la clé qui débloque :
- la vectorisation des boucles de réduction FP (sommes, dot-products) ;
- la réassociation d'accumulateurs (cf. roadmap `optimisations.md` S1.1 /
  S2.6, identifiés comme la **dominante du bench**).

**Gain attendu** : majeur sur tout noyau numérique avec réduction
(`sum`, moyenne, norme) — la roadmap chiffre S1.1+S2.6 à 2-3×. Tant que
`Fast` n'est pas stampable, ce gain est **structurellement inaccessible**.

**Soundness** : `Fast` change la sémantique IEEE-754 (NaN, zéros signés,
réassociation) — ne doit être stampé que sur opt-in explicite
(`@fast`). C'est précisément pourquoi le fix vit en sema (front-end :
lexer/parser de l'annotation → `fp_mode` sur `HirFunction`), pas en
codegen. Émettre `Fast` par défaut serait un **miscompile** des
programmes hash/crypto.

**Réf** : `function.rs:22-38, 210-215` ; `fast_math.rs:47-53`.

---

### [P1-hot] — **crates/axle_codegen/src/hir_codegen/vector_builtins/reduce.rs:56-59, 152**
**Intrinsic manquant** : flag fast-math sur l'appel
`llvm.vector.reduce.fadd` (et `fmax`/`fmin`). Le site construit
l'intrinsèque puis renvoie le résultat **sans** `apply_to_float` /
`apply_to_instruction` :
```
let site = cg.mcg.builder.build_call(func, &args, labels::LL_VEC_REDUCE_FADD)?;
llvm_helpers::call_site_basic(site)   // ← aucun flag FP attaché
```
**Fait sema** : `HirFunction.fp_mode`. Sémantique LLVM —
`llvm.vector.reduce.fadd(start, vec)` est une réduction **strictement
ordonnée** (séquentielle, lane par lane) *sauf* si l'appel porte le flag
`reassoc`, qui autorise la réduction en arbre (pairwise). Sans flag,
l'intrinsèque « SIMD reduce » produit exactement le code séquentiel
qu'on cherchait à éviter — le `sum` vectoriel demandé par l'utilisateur
ne profite pas du parallélisme.

**Gain attendu** : la réduction en arbre transforme un chemin critique
de longueur `lanes` en `log2(lanes)` — typiquement 4× sur AVX2 (8
lanes f32), davantage sur AVX-512. Direct sur le builtin `sum`.

**Soundness** : `reassoc` réassocie les additions FP → résultat
potentiellement différent au dernier ULP. **N'est sûr que si
`fp_mode` l'autorise** (`Fast`). Donc ce finding est le **co-requis
codegen de F-1** : même si F-1 câble `Fast`, rien ne se produit ici tant
que `reduce.rs` ne lit pas `fp_mode` pour stamper le flag. Sous
`Contract` (défaut actuel) l'ordre doit rester séquentiel — l'absence de
flag est alors *correcte*, pas un bug. À corriger **ensemble**.

**Réf** : `reduce.rs:56-59` (fadd), `reduce.rs:152` (fmax/fmin) ;
comparer à `ops/arith.rs:139-141` qui, lui, applique bien
`apply_to_instruction` sur l'arith vectorielle.

---

### [P2] — **crates/axle_codegen/src/hir_codegen/alloc/transitions.rs:101, 168**
**Intrinsic manquant** : alignement réel sur le `build_memcpy` des
transitions d'ownership (et, accessoirement, `@llvm.memcpy.inline` pour
les petites tailles). Les deux sites copient toute la struct avec
**`align 1`** :
```
cg.mcg.builder.build_memcpy(shared, 1, src, 1, size)?;   // :101 (wrap)
cg.mcg.builder.build_memcpy(own, 1, shared, 1, size)?;    // :168 (try_unwrap)
```
Le commentaire `:98-100` assume `align 1` comme *« conservative lower
bound — both pointers come from allocators that over-align »*.

**Fait sema/layout** : le type concret `T` est résolu (`resolve_struct_type`,
`:73/:123`) et sa taille vient de `st.size_of()`. L'alignement ABI de `T`
est donc connu via le datalayout LLVM. `axle_shared_alloc` (header 16B)
et `malloc` rendent des pointeurs ≥ 16B-alignés, donc **passer
l'alignement ABI de `T` (≤ 16) est sûr** et laisse LLVM élargir la
paire load+store inline en stores vectoriels.

**Gain attendu** : sur des classes de quelques dizaines d'octets, une
copie `align 8/16` se vectorise (1-2 stores 128/256-bit) vs une copie
octet-conservatrice. Marginal par site, mais ces transitions sont sur le
chemin `Shared::wrap`/`try_unwrap`.

**Soundness** : sûr car les allocateurs sur-alignent et le type est
statiquement connu (le commentaire `:54-57` garantit déjà static ==
dynamic au site `wrap`). Annoncer un `align` **supérieur** à
l'alignement réel serait UB — ici on annonce l'alignement ABI du type,
qui est un minorant garanti. **(à confirmer : que `st.get_alignment()`
soit exposé sans recalcul ; sinon lire le datalayout au site.)**

Note : `size` est une const-expr `ptrtoint(GEP)`, pas un `u64` littéral,
donc `emit_memcpy_inline(len: u64)` ne peut pas la consommer telle
quelle — le passage à `memcpy.inline` pour petites structs demanderait
un const-fold de la taille (lié à F-6). Le fix d'alignement, lui, est
immédiat.

**Réf** : `transitions.rs:90-101` (`emit_share_owned`), `:115-168`
(`emit_try_unwrap`) ; `memcpy_inline.rs:48-78`.

---

### [P2] — **crates/axle_codegen/src/hir_codegen/optimization/intrinsics/lifetime.rs:29-34 (doc), mem/memory.md:166-173**
**Intrinsic manquant** : granularité **lexicale** des marqueurs
`@llvm.lifetime.start/end`. Aujourd'hui ils sont **function-scope** :
`emit_start` après l'alloca du bloc d'entrée, `emit_end` avant chaque
terminateur de sortie (doc `lifetime.rs:14-18` + `:29-34`).

**Fait sema** : un *scope tracker* HIR (lexical) — quel binding vit dans
quel bloc. Sans lui, un `for { let tmp = … }` alloue `tmp` dans le bloc
d'entrée et son `lifetime.end` atterrit en fin de fonction, donc LLVM ne
peut **pas** réutiliser (stack-color) ce slot pour un binding frère
disjoint dans le temps.

**Gain attendu** : la doc `lifetime-fn.md:22-23` chiffre **5-15 % de
réduction de la frame stack** à `-O2+` sur des fonctions à nombreux
bindings courts. Effet cache/registres sur les fonctions chaudes à gros
corps.

**Soundness** : déjà sûre côté invariant — `lifetime.rs:19-27`
garantit qu'on ne marque que des allocas **non-échappantes** (escape
analysis sema). Resserrer à la portée lexicale reste sûr **tant que** le
tracker ne ferme pas un slot dont l'adresse a fui ; la condition
d'escape doit donc être réévaluée par bloc, pas par fonction. Un
`lifetime.end` prématuré sur un slot encore vivant = UB sur tout accès
ultérieur.

**Réf** : `lifetime.rs:14-18, 29-34` ; doc `codegen/lowering/memory.md:166-173` ;
`codegen/optimization/lifetime-fn.md:16-23`.

---

### [P2] — **crates/axle_codegen/src/hir_codegen/vector_builtins/fma.rs:86**
**Intrinsic manquant** : flag fast-math sur l'appel `llvm.fma.vNfM`.
```
let call = cg.mcg.builder.build_call(func, &metadata, labels::LL_VEC_FMA)?;
llvm_helpers::call_site_basic(call)   // ← aucun flag FP
```
**Fait sema** : `HirFunction.fp_mode`. Sur un `fma`, le flag utile est
`contract` (autorise la fusion en chaîne) et surtout `reassoc`/`afn`
quand le `fma` participe à un dot-product réassociable.

**Gain attendu** : modéré. Le `contract` est en grande partie redondant
(le `fma` *est* déjà la contraction), mais `reassoc` débloque la
réassociation d'une chaîne de `fma` (dot-product déroulé) — combiné à
F-1/F-2.

**Soundness** : identique à F-2 — sûr seulement sous `fp_mode` permissif.
Co-requis de F-1.

**Réf** : `fma.rs:86` ; contraste avec `ops/arith.rs:139-141`.

**Asymétrie connexe (P3)** : `vector_builtins/cmp.rs:44`
(`build_float_compare` OEQ vectoriel) **n'applique pas** `fp_mode`,
alors que le `fcmp` scalaire le fait (`ops/cmp.rs:113-114`). Même cause
(site vectoriel non câblé), même co-requis F-1 ; impact négligeable (un
`fcmp` ne profite que de `nnan`/`ninf`), mais c'est une incohérence
d'émission à aligner sur le chemin scalaire.

---

### [P3] — **crates/axle_common/src/limits.rs:38-42 ; aggregates/array/fill.rs:94,113 ; loops/idiom.rs:73 ; alloc/heap.rs:94**
**Intrinsic manquant** : `@llvm.memset.inline` pour les memset de taille
constante ≤ `MEMCPY_INLINE_MAX_BYTES`. Tous les sites de fill
byte-réplicable passent par `build_memset` (intrinsèque régulière, qui
laisse LLVM choisir inline vs appel libc selon son heuristique).

**Fait sema** : la taille const est connue (idiome `array_idioms`,
fill stack `heap.rs`). Le commentaire de `MEMCPY_INLINE_MAX_BYTES`
(`limits.rs:38-42`) mentionne explicitement *« emitted inline via
@llvm.memcpy.inline / **@llvm.memset.inline** »* — mais **aucun émetteur
`memset.inline` n'existe** dans `intrinsics/` (seul `memcpy_inline.rs`
est présent). La doc référence donc une intrinsèque non implémentée.

**Gain attendu** : faible. À `-O2`, LLVM inline déjà presque toujours un
`memset` de petite taille const ; le gain ne se manifeste qu'à `-O0` ou
quand l'heuristique préfère à tort l'appel libc. Symétrie avec
`memcpy.inline` surtout pour la cohérence (et tenir la promesse du
commentaire SSOT).

**Soundness** : sûr (taille const, pas d'overlap sur un fill). Aucun
risque.

**Réf** : `limits.rs:38-42` ; `aggregates/array/fill.rs:94,113-115` ;
`loops/idiom.rs:73` ; `alloc/heap.rs:94`.

---

### [P3] — **crates/axle_sema/src/hir_builder/bounds/mod.rs:110-142, infer.rs:20**
**Intrinsic manquant** : `@llvm.assume(idx < N)` / `!range` sur les
**loads d'entiers généraux**. `bounds::infer` calcule un `IntRange
[lo, hi)` riche (littéraux, induction `0..N`, `&`-masks, arith
propagée) — mais ce range est **vivant uniquement pendant le lowering**,
jamais publié comme champ HIR persistant (confirmé : il n'alimente que
`check_index_access`, pas un champ lu par codegen).

**Fait sema** : il manque un champ HIR « range prouvé » sur les
expressions/locals entières (analogue à `idx_signedness`). La doc
`range_md.rs:14-16` l'annonce d'ailleurs au futur : *« Bounds-driven
integer ranges ride on the same `attach_int_range` builder **once
bounds::infer data reaches load sites** »* — donc le builder côté
codegen existe (`attach_int_range`, `range_md.rs:39`), il attend juste le
fait sema.

**Gain attendu** : marginal et conditionnel (gate S2.5 de la roadmap) —
permet d'éliminer des extensions/comparaisons redondantes et conditionne
S1.1. Pas un levier chaud en soi.

**Soundness** : `!range`/`assume` sur un range **faux** = UB
(LLVM replie en `unreachable`). Le builder `attach_int_range`
(`range_md.rs:39-74`) garde déjà contre les endpoints non représentables
— le fait publié devra être tout aussi conservateur (intervalle prouvé,
jamais élargi). Note positive : `idx_signedness::KnownNonNeg` est, lui,
déjà exploité — mais via `zext` (`mem/index/gep.rs:86-90`), qui porte la
non-négativité **mieux** qu'un `assume` redondant ; donc pas de gisement
`assume` côté index.

**Réf** : `bounds/mod.rs:110-142` (IntRange, lowering-only) ;
`bounds/infer.rs:20-58` ; `range_md.rs:14-16, 39-74`.

---

### [P3] — **crates/axle_codegen/src/hir_codegen/alloc/array_free.rs:232**
**Intrinsic manquant** : `@llvm.lifetime.start/end` sur le compteur de
boucle du walk de cleanup tableau. Ce slot est créé directement par
`builder.build_alloca` **sans** passer par `build_entry_alloca`
(`alloc/stack.rs:38-77`, le seul chemin qui enregistre un `LifetimeSlot`)
:
```
let i_slot = cg.mcg.builder.build_alloca(i64_ty, labels::LL_ARR_FREE_I_SLOT)?;
```
**Fait sema** : aucun — c'est un slot purement synthétique de codegen.

**Gain attendu** : négligeable (un i64 dans une fonction de cleanup
froide), mais c'est le seul alloca recensé qui échappe au tracker
lifetime. Signalé pour exhaustivité du finding F-4.

**Soundness** : sûr d'ajouter le marqueur (slot non-échappant par
construction). Aucun risque.

**Réf** : `array_free.rs:232` ; contraste avec les ~16 sites qui passent
bien par `build_entry_alloca` (var_decl, tuple, struct_init, try_layout,
vector_builtins/fma+reduce spill slots, …).

---

### [P3] — **crates/axle_codegen/src/hir_codegen/ops/float_intrinsic.rs:61-65**
**Intrinsic manquant** : flag fast-math sur les appels `@llvm.sqrt.f64` /
`@llvm.fabs.f64` / `floor` / `ceil` / `trunc` (lowering fidèle des libm,
`function.rs:58-90`).
```
let site = cg.mcg.builder.build_call(func, &[lowered.into()], labels::LL_NOOP)?;
cg.call_basic_value(site, …)   // ← aucun flag FP
```
**Fait sema** : `HirFunction.fp_mode`. Seul `sqrt` profite réellement de
`afn`/`ninf`/`nnan` (élimine la vérification de domaine / autorise une
approximation). `fabs`/`floor`/`ceil`/`trunc` sont exacts — aucun flag
utile.

**Gain attendu** : très faible ; pertinent seulement sur du code
`sqrt`-lourd sous `Fast`.

**Soundness** : `nnan`/`ninf` sur `sqrt` supposent l'absence d'entrée
négative/NaN → sûr uniquement sous `fp_mode = Fast`. Co-requis de F-1.

**Réf** : `ops/float_intrinsic.rs:61-65` ; `function.rs:58-90`.

---

### [note] — **crates/axle_codegen/src/hir_codegen/optimization/intrinsics/lifetime.rs:80-95**
**Observation (pas un gisement actionnable)** : `emit_start`/`emit_end`
passent `i64 -1` (sentinelle « whole allocation ») au lieu de la taille
réelle. C'est une **contrainte LLVM**, pas un oubli : `BasicTypeEnum::
size_of()` renvoie une `ptrtoint(GEP)` const-expr que l'opérande
`immarg i64` de l'intrinsèque **rejette** (`lifetime.rs:82-86`). Le
stack-coloring fonctionne quand même avec `-1` (les marqueurs bornent le
*quand*, pas le *combien*). Une taille précise affinerait le coloring
mais nécessiterait un const-fold de `size_of` en littéral. À documenter
comme limitation connue, pas à « corriger » naïvement.

---

## Synthèse priorisée

| Ordre | Finding | Fichier:ligne | Fix vit en | Sûr ? |
|---|---|---|---|---|
| 1 | **F-1** `FpMode::Fast` jamais stampé (`@fast` non câblé) | `axle_hir/.../function.rs:22-24` | **sema** (front-end) | n/a (gap) |
| 2 | **F-2** `vector.reduce.fadd` sans `reassoc` → réduction ordonnée | `vector_builtins/reduce.rs:56-59,152` | codegen (lit `fp_mode`) | seulement sous `Fast` |
| 3 | **F-3** memcpy struct `align 1` (transitions) | `alloc/transitions.rs:101,168` | codegen (layout) | **oui** (allocs sur-alignés) |
| 4 | **F-4** lifetime function-scope (pas de stack-coloring lexical) | `lifetime.rs:29-34` | sema (scope tracker) | oui si escape revérifié/bloc |
| 5 | **F-5** `llvm.fma` vectoriel sans flag FP | `vector_builtins/fma.rs:86` | codegen (lit `fp_mode`) | seulement sous `Fast` |
| 6 | **F-6** pas de `@llvm.memset.inline` (petites tailles const) | `limits.rs:38-42` (doc) | codegen (politique) | **oui** |
| 7 | **F-7** `IntRange` non publié → pas de `!range`/`assume` entiers | `bounds/mod.rs:110-142` | sema (champ HIR) | oui si range jamais élargi |
| 8 | **F-8** alloca boucle cleanup non lifetime-tracké | `alloc/array_free.rs:232` | codegen | **oui** |
| 9 | **F-9** intrinsèques libm (`sqrt`…) sans flag FP | `ops/float_intrinsic.rs:61-65` | codegen (lit `fp_mode`) | seulement sous `Fast` |
| — | **F-10** lifetime size `-1` (immarg) | `lifetime.rs:80-95` | bloqué LLVM | documenter |

**Lecture transversale** : le **fait sema manquant central est
`FpMode::Fast`** (F-1). Tant qu'il n'est pas stampable depuis la source
(`@fast`/`@strict`), tous les sites de réduction/fma/sqrt (F-2, F-5, F-9)
restent corrects-mais-séquentiels : émettre les flags sans le mode serait
un miscompile. Le couple **F-1 + F-2** est le seul levier *hot* (la
roadmap `optimisations.md` chiffre la réduction FP comme dominante du
bench). Les deux gains codegen **sûrs et indépendants du mode FP** sont
**F-3** (alignement memcpy) et **F-6/F-8** (hygiène d'émission), à faible
risque. **`@llvm.assume` n'est pas un gisement** : déjà câblé sur l'arène
et tous les runtime guards — F-7 ne fait qu'ouvrir un usage entier
général, marginal et gated par un champ HIR à publier.

**Méthodo de validation** (rappel `optimisations.md`) : tout fix se
benche `--min-seconds 15 --warmup 15`, on compare le delta à la std-dev,
et tout sample qui rougit (changement de résultat) fait revert — une
optimisation FP qui change un résultat hors `@fast` est un bug, pas une
optimisation.
