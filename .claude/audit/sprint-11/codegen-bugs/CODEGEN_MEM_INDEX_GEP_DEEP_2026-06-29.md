# Codegen bugs — Index/GEP (approfondi)

**Date:** 2026-06-29
**Lens:** Deep bug hunt sur le calcul d'adresse des load/store indexés
(`arr[i]`) : mauvais niveau d'indirection (pointer-to-pointer), lecture
de `static_buf_count` côté `Local` mais pas `Param` (garde de bornes
perdue ?), résolution du pointeur receveur pour les chaînes
`index`/`field` imbriquées, extension d'index négatif/large, offset
d'en-tête des tableaux dynamiques. Cible mémoire : OOB / mauvaise
adresse. Scope : `mem/index/{gep.rs,receiver.rs,read.rs,field_gep.rs}`,
`mem/malloc_array.rs`. Contexte : `.claude/docs/codegen/lowering/memory.md`.

---

## Résumé

Le chemin d'adressage `arr[i]` est globalement **sain sur le plan
mémoire** : le widening i64 précède la garde, la garde `uge` couvre
négatif+trop-grand, l'ordre garde→CSE est correct (la garde domine
chaque réutilisation), et les trois façons de construire la base
pointeur (`Local` inline, `Param`/wrapper chargé, rvalue spillé)
mappent toutes vers le bon GEP. J'ai **écarté** un faux-positif
plausible : la divergence de stride `bool` (`[N x i1]` vs `[N x i8]`)
n'existe pas — `map(Array{Static})`, `static_buf_count` et le load
passent tous par `array_elem_storage_type` (i8).

Les vrais problèmes sont :

1. **Drift CONV-001 latent** : la décision « GEP typé `[N x T] [0,i]` »
   est sourcée **deux fois** — via le champ sema-stampé
   `static_buf_count` (Local) **et** via une re-dérivation codegen
   `receiver.ty.peel_array().filter(Static)` (`direct_array`). Une
   moitié stampée, une moitié re-dérivée : canal de drift.
2. **Asymétrie `Local`/`Param`** sur `static_buf_count` : un `Param`
   ne reçoit jamais ni le GEP typé ni la garde const. *Sans danger
   mémoire aujourd'hui* (le fait de comptage ne survit pas à l'ABI ;
   un `T[N]` param reste gardé via `direct_array`), mais c'est une
   fragilité latente : un futur stamp côté param serait silencieusement
   ignoré.
3. **Posture défensive incohérente face aux panics inkwell** : la même
   famille `.into_pointer_value()` / `.into_int_value()` est tantôt
   évitée par un `CodegenError` typé (`direct_slot_ptr`, justifiée
   CONV-021/023), tantôt appelée à cru (`Deref` arm l.144,
   `load_cached_heap_pointer` l.247) — panic potentiel traversant la
   frontière FFI.
4. **Perte de write silencieuse possible** sur le chemin write quand le
   receveur d'index est un rvalue tableau spillé (à confirmer : sema
   doit rejeter `f()[i] = x` en amont).
5. **Responsabilité** : `compute_index_gep` ~200 lignes / 5
   responsabilités (widening, résolution base, reconnaissance
   static-array, garde, synthèse de type GEP).

Aucune violation `check_no_unwrap` / `check_no_panic_family` /
`check_no_dummy_span` greppable ; CONV-002 respecté (`gep.rs` et
`receiver.rs` sont sur la whitelist).

---

## Findings

### [S2] F-01 — `direct_array` re-dérive en codegen un fait sema (drift CONV-001)
`crates/axle_codegen/src/hir_codegen/mem/index/gep.rs:130-139`

```rust
let static_buf_count = match &receiver.kind {
    HirExprKind::Local(id) => cg.current_local(*id).and_then(|l| l.static_buf_count),
    _ => None,
};
let direct_array = receiver.ty.peel_array().filter(|t| {
    matches!(t, HirType::Array { size: ArraySize::Static(_), .. })
});
let two_index = direct_array.is_some() || static_buf_count.is_some();
```

