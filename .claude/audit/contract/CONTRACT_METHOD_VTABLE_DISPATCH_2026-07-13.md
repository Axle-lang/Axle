# Contrat sema↔codegen — Dispatch dynamique (méthode virtuelle / trait)

**Date:** 2026-07-13
**Lens:** CONTRAT du dispatch dynamique. Où sema résout un appel virtuel
(`HirCallTarget::TraitMethod`) et **stampe la cible d'appel** (la ligne de
la table `trait_dispatch_rows[(trait, class)][method_index]`), et comment codegen
émet le dispatch. La question centrale : Axle a-t-il une **vtable en
mémoire** (pointeur de vtable dans le header + GEP + call indirect) ou un
**switch RTTI** sur `__type_id` ? Complétude (toute méthode virtuelle a-t-elle
un slot ? tout implémenteur atteignable a-t-il une ligne ?) et drift
(codegen recalcule-t-il l'index de slot — CONV-001 ?). Audit lecture seule.

---

## Résumé

Fait structurant, à graver pour lever toute ambiguïté du mot « vtable » :
**il n'existe aucune vtable en mémoire, aucun pointeur de vtable dans le
header objet, aucun fat pointer, aucun call indirect.** Le dispatch de
trait est un **switch RTTI déroulé au codegen** : on charge le `__type_id`
(i32) du receveur et on `switch` sur son tag vers le `FunctionId` concret de
chaque classe implémentatrice. Ce tag n'est plus `TypeId.0` mais
`rtti::tag_for_name` du nom qualifié de la classe (`rtti_tag.rs`) — un objet
peut être construit par une compilation et dispatché par une autre. `trait_dispatch.rs:8-9` l'écrit
noir sur blanc (« plain object pointer, no fat pointer, zero ABI change »),
et `trait_dispatch_rows.rs:4-12` (« Axle has no fat pointers … selects the
concrete body at codegen via the receiver's runtime `__type_id` »). La
« table » `program.trait_dispatch_rows` est une **structure compile-time**
(`HashMap<(TypeId,TypeId), Vec<FunctionId>>`, `program/mod.rs:235`) résolue
en switch, pas une vtable runtime.

Sur les trois axes du contrat, le résultat est **sain** :

1. **CONV-001 respecté** — codegen lit `trait_dispatch_rows[(trait,class)]` et
   indexe la ligne par `method_index` (`trait_dispatch.rs:164`,
   `fids.get(method_index as usize)`) ; aucun recalcul de position de slot.
2. **Complétude côté sema** — `build_row` ne publie une ligne que si elle
   est *complète* (`row.len() == methods.len()`, `trait_dispatch_rows.rs:74`) ;
   chaque sous-classe qui hérite d'une implémentation obtient sa **propre**
   ligne (test `test_trait_dispatch_rows_inherited_impl_populates_subclass`,
   `trait_dispatch_rows.rs:154-181`), et un slot défaulté omis est comblé par le
   corps grafté (`trait_dispatch_rows.rs:188-216`).
3. **Sûreté du bras default** — le `switch` codegen route un tag inconnu
   vers un abort propre via `axle_panic_msg` (`trait_dispatch.rs:131-136`),
   jamais un `unreachable` LLVM (UB). Table vide → `internal_err`
   (`trait_dispatch.rs:44-50`).

Aucun **S1/S2 actif**. Les findings sont : un **canal de drift ABI** porté
par le contrat « tag à offset 0 » qui repose entièrement sur le gate E0609
(S3) ; un `method_index: u32` **nu** non-newtype (S3, CONV-016) ; un coût
de dispatch **O(implémenteurs) par site** (S4 perf) ; et un `filter_map`
qui *silencieusement* écarte une ligne trop courte au lieu de la signaler
(S4, latent — non atteignable aujourd'hui vu la garantie sema).

---

## Matrice de couverture

| Étage | Fait | Site | État |
|---|---|---|---|
| Sema — résolution slot | receveur peel → `Trait` ⇒ `trait_method_call` | `hir_builder/expr/dispatch/calls/method.rs:145-162` puis `.../trait_dispatch.rs:33-90` | ✅ testé avant le chemin classe (`method.rs:141-144`) |
| Sema — index | `methods.iter().position(name)` dans la clôture `extends` | `.../calls/trait_dispatch.rs:102-125` (BFS visited-set) | ✅ index = position dans `HirTypeDef::Trait.methods` |
| HIR — cible | `TraitMethod { trait_id: TypeId, method_index: u32 }` | `axle_hir/src/expr/call_target.rs:36` | ⚠️ `method_index` nu (F2) |
| Sema — table | `trait_dispatch_rows[(iface, class)] = Vec<FunctionId>` en ordre de contrat | `hir_analyses/trait_dispatch_rows.rs:36-70` ; clé via `implemented_trait_closure` (`:63`) | ✅ dérivation **pure** : `build_table` (`:53-70`) rend une table neuve que `run` affecte en bloc (`:37`) — plus fort qu'un `clear()`, et cela permet à `may_throw` de l'appeler sans réordonner le schedule (`:40-52`) |
| Sema — ordonnancement | `analysis!("trait_dispatch_rows", …)` ; invariant asserté | `hir_analyses/schedule.rs:446-448`, ordre épinglé `:687` ; `program/invariants.rs:132-133` | ✅ |
| Codegen — chargement tag | `load i32` @ offset 0, **sans GEP** | `expr/trait_dispatch.rs:72-76` | ⚠️ dépend de E0609 (F1) |
| Codegen — dispatch | `switch(tag, default, cases)` ; 1 case/classe | `expr/trait_dispatch.rs:95-123` | ✅ ordre trié (`:166`) déterministe |
| Codegen — lecture table | `fids.get(method_index)` (CONV-001) | `read/class.rs:317-331` (le `.get` à `:327`), appelé `expr/trait_dispatch.rs:45` | ✅ pas de recalcul |
| Codegen — default | `emit_panic_msg` (pas `unreachable`) | `expr/trait_dispatch.rs:134-139` | ✅ anti-UB |
| Codegen — poll unwind | `emit_post_call_unwind_check` sur merge, **gaté** sur `any_case_throws` | `expr/trait_dispatch.rs:151-153`, motif `:142-150` | ✅ les callees atteignables sont exactement `rows`, chacun interrogé via le même stamp `may_throw` que la voie d'appel direct |

---

## Findings

> **Revérifié le 14 septembre 2026.** F1 se réduit à sa moitié structurelle :
> le load nu à l'offset 0 au site de dispatch a disparu — `trait_dispatch.rs`
> passe par `cg.header_tag_ptr`, et `rtti_tag.rs` énonce le couplage
> offset-0 ↔ E0609 une fois, ce que la fiche demandait. Ce qui survit est que
> `header_tag_ptr` reste un `Addr::assume` : un affaiblissement d'E0609
> miscompile toujours.


### [S3] F1 — Le contrat « tag à offset 0, load nu » repose entièrement sur E0609

**Problème.** `trait_dispatch.rs:72-76` charge le `__type_id` par un
`load i32` **directement** sur le pointeur receveur, **sans passer par
`tag_slot_ptr`** (le propriétaire unique de l'offset du tag,
`rtti_tag.rs:86-95`). C'est correct *seulement* parce que tout implémenteur
de trait est une classe « header » dont le tag est le mot de tête à
l'index 0 — garanti par le gate sema E0609 (`trait_conformance` interdit
qu'une classe *throwable*, dont le tag est *trailing*, implémente un trait
— `rtti_tag.rs:12-17`, `trait_dispatch.rs:67-71`).

**Pourquoi.** Le RTTI `is` (`expr/rtti.rs:89-102`) fait, lui, l'inverse
prudent : il route un receveur typé-classe par `tag_pointer` →
`tag_slot_ptr` (qui gère le tag *trailing* d'une throwable) et ne lit à
offset 0 que le receveur *trait*. La dispatch de trait, elle, prend le
raccourci offset-0 pour **tous** les receveurs. Si E0609 était levé ou
affaibli (p. ex. autoriser une exception à implémenter un trait pour du
pattern-matching), ou si le layout du header changeait, le load nu lirait
le champ `message` (offset 0 d'une throwable) au lieu du tag → **mauvaise
sélection de corps, miscompile silencieux**. Le contrat est donc porté par
un gate distant, non par une assertion locale.

**Correction.** Documenter explicitement la dépendance offset-0 ↔ E0609
comme invariant de couplage (déjà en commentaire `trait_dispatch.rs:67-71`,
mais pas tracé côté E0609). Alternative défensive : router aussi la
dispatch de trait par `tag_slot_ptr` quand le receveur est typé-classe
(coût nul, aligne les deux lecteurs de tag sur le même propriétaire
d'offset). À arbiter par @architect (le raccourci est un choix ABI).

**Réf.** `crates/axle_codegen/src/hir_codegen/expr/trait_dispatch.rs:67-76` ;
`crates/axle_codegen/src/hir_codegen/rtti_tag.rs:12-17,86-95` ;
`crates/axle_codegen/src/hir_codegen/expr/rtti.rs:89-102`.

### [S3] F2 — `method_index: u32` nu (pas de newtype) sur la cible virtuelle

**Problème.** `HirCallTarget::TraitMethod { trait_id: TypeId, method_index:
u32 }` (`call_target.rs:36`) porte l'index de slot en `u32` brut. À
contraster avec le variant sœur `Method { class, method: MethodId }`
(`call_target.rs:27`) qui, lui, utilise le newtype `MethodId`. Aucun
newtype `MethodIndex`/`SlotIndex` n'existe dans `axle_hir/`.

**Pourquoi.** CONV-016 exige un newtype pour tout identifiant afin d'éviter
l'inversion silencieuse. Ici le risque est atténué (l'index est borné à la
lecture par `fids.get(...)` → `None`), mais un `method_index` mal calculé
ne casse pas la compilation Rust : il produit une ligne absente ou un
mauvais `FunctionId`. La cible d'appel virtuelle — la donnée la plus
critique du dispatch — n'a pas la protection de type que sema applique
ailleurs.

**Correction.** Introduire `MethodIndex(u32)` (ou réutiliser un slot-newtype)
sur `TraitMethod`, et indexer `HirTypeDef::Trait.methods` /
`trait_dispatch_rows` rows via ce type. Coût faible, aligne CONV-016.

**Réf.** `crates/axle_hir/src/expr/call_target.rs:27,36`.

### [S4] F3 — Dispatch O(implémenteurs) déroulé par site d'appel

**Problème.** Chaque site de trait-call émet un `switch` à *une branche par
classe implémentatrice* (`trait_dispatch.rs:95-113`), avec un bloc, un
`resolve_function` et un `call` par implémenteur (`:115-123`). Il n'y a pas
de dispatch O(1) (pas de saut indirect via un pointeur). Pour un trait à N
implémenteurs appelé sur M sites, le code émet ~N·M blocs.

**Pourquoi.** LLVM replie le switch en table de saut sous `-O1+`, donc le
coût runtime est acceptable ; le coût est surtout en **taille d'IR / temps
de compilation** et en scalabilité (un trait « populaire » gonfle chaque
site). C'est le trade-off explicite du choix « pas de fat pointer »
(`trait_dispatch_rows.rs:4-12`). À documenter comme propriété connue, pas comme
bug.

**Correction.** Aucune action requise (design assumé). Si la scalabilité
devient un sujet, la piste est une vraie vtable en mémoire (pointeur dans
le header) — décision d'archi, hors périmètre audit.

**Réf.** `crates/axle_codegen/src/hir_codegen/expr/trait_dispatch.rs:95-123`.

### [S4] F4 — `implementor_rows` écarte silencieusement une ligne trop courte

**Problème.** `read::class::trait_dispatch_rows` (`read/class.rs:317-331`) collecte via
`filter_map(|((_, class), fids)| fids.get(method_index).map(|f| (class, f)))`
(`trait_dispatch.rs:159-165`). Si une ligne `(trait, class)` existait mais
était *plus courte* que `method_index`, cette classe serait **écartée
silencieusement** du switch : une instance de cette classe atterrirait sur
`default_bb` → abort runtime, au lieu d'une erreur de compilation typée.

**Pourquoi.** Aujourd'hui **non atteignable** : `build_row` ne publie qu'une
ligne complète (`row.len() == methods.len()`, `trait_dispatch_rows.rs:97`), donc
toute ligne présente couvre tout `method_index` valide. Le `filter_map` est
donc une double-défense muette. Mais si la garantie de complétude de
`build_row` régressait, le drift se manifesterait en abort runtime, pas en
diagnostic — le pire endroit pour l'attraper.

**Correction.** Transformer le miss en `internal_err` typé plutôt qu'un
skip muet : distinguer « classe n'implémente pas ce trait » (absente, OK)
de « ligne présente mais trop courte » (drift à signaler). Latent, priorité
basse.

**Réf.** `crates/axle_codegen/src/hir_codegen/expr/trait_dispatch.rs:159-165` ;
`crates/2-sema/axle_sema/src/hir_analyses/trait_dispatch_rows.rs:76-98` ;
`crates/3-codegen/axle_codegen/src/hir_codegen/read/class.rs:322-328`.

---

## Canaux de drift

| # | Fait stampé par sema | Lu par codegen | Risque si divergence | Garde-fou |
|---|---|---|---|---|
| D1 | `trait_dispatch_rows[(iface,class)][method_index]` (ordre de contrat, `trait_dispatch_rows.rs:76-98`) | `fids.get(method_index)` sans recalcul (`read/class.rs:327`) | mauvais `FunctionId` appelé | ordre partagé `HirTypeDef::Trait.methods` ; test `test_trait_dispatch_rows_in_contract_order` (`trait_dispatch_rows.rs:155`) ✅ |
| D2 | `__type_id` i32 @ offset 0 pour classe non-throwable (E0609 garantit l'implémenteur = header class) | load nu offset 0 (`trait_dispatch.rs:72-76`) | tag décalé (header exception) → mauvais corps | E0609 (`trait_conformance`) — **distant**, pas d'assertion locale (F1) |
| D3 | clôture des implémenteurs = `implemented_trait_closure(class)` incluant super-traits (`trait_dispatch_rows.rs:63`) | `filter(tid == trait_id)` sur la clé (`read/class.rs:326`) | sous-classe/super-trait sans ligne → default→abort | ligne par sous-classe testée (`trait_dispatch_rows.rs:179`) ; complétude `row.len()==methods.len()` (`:97`) ✅ |
| D4 | complétude de ligne (`build_row`, `:97`) | `filter_map` skip muet si courte (`read/class.rs:327`) | classe écartée → abort runtime au lieu d'erreur | garantie sema complète ⇒ non atteignable (F4) ; slot défaulté comblé, testé `trait_dispatch_rows.rs:213` |

Le canal le plus chaud est **D2** : c'est le seul où un drift (ici, une
évolution du gate E0609 ou du layout header) produirait un miscompile sans
qu'aucune exhaustivité Rust ni assertion locale ne l'attrape.

---

## Synthèse priorisée

| Prio | ID | Sév. | Sujet | Action |
|---|---|---|---|---|
| 1 | F1 / D2 | S3 | Load nu offset-0 couplé à E0609 sans assertion locale | Documenter le couplage côté E0609 ; envisager de router la dispatch trait par `tag_slot_ptr` |
| 2 | F2 | S3 | `method_index: u32` nu vs `MethodId` newtype ailleurs | Introduire `MethodIndex(u32)` (CONV-016) |
| 3 | F4 | S4 | `filter_map` écarte muettement une ligne courte | `internal_err` typé au lieu d'un skip |
| 4 | F3 | S4 | Dispatch O(implémenteurs) déroulé par site | Aucune (design assumé « no fat pointer ») |

**Points sains à ne pas régresser :** aucune vtable en mémoire — dispatch =
switch RTTI ; codegen lit `trait_dispatch_rows` sans recalculer l'index
(CONV-001) ; lignes complètes garanties par sema, sous-classes et defaults
grafté couverts ; bras default = abort propre (pas `unreachable`) ; ordre de
switch trié et déterministe (build reproductible).

**Verdict : APPROVED** (contrat solide ; 2×S3, 2×S4, tous latents ou de
documentation — le canal D2 mérite une assertion locale ou une note de
couplage E0609).
