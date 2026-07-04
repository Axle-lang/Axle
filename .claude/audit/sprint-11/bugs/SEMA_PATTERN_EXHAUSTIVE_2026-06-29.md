# Bugs — Exhaustivité & réfutabilité des patterns — reliquat

N1 (nullable-enum) + N3 (nomme `null` pour un nullable non-enum) fixés. Living état :
`.claude/roadmap/remaining.md` §0.05.

## Ouvert

### N2 🟡 (faux positif, sur-rejet) — const-bool ignorée par l'exhaustivité bool
`match_expr/mod.rs` (`collect_bool_literals`) ne reconnaît que `BoolLiteral(true|false)`, pas un
`ConstEq { value }` const-évaluable. Un `const YES=true; const NO=false; match b { YES=>.., NO=>.. }`
couvre `true`/`false` via `ConstEq` → `has_true`/`has_false` restent faux → `match_not_exhaustive`
émis **à tort**. Sur-rejet (pas de trou de soundness). Bloqué par l'absence d'une table de valeurs
de const accessible dans la walk d'exhaustivité — étendre `collect_bool_literals` à const-évaluer
la valeur du pattern, ou documenter la limite.

### N4 / N5 🟡 (limites de complétude, latentes) — à tracer
- **N4** `axle_hir/src/pattern.rs` (`matches_any`) : un `Struct` dont tous les sous-patterns sont
  irréfutables n'est pas reconnu irréfutable → force un `_` redondant. Dette d'exhaustivité de classe
  assumée (`mod.rs` : « we deliberately don't try to prove class exhaustiveness »).
- **N5** `match_expr/mod.rs` (`collect_covered_variants`) : couverture de variante indifférente à la
  réfutabilité du payload — **sound aujourd'hui** (payloads variant purement bindants). Invariante de
  sûreté **non locale** : le jour où un payload réfutable de variant est lowerisé (`Some(0)`), la
  couverture devra dépendre de l'irréfutabilité des sous-patterns. Documenter avant cette extension.
