# Perf runtime — HashMap (SwissTable pure-Axle)

**Date:** 2026-07-13
**Lens:** perf — probing, facteur de charge, rehash, fonction de hash de la `HashMap<K,V>`

Territoire **neuf** : aucune fiche sprint-11 ne couvre la hashmap. La `HashMap<K,V>` est une SwissTable **écrite en Axle** (`crates/5-stdlib/axle_stdlib/axle/collections/hashmap.axle`), pas du code runtime Rust : open-addressing, groupes SIMD de 16 lanes, méta-octets h2, probe `i8x16.eq().movemask()` + `cttz_i32`. Le hash dispatche via le builtin compilateur `hash_key` (SplitMix64 double-keyé pour i32/i64/classes, `hashStringSeeded` pour string, clé 128-bit OS-CSPRNG HashDoS-safe). Lecture seule ; chiffres `(à confirmer)`.

---

## Résumé

Le cœur algorithmique est **de première classe** : probing SIMD par groupe de 16, méta-mirror pour le wrap sans overrun, `cttz` pour itérer le match-mask, load factor 7/8 hashbrown, tombstones walkables. C'est du niveau flat_hash_map/hashbrown, à protéger. Les gains résiduels sont dans la **politique de croissance et de rehash**, pas dans le probe : le rehash **grandit toujours** même quand la table est saturée de tombstones (pas de rehash in-place), la vérif de load-factor tourne **avant** de savoir si le `put` est un overwrite (croissance prématurée sur une réécriture au seuil), et chaque `HashMap` neuf fait **3 `malloc` immédiats** même s'il reste vide.

| Sévérité | Sujet |
|---|---|
| S2 | Rehash tombstone-déclenché **grandit la capacité** au lieu d'un rehash in-place → croissance mémoire non bornée sous churn put/remove |
| S2 | Load-factor testé **avant** le probe existing-key : un `put` d'overwrite au seuil force une croissance inutile |
| S3 | Construction eager : 3 `malloc` (meta+keys+values) dès `new HashMap()`, même pour une map qui reste vide ou porte 1 entrée |
| S3 | Rehash recalcule `hash_key(key)` intégral par entrée vivante — O(octets de clés) pour des clés string |
| S4 | Boucle de probe dupliquée quasi à l'identique dans sept méthodes |

---

## Findings

### [S2] — hashmap.axle:135-159,293-336 — le rehash grandit la capacité même sur une table saturée de tombstones

**Problème.** Le déclencheur de rehash compte `occupied = len + tombstones` (`hashmap.axle:137`) : `(occupied * loadDen) >= (cap * loadNum)` (`:138`). Correct pour éviter des chaînes de probe O(n). Mais quand le seuil est franchi, `put` appelle **toujours** `self.__rehashInto(self.cap * factor)` (`hashmap.axle:158`) avec `factor = 2` par défaut et `factor = 4` tant que `cap < FAST_GROWTH_LIMIT` (65536) (`:155-157`) — une **croissance** systématique, et sur les petites tables une croissance ×4. Or si le franchissement est dû majoritairement aux **tombstones** (workload churn : autant de `remove` que de `put`, `len` stable et petit), la table n'a pas besoin de plus de capacité — elle a besoin d'**évacuer ses tombstones**. Un rehash *in-place à capacité égale* réinsérerait les `len` entrées vivantes et laisserait tomber tous les tombstones (`__rehashInto` les drop déjà par le test de MSB `metaByte >= 0`, `hashmap.axle:326`, rationale `:323-325`), ramenant `tombstones` à 0 **sans** grandir `cap`.

**Pourquoi ça coûte.** Sous un motif churn (cache LRU, table de sessions, dédup en flux) où `len` oscille autour d'une petite valeur mais où les insert/remove se succèdent, chaque franchissement du seuil **multiplie la capacité de façon permanente** : la table grandit de manière monotone (`cap` ne redescend jamais — il n'y a pas de shrink) alors que le nombre d'entrées vivantes reste borné. Après N cycles de saturation-par-tombstones, `cap` a été multiplié par `factor^N` pour une `len` constante → mémoire gaspillée exponentiellement et probe-chains sur une table trop grande (moins de localité cache). Le `factor = 4` des petites tables — qui est le bon arbitrage pour une map **qui se remplit vraiment** (rationale `:139-154`) — aggrave exactement ce cas, puisqu'ici la croissance ne sert à rien.

