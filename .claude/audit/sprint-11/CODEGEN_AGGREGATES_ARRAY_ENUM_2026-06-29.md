# Codegen — Aggregates (Struct/Array/Enum/Tuple) Audit

**Date:** 2026-06-29
**Auditeur:** bug-hunter (consolidation, read-only)
**Sprint:** 11

## Scope

Audit ciblé du sous-arbre codegen des littéraux/constructeurs agrégés :

- `crates/axle_codegen/src/hir_codegen/aggregates/mod.rs` (wiring + helpers enum-boundary + module de tests)
- `crates/axle_codegen/src/hir_codegen/aggregates/array/{mod,init,repeat,alloc,fill}.rs`
- `crates/axle_codegen/src/hir_codegen/aggregates/enum_ctor.rs`
- `crates/axle_codegen/src/hir_codegen/aggregates/tuple.rs`
- `scoped_path.rs`, `this_expr.rs` (lus en contexte, dans `mod.rs`)

Contexte croisé lu : `.claude/docs/codegen/lowering/memory.md`,
`.claude/docs/codegen/types/type-mapping.md`, et — pour vérifier le drift
sema↔codegen — `crates/axle_sema/src/hir_analyses/alloc_routing/strategy.rs`,
`crates/axle_hir/src/ty/dimension.rs::storage_size_bytes`,
`crates/axle_codegen/src/hir_codegen/expr/match_enum.rs`.

Focus demandé : exactitude de chaque GEP, layout conforme au type stampé par
sema, pas d'off-by-one dans le fill/repeat de tableau, pas de
unwrap/panic/dummy-span en prod.

---

## Résumé

| Sévérité | Compte | Verdict |
|---|---|---|
| S1 — mémoire/GEP/miscompile | **0** confirmé reachable | — |
| S2 — logique/archi/drift | **3** | bloquant à terme |
| S3 — convention/debt/oversized | **3** | à corriger |
| S4 — naming/idiome/dead code | **3** | nettoyage |

**État global du sous-arbre : SAIN sur le chemin chaud.** Aucun `.unwrap()`,
`panic!`, `unreachable!` ni `Span::dummy()` en code de production (uniquement
dans les `#[cfg(test)]`, toléré CONV-021/024/033). Les GEP enum/array/tuple sont
corrects et indexés par des champs stampés par sema. Tous les labels passent par
`labels::*` et tous les symboles ABI par `axle_common::abi::symbol::*` — zéro
littéral inline (CONV-005/006 respectés).

Les trois S2 sont des **canaux de drift latents** : du code aujourd'hui correct
mais dont la correction repose sur des invariants cross-crate non défendus, ou
sur une logique de layout dupliquée entre le write-side et le read-side. C'est
exactement la classe de bug que ce sous-système prétend, par ses commentaires,
avoir éliminée (« one layout source », « libc-only by construction ») — sauf
qu'à un endroit la garantie est verbale, pas mécanique.

**Note préalable sur les prémisses du brief :** la consigne annonçait
`aggregates/mod 754 → MUST split`, `array/alloc 404`, `enum_ctor 403` comme
oversized. Après mesure (cf. §"Fichiers trop longs"), **aucun de ces fichiers
ne viole CONV-017** : `mod.rs` et `enum_ctor.rs` sont à >75 % du code en module
de test inline (exclu du plafond), et `alloc.rs` (404 l. tout en production)
reste sous le plafond de 450. Le vrai sujet de `mod.rs` est CONV-019 (un `mod.rs`
ne devrait pas porter 636 lignes de tests + 4 helpers de prod), pas la taille.

---

## Findings

### [S2-001] Layout du variant-struct enum calculé en DEUX endroits (drift de l'offset payload)
**Fichiers :**
`crates/axle_codegen/src/hir_codegen/aggregates/enum_ctor.rs:93-98` (+ helper `declared_variant_field_types` l.125-137)
vs `crates/axle_codegen/src/hir_codegen/expr/match_enum.rs:71-72` (+ helper `variant_field_llvm_types` l.99-116).

