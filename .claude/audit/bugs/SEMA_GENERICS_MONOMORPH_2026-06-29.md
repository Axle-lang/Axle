# Bugs — Monomorphisation générique — reliquat

**Campagne** : 29 juin 2026. Living état : `.claude/roadmap/bugs.md` §0.05.

## Ouvert — famille « fallback identité silencieux » (durcissement noisy-fail)

`remap_stdlib_body` (`crates/2-sema/axle_sema/src/hir_builder/stdlib_class/body_remap.rs:53-102`)
échoue bruyamment sur un `FunctionId` ou un `StringId` absent de la map — il
enregistre un `IdDrift` et le caller le remonte en `Err`. Deux fallbacks
identité restent, et ils sont sur le chemin **user-facing** (remap de toute
collection utilisée dans du code user, pas seulement le build stdlib) : leur
durcissement dépend de la **complétude** de la map d'ids (l'invariant
« collecteur exhaustif » du commentaire du module) — subtil et non-local. Un
durcissement erroné casserait l'usage user de collections dans des cas que le
corpus (11 samples) ne couvre pas forcément. À faire après une analyse dédiée
de la construction de `type_map`/`fn_map`/`string_map`, pas dans une passe
balayage.

Tous **latents-inatteignables** aujourd'hui (collections n'appellent que leurs
propres méthodes + builtins ; collecteur build-side exhaustif). Les résiduels :

- **B3** `body_remap.rs:71` : `map_tid` `unwrap_or(id)` → `TypeId` non résolu laissé identité →
  mauvaise layout GEP/vtable. Délibéré et commenté (`build_type_map` laisse tomber les noms
  qu'il ne résout pas ; l'assignabilité / la bonne-formation sont le backstop en aval) —
  c'est ce backstop qui reste à attester, pas le fallback à retirer à l'aveugle.
- **B5** `generic_template.rs:186-258` / `body_remap.rs:105-124` : `MethodSlotRemapper` ne
  remappe un slot `MethodId` que sur `*class == self.class` ; un appel `Method{}` **inter-classes**
  garde le slot du build stdlib, et un slot sans contrepartie user (`Some(None)`) est laissé
  identité sans un mot. Sound tant que les bodies portés n'appellent que leurs propres méthodes.
- **B6** (info) `instantiate/mod.rs:88` : clé de cache = `format!("{args:?}")` (injectivité du `Debug`
  dérivé non garantie structurellement) — smell de robustesse ; clé structurelle dédiée préférable.
