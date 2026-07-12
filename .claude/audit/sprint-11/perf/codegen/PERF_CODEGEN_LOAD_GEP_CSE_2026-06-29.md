# Perf codegen — Redondance GEP/load

**Date:** 2026-06-29
**Lens:** perf

> Périmètre : `mem/index/{gep.rs,field_gep.rs,read.rs,receiver.rs}`,
> `mem/field.rs`, `ctx/{cache_api.rs,block_caches.rs,cache_keys.rs}`.
> Objectif : repérer le GEP/load ré-émis, jauger la couverture **et la
> sûreté** du CSE par-bloc (`block_caches` / `cache_api`), proposer un
> fix sain (CONV-001 : un fait manquant se stampe en sema, pas un hack
> codegen) avec gain attendu et **risque de correction**. Aucune
> modification de code — audit seul.

---

## Résumé

L'infra de CSE par-bloc est, dans l'ensemble, **correcte et bien
documentée** : rotation lockstep par BB (`block_caches.rs`),
invalidation par store / call / addr_of (`clear_local_load_cache`,
`invalidate_*`), cache fn-scope réservé aux défs dominants. Le test
`rotate_clears_all_per_block_caches` verrouille l'exhaustivité de la
rotation. Je n'ai trouvé **aucun cache trop agressif laissant fuiter une
valeur périmée** dans le code lu (les règles d'invalidation tiennent).

Les redondances sont des **occasions de CSE manquées**, pas des bugs de
staleness :

- **P2** — la longueur d'un tableau dynamique (`length` du header) est
  rechargée par accès, jamais mise en cache par bloc.
- **P3** — travail de keying (`elem_llvm_for_key`, lowering récepteur/idx)
  exécuté **avant** le lookup GEP (gaspillé sur hit) ; récepteur de champ
  re-lowered/spillé par accès (peut casser la CSE GEP) ; fragilité
  structurelle des caches fn-scope / pending-store (sûreté = hooks
  d'invalidation exhaustifs, non gardés mécaniquement).

---

## Findings

### [P2] — **mem/index/gep.rs:247-264** (`load_dynamic_array_len`)

> **Déféré.** Un cache par-bloc clé `base_ptr` est **inefficace** ici : la
> garde de bornes (`emit_bounds_trap`) émet un `cond_br` qui *scinde le
> bloc* entre `arr[i]` et `arr[j]`, donc la rotation vide le cache entre
> deux accès gardés (vérifié en IR : 2 charges de `length` subsistent).
> Le rendre **fonction-scope** serait **unsound** sur branches disjointes
> (`if(c){a[0]}else{a[1]}` — la valeur SSA cachée ne domine pas l'usage →
> échec `module.verify()`). Un fix correct exige un hoist de la charge
> `length` dans le bloc d'entrée (modèle `heap_ptr_cache_fn`) —
> disproportionné pour un gain **-O0 uniquement** (LLVM CSE déjà la charge
> via `!invariant.load` dès `-O1`). _Constat original ci-dessous._


**Redondance.** Pour un tableau **dynamique** `T[]` indexé `Checked`, chaque
appel à `compute_index_gep` qui retombe sur la branche `is_dynamic_array`
(gep.rs:172-175) ré-émet le GEP du header (`header_slot`) **et** le `load`
de `length`. `arr[i] + arr[j]` dans un même bloc émet donc **deux** charges
de longueur (+ deux GEP de header). La charge porte `!invariant.load`
(gep.rs:262), donc LLVM peut les CSE/hisser à -O1+, mais à -O0 c'est de
l'IR dupliqué, et aucune entrée de cache ne court-circuite la seconde.

**Fix.** Mettre en cache la valeur `length` par bloc, clé = SSA de
`base_ptr` (un petit cache analogue à `heap_ptr_cache`, ou réutiliser
`gep_value_cache` sur le GEP du header). `length` est invariant pour un
buffer `malloc<T>(n)` (jamais redimensionné) ; un `realloc` change le
`base_ptr` (et passe par un call → `clear_local_load_cache`), donc le cache
reste sain tant qu'il est invalidé sur changement de bloc et sur appel.

**Gain attendu.** Une charge de longueur (et son GEP header) par bloc au
lieu de N pour N accès au même tableau dynamique. Bénéfice net sur les
boucles déroulées / accès multiples par itération.

**Risque-correctness : FAIBLE.** L'invariance de `length` est déjà actée
par `!invariant.load` ; le cache par-bloc + invalidation sur call/addr_of
(déjà en place) couvre le seul vecteur de mutation (realloc via call).
Veiller à invalider si le `base_ptr` (slot heap-ptr) est invalidé.

**Ref.** `mem/index/gep.rs:247-264` ; `mem/index/gep.rs:166-176`.

---

### [P3] — **mem/index/gep.rs:99-205** (travail pré-lookup gaspillé sur hit)

**Redondance.** Sur un **cache-hit** GEP (gep.rs:213), tout le travail en
amont a déjà été payé : résolution du `base_ptr` (`receiver_base_ptr`,
gep.rs:99), lowering+widening de l'index (gep.rs:49-98), et surtout la
synthèse de `elem_llvm_for_key` (gep.rs:177-205 : `type_mapper.map`,
`peel_indexable`, `array_elem_storage_type`, `array_type(n_u32)`). La clé
`GepCacheKey` exige `elem_ty`, donc le type doit être calculé pour
*former* la clé — mais le `base_ptr` et l'index, eux, pourraient être
résolus paresseusement. C'est mineur : `type_mapper` mémoïse, et les
lowerings d'index/récepteur passent par `cast_cache`/`local_load_cache`/
`heap_ptr_cache`, donc le surcoût réel sur hit est faible.

**Fix.** Optionnel — ne pas réordonner au prix de la lisibilité. Le seul
gain net possible serait de mémoïser la **forme** (`two_index`,
`elem_llvm_for_key`) par `(receiver node ptr, idx node ptr)` ; rapport
gain/complexité défavorable. À documenter comme « connu, non prioritaire ».

**Gain attendu.** Marginal (économie de quelques lookups mémoïsés sur
cache-hit). Surtout de la lisibilité, pas du runtime.

**Risque-correctness : NUL** (pas de changement recommandé).

**Ref.** `mem/index/gep.rs:99-205`.

---

## Synthèse priorisée

| Prio | Lieu | Redondance | Fix | Gain | Risque |
|---|---|---|---|---|---|
| P2 | `mem/index/gep.rs:247-264` | `length` de tableau dynamique rechargée par accès | cache par-bloc clé `base_ptr` (ou `gep_value_cache` sur GEP header) ; déféré (LLVM CSE via `!invariant.load` dès `-O1`) | 1 charge `length` / bloc au lieu de N | FAIBLE (invariant + invalidation existante) |
| P3 | `mem/index/gep.rs:99-205` | keying/lowering payé avant le lookup GEP (gaspillé sur hit) | non prioritaire (type_mapper mémoïse) | marginal | NUL |

**Ligne directrice.** Le reload de `length` (**P2**) reste déféré à LLVM :
un hoist en bloc d'entrée est disproportionné pour un gain **-O0 uniquement**,
`!invariant.load` couvrant déjà la CSE dès `-O1`. Le P3 restant (keying
pré-lookup) est de la lisibilité, non prioritaire (`type_mapper` mémoïse
déjà). Le récepteur rvalue re-spillé a été investigué puis **abandonné** :
le seul fix CONV-001 sûr (matérialisation sema d'un temporaire lu par ≥2
champs) n'a pas de forme HIR déclencheuse — Axle n'a pas de `let (a,b) =
f()`, et le scrutinee d'un `match` est un nœud unique évalué une seule fois
(pas de récepteur re-lowered par champ). Tout fait manquant se stampe en
sema (CONV-001), jamais par un hack codegen.
