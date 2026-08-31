# Bugs — Exhaustivité & réfutabilité des patterns — reliquat

**Campagne** : 29 juin 2026. Living état : `.claude/roadmap/bugs.md` §0.05.

## Ouvert

- **N2** `match_expr/mod.rs:365-382` (`collect_bool_literals`) : la preuve d'exhaustivité
  d'un `match` sur `bool` par deux `const` booléens ne lit que
  `HirExprKind::Local(id)` contre `ctx.fn_ctx.const_bool_locals`
  (`stmt/var_decl.rs:110-124`). Un `const` **de niveau module** est lowerisé en
  `HirExprKind::Global(gid)` (`match_expr/pattern_lower.rs:191-195`) et n'a aucune
  table de valeurs : `const T : bool = true; const F : bool = false;` puis
  `match (b) { T => …, F => … }` est refusé « not exhaustive » alors que le
  programme est correct, et le même code avec les deux `const` déclarés *dans* la
  fonction passe. Sur-rejet, pas de soundness — mais la frontière entre les deux
  formes n'est visible nulle part pour l'auteur.
- **N4** `axle_hir/src/pattern.rs:128-132` (`matches_any`) : un `Struct` dont tous les
  sous-patterns sont irréfutables n'est pas reconnu irréfutable (`matches_any` ne rend
  vrai que sur `Wildcard | Binding`) → force un `_` redondant. Dette d'exhaustivité de
  classe **assumée** (`match_expr/mod.rs:255-257` : « we deliberately don't try to prove
  integer / class exhaustiveness »). Ergonomie mineure, pas de soundness.
- **N5** `match_expr/mod.rs:321-346` (`collect_covered_variants`) : couverture de variante
  indifférente à la réfutabilité du payload — l'arm `EnumVariant { variant_index, .. }`
  insère l'index sans regarder `bindings`. **Sound aujourd'hui** (payloads variant purement
  bindants). Invariante de sûreté **non locale** : le jour où un payload réfutable de
  variant est lowerisé (`Some(0)`), la couverture devra dépendre de l'irréfutabilité des
  sous-patterns. Note forward-looking, à honorer avant cette extension.