La même décision logique — « ce receveur s'adresse par un GEP typé à
deux indices `[N x T] [0,i]` » — a **deux sources** : pour les buffers
heap à compte constant, le champ sema-stampé `HirLocal::static_buf_count`
(conforme CONV-001) ; pour les tableaux inline `T[N]`, une
re-dérivation codegen par inspection de type (`peel_array().filter`).
C'est exactement le canal de drift que CONV-001 ferme : si la notion
sema de « static array » et `HirType::peel_array` divergent un jour
(p.ex. un nouvel `ArraySize`, un wrapper supplémentaire pelé
différemment), la forme du GEP diverge silencieusement → adresse
calculée sur le mauvais type source. Le `static_size_bytes`/`peel_array`
appartient à la catégorie « `fn(&HirType)->Option` qui décide la forme
d'émission ».
**Sévérité** : S2 (drift potentiel de forme d'adressage, pas de bug
observé aujourd'hui car `peel_array` est exact).
**FIX proposé** : stamper un unique champ sema (p.ex. étendre
`static_buf_count` à « inline static array » ou un
`HirIndexExpr.gep_shape: { TwoIndex(n) | Flat }`) et faire lire à
codegen *un seul* champ ; supprimer la re-dérivation `direct_array`.
(à confirmer : faisabilité côté `hir_analyses`.)

---

### [S3] F-02 — `static_buf_count` lu pour `Local` mais jamais pour `Param`
`crates/axle_codegen/src/hir_codegen/mem/index/gep.rs:119-122`

Le `match &receiver.kind` ne couvre que `HirExprKind::Local(id)` ;
`HirExprKind::Param(id)` retombe sur `_ => None`. Conséquences pour un
receveur `Param` :

* `two_index` reste `false` → GEP plat `T[i]` au lieu de
  `[N x T] [0,i]` → on **perd l'optimisation** (induction i64 /
  SCEV / IndVarSimplify) qui est la seule raison d'être de tout ce
  mécanisme (régression perf, pas mémoire).
* `const_len = direct_array.or(static_buf_count)` vaut `None` pour un
  wrapper-pointeur de compte connu en position param → **pas de garde
  const**, là où le `Local` équivalent serait gardé contre `N`.

**Évaluation de sûreté** : pas de bug mémoire *aujourd'hui*. Le fait de
comptage ne survit pas à la frontière d'appel : un `T[N]` inline en
param est rattrapé par `direct_array` (donc gardé), un `malloc<T>(N)`
passé en param devient soit `T[]` dynamique (gardé via l'en-tête, cf.
F-08), soit un wrapper-pointeur scalaire (non gardé **par design**,
documenté gep.rs:156-160). Le `Param` ne porte structurellement pas de
champ `static_buf_count` (c'est un `HirParameter`, pas un `HirLocal`).
**Risque** : latent — si un futur pass stampe un compte côté param, ce
`match` l'ignore en silence (garde droppée + GEP plat). À documenter
explicitement comme « params : compte non propagé, garde via en-tête
dynamique uniquement ».
**FIX** : commenter l'asymétrie sur place, ou unifier via F-01 (un
champ de forme stampé qui couvre Local **et** Param).

---

### [S3] F-03 — `.into_pointer_value()` à cru : panic inkwell pouvant traverser la FFI
`crates/axle_codegen/src/hir_codegen/mem/index/receiver.rs:144`
`crates/axle_codegen/src/hir_codegen/mem/index/receiver.rs:247`

```rust
HirExprKind::Deref(inner) => Ok(cg.lower_expr(inner)?.into_pointer_value()),
```

