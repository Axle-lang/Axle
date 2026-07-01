# Scope — collection element-ownership (`string` keys/values freed, not leaked)

> **Date** : 1 juil. 2026
> **Type** : scoping / design (aucune implémentation)
> **Contexte** : `.claude/roadmap/remaining.md` §"Fuite ownership des collections
> (NOUVEAU, hors sprint-09)" (~l.97) ; audit `05_SURETE_MEMOIRE_MODELE_CLEANUP`.
> **But** : `ArrayList<string>` / `HashMap<string,V>` / `HashMap<K,string>` /
> `HashSet<string>` doivent **libérer** leurs clés/valeurs string possédées
> (~64 o/insert de fuite aujourd'hui), sans les deux crashes qu'un patch naïf
> provoque (libérer un littéral, double-free au rehash).
> **Contrat** : *sema décide, codegen transcrit* (CONV-001) — toute décision
> owned/borrowed/move-vs-copy est un **stamp sema** lu par codegen, jamais
> re-dérivée côté codegen.

---

## 0. TL;DR — verdict

**`Shared<string>` est faisable mais n'est PAS le bon primitif.** La bonne
primitive est **l'élément `string` traité comme un élément *possédé, move-in*
(comme un `HeapOwned<class>[]` l'est déjà), libéré une seule fois via une
nouvelle feuille de disposition `ArrayElementCleanup::FreeString`** — sans header
refcount sur `string`, sans tag runtime par élément, sans copie à l'insert, sans
changement d'ABI. Elle est complétée par un **drop de réclamation générique
move-aware** (put-overwrite / remove / clear) qui ferme la fuite string **et** la
fuite de réclamation `Shared<U>` / owned-class déjà déférée
(`element_ownership.rs:38-40`).

Deux découvertes retournent l'analyse « bloqué architecturalement » :

1. **La contrainte #1 (« libérer un littéral → crash ») est fausse au niveau
   runtime.** `axle_string_free` **no-op sur un littéral** grâce au bit haut
   `STRING_STATIC_LEN_TAG` du header de longueur
   (`crates/axle_runtime/src/marshal.rs:384-399`,
   `crates/axle_common/src/limits.rs:111-124`). La raison historique de recourir
   à `Shared` (tagger owned-vs-borrowed pour ne pas free un littéral) tombe.

2. **La contrainte #2 (double-free au rehash) est déjà résolue** par la
   classification move-vs-own qui rend `Shared<U>[]` et `HeapOwned<U>[]`
   rehash-safe aujourd'hui. Un leaf `FreeString`, en tant que **pair** dans
   l'enum `ArrayElementCleanup`, **hérite verbatim** de cette sûreté : il passe
   par le *même* classifieur (`classify_array_element`) et le *même* site
   d'émission (`FreeArray{element_cleanup}`) que `RefcountDec`. Zéro nouvelle
   discipline move à inventer.

---

## 1. Frontière sema / codegen

| Fait (décidé/stampé par sema) | Passe / site | Champ / nœud | Lu par codegen |
|---|---|---|---|
| « cet élément `string` d'un tableau de collection est possédé → à libérer par slot » | `ArrayElementCleanup::classify` + stamp d'instanciation | `ArrayElementCleanup::FreeString` porté par `HirStmtKind::FreeArray{element_cleanup}` | `alloc/array_free.rs` → `axle_string_free` par slot non-null |
| « à ce site de déplacement, l'ancien élément est *déplacé* (rehash) → NE PAS libérer » vs « *displacé* (put-overwrite/remove/clear) → libérer » | rewrite de corps porté par instanciation (frère de `insert_element_incs`) + le gate structurel `internal_helper_fids` | présence/absence d'un nœud de reclaim-drop | codegen transcrit le nœud, ne décide rien |
| disposition concrète du reclaim-drop (`FreeString` / `RefcountDec` / `DtorThenFree`) | analyse post-mono lisant le type d'élément concret | `ArrayElementCleanup` sur le nœud de reclaim | dispatch sur le variant |

**Aucune décision de forme ne descend en codegen.** Codegen ne fait qu'émettre
`axle_string_free` / `axle_refcount_decrement` / `dtor+free` selon le variant
`ArrayElementCleanup` déjà stampé — exactement comme il le fait aujourd'hui pour
`RefcountDec` / `DtorThenFree` (`array_free.rs:38-254`).

---

## 2. État établi du pipeline (les faits, pas re-litigés)

### 2.1 `string`
- Type : `HirType::String` (primitive nue) — `crates/axle_hir/src/ty/mod.rs:84`.
- Valeur : **un `i8*` opaque** vers les octets ; layout `[i64 len | bytes | NUL]`,
  longueur à `ptr-8` (`crates/axle_codegen/src/hir_codegen/types.rs:142`,
  `crates/axle_runtime/src/marshal.rs:35-52`). Le doc `{ptr,len}` est **périmé**.
- `axle_string_free(ptr)` : récupère `ptr-8`, teste `STRING_STATIC_LEN_TAG`,
  **no-op sur littéral** (rodata), sinon `libc::free(ptr-8)`
  (`marshal.rs:384-399`). Symbole `axle_common::abi::symbol::STRING_FREE`.
- Littéral : global `private constant`, tag statique posé
  (`expr/leaves/string_literal.rs:32-100`). **Freeer un littéral est toujours
  sûr.**
- Ownership local : `HirLocal::owns_ffi_string` stampé par
  `hir_analyses/ffi_string_ownership.rs` (`compute:151`). Quand une string
  **s'échappe dans une collection** (arg de `Method`, `escapes_via_lvalue`,
  `ArrayInit`…), le flag du local est **abandonné** (`disqualified_locals:292`) :
  la propriété *transfère conceptuellement à la collection* — mais la collection
  ne reprend jamais la charge de libérer. **C'est exactement le trou.**

### 2.2 `Shared<T>` / `HeapShared`
- `HirType::HeapShared(Box<HirType>)` — enveloppe **n'importe quel** `HirType`
  (`ty/mod.rs:92`). `peel_class_id()` → `None` pour `HeapShared(String)`
  (`ty/peel.rs:15-45`). `Shared<Guard>` surface = `HeapShared<HeapOwned<User>>`.
- Bloc refcount : header 16 o `[strong u32 | weak u32 | size u64]`, `user_ptr`
  = début du **payload inline** (`crates/axle_runtime/src/refcount.rs:8-72`).
  `axle_shared_alloc(size)` rend le pointeur payload.
- `RefcountInc/Dec { class_id: Option<TypeId>, inner }` (`expr/mod.rs:255-265`).
  `class_id = None` → codegen `refcount_dec` → `axle_refcount_decrement`, et au
  dernier strong appelle `axle_shared_free` **sans dtor** (`alloc/refcount.rs`).

### 2.3 Collections (Axle pur, vraies classes heap à champs — PAS handle-classes)
- Backing = tableaux dynamiques via le builtin `malloc<T>` :
  `ArrayList{data:T[],len,cap}`, `HashMap{meta:i8[],keys:K[],values:V[],…}`,
  `HashSet{meta:i8[],keys:T[],…}` (`crates/axle_stdlib/axle/collections/*.axle`).
  `is_regular_heap` → `class_type_ids`, donc **dtor de champ synthétisable**
  (`stdlib_class/synthesize.rs:161-172`, `instantiate/queries.rs:39-45`).
- Rehash/grow = copie slot-à-slot ancien→nouveau (**move**), l'ancien buffer
  auto-libéré **comme buffer** (sans dec par élément) — `arraylist.__growTo`,
  `hashmap.__rehashInto`, `hashset.__rehashInto`.
- Clé string stockée **telle quelle** (`this.keys[slot] = key`), re-lue au rehash
  (`oldKeys[slot]`) et re-stockée (move). `hash_key(string)` → Axle pur
  `hashStringSeeded` ; `==` → Axle pur `__stringEquals` — les deux consomment le
  `i8*` directement, aucune conversion.
- **Trous de réclamation** (jamais libérés) : `put` sur clé existante
  (`values[slot]=value`), `remove` (tombstone seul, payload laissé), `clear`
  (`len=0` / meta resplat).

### 2.4 La machinerie de teardown (le cœur réutilisé)
- **Un seul** classifieur : `ArrayElementCleanup::classify(elem, has_dtor)`
  (`crates/axle_hir/src/stmt/mod.rs:77-90`), appelé par **synth_dtor**
  (`synth_dtor.rs:42-68`, champ) **et** **drop_insertion**
  (`drop_insertion/walker_ops.rs:263`, local + champ), via
  `FreeArray{element_cleanup}`.
- Enum actuel : `ArrayElementCleanup { None, RefcountDec(Option<TypeId>),
  DtorThenFree(TypeId) }`. **`String` → `None`** aujourd'hui (buffer libéré,
  éléments non libérés) = **la fuite**.
