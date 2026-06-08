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

## Refactor-E — Localiser la décision « émettre le poll » dans une donnée HIR (CallEffect)

> Refactor de **localisation de décision**, pas une fonctionnalité ; prépare
> l'optimisation HIR des exceptions avant LLVM. À planifier.

Aujourd'hui la décision « émettre le poll post-appel » se reconstruit au
site d'appel à partir de `HirFunction.may_throw` + type du callee, dispersée
dans codegen (`exceptions::post_call_check::emit_post_call_unwind_check`).

`HirCallExpr` ne porte pas encore de donnée d'effet. Sans introduire de
feature, déplacer cette décision dans un champ HIR stampé par une passe sema
dédiée (`hir_analyses`/`analysis/call_effects.rs`), pour que :

- codegen lise un booléen `call.effect.throws` au lieu de le recalculer ;
- une future passe d'optimisation HIR (élision de poll sur appels prouvés
  non-throwing en contexte) ait un point d'accroche unique.

**Garde-fous à préserver** (contrat « sema décide, codegen transcrit ») :
codegen ne re-dérive jamais `may_throw` / `uses_exceptions` ; le dispatch lit
`subclass_closure`, ne le recalcule pas (CONV-001/002/028).
