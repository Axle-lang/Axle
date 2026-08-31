# Codegen bugs — Émission vtable & dispatch de trait

**Date:** 2026-07-13

**Lens:** Chasse ciblée sur l'émission du dispatch virtuel de trait
(`HirCallTarget::TraitMethod`) : chargement du tag `__type_id`, ordre et
exhaustivité des slots, `switch` RTTI, slot de résultat, terminateurs des
blocs de cas / default, et poll d'exception post-appel. Distinct de
BUILTINS_RTTI (sprint-11, qui couvrait `x is T` / RTTI tag lu par
`expr::rtti`). Ici : le *site d'appel* trait, pas le test de type.

Scope lu :
- `crates/3-codegen/axle_codegen/src/hir_codegen/expr/trait_dispatch.rs` (intégral)
- `crates/3-codegen/axle_codegen/src/hir_codegen/expr/calls.rs` (routage)
- `crates/3-codegen/axle_codegen/src/hir_codegen/read/class.rs` (`trait_dispatch_rows`)
- `crates/3-codegen/axle_codegen/src/hir_codegen/rtti_tag.rs` (propriétaire du slot)
- `crates/3-codegen/axle_codegen/src/hir_codegen/runtime/call_builder.rs`
  (`emit_panic_msg` — terminateur du default)

---

## Résumé

