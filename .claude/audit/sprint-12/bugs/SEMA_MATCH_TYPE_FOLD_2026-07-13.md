# Bugs — `match type` & fold de type en instanciation (sema)

**Date:** 2026-07-13
**Lens:** Sweep sur le compile-time type-switch `match type <T> { … }`
(`hir_builder/expr/ctrl/match_type.rs`) et son fold à l'instanciation
générique (`stdlib_class/instantiate/match_type_fold.rs`, modifiés
récemment). Focale : un `HirExprKind::MatchType` résiduel qui atteint
codegen (viole CONV-001), un diagnostic non-exhaustif prématuré sur
scrutinee encore abstrait, un type placeholder `Error` qui contamine
l'aval. Aucun de ces nodes ne doit survivre jusqu'à codegen.

Périmètre lu : les deux fichiers ci-dessus (entiers). Aucune modification.
Citations `fichier:ligne` sur `sortSimd`. **(à confirmer)** = non
tranchable sans exécuter.

---

## Résumé

Deux folders du `match type` :
- **concret** (`fold_concrete`, match_type.rs:66) — décidé au lowering, ne
  survit jamais.
- **abstrait** (template) — émet un `MatchType` node, replié à l'instanciation
  par `FoldMatchTypes` (match_type_fold.rs:60).

Les deux replient par égalité structurelle `HirType == HirType`. Le point
sensible : le fold à l'instanciation déclare `NonExhaustive` (un diagnostic
E) dès qu'aucun bras ne matche et qu'il n'y a pas de wildcard — sans vérifier
si le scrutinee **rewrité** est encore abstrait (instanciation partielle /
générique imbriquée). Trouvaille F1.

Positif : `fold_concrete` utilise `unwrap_or_else` (l.81, pas `unwrap()`),
les échecs sont routés en diagnostics typés (`match_type_unsupported`,
`match_not_exhaustive`), et un bras `unsupported` sélectionné devient un
`make_error` diagnostiqué — jamais un placeholder muet vers codegen.

---

## Findings

### F1 — [S2] `fold` déclare `NonExhaustive` sur un scrutinee encore abstrait après rewrite (diagnostic prématuré)

`crates/axle_sema/src/hir_builder/stdlib_class/instantiate/match_type_fold.rs:85-121`

```rust
let scrut = rewrite_ty(&mt.scrutinee_ty);
let arm = mt.arms.iter().find(|arm| match &arm.pattern {
        HirMatchTypePattern::Exact(p) => rewrite_ty(p) == scrut,
        HirMatchTypePattern::AnyOf(ps) => ps.iter().any(|p| rewrite_ty(p) == scrut),
        HirMatchTypePattern::Wildcard => false,
    })
    .or_else(|| mt.arms.iter().find(|a| matches!(a.pattern, Wildcard)));
match arm {
    Some(a) => …,
    None => Pick::NoMatch(scrut, expr.span),   // ← E même si `scrut` reste abstrait
}
```