`BasicValueEnum::into_pointer_value()` (et `.into_int_value()`)
**panique** si la valeur lowerée n'est pas du genre attendu. La fonction
voisine `direct_slot_ptr` (receiver.rs:207-217) évite délibérément
exactement ce panic en renvoyant un `CodegenError` typé, en citant
CONV-021/023 (« never a crash that could unwind across the FFI
boundary »). La posture est donc **incohérente dans le même fichier** :
le `Deref` arm et `load_cached_heap_pointer` (l.247) appellent la
variante paniquante. Si jamais `inner` (resp. la valeur chargée) n'est
pas un pointeur (bug sema, confusion de type), c'est un panic non
diagnostiqué.
Note : l.247 est *à demi sûr* — le `build_load` est typé `ptr_ty`, donc
le résultat est toujours pointeur ; le risque réel est l.144 (`Deref`,
valeur arbitraire issue de `lower_expr`).
**Autres sites du même genre** (dépendent du typage sema, non
défendus) : gep.rs:49 `lower_expr(idx)?.into_int_value()`, malloc_array.rs:63
`lower_expr(count)?.into_int_value()`.
**FIX** : router le `Deref` par `cg.as_ptr_or_spill(...)` ou un
helper `expect_pointer(v) -> Result<_, CodegenError>` partagé (le même
que `direct_slot_ptr` utilise déjà).

---

### [S2/à confirmer] F-04 — write-path : spill d'un rvalue tableau peut perdre le store
`crates/axle_codegen/src/hir_codegen/mem/index/receiver.rs:68-80`
(atteint depuis `field_receiver_base_ptr` Index arm, receiver.rs:135-143)

L'arm générique de `receiver_base_ptr` spille un `ArrayValue` dans une
alloca fraîche (`entry_alloca_init`) puis renvoie ce pointeur. Sur le
chemin **read** c'est correct. Mais `field_receiver_base_ptr`
(write-side) route `HirExprKind::Index` → `compute_index_gep` →
`receiver_base_ptr` : si `i.receiver` est un rvalue tableau (p.ex.
`f()[i].x = v` où `f()` renvoie un `T[N]` par valeur), le GEP est
calculé sur le **spill jetable** et le store est silencieusement perdu.
La docstring (receiver.rs:98-102) affirme que « sema rejette les
temporaires par valeur en amont (`cannot_mutate_temporary_field`) »,
mais ne cite ce garde-fou que pour `Field`, pas pour l'`Index` rvalue.
**à confirmer** : existe-t-il un E0xxx sema qui rejette
l'affectation/le mut-field à travers un receveur d'index non-lvalue
(rvalue tableau) ? Si non → perte de write silencieuse (S2).
**FIX** : si le garde sema manque, faire renvoyer une
`CodegenError` typée par l'arm générique **quand le tmp_label provient
du chemin lvalue** (ou un paramètre `Mutability`), au lieu de spiller.

---

### [S3] F-05 — `compute_index_gep` : fonction de ~200 lignes, 5 responsabilités
`crates/axle_codegen/src/hir_codegen/mem/index/gep.rs:38-240`

Le corps mélange : (1) lowering+widening de l'index avec CSE de cast
(49-98), (2) résolution de la base pointeur via délégation (99),
(3) reconnaissance static-array / `static_buf_count` (119-139),
(4) émission de la garde de bornes (166-176), (5) synthèse du type LLVM
source du GEP + CSE de GEP + émission (177-239). Checklist CLAUDE.md
« Functions < 40 lines » nettement dépassée. Le fichier lui-même
(296 l.) reste sous CONV-017.
**FIX** : extraire `widen_index_to_i64(cg, idx, signedness) -> IntValue`,
`index_gep_shape(cg, receiver) -> GepShape { TwoIndex(elem_ty) | Flat(elem_ty) }`
(qui porterait aussi F-01/F-02), et `emit_index_bounds_guard(...)`.

---

### [S3, documenté] F-06 — wrapper-pointeur scalaire indexé : index négatif/large non gardé
`crates/axle_codegen/src/hir_codegen/mem/index/gep.rs:140-176`