Le write-side (`build_enum_value`) construit le struct de la variante ainsi :
```rust
let decl_field_tys = declared_variant_field_types(cg, enum_ty, variant_index)?; // Vec<HirType>
let field_tys: Vec<BasicTypeEnum> = decl_field_tys.iter().map(|t| cg.mcg.type_mapper.map(t)).collect()?;
let variant_st = cg.context.struct_type(&field_tys, false);   // enum_ctor.rs:98
```
Le read-side (`bind_enum_payload`) construit le MÊME struct ainsi :
```rust
let field_tys = variant_field_llvm_types(cg, enum_ty, variant_index)?; // Vec<BasicTypeEnum>
let variant_st = cg.context.struct_type(&field_tys, false);   // match_enum.rs:72
```
Puis les deux GEPent `build_struct_gep(variant_st, storage_ptr, i, …)` pour
adresser le i-ème champ payload dans l'union `storage`.

Les commentaires des deux fichiers affirment « one layout source, so a payload
offset cannot drift between construction and destructuring ». **C'est faux à la
lettre :** la *source de vérité* (les `variant.fields` de `HirTypeDef::Enum`) est
unique, mais la *construction du `StructType` LLVM* (map des champs + `struct_type(.., false)`)
est **dupliquée** dans deux fonctions distinctes de deux fichiers distincts. Si
l'une devenait `packed=true`, ou ajoutait un padding/préfixe, ou changeait l'ordre
de map, l'offset GEP du payload divergerait silencieusement entre write et read →
**corruption du payload enum sans diagnostic** (la valeur écrite au champ i serait
relue à un offset différent).

C'est l'esprit même de CONV-001/004 : un layout partagé entre deux chemins doit
être produit par **un seul helper**, pas re-spécifié à l'identique deux fois.

**FIX :** extraire un helper unique, p.ex. dans `aggregates/mod.rs` ou un
`enum_layout.rs` :
```rust
pub(in crate::hir_codegen) fn variant_payload_struct<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>, enum_ty: TypeId, variant_index: u32,
) -> Result<(StructType<'ctx>, Vec<BasicTypeEnum<'ctx>>), CodegenError>
```
consommé par `enum_ctor::build_enum_value` ET `match_enum::bind_enum_payload`.
Un seul `struct_type(.., false)`, plus aucun canal de drift.

---

### [S2-002] `scalar_byte_size` (fill) ne gère pas `PointerType` → constexpr `mul` rejeté par LLVM 18 en bitcode
**Fichier :** `crates/axle_codegen/src/hir_codegen/aggregates/array/fill.rs:129-161`
(divergence avec `array/alloc.rs:376-404` `static_size_bytes`).

`scalar_byte_size` couvre `IntType`/`FloatType` et retombe sur `_ => None` —
**`PointerType` n'est pas géré** (renvoie `None`). Son jumeau `static_size_bytes`
dans `alloc.rs:401` renvoie, lui, `Some(8)` pour `PointerType`. Les deux fonctions
calculent « la taille octet d'un élément primitif » mais **divergent sur les
pointeurs** (et sur `f16` : `static_size_bytes` → `Some(2)` via
`print_to_string`, `scalar_byte_size` → `None`).

Conséquence sur le chemin chaud `emit_memset_fill` (fill.rs:87-96) : pour un
`string[N](null)` / `HeapOwned<Foo>[N](null)` (élément = pointeur opaque, fill
`null` byte-replicable → `fill_byte = Some(0)`), `scalar_byte_size(ptr)` renvoie
`None`, donc la branche de **constant-fold est sautée** :
```rust
if let (Some(c), Some(s)) = (count..., scalar_byte_size(elem_ty)) { /* SAUTÉ */ }
// chemin non-const :
let count_i64 = build_int_z_extend_or_bit_cast(count, ...);          // const si count littéral
let total_bytes = build_int_mul(count_i64, elem_size /* size_of() ptrtoint constexpr */, ...);
```
Avec un `count` littéral, `total_bytes` devient `mul (i64 const, i64 ptrtoint
getelementptr(...))` — une **constant-expression `mul`**, précisément ce que les
commentaires de `alloc.rs:289-295` et `fill.rs:70-78` décrivent comme **rejeté
par LLVM 18 à l'émission bitcode (le chemin de build de la stdlib)**. De plus
l'`align` du memset retombe à 1 au lieu de 8 (fill.rs:87 :
`scalar_byte_size(elem_ty).unwrap_or(1)`) → memset non vectorisé sur un buffer
de pointeurs.

