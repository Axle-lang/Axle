# Bugs — Conformance de trait / interface polymorphe (sema)

**Date:** 2026-07-13
**Lens:** Sweep sur la conformance de trait et le dispatch `impl Self` /
interface polymorphe (`hir_builder/type_def/trait_def.rs`,
`stdlib_class/register_methods.rs`, `stdlib_class/generic_template.rs`,
`expr/dispatch/calls/trait_fallback.rs`, `hir_passes/prim_bound_dispatch.rs`).
Focale : divergence entre **satisfaction d'un bound** (conformance) et
**disponibilité d'un corps dispatchable** ; un primitif qui « conforme »
mais n'a pas de méthode → dispatch RTTI sur une valeur sans header
`__type_id` = lecture mémoire hors-header (miscompile/segfault).

Périmètre lu : les 5 fichiers ci-dessus + `preregister_ids.rs` (réservation
de slots). Aucune modification de code. Citations `fichier:ligne` sur
`sortSimd`. **(à confirmer)** = non tranchable sans exécuter le pipeline.

---

## Résumé

`lower_impl_self_bodies` (trait_def.rs:156-212) est **restreint aux traits
mono-méthode** (`decl.methods.len() != 1 → return`). Mais la satisfaction de
bound (`ctx.trait_impl_self`, alimentée par `resolve_impl_self_types`
inconditionnellement) ne l'est pas. Résultat : un primitif peut satisfaire
le bound d'un trait **multi-méthode** via `impl Self`, sans qu'aucun corps
dispatchable n'existe. `prim_bound_dispatch::Retargeter` ne peut alors pas
retargeter le `HirCallTarget::TraitMethod`, et le laisse tel quel — un
dispatch RTTI sur un primitif sans header. C'est la trouvaille F1.

Positif : `register_methods` **ne** compacte **pas** silencieusement les
`MethodId` (contraste avec le bug B1 sprint-11) — ses deux chemins de skip
(`stdlib_method_missing_metadata`, `stdlib_metadata_id_drift`) poussent tous
deux un diagnostic. La réservation de slots `impl_self_fn(name, idx)` est
alignée par **clé nom+idx** entre pass 1 et pass 3, pas par compteur compacté.

---

## Findings

### F1 — [S2] Primitif conformant à un trait multi-méthode via `impl Self` : `TraitMethod` non retargeté → RTTI sans header

`crates/axle_sema/src/hir_passes/prim_bound_dispatch.rs:60-74`
+ `crates/axle_sema/src/hir_builder/type_def/trait_def.rs:161-163`

```rust
// prim_bound_dispatch.rs
if let Some(recv_ty) = call.args.first().map(|a| a.ty.clone()) {
    if let Some(fid) = impl_self_fn_for(self.methods, trait_id, &recv_ty) {
        call.target = HirCallTarget::Function(fid);
    }
    // ← si None : la cible reste HirCallTarget::TraitMethod
}
```

**Problème** : `impl_self_methods` (le slice `self.methods`) n'est peuplé
que pour les traits **mono-méthode** (trait_def.rs:161 `if decl.methods.len()
!= 1 { return; }`). Pour un trait multi-méthode dont un primitif satisfait
le bound via `impl Self <prim> -> …`, `impl_self_fn_for` (trait_fallback.rs:32)
rend `None` → le `TraitMethod` n'est pas retargeté → il atteint codegen sur
un receiver primitif. La doc de `impl_self_fn_for` (l.28-30) est explicite :
« a primitive carries no `__type_id` header, so the RTTI path has no row » —
codegen va lire un header vtable là où il n'y en a pas → GEP/vtable corrompu,
segfault ou branchement arbitraire.

**Pourquoi c'est atteignable** : la satisfaction de bound passe par
`ctx.trait_impl_self` (`resolve_impl_self_types`, trait_def.rs:71-95), qui
n'a **aucune** restriction sur le nombre de méthodes. Donc `W<i32>` avec
`class W<T : MultiTrait>` et `impl Self i32` compile côté bound, mais
`t.methodK()` dans le template reste un `TraitMethod` non retargetable.

**(à confirmer)** : la conformance rejette-t-elle en amont un primitif face
à un trait multi-méthode (E-conformance), ce qui rendrait F1 injoignable ?
Si oui, F1 dégrade en S4 (defense-in-depth). Sinon c'est un UB latent.

**Correction** : (a) étendre `lower_impl_self_bodies` aux traits
multi-méthode (une table `(trait, receiver, method) → fid`), ou (b) faire
échouer bruyamment `prim_bound_dispatch` sur un `TraitMethod` primitif non
retargetable (`internal_err`), ou (c) rejeter la satisfaction de bound par
`impl Self` pour un trait multi-méthode tant que (a) n'est pas fait.