Le squelette CFG est **sain** : le `switch` a un `default_bb` qui abort
via `emit_panic_msg` (`call_builder.rs:208-222`, `unreachable` posé à
`:220` — pas d'UB `unreachable` nue), chaque bloc de cas se termine
par `br merge_bb`, le résultat non-Unit transite par un slot alloca
plutôt qu'un φ fragile, et le poll d'unwind est émis **une seule fois**
sur le chemin merge, et seulement si un cas peut throw
(`trait_dispatch.rs:151-153`). Le receveur est gardé
explicitement contre un non-pointeur (`:60-66`) au lieu de laisser
`into_pointer_value` paniquer — bonne hygiène.

Les trous sont **au bord**, sauf un qui est au centre : (0) le `load` du
tag (`:73-77`) ne garde pas la nullité du receveur, et sema laisse passer
un receveur trait `T | null` non narrowé, si bien que le binaire produit
**segfaute** ; (1) le tag `__type_id` est lu en **offset 0
codé en dur** (`:73-77`) au lieu de passer par `rtti_tag::tag_slot_ptr`,
le propriétaire unique de la position du slot → canal de drift silencieux
si la layout d'en-tête de classe change ; (2) un cas dont l'implémenteur
retourne `void` alors que `result_ty` est non-Unit **saute le store** et
le merge relit un slot **non initialisé** (undef) ; (3) une classe dont
la ligne de vtable est plus courte que `method_index` est **silencieusement
retirée** du `switch` et finit à l'abort au runtime.

Comptage : **1 S1**, **1 S2**, **2 S3**, **1 note SSOT**.

---

## Findings

### [S2-001] trait_dispatch.rs:73-77 — tag `__type_id` lu en offset 0 codé en dur, hors `rtti_tag` (drift de layout)
Le tag est chargé directement au début de l'objet :
```rust
let tag = expect_int(
    cg.ir().load(i32_ty, recv_ptr, labels::LL_TRAIT_TAG_LOAD)?,
    "trait dispatch receiver __type_id loads as an i32",
)?;
```
`rtti_tag.rs:25-29` se déclare pourtant **« single owner of where the slot
lives »** ; toute lecture du tag (`is` check, dispatch) est censée passer
par `tag_slot_ptr` (`rtti_tag.rs:120`), qui matérialise l'offset via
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
offset-0 en un seul point, plutôt que de la dupliquer ici. Le fait tient
aujourd'hui par deux passes en amont : `hir_analyses::rtti_layout`
(`crates/2-sema/axle_sema/src/hir_analyses/rtti_layout.rs:112-131`) conserve
l'en-tête de tête pour toute classe qui implémente un trait ou figure dans
`trait_dispatch_rows` / `trait_impl_closure`, et E0609 écarte la famille
throwable (tag en queue). Le risque est donc la duplication de la
constante, pas un décalage courant.

---

### [S3-001] trait_dispatch.rs:90-124 — slot de résultat non initialisé si un cas retourne `void` sous un `result_ty` non-Unit
Le slot n'est alloué que pour un résultat non-Unit (`:90-93`), et chaque
cas ne l'écrit que si l'appel produit une valeur :
```rust
if let (Some(slot), Some(v)) = (slot, llvm_helpers::call_site_basic(site)) {
    cg.ir().store(slot, v)?;
}
```
Si `result_ty` est non-Unit (slot = `Some`) mais qu'un implémenteur donné
lower vers une fonction LLVM **void** (`call_site_basic` = `None`), le
store est **silencieusement sauté** ; le merge relit alors
`typed_load(result_llvm, slot, …)` (`:157`) d'un `build_entry_alloca`
**jamais zéro-initialisé** → valeur **undef** propagée à l'appelant.
Contraste : `calls.rs:152` et `calls.rs:203` traitent exactement ce cas
comme un bug sema et **échouent fort** (`callee_void_but_non_unit`). Le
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

### [S3-002] read/class.rs:317-331 — un implémenteur à vtable trop courte est retiré du `switch` en silence
`read::class::trait_dispatch_rows` construit les lignes par `filter_map`
(`:327`), et `trait_dispatch::lower` les consomme telles quelles (`:45`) :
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

### [S1-001] trait_dispatch.rs:73-77 — load du tag sur un receveur `T | null` non narrowé → segfault du binaire produit
`cg.ir().load(i32_ty, recv_ptr, …)` déréférence `recv_ptr` sans garde de
nullité. Le garde `:60-66` ne vérifie que la **catégorie** (pointeur vs
autre), pas la non-nullité. Et la garantie sema que le module assume
n'existe pas sur le chemin trait : un receveur typé `Reader | null` est
accepté sans narrowing, là où le même appel sur une classe concrète
`Mem | null` est refusé par E0001 (« Argument type mismatch: expected
Mem*, found Mem*? »). Le contrôle de nullabilité de l'argument receveur
n'atteint pas `HirCallTarget::TraitMethod`.

L'IR produit est le diagnostic : sur

```axle
trait Reader { fn read(self) : i32; }
class Mem : Reader { … }
fn pick(b : bool) : Reader | null { … return null; }
fn main() : i32 {
    let r : Reader | null = pick(false);
    return r.read();
}
```

le compilateur accepte, et `main` commence par

```llvm
%trait.tag = load i32, ptr null, align 4
```

— le binaire segfaute. Le même programme avec `if (r != null) { return
r.read(); }` compile et s'exécute correctement, donc c'est bien le
contrôle de nullabilité qui manque, pas le narrowing.

**Pourquoi S1 :** segfault du binaire produit sur un programme que le
compilateur accepte sans un seul diagnostic.

**Correction :** côté sema — faire passer le receveur d'un
`HirCallTarget::TraitMethod` par le même contrôle de nullabilité que
l'argument d'un appel ordinaire, et sceller par un `compile_fail`
(`tests/samples/compile_fail/oop/trait_nullable_receiver.axle`, aucun
sample ne couvre ce cas). Côté codegen — le `load` du tag reste le point
où l'hypothèse « receveur non-null » est consommée ; le module doit citer
la garantie qui la porte, pas l'assumer.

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
| S1-001 | 🔴 S1 | trait_dispatch.rs:73-77 | receveur trait `T \| null` non narrowé accepté par sema → `load i32, ptr null` → segfault | contrôle de nullabilité du receveur `TraitMethod` en sema + `compile_fail` |
| S2-001 | 🟠 S2 | trait_dispatch.rs:73 | tag lu offset 0 codé en dur, hors `rtti_tag` (SSOT) | router par `tag_slot_ptr` / helper polymorphe centralisé |
| S3-001 | 🟡 S3 | trait_dispatch.rs:122 | cas `void` sous result non-Unit → slot undef relu au merge | `internal_err(callee_void_but_non_unit)` comme `calls.rs` |
| S3-002 | 🟡 S3 | read/class.rs:327 | vtable trop courte → implémenteur droppé → abort trompeur | distinguer absence vs slot manquant, `internal_err` sur drift |
| N-1 | note | trait_dispatch / rtti_tag | offset-0 dupliqué | un seul propriétaire de l'offset du slot |

**Verdict de la passe : REJECTED (un bloquant).** Le CFG
(switch/default/merge/terminateurs) et le poll d'exception sont
**corrects**, mais **S1-001** est un segfault reproductible sur un
programme que le compilateur accepte sans diagnostic : le contrôle de
nullabilité de l'argument receveur n'atteint pas la cible
`TraitMethod`. Derrière, deux **drifts sema/codegen** (S2-001 offset de
tag dupliqué, S3-002 vtable partielle) qui miscompilent ou abort en
silence plutôt que de casser à la compilation.
