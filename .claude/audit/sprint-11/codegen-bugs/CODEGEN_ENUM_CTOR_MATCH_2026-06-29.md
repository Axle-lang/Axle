# Codegen bugs — Enum ctor/match/drop

**Date:** 2026-06-29

**Lens:** Deep bug hunt sur le triangle de l'inline tagged-union `enum` —
construction (`aggregates/enum_ctor.rs`), lecture/destructuration
(`expr/match_enum.rs`), teardown (`stmt/drop_enum.rs`), plus le slot RTTI
(`rtti_tag.rs`). On traque le **drift d'offset de payload** entre les côtés
écriture/lecture/drop de la variant-struct, la largeur/encodage du
discriminant, le GEP/bitcast du payload, les variantes à payload nul, et
le drop des ressources possédées par le payload (quelle variante possède
quoi). Mémoire visée : lire le payload au mauvais offset, ou ne pas le
libérer.

---

## Résumé

Le triangle ctor/match/drop est **mécaniquement sain aujourd'hui** : aucun
miscompile actif, aucun `.unwrap()`/`panic!`/`Span::dummy()` en code de
production dans les quatre fichiers (les `unwrap`/`Span::dummy()` présents
sont tous sous `#[cfg(test)]`, conforme CONV-021/024/033). Le round-trip
payload est verrouillé par deux tests dédiés (`enum_ctor.rs:188`, `:268`).

**Mais le « single layout source » que les docs de module proclament est
un mensonge mécanique.** La layout de la variant-struct
(`context.struct_type(&field_tys, false)` sur
`variants[idx].fields.map(type_mapper.map)`) est **re-dérivée
indépendamment à QUATRE endroits** : `decl_types::enum_body` (sizing du
storage), `enum_ctor::build_enum_value` (write GEP),
`match_enum::bind_enum_payload` (read GEP), `drop_enum` (drop GEP). Les
quatre coïncident *uniquement* parce que les literal struct types LLVM
sont uniqués par structure et que les quatre sites copient-collent la même
dérivation — pas parce qu'une source unique les contraint. C'est
exactement le canal de drift CONV-001 que la prose dit « impossible par
construction » : la seule chose qui le rend impossible est la discipline
de copier-coller, et un seul site qui diverge (flag `packed`, filtre de
champ, ordre) corromprait silencieusement l'offset de payload entre write
et read, sans diagnostic.

Deux risques de correction secondaires (latents, **à confirmer** côté
sema) : drop ne libère QUE les champs `string` → fuite de tout autre
payload possédé ; et la troncature `disc as u64` partagée masque une
éventuelle collision de discriminants en cas de truncation à la largeur du
tag.

**Verdict consolidation :** pas de bloquant actif ; une dette de
single-source réelle (S2-latent) qui contredit la doc, plus deux limites
de drop à attester.

---

## Findings

### F1 — La layout de variant-struct est re-dérivée 4× ; le « single source » est faux (S2-latent / drift channel)

**Sites :**
- `crates/axle_codegen/src/hir_codegen/decl_types.rs:117` — sizing du
  storage : `let st = cg.context.struct_type(&field_tys, false);`
- `crates/axle_codegen/src/hir_codegen/aggregates/enum_ctor.rs:98` — write :
  `let variant_st = cg.context.struct_type(&field_tys, false);`
- `crates/axle_codegen/src/hir_codegen/expr/match_enum.rs:72` — read :
  `let variant_st = cg.context.struct_type(&field_tys, false);`
- `crates/axle_codegen/src/hir_codegen/stmt/drop_enum.rs:84` — drop :
  `let variant_st = cg.context.struct_type(field_tys, false);`