Reachabilité : sema route bien `string[N](null)` sur `LibcMalloc` (cf.
`storage_size_bytes(String) = None` → `decide_array_repeat` ligne 201 `else` →
`LibcMalloc`, strategy.rs:201-204), donc le bras malloc de `repeat.rs:71-79`
appelle `fill_heap_buffer_with` avec `fill_byte = Some(0)` → `emit_memset_fill`
avec un élément pointeur. **(à confirmer)** qu'un module `.axle` de stdlib
construise effectivement un `ptr[N](null)` / `string[N]()` compilé en bitcode —
si oui, build cassé ; sinon, dette + perte d'optimisation.

**FIX :** ajouter `PointerType(_) => Some(8)` à `scalar_byte_size`, OU — mieux —
fusionner les deux helpers (cf. S3-003). Le memset folderait alors la taille en
littéral et poserait `align 8`.

---

### [S2-003] `malloc_array_buffer` : le fallback dynamique ignore `tier` (Huge dégrade silencieusement vers libc)
**Fichier :** `crates/axle_codegen/src/hir_codegen/aggregates/array/alloc.rs:218-322`,
spécifiquement le fallback l.279-321 qui **ne lit jamais le paramètre `tier`**.

Le bras const-fold (l.224-278) traite correctement `HugeChoice::Huge`
(`__axle_runtime_huge_alloc`). Mais si l'on atteint le fallback dynamique —
quand `count_v.get_zero_extended_constant()` OU `static_size_bytes(elem_ty)`
renvoie `None` — le code émet inconditionnellement `emit_libc_malloc` (l.321),
**en jetant `tier`**. Si `tier == Huge` arrivait là, le buffer serait alloué par
`libc::malloc` alors que sema a stampé `HugeAlloc` → le free de scope-exit
appelle `__axle_runtime_huge_free` (munmap) sur un pointeur libc → **corruption
de tas silencieuse** (le scénario exact que CONV-001 et les commentaires de ce
fichier prétendent prévenir).

Le commentaire l.283-287 justifie l'omission : « This path is libc-only by
construction ». **Vérification effectuée (lecture sema) : l'invariant tient
aujourd'hui, mais pour la mauvaise raison documentée.**
- Le commentaire n'invoque que le cas overflow. Le vrai cas qui mène au fallback
  est `static_size_bytes(elem_ty) == None`, c.-à-d. élément non primitif
  (struct/array/vector LLVM).
- Or `decide_array_repeat` (strategy.rs:201) ne stampe `HugeAlloc/HugeCalloc`
  que si `value.ty.storage_size_bytes()` est `Some`, et
  `storage_size_bytes` (dimension.rs:159-186) renvoie `None` pour
  `User/Array/Tuple/Vec/String/HeapOwned/…`. Le domaine « sizable » de sema
  (`{I8,Bool,I16,I32,F32,Char,I64,F64,Ptr}`) est **inclus** dans celui de
  `static_size_bytes` codegen → tout type que sema sait dimensionner (et donc
  router en Huge), codegen sait aussi le const-folder. Le fallback n'est donc
  **jamais** atteint avec `tier == Huge` à ce jour.

Conclusion : **pas reachable aujourd'hui (donc pas S1)**, mais l'invariant est
cross-crate, verbal, et non défendu mécaniquement. Le jour où `storage_size_bytes`
apprend la taille des structs (optimisation plausible : routage Huge des grands
`MyStruct[N]`), ou que `static_size_bytes` se restreint, le canal de corruption
se rouvre **sans alerte**.

**FIX :** défendre l'invariant au lieu de le commenter :
```rust
// fallback dynamique, après les branches const-fold :
debug_assert_eq!(tier, HugeChoice::Libc, "huge tier must be const-folded above");
if tier == HugeChoice::Huge {
    return Err(internal_err(msg::ARRAY_REPEAT_HUGE_TIER_NOT_FOLDABLE));
}
```
Un `internal_err` transforme une future corruption silencieuse en erreur bruyante.

---