- Codegen `alloc/array_free.rs:38-254` : `emit_element_walk` lit le header de
  longueur, boucle, **saute les slots null**, applique la cleanup par slot, puis
  free le buffer. Ajouter un arm = ajouter une émission par slot.
- `element_ownership.rs` (déjà lu) : `insert_element_incs` pose un `RefcountInc`
  avant `this.arr[i]=<param HeapShared>` dans les **mutateurs publics
  seulement** (gate `internal_helper_fids`, calculé `instantiate/mod.rs:345`,
  fil `store_inc_allowed`, `method_clone.rs:262`). C'est le patron exact pour le
  reclaim-drop générique (Étape 2).

---

## 3. Comparaison des deux primitives

### Option A (RECOMMANDÉE) — `string` possédé, feuille `FreeString`, move-in

Un élément `string` d'une collection est **possédé** et **move-in**, exactement
comme un `HeapOwned<class>[]` (qui donne `DtorThenFree` et *n'est pas* inc'd —
déjà move-in). On complète l'enum de dispositions d'un pair `FreeString`.

```
ArrayElementCleanup { None, RefcountDec(Option<TypeId>), DtorThenFree(TypeId),
                      FreeString /* NOUVEAU */ }
classify(String, _) => FreeString            // aujourd'hui => None
```

