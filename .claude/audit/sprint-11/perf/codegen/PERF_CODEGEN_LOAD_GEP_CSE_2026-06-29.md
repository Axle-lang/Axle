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

### [P3] — **mem/field.rs:31-32** (récepteur re-lowered/spillé par accès)

**Redondance.** `field()` fait `recv_val = cg.lower_expr(receiver)` puis
`recv_ptr = cg.as_ptr_or_spill(recv_val, …)` à **chaque** accès de champ.
Pour un récepteur pointeur-like (instance de classe, `this`), `lower_expr`
d'un `Local`/`Param` passe par `cached_local_load` et `as_ptr_or_spill`
rend le pointeur tel quel → `recv_ptr` SSA stable → la CSE GEP
(`base = recv_ptr`) fonctionne. **Mais** pour un récepteur **rvalue
non-pointeur** (struct par valeur issue d'un appel, temporaire), chaque
`as_ptr_or_spill` peut produire une **alloca de spill fraîche** → `base`
différent à chaque accès → `cached_struct_field_gep` **rate** le cache,
ré-émettant le GEP de champ pour chaque `obj.a`, `obj.b` du même temporaire.

**Fix.** Mettre en cache le pointeur de récepteur spillé par identité de
nœud récepteur (per-bloc), ou — mieux, CONV-001 — laisser sema matérialiser
une fois le temporaire dans un local (slot) et faire porter les accès de
champ sur ce local, de sorte que `base` soit stable.

**Gain attendu.** Sur accès multi-champs d'un même temporaire struct
(`f().a + f().b` une fois `f()` matérialisé, decomposition de tuple/struct),
un seul spill + GEP CSE effectif au lieu de N.

**Risque-correctness : FAIBLE** (cache par-bloc + invalidations existantes).
À confirmer : fréquence réelle de récepteurs rvalue non-pointeur arrivant
ici (sema rejette déjà les mutations de temporaires —
`cannot_mutate_temporary_field`, receiver.rs:101 — donc surtout en lecture).

**Ref.** `mem/field.rs:31-35` ; `mem/index/field_gep.rs:30-37`
(clé `base = recv_ptr.as_value_ref()`).

---

### [P3] — **ctx/cache_api.rs:269-334** (fragilité des caches fn-scope / pending-store)

**Redondance / sûreté.** Pas une redondance d'IR mais une **surface de
risque** pour toute optimisation future de caching. Deux caches ont une
sûreté qui repose entièrement sur l'exhaustivité de hooks d'invalidation
*manuels*, non gardés par un test mécanique :

- `heap_ptr_cache_fn` (fn-scope, survit à la rotation BB,
  cache_api.rs:317-325) : sain **tant que** toute mutation du local passe
  par `invalidate_heap_ptr` (réassignation) ou `clear_local_load_cache`
  (call/addr_of). Un futur chemin de mutation oubliant ce hook →
  pointeur buffer périmé → **miscompile silencieuse** (lecture d'un ancien
  buffer après realloc/réassignation).
- `pending_local_stores` (DSE, cache_api.rs:179-195) : `record_pending_local_store`
  **efface** le store précédent en supposant qu'aucun consommateur
  observable n'est intervenu. Sûr **tant que** tout chemin de lecture
  appelle `drop_pending_local_store` / `clear_local_load_cache` /
  `invalidate_loads_through_buffer` avant. Un nouveau lowerer lisant le
  local sans ce hook → store vivant effacé → **miscompile**.

**Fix.** Documenter ces invariants comme contrat (déjà partiellement fait
dans les doc-comments) **et** ajouter une garde mécanique analogue à
`rotate_clears_all_per_block_caches` : un test/`debug_assert` qui, pour
`pending_local_stores`, vérifie qu'un store en attente n'est jamais effacé
sans qu'un consommateur ait tourné (p. ex. via un compteur d'événements
d'invalidation). Pour `heap_ptr_cache_fn`, envisager un watchdog
recensant les chemins de mutation de local et exigeant l'appel
d'invalidation.

**Gain attendu.** Aucun gain perf direct — protège les gains existants
(le store-forwarding et le cache heap-ptr fn-scope sont des accélérateurs
réels) contre une régression de correction lors d'une future extension.

**Risque-correctness : N/A** (durcissement, pas de changement de comportement).

**Ref.** `ctx/cache_api.rs:269-334` (`heap_ptr_cache_fn`),
`ctx/cache_api.rs:179-195` (`pending_local_stores`) ;
`ctx/block_caches.rs:43-52` (le modèle de garde à imiter).

---

## Synthèse priorisée

| Prio | Lieu | Redondance | Fix | Gain | Risque |
|---|---|---|---|---|---|
| P2 | `mem/index/gep.rs:247-264` | `length` de tableau dynamique rechargée par accès | cache par-bloc clé `base_ptr` (ou `gep_value_cache` sur GEP header) ; déféré (LLVM CSE via `!invariant.load` dès `-O1`) | 1 charge `length` / bloc au lieu de N | FAIBLE (invariant + invalidation existante) |
| P3 | `mem/index/gep.rs:99-205` | keying/lowering payé avant le lookup GEP (gaspillé sur hit) | non prioritaire (type_mapper mémoïse) | marginal | NUL |
| P3 | `mem/field.rs:31-35` | récepteur rvalue re-spillé → `base` instable → CSE GEP ratée | cache du ptr spillé par nœud, ou matérialisation sema | 1 spill+GEP / temporaire multi-champs | FAIBLE |
| P3 | `ctx/cache_api.rs:179-195,269-334` | fragilité : sûreté fn-scope/pending-store = hooks manuels | garde mécanique (test/assert) façon `rotate_clears_all_per_block_caches` | protège les gains existants | N/A (durcissement) |

**Ligne directrice.** Le reload de `length` (**P2**) reste déféré à LLVM :
un hoist en bloc d'entrée est disproportionné pour un gain **-O0 uniquement**,
`!invariant.load` couvrant déjà la CSE dès `-O1`. Les items **P3** sont du
durcissement structurel et de la lisibilité — protéger les gains de caching
existants (store-forwarding, heap-ptr fn-scope) contre une régression de
correction lors d'une future extension, sans rouvrir de trou de correction.
Tout fait manquant se stampe en sema (CONV-001), jamais par un hack codegen.
