# Bugs — Résolution scoped-path — reliquat

SCOPED-01 (détecteur d'ambiguïté), SCOPED-02 (message `A::B::C`), SCOPED-03 (garde build
payload-free), ACCESS-01 (anti-cascade) fixés. Living état : `.claude/roadmap/remaining.md` §0.05.

## Ouvert

### SCOPED-04 🟡 (à confirmer) — type du `ScopedPath` bare faux pour une constante associée
`scoped_path.rs` : un `ScopedPath` bare porte `HirType::User(ns_id)`. Correct pour une variante
d'enum payload-free ; **faux** pour un accès à une constante associée `Math::PI` (le type devrait
être celui de la constante, pas du namespace). Dépend du support réel de `::const` côté surface —
si seuls les enums atteignent ce site, risque nul ; sinon stamper le type réel.

### ACCESS-02 🟡 — bypass de visibilité des champs stdlib en build workspace
`access_grp/access.rs` (`is_field_visible_here`) autorise l'accès `Private`/`Protected` hors stdlib
via `contains_type_id(owner)`, mais `tables.rs::contains_type_id` teste `local` **ET** `base` — et
`base` (symboles stdlib/prelude) n'est jamais vidé en build workspace. Donc du code **utilisateur**
peut lire un champ `Private` d'une classe **stdlib** sur le chemin multi-crate. Déféré jusqu'à ce que
sema suive l'état multi-module (`@coherence`) ; le commentaire du code reconnaît déjà l'incomplétude.

### ACCESS-03 🟡 (à confirmer) — `lookup_field` ne remonte pas la base_chain
`access_grp/access.rs` (`lookup_field`) n'interroge que `field_layouts[id]` pour l'id exact du
receiver, sans remonter `base_chain` (asymétrie vs les méthodes qui walkent la chaîne). À confirmer :
les `field_layouts` sont-ils aplatis à l'enregistrement pour inclure les champs hérités ? (L'OOP
marche dans le corpus → probable, mais l'asymétrie mérite vérification.)
