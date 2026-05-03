# Audit AUDIT_AXLE — résiduel cosmétique

> **Statut** : 25 commits landed sur `dev` couvrent tous les sprints
> structurels du plan AUDIT_AXLE original (5 bugs sev-high, 3 dead code,
> 6 bypass IdTable, 8 dups + BUG-6, 5 renames, 7 misplacements, 4
> splits god-files, regroupement `checks/`). 1122 tests passing / 0
> failed. Voir `git log --oneline e2605e3..HEAD` pour les commits.
>
> Reste un seul résiduel cosmétique optionnel ; tout le reste est shipped.

---

## RENAME-8 (cosmétique optionnel)

`hir_codegen/expr.rs` (230L) et `hir_codegen/stmt.rs` (410L) sont
clairement les dispatchers de `HirExprKind` / `HirStmtKind`.
Renommer en `dispatch_expr.rs` / `dispatch_stmt.rs` clarifierait
leur rôle vs les autres fichiers thématiques. Touche 7 sites
d'import — optionnel, faible ROI.

---

## SPLIT-4 (cosmétique optionnel)

`transforms/inline_trivial.rs` (366L après BUG-6) tient dans un
seul fichier. Le plan original le voulait splitter en
`inline_trivial/{mod, substitute, tests}.rs` mais 366L reste sous
le seuil "god-file". À reporter si le fichier regrandit.

---

## Bugs informationnels (à documenter, pas à corriger)

- **BUG-8** propagation absente sur `else_if` de `if_stmt` →
  `docs/limitations.md`.
- **BUG-9** `exception_check::is_covered` no polymorphism →
  `docs/04-SEMA.md` + `docs/05-EXCEPTIONS.md`.
- **BUG-10** `function_builder::build` `OwnershipKind::Borrowed`
  hardcodé pour `self` — pas de bug pratique, à compléter avec
  `Destructor` dans `KindTemplate`.