**Réf** : CONV-001 (le fait « dispatchable » doit être stampé, pas re-dérivé
en codegen) ; note mémoire `stdlib-interface-as-polymorphic-type`.

### F2 — [S3] Slot `impl_self_fn` réservé mais non rempli quand le receiver résout `Error`

`crates/axle_sema/src/hir_builder/type_def/trait_def.rs:189-205`
+ `crates/axle_sema/src/hir_builder/passes/preregister_ids.rs:220-232`

**Problème** : pass 1 réserve un `FunctionId` pour toute branche
`impl Self` *lowerable* (`TypePattern::Type` + corps Expr/Block/Delegate,
preregister_ids.rs:221-231). Pass 3 (`lower_impl_self_bodies`) ajoute un
skip supplémentaire : `if matches!(receiver, HirType::Error) { continue; }`
(l.190). Quand le type receiver ne résout pas, le slot réservé n'est
**jamais** rempli par `set_function` → un `HirFunction` par défaut (corps
vide) reste dans la table sous la clé `impl_self_fn(name, idx)`. Il n'est
pas ajouté à `impl_self_methods`, donc jamais appelé — dette morte, pas une
corruption. En code user non-stdlib, un receiver `Error` a déjà émis E0014,
donc la compilation échoue de toute façon.

**Correction** : soit résoudre le receiver en pass 1 pour ne réserver que
les branches valides, soit remplir le slot avec un corps `Error` explicite
en pass 3 (cohérence write-once, CONV-027).

**Réf** : CONV-027 (table write-once frozen).

### F3 — [S3] `remap_template_method_slots` : `slot_map` `None` → slot `MethodId` laissé identité (miroir B5 sprint-11)

`crates/axle_sema/src/hir_builder/stdlib_class/generic_template.rs:203-257`

**Problème** : sur drift `stdlib_meta.bin` (un overload sans contrepartie
user), `slot_map[k] = None` (l.232-243) ; `MethodSlotRemapper` laisse alors
le slot à l'identité (id stdlib-relatif). Un `self.method(…)` interne
dispatcherait sur le mauvais slot de la table de méthodes → mauvaise
fonction appelée. Documenté comme « only reachable on drift, already
diagnosed at registration via `stdlib_method_missing_metadata` » (l.227-230).
C'est le **B5** du sprint-11 (slot `MethodId` inter-méthodes non remappé),
resté latent-inatteignable. À re-trancher avec le durcissement B2-B5 groupé.

**Correction** : sur `None`, pousser un `stdlib_metadata_id_drift` et abandonner
la classe (noisy-fail), au lieu de laisser l'identité (même discipline que le
fix B1 de `instantiate/mod.rs`).

**Réf** : sprint-11 `SEMA_GENERICS_MONOMORPH` (B5) ; CONV-001.

### F4 — [S4] `resolve_impl_self_types` ignore les branches `Wildcard`/`WildcardWhere`

`crates/axle_sema/src/hir_builder/type_def/trait_def.rs:87-93`

**Problème** : un `impl Self for _` (blanket) ne produit aucun type exact
dans la table de conformance primitive (l.92 rend `vec![]`). Un primitif
couvert **uniquement** par un blanket ne serait pas reconnu conformant par
l'exact-membership. Documenté comme délégué à la conformance structurelle /
travail futur (trait_def.rs:66-70). Ergonomie, pas de soundness.

**Réf** : parité avec la dette N4 (`SEMA_PATTERN_EXHAUSTIVE`, sprint-11).

---

## Synthèse

| # | Sév. | Fichier:ligne | Nature |
|---|---|---|---|
| F1 | S2 | prim_bound_dispatch.rs:60-74 | trait multi-méthode + primitif : `TraitMethod` sur receiver sans header → RTTI UB |
| F2 | S3 | trait_def.rs:189-205 | slot `impl_self` réservé non rempli (receiver Error) — dette morte |
| F3 | S3 | generic_template.rs:203-257 | slot `MethodId` identité sur drift (miroir B5) |
| F4 | S4 | trait_def.rs:87-93 | blanket `impl Self for _` hors exact-membership |

**Verdict : NEEDS WORK** (BLOCKED si F1 confirmé atteignable). Point positif
notable : `register_methods` est **sound** — pas de compaction silencieuse
de `MethodId`, les deux skips diagnostiqués. Le risque dur est F1 : la
frontière conformance/dispatch diverge pour les traits multi-méthode +
primitifs. À confirmer par un sample `class W<T: MultiMethodTrait>` +
`impl Self i32` + `W<i32>` **(à confirmer)**.
