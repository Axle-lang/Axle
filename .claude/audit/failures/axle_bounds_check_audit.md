# Axle — Audit Bounds Checking — **CLOSED (landed)**

> Cet audit est entièrement implémenté. Conservé en stub pour traçabilité.

## Ce qui a été livré

- `crates/axle_sema/src/hir_builder/bounds/{mod.rs, infer.rs, propagate.rs}` — `IntRange`, `BoundsScope`, inférence de range pour IntLiteral / Local / ArithBinary, propagation depuis les conditions `if`.
- `LowerCtx.bounds_scope` — `crates/axle_sema/src/hir_builder/ctx.rs:125`.
- `check_index_access` — `bounds/mod.rs:39-61` + intégration dans `expr/collections.rs::index_access`.
- Codes E0293, E0294, E0295 dans `axle_sema::error::code`.
- `for-of` enregistre le range de la variable d'induction ; `if` propage les contraintes ; `var_decl` enregistre le range des locales à valeur littérale.

## Ce qui n'a pas été fait (et reste hors scope de cet audit)

- Receveurs `Dynamic` (tableaux dynamiques) — diag absente, à reprendre dans un audit séparé si besoin (cf. AUDIT_SEMA_CODEGEN.md §5.4).

Pour le détail historique du design, voir l'historique git de ce fichier.
