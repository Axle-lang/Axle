# Bugs — Résolution scoped-path — reliquat

SCOPED-01/02/03, ACCESS-01 fixés (1ʳᵉ passe). ACCESS-02 fixé (`contains_local_type_id`).
ACCESS-03 vérifié NON-ISSUE (`field_layouts` aplatis base-first). Living état :
`.claude/roadmap/remaining.md` §0.05.

## Ouvert

### SCOPED-04 🟡 (à confirmer) — type du `ScopedPath` bare faux pour une constante associée
`scoped_path.rs` : un `ScopedPath` bare porte `HirType::User(ns_id)`. Correct pour une variante
d'enum payload-free ; **faux** pour un accès à une constante associée `Math::PI` (le type devrait
être celui de la constante, pas du namespace). Dépend du support réel de `::const` côté surface —
si seuls les enums atteignent ce site, risque nul ; sinon stamper le type réel.