- **Teardown** : `keys:string[]` → `FreeArray(FreeString)` → dtor libère chaque
  slot vivant via `axle_string_free` (littéraux no-op via static-tag).
- **Rehash-safety : HÉRITÉE.** `FreeString` étant un pair de `RefcountDec`, il
  passe par le *même* `classify_array_element` et le *même* `FreeArray`. Partout
  où `RefcountDec` est correctement émis (dtor du champ possédant) ou supprimé
  (buffer local *moved-from* du rehash, défusé par `array_drops` /
  `classify_array_buffer_init` qui rend `None` sur un init alias de champ), la
  sûreté vaut identiquement pour `FreeString`. **Aucune nouvelle discipline.**
- **Littéral** : sûr par le static-tag runtime (pas de proof statique requise).
- **Coût** : stocke le pointeur tel quel, `get`/`hash`/`==` inchangés, **zéro
  copie/insert, zéro indirection, zéro octet d'overhead, zéro ABI**.
- **Risque** : aliasing double-free (même heap-string possédée dans deux
  conteneurs, ou gardée après insert). Aujourd'hui `map.put("k",s); a[0]=s;` ne
  double-free pas *parce que personne ne libère*. Sous A, les deux propriétaires
  libèrent → double-free. **Maîtrise** : (i) borner le blast-radius Étape 1 aux
  backing-arrays de collections instanciées (stamp par instance), (ii) Étape 3
  durcir l'ownership-flow pour traiter « string → conteneur » comme un **move
  tracké** (E0501 à la réutilisation), rendant le double-free non-représentable
  — exactement la discipline déjà appliquée aux éléments owned-class.

### Option B — `Shared<string>` (normalisation interne de stockage)

`ArrayList<string>` en surface, stockage normalisé `HeapShared(string)`. Réutilise
`element_ownership` (inc), `synth_dtor` (`HeapShared[]`→`RefcountDec`),
`array_free` (`class_id=None`→`shared_free`) **inchangés**.

- **Faisable** : le type système l'accepte (HeapShared enveloppe String,
  `class_id=None`, teardown = `axle_shared_free` sans dtor).
