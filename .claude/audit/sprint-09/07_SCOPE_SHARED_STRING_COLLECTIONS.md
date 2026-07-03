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

---

## §11 — Design unifié Étape 2+3 (reclaim compilateur + move-into-slot, sound)

> **Statut** : implementation-ready. Supersede le cadrage `__dropElement`
> builtin-de-surface de §4.1/§6-Étape 2 : **le reclaim n'est PAS un appel
> stdlib, c'est une capacité compilateur** — un nouveau nœud HIR stampé par
> sema, transcrit par codegen. Étape 1 est landée (`4562baee`).
>
> **Deux parties couplées, zéro édition `.axle` :**
> **Partie 1 — drop-on-owned-slot-store** (le reclaim) ; **Partie 2 —
> move-into-owned-slot** (E0501, ce qui rend la Partie 1 sound).

### 11.0 Correction de la co-conception (lire en premier)

La co-conception fournie est **sound après UNE correction load-bearing** :
la Partie 2 (consume/E0501) ne s'applique **PAS** à `Shared<U>`.

| Disposition (type d'élément) | Sémantique de stockage | Partie 1 reclaim | Partie 2 consume (E0501) |
|---|---|---|---|
| `FreeString` (`string`) | **move-in** (mono-propriétaire) | `axle_string_free` du déplacé | **OUI** — source consommée |
| `DtorThenFree` (owned-class `HeapOwned`) | **move-in** (mono-propriétaire) | `dtor+free` du déplacé | **OUI** — source consommée |
| `RefcountDec` (`Shared<U>`) | **co-own** (inc-on-store, la source garde sa réf) | `axle_refcount_decrement` du déplacé | **NON** — la source reste vivante |
| `None` (POD) | copie | — | **NON** |

Raison de la correction : `element_ownership::insert_element_incs` pose déjà
un `RefcountInc` au store d'un `Shared` — la source **co-possède** (refcount
= 2, l'appelant garde sa réf). Marquer l'arg `Shared` *consommé* casserait ce
contrat de co-ownership et transformerait un pattern valide
(`list.add(g); … use g`) en faux E0501. Le refcount rend déjà le `Shared`
sound (pas d'UAF : l'appelant garde une réf comptée ; le reclaim ne fait que
`dec`, ne libère qu'à 0). **`string`/owned-class sont move-in (mono-prop) et
n'ont PAS d'inc → ils exigent le consume ; `Shared` est co-own → il ne le
tolère pas.** C'est le principe central : **le consume suit exactement les
dispositions move-in, jamais la disposition co-own.**

Deuxième précision : la Partie 1 est un **rewrite de site-de-store uniforme**
(pas une édition chirurgicale par méthode). Toute écriture
`this.<arr>[slot] = <param>` dans un **mutateur public** où `<arr>` est un
backing move-in stampé possédant → insérer un reclaim du slot **avant** le
store. Uniforme sur insert ET overwrite : un slot d'insert peut être une
**tombstone** portant un pointeur `string` périmé (clé removée non libérée),
donc l'insert-dans-tombstone réclame la string périmée ; un slot vraiment vide
est null → drop-de-null no-op. Cela ferme `remove` (§2.3) **par réutilisation
de slot** sans y toucher.

### 11.1 Frontière sema / codegen

| Fait (stampé par sema) | Passe / site | Champ / nœud | Lu par codegen |
|---|---|---|---|
| « le slot `arr[i]` d'un backing move-in possédé doit être réclamé avant ce store » | rewrite d'instanciation (frère de `insert_element_incs`, même gate `internal_helper_fids`) | nouveau `HirStmtKind::ReclaimSlot { place, cleanup }` inséré avant le store | dispatcher `stmt` → per-slot emitter réutilisé |
| disposition du reclaim (`FreeString`/`RefcountDec`/`DtorThenFree`/`None`) | `ArrayElementCleanup::classify` sur le type d'élément concret | `cleanup: ArrayElementCleanup` sur le nœud `ReclaimSlot` | dispatch sur le variant (arm existant) |
| « ce paramètre de mutateur public est **déplacé** dans un slot possédé move-in → consomme l'arg » | même rewrite d'instanciation | nouveau champ `HirParameter::container_move: ContainerMove` | rien — lu **uniquement** par `apply_call_consume` (sema) |

Aucune décision de forme ne descend en codegen. Codegen émet le reclaim par
transcription du variant `ArrayElementCleanup` déjà stampé (CONV-001).

### 11.2 Partie 1 — drop-on-owned-slot-store (le reclaim)

**Forme HIR (L1 — `axle_hir`, `stmt/mod.rs` + `stmt/payloads.rs`)**
```
HirStmtKind::ReclaimSlot { place: HirExpr, cleanup: ArrayElementCleanup }
```
- `place` = l'expression `this.<arr>[slot]` (un `HirExprKind::Index`) dont le
  slot doit être réclamé. Codegen calcule l'adresse du slot, charge la valeur,
  null-skip, applique la disposition. `cleanup` réutilise l'enum **existant**
  (aucun nouveau variant de disposition — Étape 1 a déjà ajouté `FreeString`).
- Exhaustivité : ajouter `ReclaimSlot` **casse à la compilation** tous les
  `match &stmt.kind` déclarés — le dispatcher codegen `stmt/dispatcher.rs`, le
  walker `flow/walk/stmt.rs`, les visiteurs `HirVisit`/`HirVisitMut`, le
  watchdog `check_no_manual_full_hir_walk.sh`. Voulu (CONV-003/028).
- `HirVisit`/`HirVisitMut` : `ReclaimSlot` descend dans `place` (un `HirExpr`).

**Placement sema (L2 — `axle_sema`)**
- Site : `hir_builder/stdlib_class/instantiate/element_ownership.rs`, un **frère
  de `insert_element_incs`** appelé depuis `method_clone::substitute_body_types`
  (`method_clone.rs:262`, sous le même gate `carried_body && store_inc_allowed`).
  Le gate `store_inc_allowed` = non-membre de `internal_helper_fids` = mutateur
  public → jamais dans `__insertRaw`/`__rehashInto`/`__growTo` (les moves).
- Algorithme (un `HirStmtRewrite`, miroir de `IncWalker`) :
  - **In** : le corps `new_fn.body` déjà substitué (élément concret), la table
    des champs backing move-in de l'instance (voir 11.5), `resolved_args`.
  - Pour chaque `HirStmtKind::Expression(Assign { target: Index{receiver,idx}, value })`
    où `receiver` est `this.<field>` et `<field>` est un backing move-in stampé
    possédant (string via `owned_string_array_fields` ; owned-class via
    `has_dtor(elem)`), et `value` est un `Param` read (l'élément confié) :
    calculer `cleanup = ArrayElementCleanup::classify(elem, has_dtor, Owned)` et
    émettre, **avant** le store, un `ReclaimSlot { place: <copie de l'Index>, cleanup }`.
  - **Out** : le corps avec un reclaim inséré à chaque store move-in.
  - Complexité : O(n) sur les stmts du corps (un `walk_stmt_rewrite`).
  - `Shared` → `classify` rend `RefcountDec` : le reclaim déc le déplacé (co-own
    correct) ; POD → `None` → aucun nœud émis.
- `requires()` : tourne à l'instanciation (pendant le lowering), donc **avant**
  toute la chaîne de blocking-checks — l'ordre est déjà correct (voir 11.4).

**Plan codegen (L3 — `axle_codegen`)**
- `stmt/dispatcher.rs` : nouvel arm `HirStmtKind::ReclaimSlot { place, cleanup }`
  → un lowerer focalisé `mem/reclaim_slot.rs` (fichier neuf, ~40 l).
- Le lowerer : lower `place` en adresse de slot (GEP array+index, la même que le
  store qui suit), **charge** la valeur courante, `build_is_null` → skip, sinon
  dispatch sur `cleanup` en **réutilisant verbatim** les emitters Étape 1 de
  `alloc/array_free.rs` : `emit_free_string_slot` / `emit_refcount_dec_slot` /
  `emit_dtor_then_free` (les rendre `pub(in crate::hir_codegen)`). C'est
  « une itération » de `emit_element_walk` sans la boucle.
- Labels via `labels::*`, symboles via `abi::symbol::*` (CONV-005/006). Aucune
  re-dérivation : la disposition est lue sur le nœud (CONV-001), aucun miroir
  `EmitState` (CONV-004).

### 11.3 Partie 2 — move-into-owned-slot (E0501)

**Constat (réponse à la question b)** : `apply_call_consume`
(`flow/diagnostics.rs:45-86`) transitionne un arg vers `Consumed` **uniquement**
si `callee_param.ownership == OwnershipKind::Owned` (ligne 63). Les mutateurs de
collection déclarent leurs params en `Borrowed` (défaut — le `.axle` n'écrit pas
`own`). Donc **E0501-on-move-into-collection NE se déclenche PAS aujourd'hui** ;
le signal de consume **doit être ajouté**. (Le `string` n'est de toute façon pas
suivi par le flow tracker via consume — il ne l'est que par
`ffi_string_ownership`, qui *abandonne* le free-flag à l'escape mais **n'interdit
pas** la réutilisation.)

**Pourquoi PAS réutiliser `OwnershipKind::Owned`** : `retains_argument()`/`Owned`
est lu par **trois** autres passes — `escape` (force l'arg en heap),
`drop_insertion::collect_moved_out` (« le callee libère l'arg »),
`ffi_string_ownership` — . Promouvoir un param de collection en `own` perturberait
l'escape analysis et risquerait un double-`dec` sur un élément `Shared`. Le signal
doit être **orthogonal**, lu par le **seul** site E0501.

**Forme HIR (L1)** — nouveau champ sur `HirParameter` (`program/binding.rs`) :
```
pub enum ContainerMove { #[default] None, Consumes }   // CONV-015 (pas un bool)
pub struct HirParameter { …, pub container_move: ContainerMove }  // absorbé par ..Default::default() (CONV-026)
```

**Placement sema (L2)** — stampé par **le même rewrite d'instanciation** que la
Partie 1 (11.2) : quand un store `this.<owned-move-in-arr>[slot] = Param(pid)` est
identifié, poser `new_fn.params[index_of(pid)].container_move = Consumes` — **mais
seulement pour les dispositions move-in** (`FreeString`/`DtorThenFree`), **jamais
`RefcountDec`/`None`** (11.0). Pour `HashMap<string,i32>` seul le param `key`
(string) est marqué ; pour `HashMap<i32,string>` seul `value`.

**Extension E0501 (L2, `flow/diagnostics.rs`)** — une ligne dans
`apply_call_consume` :
```
if !matches!(callee_param.ownership, OwnershipKind::Owned)
   && !matches!(callee_param.container_move, ContainerMove::Consumes) { continue; }
```
Le reste des arms (`LiveBorrow`→E0504, `Consumed`→E0501, `LiveOwned`→`Consumed`)
est **inchangé**. Un `string` local est `LiveOwned` (toute `VariableDecl` →
`LiveOwned`, `flow/walk/stmt.rs:29`), donc `m.put("k", s)` le transitionne en
`Consumed` et un `print(s)` ultérieur (`check_readable`, `flow/diagnostics.rs:25`)
émet **E0501** (`use_after_consume`). Zéro autre changement du tracker.

**Interaction avec `ffi_string_ownership` (réponse à la question `string`)** :
`arg_is_moved` rend déjà `true` pour tout `Method` call (`ffi_string_ownership.rs:112`)
→ le free-flag du local source est déjà abandonné → **pas de free scope-exit côté
source** → la collection libère une seule fois. La Partie 2 ajoute la seule pièce
manquante : **interdire la lecture** de la source après le move (l'UAF que le leak
masquait). Les deux passes lisent le même fait, restent en lock-step.

### 11.4 Ordre des passes & soundness-by-construction (question 3)

```
LOWERING/instantiation : ReclaimSlot inséré + container_move stampé   (Parties 1+2 posées)
        ↓  (bien avant les blocking-checks)
BLOCKING CHECKS (checks_schedule.rs, ordre figé & testé) :
   1. ownership   → flow tracker → E0501  ← REJETTE le move-then-use ICI
   2. refcount_balance
   3. drop_insertion
   … (exception, flow, return_type, …)
        ↓
run() ne renvoie Ok(HIR) que si errors.is_empty() → CODEGEN
```

- E0501 (étape **1**) court **avant** `drop_insertion` et **avant** tout codegen.
- `ownership::check` **skip les `carried_body`** (`ownership/mod.rs:34`) : les corps
  de collection (avec les `ReclaimSlot`) ne sont jamais E0501-checkés — correct,
  leur reclaim est toujours sound (il déplace/libère un slot que l'instance
  possède). Le code **utilisateur** (`main`, non-carried) EST checké.
- **Argument de soundness d'ordre** : si l'utilisateur écrit un move-then-use non
  sound, E0501 pousse une erreur → `errors` non-vide → `run()` renvoie `Err` →
  **codegen ne tourne jamais**. Le `ReclaimSlot` existe dans le HIR mais n'est
  jamais abaissé en LLVM. Donc **codegen n'émet un reclaim que sur des programmes
  où le move est réel** (aucune lecture ultérieure de la source). La vérif qui
  rejette précède la transcription qui libère — la propriété demandée est
  garantie par construction, sans dépendance d'ordre fragile entre les deux
  (elles sont dans des phases différentes, l'une gate l'autre par `errors`).

### 11.5 Preuve de soundness, cas par cas (question 2)

Table des champs backing move-in de l'instance : réutilise le stamp Étape 1
`HirProgram::owned_string_array_fields` (string) ; pour owned-class, l'élément a
un dtor (`has_dtor(elem)`) et le champ est `TypeParam(i)[]` monomorphisé — même
prédicat que `owned_string_array_fields`, généralisé au type d'élément.

**`string` (mono-prop, move-in) — sound total :**
- *Pas de leak* : put-overwrite d'une **valeur** string libère l'ancienne
  (`ReclaimSlot(FreeString)` avant `values[slot]=v`) → ferme la fuite non-bornée ;
  insert d'une **clé** dans une tombstone libère la clé removée périmée (slot
  reuse) ; teardown (Étape 1) libère tout slot vivant. `remove`/`clear` :
  bornés — libérés à la réutilisation de slot ou au teardown ; **aucun changement
  requis** (confirmé).
- *Pas de double-free* : (i) rehash → dest = buffer neuf **zéro-initialisé** →
  `ReclaimSlot` jamais inséré (gate internal-helper) **et** de toute façon
  drop-de-null no-op ; source déplacée jamais réclamée (gate) ; (ii) source
  utilisateur : `ffi_string_ownership` a déjà abandonné son free scope-exit
  (Method arg = moved) → la collection libère **une** fois ; (iii) littéral :
  `axle_string_free` no-op via le static-tag.
- *Pas d'UAF* : E0501 (Partie 2) interdit toute lecture de la source après
  `put`/`add`. Mono-propriétaire car chaque entrée est un move (aucun inc, aucun
  alias externe encore utilisable).

**`Shared<U>` (co-own) — sound par le refcount existant :**
- put-overwrite → `ReclaimSlot(RefcountDec)` déc l'ancien (libère à 0) ; le
  nouveau est inc'd par `insert_element_incs` (co-own) ; la source **n'est PAS
  consommée** (11.0) → `list.add(g); … use g` reste valide (refcount = 2). Pas
  d'UAF (réf comptée), pas de double-free (dec ≠ free tant que >0), pas de leak
  (reclaim déc + teardown déc). C'est la fuite de réclamation `Shared` déférée
  (`element_ownership.rs:38-40`) — fermée par le même `ReclaimSlot`, sans consume.

**owned-class `HeapOwned` (mono-prop, move-in) — sound comme `string` :**
- Non inc'd (`co_owning_param` ne matche que `HeapShared`) → move-in.
  `ReclaimSlot(DtorThenFree)` au store ; E0501 consume la source ; le drop
  scope-exit de la source (`DropOwnedObject`) **doit** être supprimé côté source
  par le même fait « moved-into-Method » (aligné sur `collect_moved_out`). Sans
  le consume+reclaim apparié, un `HeapOwned` en collection double-free
  (scope-exit source + teardown) — **latent aujourd'hui**. Recommandation : livrer
  `string` d'abord (périmètre concret), owned-class en suivant, avec le **même**
  couple consume+reclaim (le mécanisme est identique, seul le prédicat
  d'appartenance et le drop-suppression source diffèrent).

### 11.6 Fichiers d'intégration (le delta exact)

**L1 — `axle_hir`**
- `~ src/stmt/mod.rs` (+ `stmt/payloads.rs` si struct payload) : variant
  `HirStmtKind::ReclaimSlot { place, cleanup }`. Casse d'exhaustivité gérée.
- `~ src/program/binding.rs` : `enum ContainerMove` + champ `HirParameter::container_move`.
- `~ src/visitor/*` : arm `ReclaimSlot` dans `HirVisit`/`HirVisitMut`/`walk_hir_stmt*`
  (descend dans `place`).

**L2 — `axle_sema`**
- `~ hir_builder/stdlib_class/instantiate/element_ownership.rs` : nouveau rewrite
  `insert_reclaim_and_mark_moves` (frère de `insert_element_incs`) — insère
  `ReclaimSlot` avant chaque store move-in **et** stampe `container_move` sur le
  param source. Généralise `co_owning_param`/`owned_string_array_fields` aux 3
  dispositions.
- `~ hir_builder/stdlib_class/instantiate/method_clone.rs:262` : appeler le
  nouveau rewrite sous le même gate `carried_body && store_inc_allowed`.
- `~ hir_checks/ownership/flow/diagnostics.rs:63` : la condition `continue` lit
  aussi `container_move == Consumes`.
- `~ hir_checks/ownership/flow/walk/stmt.rs` : arm `ReclaimSlot` (no-op lattice,
  descend dans `place` — comme `FreeArray`/`StringFree`).
- `~ hir_analyses/ffi_string_ownership.rs` : inchangé (déjà `arg_is_moved` pour
  Method) ; owned-class : aligner la drop-suppression source si/quand livré.

**L3 — `axle_codegen`**
- `+ hir_codegen/mem/reclaim_slot.rs` (~40 l) : le lowerer (load slot + null-skip
  + dispatch `cleanup`).
- `~ hir_codegen/stmt/dispatcher.rs` : arm `ReclaimSlot` → `reclaim_slot::lower`.
- `~ hir_codegen/alloc/array_free.rs` : rendre `emit_free_string_slot` /
  `emit_refcount_dec_slot` / `emit_dtor_then_free` visibles (`pub(in crate::hir_codegen)`).

**Aucune édition `.axle`, aucun changement runtime/ABI.**

### 11.7 Impact contrat de langage (question 4, CRITIQUE)

**Nouveaux E0501** : `let s = <string>; coll.put/add(s); … use s;` où `coll` est
une **collection stdlib générique** instanciée (`ArrayList`/`HashMap`/`HashSet`)
et `s` un **local string réutilisé passé par nom nu**. (Owned-class idem quand
livré.)

**Audit `tests/samples/compile_pass/**` — flip = 0.** Tous les samples
string-collection stockent des **littéraux** (`l.add("one")`, `m.put("alpha",1)`)
ou des **expressions Index** (`m.put(ks[i], …)`) — jamais un local string réutilisé
par nom nu : `arraylist_string_build`, `generic_arraylist_string`,
`hashmap_string_keys`, `hashmap_i64_string`, `hashset_string`,
`hashmap_all_kv_combos`, `hashset/hashmap_adversarial_keys`, +
les 6 samples mémoire Étape 1. Un littéral / un Index n'est pas un `place`
(`arg.as_place()` → `None`) → aucun consume. Les samples `Shared`
(`arraylist_shared_*`, `hashmap_shared_*`, `hashset_shared_*`,
`shared_array_field_co_owned`) restent verts **par conception** (Shared exclu du
consume, 11.0). Les StrMap **hand-roulés** (`strmap_pure_axle`, `strmap_optimized`)
sont des classes utilisateur non-génériques → jamais stampées → intouchés.
**Conclusion : la fenêtre de flip vise exactement les programmes non-sound
(move-then-use) ; aucun programme sound existant ne rougit.**

**Nouveaux samples `compile_fail`** (E0501 use-after-move-into-collection) :
- `compile_fail/ownership/use_after_put_into_hashmap.axle` — `let s="a"+toString(x); m.put("k",s); print(s);` → E0501.
- `compile_fail/ownership/use_after_add_into_arraylist.axle` — idem `ArrayList<string>.add`.
- `compile_fail/ownership/use_after_add_into_hashset.axle` — idem `HashSet<string>`.

**Nouveaux samples `compile_pass` RSS** (reclaim, RSS plat / drop-counter) :
- `compile_pass/memory/hashmap_string_put_overwrite_freed.axle` — put répété même clé (valeur string), RSS plat.
- `compile_pass/memory/hashmap_string_remove_reuse_freed.axle` — remove puis insert (slot-reuse libère la clé removée), RSS plat.
- `compile_pass/memory/hashmap_shared_put_overwrite_balanced.axle` — unification Shared reclaim : cellule-compteur, exact-N dec.
- (Contre-preuve co-own) un sample `compile_pass` `arraylist_shared_add_then_use.axle` — `list.add(g); use g;` **doit rester vert** (Shared non consommé).

### 11.8 Garder ou lever le gate par instance (question 5)

**Recommandation : GARDER le gate par instance (défense en profondeur), même
avec le move-tracking.** Le gate `owned_string_array_fields` (Étape 1) borne
`FreeString` aux backings `TypeParam(i)[]` de collections instanciées. Le
move-tracking (Partie 2) rend le double-free d'alias non-représentable **au
niveau flow**, mais uniquement pour les valeurs qui **passent par le flow
tracker** d'une fonction non-carried. Un `string[]` utilisateur brut, un champ
`string[]` littéral, ou un alias créé hors du chemin `put`/`add` resterait hors
de portée du consume. Lever le gate exposerait ces `string[]` au `FreeString`
sans garantie de mono-propriété prouvée → risque S1. Le gate coûte zéro (déjà
en place) et confine le blast-radius aux backings dont la Partie 2 prouve
effectivement la mono-propriété. Le lever est une décision Étape 3 séparée, à
n'entreprendre qu'avec un move-tracking généralisé à tout `string[]` (hors
périmètre ici).

### 11.9 Risques, effort, CONV (question 6)

**Top 3 risques :**
1. **[S1] Consume appliqué par erreur à `Shared`** → casse la co-ownership,
   double-dec / faux E0501. *Mitigation* : `container_move` stampé **uniquement**
   sur dispositions move-in (`FreeString`/`DtorThenFree`) ; test-invariant
   dédié + le sample co-own `arraylist_shared_add_then_use`.
2. **[S1] Reclaim inséré dans un helper interne** (`__insertRaw`/`__rehashInto`)
   → libère un élément **déplacé** → double-free. *Mitigation* : réutiliser tel
   quel le gate `internal_helper_fids` (`store_inc_allowed`) ; les samples rehash
   existants restent verts.
3. **[S2] Reclaim sans null-skip** sur slot vide/non-écrit → free d'un pointeur
   invalide. *Mitigation* : `build_is_null` obligatoire dans `reclaim_slot::lower`
   (miroir du null-skip de `emit_element_walk`) ; buffers move-in déjà
   zéro-initialisés (`zero_data_for`, Étape 1).

**Effort** : **~4–6 j** (hors owned-class, follow-on). Nœud `ReclaimSlot` +
champ `container_move` + exhaustivité (~1,5 j) ; rewrite d'instanciation unifié
(~1,5 j) ; lowerer codegen réutilisant les emitters (~1 j) ; extension E0501
(~0,5 j) ; samples + invariants (~1 j).

**CONV en jeu** : CONV-001 (disposition stampée, codegen transcrit — aucun
`fn(&HirExpr)->…` en codegen) ; CONV-002/003 (nouveau `ReclaimSlot` → arm
exhaustif au `stmt/dispatcher.rs`, casse voulue) ; CONV-004 (aucun miroir
`EmitState`) ; CONV-005/006 (`STRING_FREE`/`REFCOUNT_DECREMENT`/`SHARED_FREE` via
`abi::*`, labels via `labels::*`) ; CONV-015 (`ContainerMove` enum, pas `bool`) ;
CONV-016 (`ArrayElementCleanup::FreeString` sans payload — String nue) ;
CONV-026 (`container_move` absorbé par `..Default::default()`) ; CONV-034 (corpus
+ `invariants.rs` verts, flips justifiés en 11.7).