Pour un receveur pointeur sans compte connu (un `HeapOwned<T>` scalaire
indexé comme pointeur brut), `const_len = None` et
`is_dynamic_array() == false` → **aucune garde**. Un index négatif
(sext → énorme non signé) ou trop grand calcule alors une adresse hors
allocation, sans trap. C'est **documenté comme intentionnel**
(gep.rs:156-160 : longueur inconnue de codegen, `Checked` n'est qu'un
défaut conservateur sema). Je le liste pour traçabilité : c'est le seul
chemin d'index où l'extension d'un index hostile n'est pas neutralisée
par la garde `uge`.
**FIX** : aucun requis (par design). Vérifier que sema interdit bien
d'indexer un `own T` scalaire hors collection (à confirmer).

---

### [info] F-07 — vérifié sain : pas de divergence de stride `bool`, pas de mauvais niveau d'indirection
Investigations négatives, documentées pour fermer les hypothèses :

* **Stride bool** : `map(Array{Static})` (types.rs:218-222),
  le chemin `static_buf_count` (gep.rs:188-198) et le load
  (read.rs:46) passent **tous** par `array_elem_storage_type` → `[N x i8]`
  pour `bool`. Stride GEP = type de load. Cohérent, pas de bug.
* **Indirection inline vs wrapper** : `direct_array`/`two_index` est
  décidé sur `receiver.ty` indépendamment de `is_pointer_like`, mais
  `receiver_base_ptr` différencie correctement : inline `T[N]` →
  alloca *sans* load (receiver.rs:42-44 via `cached_heap_pointer_payload`
  qui court-circuite, receiver.rs:188-192) ; `Borrow<T[N]>` /
  `HeapOwned<T[N]>` / param `T[N]` → load du pointeur d'abord
  (receiver.rs:62-66, 188-193). Les deux aboutissent à la bonne base
  pour un GEP `[N x T] [0,i]`. Pas de pointer-to-pointer.
* **Ordre garde→CSE** : la garde (gep.rs:166-176) précède le lookup de
  cache GEP (gep.rs:213) ET, dans `read.rs`, `compute_index_gep`
  (l.34) précède le store-forwarding (l.43) → la garde domine toujours
  chaque réutilisation/forward. Pas de trap sauté.

---

### [info/à confirmer] F-08 — en-tête dynamique : offset négatif sur le pointeur utilisateur
`crates/axle_codegen/src/hir_codegen/mem/index/gep.rs:247-264`,
`crates/axle_codegen/src/hir_codegen/mem/malloc_array.rs:310-328`

`load_dynamic_array_len` lit la longueur à `ptr + ARRAY_LEN_OFFSET`
(`-8`), où `ptr` est le pointeur utilisateur (post-en-tête) renvoyé par
`receiver_base_ptr`. C'est cohérent avec `write_array_header`
(malloc_array.rs:279-304) qui renvoie `base + ARRAY_HEADER_SIZE`. Sain
tant que tout `T[]` dynamique provient de `malloc<T>(n)` (qui pose
toujours l'en-tête). **à confirmer** : aucun `T[]` ne peut arriver à
l'index sans en-tête (p.ex. un `T[]` null, ou un tableau statique
« décayé » en pointeur sans en-tête) — sinon `ptr-8` lit hors
allocation. La discipline null sema couvre le cas null.

---

## Responsabilités mal placées

| Lieu | Responsabilité mal placée | Devrait vivre |
|---|---|---|
| `gep.rs:130-139` (`direct_array`) | décision de forme d'adressage re-dérivée du type en codegen | un champ stampé `hir_analyses` lu par codegen (F-01) |
| `gep.rs:119-122` | source du compte d'éléments asymétrique Local/Param | un champ de forme unique couvrant les deux (F-02) |
| `gep.rs:38-240` | 5 responsabilités dans une fonction | helpers `widen_index_to_i64` / `index_gep_shape` / `emit_index_bounds_guard` (F-05) |
| `receiver.rs:144` | déballage pointeur paniquant vs error typée ailleurs | helper partagé `expect_pointer` (F-03) |
| `gep.rs:177-205` | synthèse manuelle de `[N x elem]` qui duplique `map(Array{Static})` | déléguer à `HirTypeMapper` (voir Doublons) |