**Correction.** Décider la cible du rehash selon la composition : si `len * loadDen < cap * loadNum` (les entrées vivantes seules tiennent sous le load-factor à capacité **actuelle**), rehasher in-place à `cap` (évacue les tombstones sans grandir) ; sinon appliquer `factor`. Concrètement au site du déclencheur (`hashmap.axle:138-159`) :

```
let target : i64 = self.cap;
if ((self.len * loadDen) >= (self.cap * loadNum)) { target = self.cap * factor; }
self.__rehashInto(target);
```

`__rehashInto` gère déjà une cible arbitraire puissance-de-2 (`hashmap.axle:293`, doc `:290-291`) — le fix est **local et purement Axle** (aucune décision sema/codegen). Sémantique préservée : même contenu observable, tombstones toujours droppés. Gain : borne la croissance mémoire au véritable working-set sous churn. `(à confirmer par bench churn put/remove)`.

**Attention à l'effet de bord compilateur.** Le pas de croissance est aujourd'hui `self.cap * factor` où `factor` est un **local**, pas un littéral. Toute réécriture de ce site doit être vérifiée sur le compte de gardes à `-O0` : un facteur non littéral prive le domaine relationnel de la preuve `cap` = puissance de deux dont dépend l'élision de l'index masqué `keys[h & self.mask]`, et `-O3` masque la régression.

**Réf.** `hashmap.axle:135-159` (déclencheur + facteur), `:293-336` (`__rehashInto`, accepte toute `newCap`), `:326` (drop des tombstones déjà en place).

---

### [S2] — hashmap.axle:138-176 — load-factor testé avant le probe : overwrite au seuil ⇒ croissance inutile

**Problème.** `put` (`hashmap.axle:124`) teste le load-factor et rehashe **en tout premier** (`:138-159`), *avant* que la boucle de probe ne démarre (`:176`), donc avant de savoir si `key` existe déjà. Or un `put(existingKey, newValue)` est un **overwrite** : il n'augmente ni `len` ni `occupied`. Si la table est pile au seuil 7/8, un flot d'overwrites de clés déjà présentes **déclenche une croissance** à chaque fois qu'on franchit le test — alors qu'aucune entrée n'est ajoutée. Après la croissance le seuil n'est plus atteint, donc c'est un one-shot par palier — mais c'est une croissance **entièrement gratuite** : la table grandit pour accueillir des insertions qui n'auront jamais lieu (ce ne sont que des réécritures). Et sous `FAST_GROWTH_LIMIT` le palier gratuit est un ×4, pas un ×2.

**Pourquoi ça coûte.** Un workload « table pleine à 7/8, réécriture répétée des mêmes clés » (compteurs, agrégation `map[k] = f(map[k])`, mémoïsation qui rafraîchit) paie un rehash O(cap) — allocation de 3 tableaux agrandis + réinsertion de toutes les entrées — pour une opération qui devait être un simple store en place dans `values`. La croissance est déclenchée par la seule présence au seuil, indépendamment de la nature insert-vs-overwrite de l'appel.

**Correction.** Sonder d'abord pour un overwrite, ne tester/déclencher le rehash **que sur le chemin insertion réelle**. Structurellement : déplacer le bloc load-factor (`hashmap.axle:138-159`) après la boucle de match existing-key, juste avant de revendiquer un `claimedSlot` neuf. Subtilité : le probe se fait sur `mask`/`meta` courants ; si le rehash intervient au milieu il faut re-sonder — donc le pattern propre est « probe pour overwrite ; si trouvé, store et return ; sinon, si au seuil, rehash puis re-probe pour l'insertion ». Un peu plus de code mais supprime toute croissance sur overwrite. Fix **local Axle**, sémantique préservée. `(à confirmer)`.

**Réf.** `hashmap.axle:124-241` (`put`), `:138-159` (test avant probe), `:176` (début du probe).