### [S3-001] `array_init` : commentaire SAFETY inexact + invariant `N == elements.len()` non défendu
**Fichier :** `crates/axle_codegen/src/hir_codegen/aggregates/array/init.rs:33-44`.

L'alloca est typé `map(array_ty)` = `[N x T]` où `N` provient de la **taille
stampée** dans `array_ty` (`ArraySize::Static(N)`), l.19-22. La boucle GEP itère
sur `elements` (l.25). Le commentaire SAFETY l.33-35 affirme :
> « the alloca was typed `[elements.len() x T]` »

C'est **inexact** : l'alloca est dimensionné par le *type stampé*, pas par
`elements.len()`. La sûreté du `build_in_bounds_gep([0, i])` + `store` (l.36-44)
repose donc sur l'égalité `N == elements.len()`, que codegen **ne vérifie pas**.
Si jamais sema stampait un `Static(N)` avec `N < elements.len()` (régression de
lowering du littéral `[a,b,c]`), la GEP `[0, i]` pour `i ≥ N` produit un pointeur
hors-borne et le `store` écrit **au-delà de l'alloca → corruption de pile**, sans
diagnostic.

L'invariant tient très probablement (le type d'un littéral `[a,b,c]` est dérivé
du nombre d'éléments). **(à confirmer)** côté `axle_sema` lowering de `ArrayInit`.

**FIX :** corriger le commentaire (citer le vrai invariant : « sema garantit
`array_ty.static_size == elements.len()` ») et, par défense en profondeur,
asserter l'égalité avant la boucle :
`debug_assert_eq!(arr_ty.len() as usize, elements.len());`.

---

### [S3-002] `mod.rs` n'est pas un wiring pur (CONV-019) : 4 helpers de prod + 636 l. de tests fourre-tout
**Fichier :** `crates/axle_codegen/src/hir_codegen/aggregates/mod.rs` (754 l. au total).

CONV-019 : « un `mod.rs` déclare ses submodules et ré-exporte la surface
publique ; il ne porte pas de logique lourde ». Ici `mod.rs` porte :
- 4 helpers de production enum-boundary (`unwrap_enum_tag` l.42, `wrap_enum_tag`
  l.69, `is_user_enum` l.93, `coerce_enum_boundary` l.106) — ~75 lignes de
  logique réelle ;
- un module `#[cfg(test)]` de **636 lignes** (l.119-754) testant un fourre-tout :
  tuple, scoped_path, array_repeat (tous tiers), array_init, tuple_init. Ces
  tests devraient être colocalisés avec le module qu'ils couvrent (les tests
  enum vivent déjà dans `enum_ctor.rs`, par cohérence).

Ce n'est **pas** une violation CONV-017 (le code de prod ≈ 117 lignes, sous le
plafond), mais c'est l'inverse de ce que CONV-019 attend d'un `mod.rs`.

**FIX :** déplacer les 4 helpers enum-boundary dans `aggregates/enum_boundary.rs`
(ils sont la « décision needs-enum-normalisation? », surface ABI partagée), et
les tests dans des modules `#[cfg(test)]` colocalisés (`tuple.rs`, `array/init.rs`,
`array/repeat.rs`, `scoped_path.rs`) ou un `aggregates/tests.rs`. `mod.rs` redevient
du wiring + ré-exports.

---

### [S3-003] Trois tables de taille-octet primitive parallèles (drift surface)
**Fichiers :** `array/alloc.rs:376-404` `static_size_bytes`,
`array/fill.rs:129-161` `scalar_byte_size`,
`axle_hir/src/ty/dimension.rs:159-186` `storage_size_bytes` (sema).

Trois fonctions calculent « combien d'octets occupe un élément primitif » avec
des domaines qui **divergent déjà** (cf. S2-002 : pointeurs, `f16`, ints à
largeur non-standard). Elles doivent rester en lockstep — `storage_size_bytes`
(sema) pilote le routage Huge, `static_size_bytes` pilote le const-fold de la
taille d'alloc, `scalar_byte_size` pilote le const-fold du memset. Toute
divergence est soit une perte d'optimisation, soit (S2-002) un constexpr rejeté,
soit (S2-003, à terme) un mismatch de désallocateur.

