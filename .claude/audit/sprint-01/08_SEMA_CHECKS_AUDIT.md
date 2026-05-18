# SEMA_CHECKS_AUDIT — Axle compiler

> **Périmètre** : checks sémantiques manquants, incomplets ou mal-ordonnés dans `crates/axle_sema/`. Couvre type checking, exception checking, flow analysis, range/bounds, ownership flow, generics/inheritance, analyses cross-pass, diagnostics.

---

## 1. Statut global

`MAINTENANCE`. Le body original (960 lignes) a été retiré : verification systématique montrait que la majorité des items "S1" étaient soit déjà landés (E1, D1, E5, B2, C1, C3, H1, B1), soit des non-findings (C2 — `Match` est un `HirExprKind` géré via `block.result` ; B5 — `is_checked` est déjà un base-walk via name chain ; A1 — design intentionnel `assignability/mod.rs:73-106` ; K1 — design intentionnel pour structural type errors), soit du polish doc déjà fait. Les counts § étaient stales (TODO/FIXME / pub(crate) / etc.).

---

## 2. OPEN ITEMS

### 2.1 C5 — Pas de definite-assignment check (S1)

```axle
fn foo(): i32 {
    let x: i32;        // uninit
    if (cond) { x = 1; }
    return x;          // read uninit dans la branche else !
}
```

Aucune analyse `definite_assignment` sous `crates/axle_sema/src/hir_builder/checks/`. Lattice-based dataflow (`BindingState::{Uninit, Init, MaybeInit}`) à implémenter — pass dédiée, sprint multi-commit. Débloque aussi le slot d'erreur `E0502` (`code.rs` reserved-future).

### 2.2 A6 — Type-test narrowing limité au null (S3)

`if (x != null) { /* x: T non-nullable */ }` fonctionne via `null_scope.rs` pour Local / Param. **Pas** de narrowing pour `if (x is Foo) { /* x: Foo */ }` (aucun `type_test_state`). Future feature ; design discussion requise (intersection avec generics + RTTI dispatch).

### 2.3 C9 — Match exhaustiveness bool-only (S3)

`match_expr/mod.rs:129-146` couvre uniquement les cas booléens (has_true && has_false). Le commentaire `match_expr/mod.rs:126-128` documente explicitement le defer pour enum / class hierarchy. Étendre une fois RTTI / class-tag dispatch en place.

### 2.4 A1 — Loose-numeric Return/CallArgument (design)

`AssignContext::CallArgument` et `AssignContext::Return` acceptent `i64 → i32` silencieusement par design (`assignability/mod.rs:82-91`). Tighten the rules casserait beaucoup de stdlib — discussion roadmap requise, pas un fix audit.