**Problème** : `rewrite_ty` est la map de substitution de l'instance. Sur
une **instanciation partielle** (un `TypeParam` de la classe substitué mais
un paramètre imbriqué encore libre, ou une classe générique instanciée à
l'intérieur d'une autre), `scrut = rewrite_ty(&mt.scrutinee_ty)` peut rester
un `HirType::TypeParam(..)` / une forme abstraite. Aucun bras `Exact`
concret ne matchera, et s'il n'y a pas de wildcard, `Pick::NoMatch` pousse
`match_not_exhaustive` — alors que le switch devrait rester **différé** (le
node re-replié à l'instanciation suivante). Un `match type` légitime, non
encore résoluble, produit un faux E de non-exhaustivité.

**Pourquoi latent** : les collections stdlib actuelles instancient en une
passe complète (`TypeParam(0) → arg` mono-niveau), donc `scrut` est concret.
Le jour où une classe générique en instancie une autre dans un corps portant
un `match type`, F1 mord. **(à confirmer)** que l'instanciation imbriquée
existe déjà dans le corpus.

**Correction** : avant de pousser `NonExhaustive`, tester
`contains_type_param(&scrut)` (helper déjà utilisé en match_type.rs:46) ; si
abstrait, laisser le node en place (fold différé) au lieu de diagnostiquer.

**Réf** : CONV-001 (pas de `MatchType` en codegen) ; symétrie avec le garde
`contains_type_param` du chemin de lowering (match_type.rs:46-59).

### F2 — [S3] Node `MatchType` abstrait typé `Error` quand le premier bras est `unsupported`

`crates/axle_sema/src/hir_builder/expr/ctrl/match_type.rs:46-59`

**Problème** : pour un scrutinee abstrait, le node `MatchType` prend
`ty = hir_arms.first().map(|a| a.body.ty.clone()).unwrap_or(HirType::Unit)`
(l.47-50). Or un bras `unsupported "msg"` lower son corps en
`make_error(span, HirType::Error)` (lower_body, l.132). Si le **premier**
bras est `unsupported`, le node `MatchType` porte `HirType::Error` comme
type — une contamination : toute inférence en aval sur la valeur du
`match type` (assignabilité, coercion) voit `Error`. Le fold à
l'instanciation remplace le node (`*expr = body`) donc corrige le type au
final, mais entre-temps le type du template est `Error`, ce qui peut
fausser un check intermédiaire du template body **(à confirmer)**.

**Correction** : choisir le type placeholder du node abstrait sur le premier
bras **non-`unsupported`** (dont le corps est réel), pas simplement `first()`.

**Réf** : match_type.rs:44-45 ; CONV-024 non concerné (spans réels partout).

### F3 — [S4] Repli par `==` structurel : deux `User(id)` d'instances distinctes ne matchent pas

`crates/axle_sema/src/hir_builder/stdlib_class/instantiate/match_type_fold.rs:94-95`
+ `crates/axle_sema/src/hir_builder/expr/ctrl/match_type.rs:119-125`

**Problème** : le match d'un bras repose sur l'égalité structurelle
`HirType == HirType` (dérivée). Un pattern `Exact(User(a))` et un scrutinee
`User(b)` où `a`/`b` sont deux `TypeId` de la **même** classe instanciée
différemment (ou template vs instance) ne matcheront pas — potentiel bras
raté → `NonExhaustive`. Aujourd'hui les `TypeId` sont canoniques par
instanciation (cache `try_instantiate`), donc les formes égales partagent
un id. Robustesse à surveiller si le cache d'instanciation évolue (cf. le
smell B6 sprint-11 sur la clé de cache `format!("{args:?}")`).

**Réf** : sprint-11 `SEMA_GENERICS_MONOMORPH` (B6, injectivité de la clé de
cache) ; note.

---

## Synthèse

| # | Sév. | Fichier:ligne | Nature |
|---|---|---|---|
| F1 | S2 | match_type_fold.rs:85-121 | `NonExhaustive` prématuré sur scrutinee resté abstrait |
| F2 | S3 | match_type.rs:46-59 | node abstrait typé `Error` si 1er bras `unsupported` |
| F3 | S4 | match_type_fold.rs:94-95 | repli par `==` structurel dépend de la canonicité des `TypeId` |

**Verdict : NEEDS WORK.** Aucun panic survivant, aucun `MatchType` résiduel
prouvé atteignant codegen, échecs correctement diagnostiqués. Le point dur
est F1 : le fold ne re-teste pas `contains_type_param` avant de crier
non-exhaustif — inoffensif tant que l'instanciation reste mono-niveau, faux
E dès l'instanciation imbriquée. F1 et F2 sont des lacunes de robustesse à
honorer **avant** d'introduire des classes génériques imbriquées portant un
`match type` **(à confirmer)**.