Chacun part de `cg.hir.type_def(enum_ty)` → `variants[idx].fields`, mappe
**tous** les champs via `type_mapper.map`, et appelle `struct_type(.., false)`.
Trois helpers distincts encapsulent la même dérivation avec des signatures
divergentes :
- `enum_ctor.rs:125 declared_variant_field_types(..) -> Vec<HirType>`
  (retourne les `HirType`, mappe ensuite chez l'appelant ligne 94-97),
- `match_enum.rs:99 variant_field_llvm_types(..) -> Vec<BasicTypeEnum>`
  (mappe en interne),
- `drop_enum.rs:127 collect_owning_variants(..)` (mappe en interne,
  champ `field_tys` du tuple `OwningVariant`).

**Pourquoi ce n'est pas un bug actif :** `context.struct_type` retourne un
*literal struct type* LLVM, uniqué par structure ; les 4 appels avec la
même liste de champs et `packed=false` renvoient le **même** `StructType`,
donc les GEP produisent des offsets identiques. Le round-trip est verrouillé
par `test_enum_ctor_match_payload_roundtrips` (`enum_ctor.rs:188`) et
`test_enum_ctor_selects_layout_by_index_not_discriminant` (`:268`).

**Pourquoi c'est quand même grave :** les `//!` et les commentaires de bloc
affirment l'inverse de la réalité :
- `enum_ctor.rs:10-12` : « The union's field layout is taken from the
  variant's DECLARED field types … the same single source the read path …
  destructures through, so a payload offset cannot drift ».
- `enum_ctor.rs:89-91` : « one layout source, so a payload offset cannot
  drift between construction and destructuring ».
- `enum_ctor.rs:121-124` (doc de `declared_variant_field_types`) : « This
  is the single layout source the read path … also derives by index ».

Il n'y a **pas** de source unique : il y a quatre dérivations parallèles.
La garantie « cannot drift » est portée par du copier-coller, pas par le
type system. Un futur edit (par ex. passer `packed=true` à un seul site,
ou filtrer un champ zero-sized, ou réordonner) ferait diverger le GEP
write du GEP read → lecture de payload au mauvais offset, **miscompile
silencieux sans diagnostic** — la corruption la plus chère décrite par
CONV-001. C'est précisément la classe de drift que la convention veut
éliminer en *stampant* le fait une fois.

**Fix :** matérialiser la variant-struct comme **une** fonction partagée,
idéalement portée par `HirTypeMapper` (à côté de `user_type`), p.ex.
`fn variant_struct(&self, enum_ty: TypeId, variant_index: u32) -> Result<StructType>`,
mémoïsée. Les quatre sites (sizing inclus) l'appellent ; la dérivation
n'existe alors qu'une fois et le drift devient structurellement
impossible — la prose redevient vraie. Cela retire aussi les helpers
triples `declared_variant_field_types` / `variant_field_llvm_types` /
le champ `field_tys` de `OwningVariant`.

---

### F2 — Drop ne libère que les champs `string` ; tout autre payload possédé fuit (S3, à confirmer côté sema)

**Site :** `crates/axle_codegen/src/hir_codegen/stmt/drop_enum.rs:140`
```
.filter(|(_, t)| matches!(t, HirType::String))
```
`collect_owning_variants` ne considère comme « owning » que
`HirType::String`. Une variante portant un autre payload propriétaire —
`HeapOwned<T>` (`own Foo`), un `string[]` / `Array{Dynamic}`, un tuple
contenant une string, ou une autre enum à champs owning — n'est **jamais**
récupérée par le `switch` de teardown : ses ressources fuient à la sortie
de scope.

**Pourquoi c'est une fuite, pas une corruption :** la valeur enum est
inline (value-type, jamais heap-allouée — `type-mapping.md` §Enum), donc
pas de double-free ni d'use-after-free ; seulement une fuite des
ressources transitivement possédées par le payload non-string.

**À confirmer :** sema autorise-t-il un payload de variante non-string et
propriétaire ? La mémoire projet note que `enum + async` crashe déjà
codegen/runtime et que les payloads enum sont contraints ; si sema rejette
tout payload owning ≠ string en amont, F2 est inerte (mais alors le
`filter` et tout `drop_enum` deviennent du code mort à documenter comme
tel). Si sema l'autorise (p.ex. `enum Tree { Node(own Tree, own Tree) }`),
c'est une fuite mémoire réelle. Le `//!` (`drop_enum.rs:5-6`) et le
commentaire `:126` disent honnêtement « today: string fields » — donc la
limite est connue ; reste à la verrouiller par un check sema ou un sample.

**Fix :** soit (a) un gate sema explicite (E0xxx) rejetant un payload de
variante owning non encore supporté par le teardown, soit (b) généraliser
`collect_owning_variants` au modèle de drop existant (réutiliser la même
classification owning que les champs de classe/struct), via un fait stampé
par sema plutôt qu'un `matches!(HirType::String)` re-dérivé en codegen
(ce `matches!` est lui-même une micro-dérivation de fait shape côté
codegen — borderline CONV-001).

---

### F3 — Troncature `disc as u64` partagée : collision de discriminants masquée dans le `switch` de drop (S3, à confirmer côté sema)

**Sites :** `enum_ctor.rs:79` (`tag_ty.const_int(discriminant as u64, false)`),
`match_enum.rs:35` (`tag.get_type().const_int(discriminant as u64, false)`),
`drop_enum.rs:116` (`tag_ty.const_int(*disc as u64, false)`).

Les trois côtés tronquent identiquement le `i64` HIR à la largeur `iN` du
tag avec `sign_extend = false`. **Conséquence positive :** ctor/match/drop
restent bit-à-bit cohérents même pour un discriminant négatif ou
hors-largeur — il n'y a donc **pas** de désync write/read (le long
commentaire `drop_enum.rs:105-115` qui craint un « desync … from the
stored tag » surévalue le risque côté drop : la troncature étant
identique, le case matche toujours le tag stocké).

