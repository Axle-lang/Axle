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

- **P1 (hot)** — Le chemin lecture de **champ** (`obj.field`) ré-émet un
  `load` à chaque accès : il réutilise le GEP (`cached_struct_field_gep`)
  mais **n'alimente pas le store-forwarding** `gep_value_cache`, contrairement
  au chemin `arr[i]` (`read::index`) qui le fait. Asymétrie pure → `this.x`
  relu N fois = N `load`.
- **P2** — (a) un index `Checked` répété ré-émet un **bounds guard
  identique** (trap-avant-lookup), le GEP est CSE mais pas la garde ;
  (b) la longueur d'un tableau dynamique (`length` du header) est rechargée
  par accès, jamais mise en cache par bloc ; (c) `obj?.field` matérialise
  toujours slot + branche null même quand le récepteur est prouvé non-null.
- **P3** — travail de keying (`elem_llvm_for_key`, lowering récepteur/idx)
  exécuté **avant** le lookup GEP (gaspillé sur hit) ; récepteur de champ
  re-lowered/spillé par accès (peut casser la CSE GEP) ; fragilité
  structurelle des caches fn-scope / pending-store (sûreté = hooks
  d'invalidation exhaustifs, non gardés mécaniquement).

---

## Findings

### [P1] — **mem/field.rs:35-39** (vs `mem/index/read.rs:43-57`)

**Redondance.** Le chemin lecture de champ réutilise le **GEP** via
`cached_struct_field_gep` (field_gep.rs) mais émet **toujours** un
`load` :

```
let gep = cached_struct_field_gep(cg, st, recv_ptr, index, …);   // CSE OK
let loaded = cg.typed_load(llvm_ty, gep, result_ty, …);          // jamais forwardé
```

Il ne consulte pas `cg.cached_gep_value(gep)` et n'appelle pas
`cg.seed_gep_value_from_load(gep, loaded)`. Le chemin tableau, lui, fait
exactement les deux (`read.rs:43` lookup, `read.rs:56` seed). Conséquence :
dans un même bloc, `this.x + this.x`, `p.a * p.a`, ou un champ relu
plusieurs fois dans un corps de méthode émet **un `load` par occurrence**,
alors que `arr[i] + arr[i]` n'en émet qu'un. Le GEP étant identique
(`recv_ptr` stable pour un récepteur pointeur-like → `base` identique dans
`GepCacheKey`), seule la charge est dupliquée.

C'est précisément l'angle « battre clang -O0 » : mem2reg/GVN nettoient ça
à -O1+, mais l'IR pré-optimisé d'Axle doit arriver propre au backend ; le
chemin tableau honore déjà ce contrat, les champs non.

**Fix.** Symétriser `field()` sur `read::index` : avant le `typed_load`,
`if let Some(v) = cg.cached_gep_value(gep) { return Ok(v); }` ; après le
load, `cg.seed_gep_value_from_load(gep, loaded)`. Le `gep_value_cache` est
déjà invalidé par `invalidate_all_gep_values` (écritures `Field`/`Deref`),
par `clear_local_load_cache` (appels) et par la rotation BB — même régime
que les charges tableau, donc l'ossature de sûreté existe déjà.

**Gain attendu.** Élimine les charges de champ redondantes par bloc : code
champ-lourd (`this.<field>` répété en boucle/méthode, getters chaînés)
voit son IR rétrécir d'autant. Compile plus rapide (moins d'instructions à
porter jusqu'au backend) **et** meilleur runtime à -O0/-O1.

**Risque-correctness : MOYEN — à valider avant d'implémenter.** Le
`gep_value_cache` stocke par contrat des valeurs **storage-typed**
(`read.rs:46-47` seed le `raw` pré-`narrow_to_hir` ; doc `cache_api.rs:204-213`).
`field()` charge en revanche directement au type HIR
(`type_mapper.map(result_ty)`, field.rs:36), sans narrow. Tant que les
clés GEP champ et tableau restent disjointes (un GEP de champ et un GEP
d'index n'ont jamais le même SSA `as_value_ref`), un slot « champ » ne
contient que des valeurs champ → cohérent côté lecture champ. **MAIS** si
le chemin d'écriture de champ (`assignment` lvalue `Field`) appelle
`record_gep_value` avec une valeur storage-typed, une lecture de champ
`Bool`/`Char` (storage i8 vs HIR i1) lirait une largeur erronée. À
confirmer : le store de champ alimente-t-il `gep_value_cache`, et avec
quel typage (à confirmer — chemin `assignment` hors périmètre lu). Fix sûr
si doute : cache de charge **dédié aux champs** (clé = SSA GEP) plutôt que
de partager `gep_value_cache`, supprimant tout couplage storage/HIR.

**Ref.** `mem/field.rs:35-39` ; `mem/index/read.rs:43-57` ;
`ctx/cache_api.rs:204-267` (`cached_gep_value` / `seed_gep_value_from_load`
/ `record_gep_value` / `invalidate_all_gep_values`).

---

### [P2] — **mem/index/gep.rs:166-176 + 213-215**

**Redondance.** Pour un index `Checked`, la garde de bornes (`icmp uge`
+ branche + bloc panic via `emit_bounds_trap`) est émise **avant** le
lookup du `gep_cache` (gep.rs:213). Le commentaire l'assume sciemment
(« trap-then-lookup keeps the guard dominating every reuse », gep.rs:162-165)
pour éviter qu'un accès `Elided` peuple le cache et qu'un `Checked`
ultérieur saute sa trappe. Mais la conséquence directe : deux accès
`Checked` identiques dans le même bloc (`arr[i] = arr[i] + arr[i-1]`, où
`arr[i]` apparaît en lvalue **et** rvalue) ré-émettent **deux gardes
`icmp uge` + branches identiques** ; seul le GEP est CSE au second tour.

**Fix (côté SEMA, CONV-001).** La déduplication de garde ne peut pas se
faire en codegen sans dériver un fait (« cette borne domine déjà ») —
interdit. Le bon fix : étendre `bounds::check_index_access` (sema) à
l'élision par **dominance** — une fois qu'un accès `Checked` à `arr[i]`
(mêmes opérandes) domine, les accès identiques suivants dans la même
région sont stampés `Elided`. Codegen lit alors `BoundsCheckPolicy::Elided`
et émet le GEP nu. C'est l'extension naturelle de l'analyse qui stampe
déjà `Elided` pour `0 ≤ idx < N` prouvé.

**Gain attendu.** Supprime les `icmp`+branche+bloc panic dupliqués sur les
patterns d'accès répété (très fréquents : `a[i] op= …`, stencils,
`a[i] = f(a[i])`). Réduit la taille d'IR et le nombre de blocs → compile
plus rapide ; à -O0, garde runtime en moins.

