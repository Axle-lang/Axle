# Bugs — Monomorphisation générique — reliquat

Doc drifts B3/B7 corrigés. Living état : `.claude/roadmap/remaining.md` §0.05.

## Ouvert — famille « fallback identité silencieux » (durcissement noisy-fail)

**B1 CORRIGÉ** : `instantiate/mod.rs` — le `filter_map` (compaction silencieuse → décalage
`MethodId`) est remplacé par une boucle qui **échoue bruyamment**
(`SemanticError::generic_method_clone_failed`, E0001) au lieu de corrompre la table. Un
`clone_method_for_instance` `None` est toujours une dérive (fid invalide / mangling raté),
jamais un skip légitime — indépendant des types user. Validé : le build stdlib complet (toutes
collections instanciées) + corpus intégration ne le déclenchent jamais.

**B2/B3/B4/B5 différés (risque > B1)** : tous dans `body_remap.rs::remap_stdlib_body`, sur le
chemin **user-facing** (remap de toute collection utilisée dans du code user, pas seulement le
build stdlib). Leur correction dépend de la **complétude** de la map d'ids (l'invariant
« collecteur exhaustif » du commentaire du module) — subtil et non-local, contrairement au
`None` catégorique de B1. Un durcissement erroné casserait l'usage user de collections dans des
cas que le corpus (11 samples) ne couvre pas forcément. À faire après une analyse dédiée de la
construction de `type_map`/`fn_map`/`string_map`, pas dans une passe balayage.

Tous **latents-inatteignables** aujourd'hui (collections n'appellent que leurs propres méthodes
+ builtins ; collecteur build-side exhaustif). Les résiduels B2-B5 :

- **B2** `generic_template.rs`/`body_remap.rs` : `FunctionId` non résolu laissé identité (free-fn /
  `SuperCall.base_ctor` / `CoroCreate.resume`) → mauvaise fonction appelée.
- **B3** `body_remap.rs` : `map_tid` `unwrap_or(id)` → `TypeId` non résolu laissé identité → mauvaise
  layout GEP/vtable. (Commentaire trompeur corrigé.)
- **B4** `body_remap.rs` : `StringLiteral` fallback identité sur `StringId` (défense asymétrique vs B3).
- **B5** `body_remap.rs`/`generic_template.rs` : slot `MethodId` d'un appel `Method{}` inter-classes
  jamais remappé par nom.
- **B6** (info) `instantiate/mod.rs` : clé de cache = `format!("{args:?}")` (injectivité du `Debug`
  dérivé non garantie structurellement) — smell de robustesse ; clé structurelle dédiée préférable.
