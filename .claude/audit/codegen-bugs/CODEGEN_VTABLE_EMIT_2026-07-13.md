# Codegen bugs — Émission vtable & dispatch de trait

**Date:** 2026-07-13

**Lens:** Chasse ciblée sur l'émission du dispatch virtuel de trait
(`HirCallTarget::TraitMethod`) : chargement du tag `__type_id`, ordre et
exhaustivité des slots, `switch` RTTI, slot de résultat, terminateurs des
blocs de cas / default, et poll d'exception post-appel. Distinct de
BUILTINS_RTTI (sprint-11, qui couvrait `x is T` / RTTI tag lu par
`expr::rtti`). Ici : le *site d'appel* trait, pas le test de type.

Scope lu :
- `crates/axle_codegen/src/hir_codegen/expr/trait_dispatch.rs` (intégral)
- `crates/axle_codegen/src/hir_codegen/expr/calls.rs` (routage)
- `crates/axle_codegen/src/hir_codegen/rtti_tag.rs` (propriétaire du slot)
- `crates/axle_codegen/src/hir_codegen/runtime/call_builder.rs`
  (`emit_panic_msg` — terminateur du default)

---

## Résumé

Le squelette CFG est **sain** : le `switch` a un `default_bb` qui abort
via `emit_panic_msg` (`call_builder.rs:196` émet bien `unreachable` comme
terminateur — pas d'UB `unreachable` nue), chaque bloc de cas se termine
par `br merge_bb`, le résultat non-Unit transite par un slot alloca
plutôt qu'un φ fragile, et le poll d'unwind est émis **une seule fois**
sur le chemin merge (`trait_dispatch.rs:142`). Le receveur est gardé
explicitement contre un non-pointeur (`:59-65`) au lieu de laisser
`into_pointer_value` paniquer — bonne hygiène.

Les trous sont **au bord** : (1) le tag `__type_id` est lu en **offset 0
codé en dur** (`:73-74`) au lieu de passer par `rtti_tag::tag_slot_ptr`,
le propriétaire unique de la position du slot → canal de drift silencieux
si la layout d'en-tête de classe change ; (2) un cas dont l'implémenteur
retourne `void` alors que `result_ty` est non-Unit **saute le store** et
le merge relit un slot **non initialisé** (undef) ; (3) une classe dont
la ligne de vtable est plus courte que `method_index` est **silencieusement
retirée** du `switch` et finit à l'abort au runtime. Aucun crash compilo,
mais deux drifts sema/codegen qui miscompilent en silence.

Comptage : **1 S2**, **3 S3**, **1 note SSOT**.

---

## Findings

### [S2-001] trait_dispatch.rs:72-76 — tag `__type_id` lu en offset 0 codé en dur, hors `rtti_tag` (drift de layout)
Le tag est chargé directement au début de l'objet :
```rust
let tag = expect_int(
    cg.ir().load(i32_ty, recv_ptr, labels::LL_TRAIT_TAG_LOAD)?,
    "trait dispatch receiver __type_id loads as an i32",
)?;
```
`rtti_tag.rs:23` se déclare pourtant **« single owner of where the slot
lives »** ; toute lecture du tag (`is` check, dispatch) est censée passer
par `tag_slot_ptr` (`rtti_tag.rs:86`), qui matérialise l'offset via
`tag_slot_index`. Ici le dispatch **court-circuite** ce propriétaire et
ré-encode l'hypothèse « tag @ offset 0 ». C'est correct *aujourd'hui*
(l'E0609 exclut les classes throwable, donc tout implémenteur est une
classe normale dont le tag est en tête, `class_has_rtti_header == true`),
mais c'est un fait dérivé en codegen (esprit CONV-001/SSOT) : le jour où
`CLASS_HEADER_SLOTS` passe à 2, ou qu'un en-tête (refcount, GC, moniteur)
est préfixé à une classe partagée implémentant un trait,
`tag_slot_ptr` sera mis à jour mais **ce `load` restera à 0** → il lit le
mauvais mot i32, le `switch` ne matche aucun cas → abort runtime (au
mieux) ou dispatch vers le mauvais corps (au pire, miscompile).

**Pourquoi S2 :** divergence sema/codegen sur la layout d'objet, sans
diagnostic — exactement la classe de drift la plus coûteuse.

**Correction :** router par le propriétaire —
`let tag_ptr = cg.tag_slot_ptr(st, recv_ptr, class_ty)?` puis load — de
sorte qu'un changement de placement du slot se propage mécaniquement.
Le receveur trait est polymorphe (classe concrète inconnue au site) ; si
`tag_slot_ptr` a besoin d'un `TypeId` concret, exposer un
`rtti_tag::polymorphic_tag_ptr(recv_ptr)` qui centralise la constante
offset-0 en un seul point, plutôt que de la dupliquer ici. **(à confirmer)**
qu'aucune classe partagée/refcountée ne peut aujourd'hui implémenter un
trait (si oui, le bug est déjà live, pas latent).

---

### [S3-001] trait_dispatch.rs:88-121 — slot de résultat non initialisé si un cas retourne `void` sous un `result_ty` non-Unit
Le slot n'est alloué que pour un résultat non-Unit (`:89-92`), et chaque
cas ne l'écrit que si l'appel produit une valeur :
```rust
if let (Some(slot), Some(v)) = (slot, llvm_helpers::call_site_basic(site)) {
    cg.ir().store(slot, v)?;
}
```
Si `result_ty` est non-Unit (slot = `Some`) mais qu'un implémenteur donné
lower vers une fonction LLVM **void** (`call_site_basic` = `None`), le
store est **silencieusement sauté** ; le merge relit alors
`typed_load(result_llvm, slot, …)` (`:145`) d'un `build_entry_alloca`
**jamais zéro-initialisé** → valeur **undef** propagée à l'appelant.
Contraste : `calls.rs:185` (`lower_llvm_call`) traite exactement ce cas
comme un bug sema et **échoue fort** (`callee_void_but_non_unit`). Le
chemin trait avale l'incohérence.

**Pourquoi S3 (et pas S2) :** la conformance de trait rend le cas
improbable (les signatures des implémenteurs doivent matcher le contrat),
donc c'est un garde-fou anti-drift manquant plutôt qu'un bug live — mais
s'il survient, c'est un undef silencieux, pas un abort.

**Correction :** dans la boucle des cas, si `slot.is_some()` et
`call_site_basic(site).is_none()`, propager
`Err(internal_err(msg::callee_void_but_non_unit(result_ty)))` comme le
fait `lower_llvm_call`.

---

### [S3-002] trait_dispatch.rs:154-167 — un implémenteur à vtable trop courte est retiré du `switch` en silence
`implementor_rows` construit les lignes par `filter_map` :
```rust
.filter_map(|((_, class), fids)| fids.get(method_index as usize).map(|f| (*class, *f)))
```
Si une classe implémente le trait mais que son vecteur `fids` est plus
court que `method_index` (vtable partielle — drift entre l'analyse
`trait_vtables` et le type-checker), la classe est **droppée
silencieusement** de `rows`. Elle disparaît du `switch` : au runtime, un
objet de cette classe frappe le `default_bb` et **abort** via
`TRAIT_DISPATCH_NO_MATCH_PANIC` — alors que la vraie cause est une vtable
incomplète, pas un tag hors-domaine. Le message d'abort ment sur l'origine.

**Correction :** distinguer « classe absente de la table » (légitime, pas
implémenteur) de « classe présente mais slot `method_index` manquant »
(drift). Le second doit remonter un `internal_err` à la compilation, pas
se transformer en abort runtime trompeur. Au minimum : après le
`filter`, si une classe présente pour `trait_id` n'a pas de slot
`method_index`, `Err(internal_err(...))`.

---

### [S3-003] trait_dispatch.rs:73-74 — load du tag sur un receveur potentiellement null → segfault du binaire
`cg.ir().load(i32_ty, recv_ptr, …)` déréférence `recv_ptr` sans garde de
nullité. Le garde `:59-65` ne vérifie que la **catégorie** (pointeur vs
autre), pas la non-nullité. Un objet trait-typé null (issu d'un champ
`Nullable`, d'un retour non initialisé, d'un cast) ferait **segfault** le
binaire généré au chargement du tag.

**Pourquoi S3 :** dépend de la garantie sema « un receveur de trait est
non-null ». Le commentaire du module l'assume mais ne la cite pas.
**(à confirmer)** que sema interdit un receveur trait `Nullable`/null (via
typage ou E0xxx) avant ce point ; sinon promouvoir en S1 (segfault du
binaire produit).

---

## Note SSOT

### N-1 — la connaissance « tag @ offset 0 » vit à deux endroits
Après correction de S2-001, il ne doit rester **qu'un** point qui encode
l'offset du `__type_id` : `rtti_tag::tag_slot_index`. Aujourd'hui la
constante 0 est ré-écrite implicitement dans `trait_dispatch::lower`
(`recv_ptr` chargé tel quel). C'est le même anti-pattern que les seuils
dupliqués de CONV-007, appliqué à une constante de layout mémoire.

---

## Synthèse priorisée

| # | Sév | Lieu | Problème | Fix (résumé) |
|---|-----|------|----------|--------------|
| S2-001 | 🟠 S2 | trait_dispatch.rs:73 | tag lu offset 0 codé en dur, hors `rtti_tag` (SSOT) | router par `tag_slot_ptr` / helper polymorphe centralisé |
| S3-001 | 🟡 S3 | trait_dispatch.rs:119 | cas `void` sous result non-Unit → slot undef relu au merge | `internal_err(callee_void_but_non_unit)` comme `lower_llvm_call` |
| S3-002 | 🟡 S3 | trait_dispatch.rs:164 | vtable trop courte → implémenteur droppé → abort trompeur | distinguer absence vs slot manquant, `internal_err` sur drift |
| S3-003 | 🟡 S3 | trait_dispatch.rs:73 | load tag sur receveur potentiellement null → segfault | confirmer garantie non-null sema, sinon garder ; sinon S1 |
| N-1 | note | trait_dispatch / rtti_tag | offset-0 dupliqué | un seul propriétaire de l'offset du slot |

**Verdict de la passe :** le CFG (switch/default/merge/terminateurs) et le
poll d'exception sont **corrects** ; les deux vrais risques sont des
**drifts sema/codegen** (S2-001 offset de tag dupliqué, S3-002 vtable
partielle) qui miscompilent ou abort en silence plutôt que de casser à la
compilation. À trancher côté sema : (a) une classe partagée/refcountée
peut-elle implémenter un trait (sinon S2-001 devient live), (b) le
receveur trait est-il prouvé non-null (sinon S3-003 → S1).