**Risque-correctness : FAIBLE** si fait en sema (l'analyse de dominance est
conservatrice par construction). **ÉLEVÉ** si tenté en codegen (cacher la
garde rouvre exactement le trou décrit gep.rs:162-165 — un `Elided`
précédent ferait sauter un `Checked` réel).

**Ref.** `mem/index/gep.rs:166-176`, `gep.rs:206-215`,
`gep.rs:274-295` (`emit_bounds_trap`) ; doc `lowering/memory.md` §"Bounds guard".

---

### [P2] — **mem/index/gep.rs:247-264** (`load_dynamic_array_len`)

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

### [P2] — **mem/field.rs:56-137** (`safe_field`, `obj?.field`)

**Redondance.** `safe_field` matérialise **systématiquement** : un slot
`alloca` (field.rs:90), une init zéro (`typed_store`, field.rs:93), trois
blocs (`null`/`load`/`merge`), une branche conditionnelle et un reload du
slot au merge (field.rs:135). Si sema a déjà prouvé le récepteur non-null
(narrowing — cf. `load_attrs`/`nonnull` doc `lowering/memory.md` §"Null-pointer
treatment"), toute cette danse est de l'IR mort : un `obj?.field` sur
récepteur prouvé non-null équivaut à un `obj.field` simple.

**Fix (côté SEMA, CONV-001).** Quand `nullable-narrowing` prouve le
récepteur non-null, sema doit réécrire `HirExprKind::SafeField` →
`HirExprKind::Field` (le fait existe déjà côté analyse nonnull). Codegen
n'a alors plus à choisir : il lit un `Field`. Aucune dérivation de forme
en codegen.

**Gain attendu.** Sur les chaînes `a?.b?.c` où le narrowing tient, supprime
slot + 3 blocs + branche + reload par maillon → IR nettement plus court et
moins de pression sur le backend.

**Risque-correctness : FAIBLE** (fait en sema, sur une preuve nonnull déjà
calculée). À confirmer : le narrowing nonnull réécrit-il déjà certains
`SafeField` en `Field`, ou la réécriture est-elle absente (à confirmer —
passe nonnull hors périmètre lu).

**Ref.** `mem/field.rs:56-137` ; doc `lowering/memory.md` §"Null-pointer
treatment" / §"Safe field".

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
| **P1** | `mem/field.rs:35-39` | charge de champ ré-émise (pas de store-forwarding, asymétrie vs `read::index`) | symétriser sur `read::index` (`cached_gep_value`+`seed_gep_value_from_load`) **ou** cache de charge champ dédié | charges de champ redondantes éliminées par bloc (`this.x` ×N → 1) | **MOYEN** : typage storage vs HIR + chemin store de champ (à confirmer) |
| P2 | `mem/index/gep.rs:166-176,213` | bounds guard `Checked` dupliqué pour index répété | **sema** : `check_index_access` élision par dominance → stamp `Elided` | gardes runtime + blocs dupliqués supprimés (`a[i] op= …`) | FAIBLE (sema) / ÉLEVÉ si tenté en codegen |
| P2 | `mem/index/gep.rs:247-264` | `length` de tableau dynamique rechargée par accès | cache par-bloc clé `base_ptr` (ou `gep_value_cache` sur GEP header) | 1 charge `length` / bloc au lieu de N | FAIBLE (invariant + invalidation existante) |
| P2 | `mem/field.rs:56-137` | `obj?.field` matérialise slot+branche même si non-null prouvé | **sema** : nonnull-narrowing réécrit `SafeField`→`Field` | slot+3 blocs+branche+reload supprimés par maillon | FAIBLE (sema, preuve déjà calculée) |
| P3 | `mem/index/gep.rs:99-205` | keying/lowering payé avant le lookup GEP (gaspillé sur hit) | non prioritaire (type_mapper mémoïse) | marginal | NUL |
| P3 | `mem/field.rs:31-35` | récepteur rvalue re-spillé → `base` instable → CSE GEP ratée | cache du ptr spillé par nœud, ou matérialisation sema | 1 spill+GEP / temporaire multi-champs | FAIBLE |
| P3 | `ctx/cache_api.rs:179-195,269-334` | fragilité : sûreté fn-scope/pending-store = hooks manuels | garde mécanique (test/assert) façon `rotate_clears_all_per_block_caches` | protège les gains existants | N/A (durcissement) |

**Ligne directrice.** Le seul gain perf « pur codegen » sain et immédiat
est **P1** (le store-forwarding champ existe déjà côté tableau — c'est une
symétrisation, pas une nouvelle politique de cache), sous réserve de lever
le risque de typage (préférer un cache de charge champ **dédié** si le
chemin store de champ ne narrow pas de façon cohérente). Les autres gains
de premier ordre (**P2** garde dupliquée, **P2** `obj?.field`) sont des
**faits manquants à stamper en sema** (CONV-001), pas des hacks codegen :
respecter ça protège l'avantage « IR pré-optimisé » d'Axle au lieu de
rouvrir des trous de correction déjà identifiés dans `gep.rs`.