- **Friction rédhibitoire (représentation)** : le payload d'un bloc Shared **n'est
  pas** une string Axle valide (pas de header de longueur `[i64 len]` à `ptr-8` ;
  le champ `size` du header Shared occupe `user_ptr-8` avec une sémantique
  différente). Il faut donc **soit** boxer (bloc = `char*` vers un buffer libc
  séparé → indirection au `get` + dtor interne `axle_string_free`), **soit** un
  layout inline couplant les deux schémas de header. Plus : **memcpy par
  insert**, **+16 o/élément**, et **conversions à chaque frontière**
  (`hash_key`/`==`/`get` prennent une `string`, pas un `HeapShared`).
- **Bénéfice** : co-ownership (garder `s` après l'avoir mis dans la map) + marge
  `dec≠free`. Mais les éléments string sous contrat move-in **n'en ont pas
  besoin**.

### Verdict

| Critère | A (`FreeString` move-in) | B (`Shared<string>`) |
|---|---|---|
| Faisabilité | ✅ | ✅ (mais friction layout) |
| Changement ABI / runtime | **aucun** | header/box + `axle_shared_free` |
| Coût par insert | **0** | memcpy + 16 o |
| `get`/`hash`/`==` | **inchangés** | conversions de frontière |
| Réutilise la sûreté move prouvée | ✅ (pair de `RefcountDec`) | ✅ (mais via copie) |
| CONV-001 | ✅ stamp `FreeString` | ✅ stamp inc/dec |
| Co-ownership string | ❌ (non requis) | ✅ (payé cher) |
| Unifie la fuite de réclamation Shared/owned | ✅ (drop générique) | ✅ (drop générique) |

**Recommandation : Option A**, l'option « tag d'ownership par élément + drop
générique move-aware » du roadmap — **réalisée sans tag runtime par élément**
(le static-tag du header string discrimine déjà littéral-vs-heap). `Shared<string>`
reste un fallback documenté si un besoin réel de co-ownership d'éléments string
apparaît.

---

## 4. Trace pipeline de la conception recommandée (A)

### 4.1 Forme HIR (L1 — `axle_hir`)
- `ArrayElementCleanup` (`crates/axle_hir/src/stmt/mod.rs:42-58`) gagne un variant
  **`FreeString`**. `classify` (`:77-90`) gagne l'arm `HirType::String =>
  FreeString`. Exhaustivité (CONV-003/028) : la compilation casse à tous les
  `match ArrayElementCleanup` jusqu'à traitement — voulu.
- **Nœud de reclaim-drop générique** (Étape 2) : le plus propre est un **builtin
  compilateur** utilisable dans les corps `.axle`, ex. `__dropElement(expr)`,
  dont sema stampe la disposition (`ArrayElementCleanup`) d'après le type
  d'élément concret post-mono, et que codegen transcrit (dispatch → `axle_string_free`
  / `axle_refcount_decrement(+dtor+shared_free)` / `dtor+free`, null-skip). Le
  builtin met la **décision de placement** (où un déplacement a lieu) dans la
  source stdlib — un choix sémantique légitime de l'auteur `.axle` — et la
  **décision de disposition** dans sema. (Alternative : un `HirStmtKind::ReclaimSlot
  { place, cleanup }` stampé par un rewrite de corps ; plus de code compilateur,
  pas de builtin de surface.)

### 4.2 Placement sema (L2 — `axle_sema`)
- **Teardown (Étape 1)** :
  - `ArrayElementCleanup::classify` (partagé synth_dtor + drop_insertion) rend
    `FreeString` pour `String` — mais **gaté** par instance pour borner le blast
    radius : un stamp posé à l'instanciation marque le champ backing `string[]`
    d'une collection comme *possédant ses éléments*. Site : frère de
    `element_ownership::insert_element_incs`, appelé depuis
    `method_clone`/`instantiate` (`instantiate/mod.rs`), lu par
    `synth_dtor::owned_field_cleanup` (`synth_dtor.rs:42-68`).
  - `requires()` : tourne **après** l'instanciation générique (les classes
    `string`-mono existent) et **après** `synthesize_destructors`
    (`orchestrate.rs:356`) consomme le marqueur. Position : identique à la
    chaîne actuelle qui classe `Shared<U>[]` — aucune arête ne remonte les
    couches.
- **Reclaim (Étape 2)** : un rewrite de corps porté par instanciation (frère de
  `insert_element_incs`, même gate `internal_helper_fids`) — ou l'insertion
  directe de `__dropElement` dans les corps `.axle` + une analyse post-mono qui
  stampe la disposition. **Mutateurs publics uniquement** ; jamais dans
  `__insertRaw`/`__rehashInto` (déplacements = moves, non réclamés).

### 4.3 Plan codegen (L3 — `axle_codegen`)
- `alloc/array_free.rs` : ajouter l'arm `FreeString` dans `lower_free_array` →
  `emit_element_walk` avec un `emit_free_string_slot` : charge le slot, saute si
  null (`build_is_null`), appelle `RuntimeCall(STRING_FREE)` (résolu via
  `axle_common::abi::symbol::STRING_FREE`), puis (comme les autres) free le
  buffer. **Miroir exact** de `emit_refcount_dec_slot` (`:80-132`) sans la
  branche dtor.
- Reclaim-drop : nouvel arm de dispatch (dispatcher `expr`/`stmt` déclaré, CONV-002)
  transcrivant `ArrayElementCleanup` → l'appel runtime idoine.
- Labels via `axle_codegen::labels::*`, symboles via `axle_common::abi::*`
  (CONV-005/006).

### 4.4 Runtime / ABI (L3 — `axle_runtime`)
- **Aucun changement.** `axle_string_free` est déjà littéral-safe et idempotent-
  safe par le static-tag. `axle_refcount_*` inchangés.

### 4.5 Stdlib (L3 — `axle_stdlib`)
- **Étape 1 : aucune édition `.axle`.** Le teardown est purement sema/codegen
  (le dtor synthétisé libère le champ `string[]`).
- **Étape 2** : insérer le reclaim-drop aux sites de déplacement dans
  `hashmap.axle` (`put` overwrite `:160-163`, `remove` `:439-484`, `clear`
  `:99-113`), `hashset.axle` (`add` dup, `remove`, `clear`), `arraylist.axle`
  (`set` renvoie déjà l'ancien → move-out, rien ; `clear` `:59-61` doit
  réclamer les slots `[0..len)` si le backing possède). **Ne pas** toucher
  `__insertRaw`/`__rehashInto`/`__growTo` (moves).

---

## 5. Blast radius par méthode (élément possédé : string OU Shared/owned-class)

| Méthode | Sémantique élément | Étape 1 (teardown) | Étape 2 (reclaim) |
|---|---|---|---|
| `ArrayList.add` / `HashMap.put`(insert) / `HashSet.add` | store move-in | — (dtor libère au drop) | — |
| `HashMap.put`(overwrite `keys[slot]==key`) | ancienne valeur **displacée** | — | **reclaim** `values[slot]` avant store |
| `ArrayList.set` | renvoie l'ancien (**move-out**) | — | — (déjà équilibré) |
| `ArrayList.removeAt` | renvoie le retiré (**move-out**), compacte en buffer neuf | — | — (déjà équilibré) |
| `HashMap.remove` / `HashSet.remove` | tombstone, payload **laissé** | — | **reclaim** `keys[slot]`(+`values[slot]`) |
| `clear` (tous) | slots vivants **abandonnés** | — | **reclaim** `[0..len)` / slots occupés |
| `__rehashInto` / `__growTo` / `__insertRaw` | **move** ancien→neuf | ancien buffer free **bare** (hérité) | **jamais** de reclaim (gate interne) |
| `get` / `getOrDefault` / `contains` / iteration | **borrow** (pas de transfert) | — | — |

**Unification (Q6)** : le drop de réclamation Étape 2 dispatche sur
`ArrayElementCleanup`, donc il ferme d'un coup la fuite string **et** la fuite de
réclamation `Shared<U>`/owned-class déférée (`element_ownership.rs:38-40`). C'est
le gain partagé le plus important : un seul mécanisme move-aware pour toutes les
dispositions.

---

## 6. Plan de migration incrémental (chaque étape : arbre compilable, watchdogs
verts, corpus anti-double-free vert)

**Étape 0 — filet rouge d'abord.** Écrire les samples RSS « fuite présente »
(§8) en `pending_features` (documenter la fuite mesurée) pour verrouiller le
point de départ.

**Étape 1 — teardown string (le gros de la fuite).**
1. `ArrayElementCleanup::FreeString` + arm `classify` + marqueur d'appartenance
   par instance (backing `string[]` de collection). Casse d'exhaustivité
   traitée dans synth_dtor / drop_insertion / codegen.
2. `array_free.rs` arm `FreeString` (`emit_free_string_slot`).
3. Basculer les samples RSS string de `pending_features` → `compile_pass`
   (exit 0, RSS plat, pas de SIGSEGV).
   *Invariant à ne pas casser* : le buffer *moved-from* du rehash reste free
   bare (les samples `hashmap_shared_rehash_balanced` etc. restent verts) ; les
   `string[]` **utilisateur** hors collection restent `None` (pas de régression
   ni double-free d'alias non gaté).

**Étape 2 — reclaim générique move-aware.**
4. Builtin/nœud de reclaim-drop + dispatch codegen sur `ArrayElementCleanup`.
5. Éditer `put`-overwrite / `remove` / `clear` (`.axle`) aux sites de
   déplacement. `__insertRaw`/`__rehashInto`/`__growTo` intouchés.
6. Samples reclaim (put-overwrite en boucle, remove/clear en boucle) : RSS plat,
   exit 0. Le même mécanisme referme la réclamation `Shared<U>` — ajouter le
   sample `hashmap_shared_put_overwrite_balanced`.
   *Invariant* : gate `internal_helper_fids` inchangé ; un reclaim ne doit
   jamais viser un élément qui sera déplacé.

**Étape 3 (séparée, durcissement) — soundness d'aliasing + généralisation.**
7. Étendre l'ownership-flow : « string → conteneur/ tableau » = **move tracké**
   (E0501 à la réutilisation). Une fois en place, généraliser `FreeString` à
   *tout* `string[]` possédé (retirer le gate d'instance), le double-free
   d'alias devenant non-représentable. Corpus `compile_fail` rouge au bon
   E0501.

---

## 7. Risques & trade-offs

- **[S1 si mal gaté] Aliasing double-free.** Une heap-string possédée stockée
  dans deux tableaux possédants → libérée deux fois. *Mitigation* : gate par
  instance (Étape 1) borne au backing de collection ; l'ownership-move (Étape 3)
  le rend non-représentable. **Ne pas** flip `string[]` global avant Étape 3.
- **[S1 évité] Rehash double-free.** Neutralisé par héritage : `FreeString` pair
  de `RefcountDec`, buffer moved-from free bare. À verrouiller par les samples
  rehash existants (restent verts) + un sample string-rehash dédié.
- **[S2 résiduel] `string[]` utilisateur hors collection.** Reste en fuite après
  Étape 1 (gate) — acceptable, fermé en Étape 3.
- **Drift** : `FreeString` étant un pair dans l'enum partagé, aucun fait dupliqué
  entre synth_dtor et drop_insertion (ils appellent le même `classify`). Pas de
  miroir dans `EmitState` (CONV-004).
- **Alternative écartée** : `Shared<string>` (Option B) — friction layout +
  copie/insert + conversions ; gardée en fallback co-ownership.
- **Alternative écartée** : tag runtime owned-bit par slot (tableau parallèle) —
  inutile, le static-tag du header string discrimine déjà littéral-vs-heap ;
  n'ajouterait que la distinction owned-heap-vs-borrowed-heap, éliminée par le
  contrat move-in.

---

## 8. Tests qui verrouillent (samples `tests/samples`, exécutés sous
`cargo test -p axle_cli --test integration` — un double-free = exit `None`/SIGSEGV)

Patron RSS existant à réutiliser : cellule-compteur de drop + `return seen - N`
(cf. `memory/arraylist_shared_grow_balanced.axle`) ; et boucle 500K + assertion
RSS plate (cf. `strings/owned_string_freed_per_loop_iteration.axle`).

- `compile_pass/memory/hashmap_string_key_freed_no_leak.axle` — `for {let m=new
  HashMap<string,i32>; m.put("k"+toString(i), i)}` 500K itér : RSS plat (la fuite
  ~32 Mo disparaît), exit 0.
- `compile_pass/memory/arraylist_string_freed_no_leak.axle` — idem `ArrayList<string>`.
- `compile_pass/memory/hashset_string_freed_no_leak.axle` — idem `HashSet<string>`.
- `compile_pass/memory/hashmap_string_value_freed_no_leak.axle` — `HashMap<i32,string>`.
- `compile_pass/memory/hashmap_string_literal_key_no_crash.axle` — clés
  **littérales** (`m.put("fixed", i)`) : le static-tag no-op, exit 0, pas de
  SIGSEGV (verrouille la non-régression contrainte #1).
- `compile_pass/memory/hashmap_string_rehash_no_double_free.axle` — assez d'insertions
  distinctes pour ≥1 rehash : exit 0 (verrouille contrainte #2 pour string).
- **Étape 2** : `hashmap_string_put_overwrite_freed.axle` (put répété sur mêmes
  clés en boucle : RSS plat), `hashmap_string_remove_clear_freed.axle`,
  `hashmap_shared_put_overwrite_balanced.axle` (unification Shared reclaim :
  cellule-compteur, exact N drops).

---

## 9. Estimation d'effort & contraintes CONV

**Effort** (design → done, hors Étape 3) : **~1,5–2,5 semaines**.
- Étape 1 : ~3–5 j (enum + classify + marqueur d'instance + arm codegen +
  samples). *La plus rentable* (ferme le gros de la fuite).
- Étape 2 : ~4–6 j (builtin/nœud reclaim + dispatch + éditions `.axle` + samples,
  + unification Shared reclaim).
- Étape 3 (durcissement ownership) : chantier séparé, plus large (~1–2 sem).

**CONV en jeu** :
- **CONV-001** : la disposition (`FreeString`/reclaim) est un **stamp sema**,
  codegen transcrit — aucun `fn(&HirExpr)->…` en codegen.
- **CONV-003/028** : ajouter `FreeString` casse tous les `match ArrayElementCleanup`
  jusqu'à traitement — exhaustivité gardée.
- **CONV-004** : pas de miroir dans `EmitState` ; codegen lit le variant.
- **CONV-005/006** : `axle_string_free` via `abi::symbol::STRING_FREE`, labels via
  `labels::*`.
- **CONV-016** : `TypeId`/`LocalId` newtypes ; `ArrayElementCleanup::FreeString`
  sans payload (String est nue).
- **CONV-017/018** : `array_free.rs` proche du cap — l'arm `FreeString` (~30 l,
  miroir de `emit_refcount_dec_slot`) peut vivre en sous-module `mem`/`alloc`.
- **CONV-020/023** : chemins faillibles en `Result`, aucun panic.
- **CONV-030** : `unsafe` déjà documenté côté runtime ; rien de nouveau.
- **R-09 / L0 purity** : intact — la feature vit dans le HIR domaine
  (`ArrayElementCleanup`) et les passes domaine, pas dans les kernels L0.
- **CONV-034** : corpus + `invariants.rs` verts à chaque étape ; samples §8
  deviennent le contrat exécutable.

---

## 10. Conclusion

La fuite n'est pas un blocage architectural : deux prémisses du roadmap sont
périmées (le static-tag rend `axle_string_free(littéral)` sûr ; la sûreté move du
rehash est déjà acquise et héritable). Le bon primitif n'est pas `Shared<string>`
(faisable mais lourd — friction layout, copie, conversions) mais **un élément
`string` possédé move-in libéré via une feuille `ArrayElementCleanup::FreeString`,
pair de `RefcountDec`**, qui hérite verbatim de la discipline move prouvée, plus un
**drop de réclamation générique move-aware** qui unifie la fermeture des fuites
string **et** `Shared<U>`/owned-class. Zéro ABI, zéro copie/insert, contrat
fondateur respecté (sema stampe la disposition, codegen la transcrit). Gate par
instance à l'Étape 1 pour borner le blast radius ; durcissement ownership-move à
l'Étape 3 pour rendre l'aliasing double-free non-représentable.