---

## Doublons

1. **Construction du type `[N x T]`** : `gep.rs:188-198`
   (`array_elem_storage_type(elem).array_type(n)`) ré-implémente
   exactement l'arm `Array { ArraySize::Static }` de
   `HirTypeMapper::map` (types.rs:218-222). Dans la *même* fonction,
   le chemin `direct_array` utilise `map(arr_hir)` (gep.rs:179) tandis
   que le chemin `static_buf_count` construit le type à la main — deux
   façons de produire le même type LLVM logique, risque de divergence
   si la convention de stockage change.
   **FIX** : exposer un `HirTypeMapper::static_array_type(elem, n)` et
   l'appeler des deux côtés.

2. **Widening d'index vers i64** : `gep.rs:56-98` (zext/sext selon
   `idx_signedness`, avec CSE de cast) vs `malloc_array.rs:127-139`
   (`widen_count_to_i64`, sext systématique). Sémantiques différentes
   (signedness-aware vs sext pur) donc pas fusionnables tel quel, mais
   forme proche — au minimum, co-documenter pourquoi le compte de
   malloc est toujours sext (compte sema-prouvé positif) alors que
   l'index est signedness-aware.

3. **Garde icmp + runtime guard** : `emit_bounds_trap` (gep.rs:274-295,
   `uge` → `emit_oob_guard`) et `emit_array_size_guard`
   (malloc_array.rs:347-368, `sle 0` → `emit_runtime_guard`) partagent
   la forme « build_int_compare + helper de garde ». Doublon mineur,
   acceptable (prédicats et messages distincts) ; `header_slot` est lui
   correctement partagé (single source) — bon contre-exemple.

---

## Synthèse priorisée

| # | Sév | Fichier:ligne | Problème | Mémoire ? |
|---|-----|---------------|----------|-----------|
| F-01 | S2 | gep.rs:130-139 | forme GEP typée re-dérivée du type (drift CONV-001) | drift de forme, pas de bug observé |
| F-04 | S2 (à confirmer) | receiver.rs:68-80,135-143 | spill d'un rvalue tableau peut perdre un store | perte de write si sema ne rejette pas |
| F-03 | S3 | receiver.rs:144,247 | `.into_pointer_value()` à cru → panic FFI possible | crash (unwind FFI), pas corruption |
| F-02 | S3 | gep.rs:119-122 | `static_buf_count` Local-only ; asymétrie Param | aucun bug aujourd'hui, fragilité latente |
| F-05 | S3 | gep.rs:38-240 | fonction de 200 l. / 5 responsabilités | — (lisibilité/maintenance) |
| F-06 | S3 (design) | gep.rs:140-176 | wrapper-pointeur scalaire indexé non gardé | OOB possible, intentionnel/documenté |
| F-08 | info (à confirmer) | gep.rs:247-264 | `ptr-8` suppose un en-tête toujours présent | OOB si `T[]` sans en-tête |
| F-07 | info | — | vérifié sain : stride bool, indirection, ordre garde→CSE | — |

**Ordre d'action recommandé** : (1) trancher F-04 (chercher le garde
sema `cannot_mutate_temporary_*` pour l'index — bug réel ou non) ;
(2) F-03 (helper `expect_pointer`, gain immédiat, sans risque) ;
(3) F-01+F-02+F-05 ensemble via un champ de forme stampé + extraction
de helpers (refacto cohérente, supprime aussi le doublon #1).
Aucune correction de code appliquée (mandat consolidation, Read-only).