**Le vrai risque latent :** deux discriminants `i64` distincts qui
**tronquent vers la même valeur** à la largeur du tag (p.ex.
`A = 0`, `B = 2^32` sur un backing `i32`) produiraient, dans `drop_enum`,
deux cases de `switch` avec la **même** constante → IR invalide
(duplicate switch case) → `module.verify()` échoue, ou pour match deux
arms qui comparent au même tag. C'est un breach d'invariant amont (sema
doit garantir des discriminants uniques *dans la largeur du backing*, pas
seulement uniques en `i64`).

**À confirmer :** sema vérifie-t-il l'unicité des discriminants *après*
réduction à la largeur du backing, et leur appartenance à `[0, 2^width)` ?
Le commentaire `drop_enum.rs:105-115` le suppose (« sema assigns enum
discriminants in `[0, 2^width)` ») mais aucun des quatre fichiers ne le
défend. Si l'invariant existe et est testé côté sema, F3 est inerte.

**Fix :** si non couvert, un check sema (E0xxx) « discriminant hors plage
du backing / collision après troncature ». Aucun changement codegen requis.

---

### F4 — Re-spill du scrutinee par arm dans `match` (S4, perf)

**Site :** `match_enum.rs:66` — `bind_enum_payload` fait
`cg.entry_alloca_init(scrutinee.get_type(), scrutinee, …)` à **chaque** arm
liant un payload. Pour un `match` à plusieurs arms payload-bearing sur le
même scrutinee, on émet une alloca + store du `{tag,storage}` complet par
arm. Correct (alloca en entry block, dominé), mais redondant ; un seul
spill partagé suffirait. Pas un bug — note de consolidation.

---

### F5 — `enum_ctor` charge la valeur enum entière par valeur pour la retourner (S4, perf)

**Site :** `enum_ctor.rs:110-117` — après alloca + memset + stores, un
`build_load(enum_st, slot, …)` ramène la valeur `{tag, [K x iA] storage}`
entière par valeur. Pour un storage large, c'est une grosse copie
by-value que l'appelant re-stockera souvent aussitôt dans un local.
Cohérent avec le style « value enum », mais une opportunité d'élision si
la cible est déjà une slot. Pas un bug.

---

## Responsabilités mal placées

1. **La layout de variant-struct appartient à `HirTypeMapper`, pas aux
   lowerers (F1).** Aujourd'hui `enum_ctor`, `match_enum`, `drop_enum` et
   `decl_types` fabriquent chacun le `StructType` de la variante. C'est une
   décision de *layout* (mapping HIR→LLVM) qui est la responsabilité
   exclusive de `types.rs::HirTypeMapper` (cf. `type-mapping.md:3` « the
   only place that turns `HirType` into a `BasicTypeEnum` »). La
   variant-struct est une layout dérivée de l'enum et devrait vivre au même
   endroit que `user_type(enum_ty)`, mémoïsée, exposée comme un seul
   accesseur. Les lowerers ne devraient que **lire** ce type, jamais le
   reconstruire.

