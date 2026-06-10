# Plan algorithmique — Sous-système d'exceptions Axle (reliquat)

> Consolidation du sous-système d'exceptions, **quasi entièrement landée**.
> Sont en place : la correction `base = parent_id` sur les classes stdlib
> synthétisées (BUG-EXC-01), l'aplatissement de layout indépendant de
> l'ordre (BUG-EXC-02, helper `type_def/layout.rs::flatten_inherited_layout`
> + pré-passe `passes/field_layouts.rs`), les hints E0001 à corps
> (BUG-EXC-03), la réconciliation de la doc ABI codegen (DOC-01), la
> suppression des fns runtime mortes `axle_current_exception` /
> `axle_clear_exception` (DEAD-01), la fermeture roadmap §4.4/§4.5 (DOC-02),
> le doc-comment `naming.rs` (DOC-03), les refactors A (helper unique de
> layout), B (invariant croisé « parent ⇒ base = Some » dans
> `axle_sema/tests/invariants.rs`), C (constantes `EXCEPTION_MESSAGE_FIELD_INDEX`
> / `NO_CLASS_ID` dans `axle_common::abi`) et D (split
> `axle_runtime/src/exception/{mod,slot,registry,native_throw,panic}.rs`).
>
> Ne restent que les deux items ci-dessous.

---

## Fix-08 — Documenter la dépendance implicite `axle_doc` (DUP-02)

**Cible** : `crates/axle_doc/src/extract/walker.rs::parse_exception`.

**État** : la fonction existe et fonctionne ; il manque uniquement le
doc-comment d'avertissement.

**Action** : ajouter un doc-comment « *Doit suivre la grammaire de
`axle_parser::declarations::structs::exception` — re-implémentation
volontairement découplée ; toute évolution de la grammaire `exception` doit
être répercutée ici.* » + un test de coïncidence minimal sur un échantillon
`exception Foo extends IOException { … }`.

**Risque** : nul.

---

## Refactor-E — CLOS sans code (réconciliation roadmap §6.2)

> Tranché au profit de la réconciliation `remaining.md` §6.2 : la
> partie call-node de `CallEffect` est landée (`tail_position`, stampé
> par `hir_analyses/call_effects`), mais `throws` reste volontairement
> un fait **par-callee** lu au chokepoint unique
> `cg.callee_may_throw(fid)` — pas une re-dérivation de forme HIR
> (CONV-001 est respecté : codegen lit la map `may_throw` stampée par
> sema, il ne la recalcule pas). Dupliquer ce fait sur chaque nœud
> `Call` créerait un canal de drift (deux sources pour la même
> décision) sans débloquer l'élision de poll : une future passe
> d'élision raisonnera par contexte d'appel et aura `call_effects`
> comme point d'accroche existant. Le chemin ctor est couvert par le
> stamp des nœuds d'allocation dans `call_site_unwind_cleanups`
> (B-S2 (i)).
