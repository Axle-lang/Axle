# Bugs — Exhaustivité & réfutabilité des patterns — reliquat

N1 (nullable-enum) + N3 (nomme `null`) + **N2 (const-bool)** fixés. Living état :
`.claude/roadmap/remaining.md` §0.05.

## Ouvert — limites de complétude MVP (documentées, pas des bugs)

- **N4** `axle_hir/src/pattern.rs` (`matches_any`) : un `Struct` dont tous les sous-patterns
  sont irréfutables n'est pas reconnu irréfutable → force un `_` redondant. Dette
  d'exhaustivité de classe **assumée** (`mod.rs` : « we deliberately don't try to prove class
  exhaustiveness »). Ergonomie mineure, pas de soundness.
- **N5** `match_expr/mod.rs` (`collect_covered_variants`) : couverture de variante indifférente
  à la réfutabilité du payload — **sound aujourd'hui** (payloads variant purement bindants).
  Invariante de sûreté **non locale** : le jour où un payload réfutable de variant est lowerisé
  (`Some(0)`), la couverture devra dépendre de l'irréfutabilité des sous-patterns. Note
  forward-looking, à honorer avant cette extension.