**FIX :** unifier les deux helpers codegen en un seul (`static_size_bytes`, qui
est le sur-ensemble correct) et le ré-exporter pour `fill.rs`. Documenter que
son domaine doit rester ⊇ celui de `storage_size_bytes` côté sema (l'invariant
de S2-003), idéalement avec un test cross-crate.

---

### [S4-001] `try_stack_alloc_buffer` : paramètre `is_zero_fill` mort
**Fichier :** `array/alloc.rs:50-96`, l.91 `let _ = is_zero_fill;`
(« both branches collapse to the same memset call today »).

Le paramètre est calculé et threadé par le caller (`repeat.rs:53-57`) puis jeté.
Bruit de signature (CONV-015 : pas de bool positionnel sans usage). **FIX :**
supprimer le paramètre de la signature et de l'appelant.

### [S4-002] `alloc.rs` : `calloc_ty` reconstruit + noms d'attributs LLVM en littéraux
**Fichier :** `array/alloc.rs:127-146` et `:178,191`.
- `calloc_ty` (l.127-129) est construit inconditionnellement, alors que le bras
  `HugeChoice::Huge` (l.139-144) rebâtit un `fn_type(&[i64,i64], false)` identique
  et que le bras `Libc` réutilise `calloc_ty`. Factoriser le `fn_type` partagé.
- `Attribute::get_named_enum_kind_id("align")` (l.178) et
  `"dereferenceable_or_null"` (l.191) sont des littéraux inline. Borderline
  CONV-006 (noms passés à inkwell) — les promouvoir en `const` locaux clarifierait.

### [S4-003] Conversions inkwell `into_*` = panics latents (classe à surveiller)
**Fichiers :** `tuple.rs:44` `lower_expr(base)?.into_struct_value()`,
`array/repeat.rs:29` `lower_expr(count)?.into_int_value()`.

