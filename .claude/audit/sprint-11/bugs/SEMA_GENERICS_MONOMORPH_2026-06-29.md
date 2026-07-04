# Bugs — Monomorphisation générique — reliquat

Doc drifts B3/B7 corrigés. Living état : `.claude/roadmap/remaining.md` §0.05.

## Ouvert — famille « fallback identité silencieux » (durcissement noisy-fail différé)

Tous **latents-inatteignables** aujourd'hui (les collections n'appellent que leurs propres
méthodes + builtins ; le collecteur build-side est exhaustif). Le design encode une
miscompilation silencieuse au lieu d'un échec bruyant en cas de drift metadata / classe mixte.
Fix commun : remplacer chaque `unwrap_or(id)` / drop d'entrée non résolue par un
`SemanticError` interne propagé (miroir du guard `unportable` du collecteur).

- **B1** `instantiate/mod.rs` : `filter_map` compacte le `Vec` de méthodes → décalage `MethodId`
  → mis-dispatch/corruption ABI si un `clone_method_for_instance` échoue (classe mixte natif-mangle-faillible).
  Contraste : la synthèse corrige par nom (`remap_template_method_slots`), l'instanciation compacte.
- **B2** `generic_template.rs`/`body_remap.rs` : `FunctionId` non résolu laissé identité (free-fn /
  `SuperCall.base_ctor` / `CoroCreate.resume`) → mauvaise fonction appelée.
- **B3** `body_remap.rs` : `map_tid` `unwrap_or(id)` → `TypeId` non résolu laissé identité → mauvaise
  layout GEP/vtable. (Commentaire trompeur corrigé.)
- **B4** `body_remap.rs` : `StringLiteral` fallback identité sur `StringId` (défense asymétrique vs B3).
- **B5** `body_remap.rs`/`generic_template.rs` : slot `MethodId` d'un appel `Method{}` inter-classes
  jamais remappé par nom.
- **B6** (info) `instantiate/mod.rs` : clé de cache = `format!("{args:?}")` (injectivité du `Debug`
  dérivé non garantie structurellement) — smell de robustesse ; clé structurelle dédiée préférable.
