# Bugs — Conformance de trait / interface polymorphe (sema)

**Date:** 2026-07-13
**Lens:** Sweep sur la conformance de trait et le dispatch `impl Self` /
interface polymorphe (`hir_builder/type_def/trait_def.rs`,
`stdlib_class/register_methods.rs`, `stdlib_class/generic_template.rs`,
`expr/dispatch/calls/trait_fallback.rs`, `hir_passes/prim_bound_dispatch.rs`).
Focale : divergence entre **satisfaction d'un bound** (conformance) et
**disponibilité d'un corps dispatchable** ; alignement des slots
`impl_self` / `MethodId` entre les trois passes qui les écrivent.

Périmètre lu : les 5 fichiers ci-dessus + `preregister_ids.rs` (réservation
de slots). Aucune modification de code. Citations `fichier:ligne` sur
`sortSimd`. **(à confirmer)** = non tranchable sans exécuter le pipeline.

---

## Résumé

`lower_impl_self_bodies` (trait_def.rs:156-212) est **restreint aux traits
mono-méthode** (`decl.methods.len() != 1 → return`, :161-163), et la
satisfaction de bound l'est avec lui : `ctx.trait_impl_self` n'est alimentée
par `resolve_impl_self_types` que sous le même test
(lower_decls.rs:166-171), et la réservation de slot de pass 1 sous le même
test encore (preregister_ids.rs:223-225). Un primitif face à un trait
multi-méthode est donc refusé au site du bound — E0601 par
`bounds::satisfies` (instantiate/bounds.rs:284-296) — au lieu de descendre
en `HirCallTarget::TraitMethod` sur un receiver sans header `__type_id`.

Positif : `register_methods` **ne** compacte **pas** silencieusement les
`MethodId` (contraste avec le bug B1 sprint-11) — ses deux chemins de skip
(`stdlib_method_missing_metadata`, `stdlib_metadata_id_drift`) poussent tous
deux un diagnostic. La réservation de slots `impl_self_fn(name, idx)` est
alignée par **clé nom+idx** entre pass 1 et pass 3, pas par compteur compacté.

---

## Findings

### F2 — [S3] Slot `impl_self_fn` réservé mais non rempli quand le receiver résout `Error`

`crates/2-sema/axle_sema/src/hir_builder/type_def/trait_def.rs:190-196`
+ `crates/2-sema/axle_sema/src/hir_builder/passes/preregister_ids.rs:226-238`

**Problème** : pass 1 réserve un `FunctionId` pour toute branche
`impl Self` *lowerable* (`TypePattern::Type` + corps Expr/Block/Delegate,
preregister_ids.rs:226-236). Pass 3 (`lower_impl_self_bodies`) ajoute un
skip supplémentaire : `if matches!(receiver, HirType::Error) { continue; }`
(l.190-192), plus un second sur un `lookup_function` manquant (l.194-196).
Quand le type receiver ne résout pas, le slot réservé n'est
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

`crates/2-sema/axle_sema/src/hir_builder/stdlib_class/generic_template.rs:204-258`
+ `crates/2-sema/axle_sema/src/hir_builder/stdlib_class/body_remap.rs:110-121`

**Problème** : sur drift `stdlib_meta.bin` (un overload sans contrepartie
user), `slot_map[k] = None` (l.233-244) ; `MethodSlotRemapper` laisse alors
le slot à l'identité (id stdlib-relatif). Un `self.method(…)` interne
dispatcherait sur le mauvais slot de la table de méthodes → mauvaise
fonction appelée. Documenté comme « only reachable on drift, already
diagnosed at registration via `stdlib_method_missing_metadata` » (l.228-231) ; le `if let Some(Some(…))`
qui l'applique est body_remap.rs:117-119.
C'est le **B5** du sprint-11 (slot `MethodId` inter-méthodes non remappé),
resté latent-inatteignable. À re-trancher avec le durcissement B2-B5 groupé.

**Correction** : sur `None`, pousser un `stdlib_metadata_id_drift` et abandonner
la classe (noisy-fail), au lieu de laisser l'identité (même discipline que le
fix B1 de `instantiate/mod.rs`).

**Réf** : sprint-11 `SEMA_GENERICS_MONOMORPH` (B5) ; CONV-001.

### F4 — [S4] `resolve_impl_self_types` ignore les branches `Wildcard`/`WildcardWhere`

`crates/2-sema/axle_sema/src/hir_builder/type_def/trait_def.rs:92`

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
| F2 | S3 | trait_def.rs:190-196 | slot `impl_self` réservé non rempli (receiver Error / fid absent) — dette morte |
| F3 | S3 | body_remap.rs:117-119 | slot `MethodId` identité sur drift (miroir B5) |
| F4 | S4 | trait_def.rs:92 | blanket `impl Self for _` hors exact-membership |

**Verdict : NEEDS WORK.** Point positif notable : `register_methods` est
**sound** — pas de compaction silencieuse de `MethodId`, les deux skips
diagnostiqués. Le reste est latent : F3 (slot `MethodId` laissé à l'identité
sur drift `stdlib_meta.bin`, inatteignable tant que le drift est diagnostiqué
en amont), F2 (dette morte) et F4 (ergonomie).
