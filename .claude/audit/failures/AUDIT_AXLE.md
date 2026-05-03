# Audit AUDIT_AXLE — résiduel

> **Statut** : 22 commits landed sur `dev` couvrent Sprints 1-6 du plan
> initial (5 bugs sev-high, 3 dead code, 6 bypass IdTable, 7 dups +
> BUG-6, 3 renames, 7 misplacements, 3 splits god-files). 1122 tests
> passing / 0 failed. Le master audit qui décrivait la cible
> architecturale est désormais `git log` ; ce doc liste uniquement les
> items restants à shipper.
>
> Pour le détail des items shipped, voir `git log --oneline e2605e3..HEAD`
> (BUG-1 à SPLIT-1).

---

## Reportés — cosmétique / churn élevé

### DUP-8 — `LowerCtx::with_scope` RAII guard

8 sites pushent/poppent `scope` + `bounds_scope` en lockstep
(`block`, `if_stmt`, `while`, `do_while`, `for_loop`, `for_of`,
`for_in`, `try_resources`, `switch`, `lower_catch`). Une méthode
`with_scope<R>(self, f: impl FnOnce(&mut LowerCtx) -> R) -> R` ou
un `ScopeGuard<'a>` Drop-based éliminerait la duplication.

**Pourquoi reporté** : 8 sites à migrer, chacun avec ses propres
early returns / `?`-propagations à adapter. Le pattern actuel
fonctionne ; le gain est cosmétique. À reprendre si un sprint
"polish lvl 2" est planifié.

### RENAME-1 — `function.rs` + `function_builder.rs` → `function/`

Fusionner les deux fichiers (316L + 250L) sous
`function/{mod, builder, lower_param, method_ctx}.rs`. Mécanique
mais touche les paths dans tous les call-sites de
`function::convert_*`. Pas de gain fonctionnel.

### RENAME-6 — `hir_codegen/lowering.rs` → `visit.rs` ou inliner

Cosmétique. Le nom `lowering.rs` ne dit rien de spécifique alors
que tout dans `hir_codegen/` fait du lowering.

### RENAME-8 — `hir_codegen/expr.rs` & `stmt.rs` → `dispatch_*.rs`

Cosmétique, optionnel.

### SPLIT-4 — `transforms/inline_trivial.rs` 366L → 3 files

Avait 438L avant BUG-6 (qui a centralisé le whitelist trivial-leaf
dans `axle_hir::HirExpr`). Désormais 366L — ROI réduit du split.

### Réorganisation `hir_builder/checks/`

Regrouper `exception_check.rs`, `return_type.rs`, `range_check.rs`,
`flow/`, `ownership/` sous `hir_builder/checks/`. Pure organisation,
faible valeur immédiate.

---

## Bugs informationnels (à documenter, pas à corriger)

- **BUG-8** propagation absente sur `else_if` de `if_stmt` — feature
  absente, pas un bug. À documenter dans `docs/limitations.md`.
- **BUG-9** `exception_check.rs::is_covered` pas de polymorphisme —
  décision architecturale (no RTTI au compile-time). À documenter
  dans `docs/04-SEMA.md` et `docs/05-EXCEPTIONS.md`.
- **BUG-10** `function_builder::build` `OwnershipKind::Borrowed`
  hardcodé pour `self` — pas de bug pratique (`convert_destructor`
  n'utilise pas `with_self`). À compléter quand `Destructor` est
  ajouté à `KindTemplate`.