Ces conversions paniquent (assertion interne d'inkwell) si l'invariant de type
sema est violé. Ce ne sont pas des `.unwrap()` (donc invisibles à
`check_no_unwrap.sh`) mais la même classe de panic. Idiomatiques et garantis par
sema dans tout codegen — signalé pour information, pas une action requise ici.

---

## Doublons

| Doublon | Localisation | Recommandation |
|---|---|---|
| Construction du `variant_st` enum (map fields + `struct_type(..,false)`) | `enum_ctor.rs:93-98` ⟷ `match_enum.rs:71-72` | **S2-001** — helper unique `variant_payload_struct(..) -> StructType` |
| Tables de taille-octet primitive | `static_size_bytes` (alloc.rs) ⟷ `scalar_byte_size` (fill.rs) ⟷ `storage_size_bytes` (sema) | **S3-003 / S2-002** — fusionner les deux codegen, invariant ⊇ documenté |
| `fn_type(&[i64,i64], false)` calloc | `alloc.rs:127-129` ⟷ `alloc.rs:140-142` | **S4-002** — un seul `let` partagé |
| `malloc_tier` / `calloc_tier` | `repeat.rs:97-126` | Pas un doublon nuisible : deux mappings exhaustifs par-famille, garde la propriété « nouveau variant = erreur de compil ». **Conserver.** |
| Helper de fonction-tests `compile_repeat_ir` / `compile_repeat_ir_uninit` | `mod.rs:324-367` ⟷ `:431-475` | Quasi-identiques (le second ajoute `uninit_ok`). Fusionnables via un param. Mineur (tests). |

## Fichiers trop longs / découpage

Mesures réelles (lignes totales ; production = hors module `#[cfg(test)]`) :

| Fichier | Total | Prod ≈ | Verdict CONV-017 (≤450 prod) |
|---|---|---|---|
| `aggregates/mod.rs` | 754 | ~117 (l.1-118) | **OK** (tests l.119-754 exclus). Sujet réel = **CONV-019** (cf. S3-002). |
| `aggregates/enum_ctor.rs` | 403 | ~137 (l.1-138) | **OK** (tests l.139-403 exclus). |
| `array/alloc.rs` | 404 | 404 (pas de tests) | **OK** sous 450, mais dense — candidat à surveiller. |
| `array/fill.rs` | 297 | 297 | OK |
| `array/repeat.rs` | 126 | 126 | OK |
| `array/init.rs` | 50 | 50 | OK |
| `tuple.rs` | 49 | 49 | OK |
| `scoped_path.rs` | 43 | 43 | OK |
| `this_expr.rs` | 36 | 36 | OK |

**Correction de la prémisse du brief :** aucun de ces fichiers ne dépasse le
plafond CONV-017 de 450 lignes *de production*. Le « MUST split » de `mod.rs`
n'est pas justifié par la taille ; le découpage pertinent est organisationnel
(S3-002 : sortir les tests et les helpers enum-boundary). `alloc.rs` (404 l. tout
en prod, 4 entry points + 3 helpers + `static_size_bytes`) est le seul à
réellement frôler le plafond — si on lui ajoute un helper, le scinder
(`alloc/stack.rs`, `alloc/heap.rs`, `alloc/size.rs`) deviendra nécessaire.

## Centralisation/SSOT

- **Labels LLVM :** OK. Tous via `labels::LL_*` / `labels::ll_*`
  (`LL_ENUM_TAG`, `LL_ENUM_CTOR_ALLOCA`, `LL_ENUM_PAYLOAD_GEP`, `ll_tuple_field`,
  `ll_array_elem`, `LL_MALLOC_ARR`, `LL_ARR_FILL_*`, …). Aucun `format!` inline.
- **Symboles ABI :** OK. `axle_common::abi::symbol::{MALLOC, CALLOC, HUGE_ALLOC,
  HUGE_CALLOC}` (alloc.rs:143,145,244,264,340). Aucun littéral `"__axle_*"`.
- **Seuils :** OK. `STACK_ALLOC_BYTES_MAX` importé de `axle_common::limits`
  (alloc.rs:26,66), `HUGE_PAGE_MIN_BYTES` côté sema. Pas de copie locale.
- **Messages diagnostics :** OK. Tous via `error::msg::*`
  (`ARRAY_REPEAT_*`, `scoped_path_not_enum`, `enum_backing_not_int`, …).
- **À ajouter (cf. fixes) :** `msg::ARRAY_REPEAT_HUGE_TIER_NOT_FOLDABLE` (S2-003),
  et — borderline — promouvoir `"align"` / `"dereferenceable_or_null"` en consts
  (S4-002).

## Synthèse priorisée

1. **[S2-001]** Extraire un helper unique `variant_payload_struct` partagé par
   `enum_ctor` (write) et `match_enum` (read). Ferme le seul vrai canal de drift
   d'offset GEP enum — le plus impactant (corruption payload silencieuse si une
   des deux constructions diverge). Priorité haute.
2. **[S2-002]** Ajouter `PointerType => Some(8)` à `scalar_byte_size` (ou fusionner
   avec `static_size_bytes`). Évite un constexpr `mul` rejeté par LLVM 18 en
   bitcode pour `ptr[N](null)` / `string[N]` (à confirmer côté stdlib) et restaure
   `align 8` sur le memset.
3. **[S2-003]** Défendre l'invariant « fallback dynamique = libc-only » par un
   `internal_err`/`debug_assert` sur `tier == Libc`. Non reachable aujourd'hui
   (vérifié : domaine sema ⊆ domaine codegen), mais l'invariant est cross-crate et
   non mécanisé — un futur changement rouvre un mismatch munmap/libc::free.
4. **[S3-003]** Unifier les trois tables de taille primitive + documenter
   l'invariant d'inclusion sema⊆codegen (sous-tend 2 et 3).
5. **[S3-001]** Corriger le commentaire SAFETY de `array_init` et asserter
   `N == elements.len()`.
6. **[S3-002]** Rendre `mod.rs` conforme à CONV-019 (sortir helpers + tests).
7. **[S4-001..003]** Nettoyages : param `is_zero_fill` mort, `fn_type` calloc
   dupliqué, noms d'attributs en littéraux ; conversions `into_*` notées pour
   info.

**Verdict :** sous-arbre fonctionnellement correct, GEP/layout exacts, zéro panic
en prod. Aucun bloquant immédiat (0 S1 reachable), mais **3 invariants de
non-drift sont verbaux plutôt que mécaniques** — à matérialiser (helper partagé,
table unique, garde défensive) pour que la garantie « sema decides, codegen
transcribes » reste vraie après le prochain refactor.