2. **La classification « owning » du payload est re-dérivée en codegen
   (F2).** `drop_enum.rs:140` décide « ce champ possède une ressource » via
   `matches!(t, HirType::String)`. C'est un fait sémantique (qui possède
   quoi, quel teardown) qui devrait être stampé par sema (le même appareil
   qui décide d'insérer `DropEnumPayload`), pas re-jugé par un `matches!`
   dans le back-end — borderline CONV-001. Codegen devrait recevoir la
   liste des `(variant, field_idx, drop_kind)` déjà résolue.

3. **L'invariant de plage/unicité du discriminant n'est défendu nulle
   part dans le triangle (F3).** Trois sites en *dépendent* (`as u64,
   false`) et un commentaire l'invoque, mais l'attestation est censée vivre
   en sema. À garder côté sema, pas à re-vérifier en codegen — simplement à
   confirmer qu'elle existe.

`rtti_tag.rs` est, lui, **exemplaire** sur ce point : il se déclare « single
owner of where the slot lives and how user fields shift » (`:18-23`) et
l'est réellement — `tag_slot_index`/`phys_field_index`/`tag_slot_ptr`/
`stamp_tag` sont les uniques points de matérialisation de l'offset, lus par
write (`stamp_type_id`) et read (`expr::rtti`). C'est le **patron à
appliquer** à la variant-struct (F1) : un seul propriétaire de l'offset.

---

## Doublons

| Logique dupliquée | Sites | Note |
|---|---|---|
| `context.struct_type(&fields.map(map), false)` (variant-struct) | `decl_types.rs:117`, `enum_ctor.rs:98`, `match_enum.rs:72`, `drop_enum.rs:84` | **4 copies** ; sain par uniquing LLVM seulement. À fusionner (F1). |
| Helper « champs LLVM de la variante idx » | `enum_ctor.rs:125 declared_variant_field_types` (→`Vec<HirType>`), `match_enum.rs:99 variant_field_llvm_types` (→`Vec<BasicTypeEnum>`) | Même requête, deux signatures. Un seul helper sur le mapper. |
| Extraction `HirTypeDef::Enum { variants, .. } else Err(scoped_path_not_enum)` | `enum_ctor.rs:130`, `match_enum.rs:104`, `drop_enum.rs:131` | Même garde + même erreur 3×. Factorisable en `cg.enum_variants(ty)`. |
| Lecture tag-type `enum_st.get_field_type_at_index(0)` → `IntType` sinon `enum_backing_not_int` | `enum_ctor.rs:59-64`, `drop_enum.rs:44-49` | Même décompactage du tag-type, deux fois. |
| GEP storage = field 1 (`LL_ENUM_PAYLOAD_GEP`) | `enum_ctor.rs:82-85`, `match_enum.rs:67-70`, `drop_enum.rs:62-65` | Cohérent ; candidat à un `enum_storage_ptr(enum_st, slot)` partagé. |
| GEP tag = field 0 (`LL_ENUM_TAG_GEP`) | `enum_ctor.rs:73-76`, `drop_enum.rs:53-56` | idem, candidat `enum_tag_ptr`. |

Tous ces doublons convergent vers **un seul refactor** : un petit module
`aggregates::enum_layout` (ou des méthodes sur le mapper) propriétaire de
`{ enum_st, tag_ty, variant_struct(idx), tag_ptr, storage_ptr }`. Les trois
lowerers deviennent de purs consommateurs — write/read/drop ne peuvent
plus diverger.

---

## Synthèse priorisée

| # | Sévérité | Fichier:ligne | Problème | Action |
|---|---|---|---|---|
| F1 | **S2-latent** | `enum_ctor.rs:98`, `match_enum.rs:72`, `drop_enum.rs:84`, `decl_types.rs:117` | Variant-struct re-dérivée 4× ; le « single source » documenté n'existe pas ; drift CONV-001 prévenu seulement par copier-coller | Source unique sur `HirTypeMapper::variant_struct(enum_ty, idx)`, mémoïsée ; les 4 sites la lisent. Rend la prose vraie. |
| F2 | S3 (à confirmer) | `drop_enum.rs:140` | Drop ne libère que `string` → fuite de tout autre payload owning | Confirmer le gate sema ; sinon gate E0xxx ou généraliser via fait stampé (sortir le `matches!` du codegen) |
| F3 | S3 (à confirmer) | `enum_ctor.rs:79`, `match_enum.rs:35`, `drop_enum.rs:116` | Collision possible de discriminants après troncature `as u64` à la largeur du tag → `switch`/arms ambigus | Confirmer l'unicité+plage côté sema ; check E0xxx si absent. Aucun changement codegen. |
| F4 | S4 (perf) | `match_enum.rs:66` | Re-spill du scrutinee par arm payload-bearing | Spill partagé unique |
| F5 | S4 (perf) | `enum_ctor.rs:110` | Load by-value de l'enum entier en sortie de ctor | Élision si la cible est une slot |

**Aucun bug actif de corruption mémoire ni de miscompile** dans le triangle
ctor/match/drop à HEAD : les offsets de payload coïncident, le tag a une
largeur/encodage cohérents sur les trois côtés, les variantes nullaires
zéro­tent le storage (`enum_ctor.rs:72`, testé `:363`), et le teardown
n'attaque que la variante active via `switch`. Le travail de consolidation
est **F1** (transformer une garantie copier-coller en garantie
structurelle, alignée sur le patron exemplaire de `rtti_tag.rs`), puis
**F2/F3** à attester côté sema. Le contrat de tests
(`tests/samples/**`, `invariants.rs`, tests inline) reste **inchangé**.