---

### [S3] — hashmap.axle:60-86 — construction eager : 3 mallocs dès `new HashMap()`

**Problème.** Le constructeur (`hashmap.axle:60-86`) alloue immédiatement trois tableaux (`:76-78`) — `meta` (32 octets : 16 + 16 mirror), `keys` (16×sizeof K), `values` (16×sizeof V) — et splatte les sentinelles dans une boucle (`:80-85`). Toute `HashMap` créée paie ces 3 `malloc` + la boucle d'init, **même si elle reste vide** ou ne reçoit qu'une seule entrée.

**Pourquoi ça coûte.** Les maps transitoires et les maps-de-maps sont un motif courant : `HashMap<string, HashMap<string,i64>>`, une map locale par itération de boucle, un `group-by` qui crée une sous-map par clé. Chaque sous-map neuve = 3 `malloc` + init, souvent pour 0 ou 1 entrée. hashbrown et abseil retardent l'allocation : une table neuve pointe sur un groupe **statique partagé** de sentinelles vides (aucune allocation), et n'alloue qu'au premier `insert`. Ici il n'y a pas de « empty singleton ».

**Correction.** Allocation paresseuse : `cap = 0`, `meta/keys/values` non alloués (ou pointant un sentinelle statique partagé si le langage l'exposait) ; le premier `put` fait le `__rehashInto(16)` initial. `get`/`containsKey` sur une map `cap == 0` retournent immédiatement `null`/`false` sans probe. Coût : une branche `cap == 0` en tête des accès chauds — négligeable vs 3 `malloc` économisés par map vide. Fix **local Axle**. Attention à `clear()` (`hashmap.axle:99-113`), qui parcourt `cap + 16` octets en écrivant `ctrlEmpty` (`:104-109`) sans aucune garde de non-allocation — le rendre cohérent avec l'état paresseux fait partie du fix. `(à confirmer)`.

**Réf.** `hashmap.axle:60-86` (constructeur), `:99-113` (`clear` suppose alloué).

---

### [S3] — hashmap.axle:329 — rehash recalcule le hash intégral par entrée

**Problème.** `__rehashInto` recompute `let h : i64 = hash_key(key)` pour **chaque** entrée vivante ré-homée (`hashmap.axle:329`, dans le parcours `:321-333`, suivi de `__insertRaw(key, value, h)` `:330`). Le méta-octet ne conserve que les 7 bits h2 (`h2Mask = 0x7F`, encodage documenté `hashmap.axle:29-32`) — le hash complet 64-bit n'est stocké nulle part. Un rehash doit donc re-hasher intégralement chaque clé survivante.

**Pourquoi ça coûte.** Pour des clés `i64`/`i32`/classes, `hash_key` est un SplitMix64 inliné (quelques instructions) — négligeable. Pour des clés **string**, `hashStringSeeded` est un mix keyé sur **tous les octets** de la clé : un rehash d'une table de M clés string de longueur moyenne L coûte O(M·L). Sur une table string-keyée qui grandit par doublements successifs jusqu'à des centaines de milliers d'entrées, le coût cumulé des rehashes re-scanne toutes les clés log2(N) fois.

**Pourquoi c'est *inhérent* (et donc S3, pas S2).** Ne conserver que 7 bits de hash dans le méta est **le** choix SwissTable qui donne la densité mémoire (1 octet de méta/slot au lieu de 8). Stocker le hash 64-bit complet par slot pour l'économiser au rehash **détruirait** l'avantage mémoire — c'est le trade-off de la structure, pas un défaut. Le seul mitigant réaliste : moins de rehashes (voir S2, qui supprime les rehashes gratuits sur tombstones/overwrites), ce qui réduit mécaniquement le nombre de re-hash intégraux. Noté pour visibilité sur les grosses maps string.

**Correction.** Aucune directe sans casser la densité méta. Bénéficie indirectement des fixes S2 (moins de rehashes = moins de re-hash). Ne pas stocker le hash complet. `(à confirmer)`.

**Réf.** `hashmap.axle:321-333` (boucle de re-home), `:329` (`hash_key` recalculé), `:29-32` (7 bits h2 seuls conservés).

---

### [S4] — boucle de probe dupliquée 7× — et la duplication est une contrainte, pas un oubli

**Problème.** La boucle de probe SIMD (charger le groupe, `eq(needle).movemask`, itérer via `cttz`, tester l'empty-mask, avancer de `groupWidth`) est recopiée quasi à l'identique dans **sept** méthodes, chacune redéclarant localement `groupWidth` / `h2Mask` / `ctrlEmpty` :

| méthode | lignes | consts locales |
|---|---|---|
| `put` | 124-241 | :126-132 |
| `__insertRaw` | 251-285 | :253-257 |
| `containsKey` | 344-377 | :346-348 |
| `get` | 387-422 | :389-391 |
| `getOrDefault` | 436-486 | :453-455 |
| `__locate` | 502-537 | :504-506 |
| `remove` | 598-656 | :600-605 |

`__locate` (`@upsert("probe")`, `:501-502`) appartient à la famille upsert probe-once (`__valueAt` `:549`, `__valueAtOr` `:565`, `__setValueAt` `:587`) pilotée par `hir_passes::upsert_idiom` — c'est une copie **ajoutée**, pas une factorisation.

**Pourquoi ce n'est que S4, et pourquoi la factorisation est bloquée.** Ce n'est **pas** un coût runtime : chaque méthode est compilée séparément et le probe y est optimal. C'est de la dette de maintenance — une amélioration du probe (prefetch, unroll, changement de largeur de groupe) doit être appliquée sept fois, et une divergence introduirait un bug silencieux. Mais la duplication est aujourd'hui **documentée comme requise** (`hashmap.axle:437-451`) : déléguer à un helper violerait la règle « pas de corps » de `hir_analyses::ffi_string_ownership` et ferait fuir un buffer de clé par appel.

**Correction.** Aucune tant que cette contrainte tient. Un helper `__probe(key) : i64` rendant le slot ou `-1` serait la forme voulue ; il faut d'abord lever la contrainte côté `ffi_string_ownership`, pas côté stdlib. `(sans gain perf mesurable)`.

**Réf.** `hashmap.axle:437-451` (la raison de la duplication), et les sept sites du tableau ci-dessus.

---

## Synthèse

| Sévérité | Count | Items |
|---|---|---|
| S2 | 2 | Rehash tombstone-déclenché grandit la capacité (hashmap.axle:137-159,293) ; load-factor avant probe ⇒ croissance sur overwrite (hashmap.axle:138-176) |
| S3 | 2 | 3 mallocs eager à la construction (hashmap.axle:60-86) ; rehash re-hashe intégralement chaque clé (hashmap.axle:329, inhérent) |
| S4 | 1 | Probe dupliqué 7× (dette de maintenance, bloquée par `ffi_string_ownership`) |

**Verdict.** L'algorithme SwissTable est **excellent et à protéger** (probe SIMD 16-lanes, méta-mirror anti-overrun, load-factor hashbrown, hash HashDoS-safe keyé OS-CSPRNG). Les deux vrais leviers sont dans la **politique de croissance**, tous deux **corrigibles en Axle pur, sans toucher sema/codegen** : (1) **rehash in-place à capacité égale** quand le franchissement du seuil est dû aux tombstones et non aux entrées vivantes — supprime une croissance mémoire monotone non bornée sous churn ; (2) **sonder l'overwrite avant de tester le load-factor** — supprime une croissance gratuite sur réécriture au seuil. Les deux préservent la sémantique observable (samples verts) et bornent la mémoire au working-set réel, et les deux sont **aggravés** par le pas ×4 des petites tables, qui est le bon arbitrage pour une map qui se remplit et le mauvais pour une croissance qui ne sert à rien. Contrainte de mesure : le pas de croissance passe par un local (`factor`), donc toute réécriture du site se vérifie sur le compte de gardes **à `-O0`** — `-O3` masque une perte d'élision d'index masqué. Le reste (construction eager, re-hash au rehash) est de l'orientation à conditionner à un bench. **À corriger d'abord : les deux S2, quand un bench churn/overwrite les exhibe.**
