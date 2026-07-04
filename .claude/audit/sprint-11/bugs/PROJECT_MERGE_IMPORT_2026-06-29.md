# Bugs — Project/import/merge — reliquat

Fixed items removed. Living état : `.claude/roadmap/remaining.md` §0.05.

## Ouvert

### S3-002 🟡 — récursion non bornée → stack overflow sur graphe profond
`crates/axle_project/src/graph.rs` (`parse_file` par dépendance, `visit` post-order) et
`workspace.rs` (`visit` par dépendance de crate) : trois descentes récursives sans limite
de profondeur. Les cycles sont gardés (couleurs Gray/Black, `cache.contains_key`) — **pas
de boucle infinie** — mais une chaîne linéaire profonde (`a use b; b use c; …`, N milliers)
ou un graphe de crates très profond fait croître la pile en O(profondeur) → **stack overflow**
(abort du process, pas un diagnostic). Déni de service sur entrée générée/adverse.

**Fix** : parcours itératif sur pile explicite, ou plafond de profondeur d'import avec un
`ResolveError`/`WorkspaceError` dédié (`axle_common::limits::MAX_IMPORT_DEPTH`, CONV-007).
Priorité basse (projets réels peu profonds) ; seule voie de crash franc de la couche.
