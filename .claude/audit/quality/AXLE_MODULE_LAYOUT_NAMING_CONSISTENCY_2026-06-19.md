# Organisation des modules & cohérence de nommage — `sema` / `codegen`

> **Campagne** : 19 juin 2026. **Reste ouvert vérifié contre l'arbre le 9 août 2026.**
> **Sévérité** : maintenabilité / navigation — basse.

La profondeur d'arborescence n'est pas un défaut : le découpage thématique profond est
ce que la constitution demande (CONV-018), et la crainte des chaînes `super::super::super`
ne s'est pas matérialisée — deux occurrences dans tout sema+codegen. Rien à faire de
ce côté.

Ce qui reste tient en deux inconsistances de convention, l'une structurelle, l'autre
cosmétique.

---

## 1. Des `mod.rs` qui portent la logique au lieu de la carte

La convention lisible est : `mod.rs` = doc du sous-arbre, `mod`/`pub use`, au plus le
point d'entrée qui délègue ; la mécanique vit dans des fichiers nommés. Plusieurs
`mod.rs` de `hir_passes` / `hir_analyses` font l'inverse — ouvrir
`drop_insertion/mod.rs` en cherchant la carte du sous-module donne le walker et
`rewrite_function`.

Le watchdog ne compte que les lignes de production, mais `drop_insertion/mod.rs`
en porte **855** (2090 au total, le module de test ouvrant à `:856`) : il ne passe
pas le cap de 450, il en est **exempté** par l'`ORGANIC_ALLOWLIST` de
`axle_internal_lint` `file-too-long`. Le smell est donc de convention *et* de longueur, mais
son coût reste de navigation.

Le cas de `drop_insertion` est déjà inscrit au ledger vivant
(`.claude/roadmap/reference.md:342`, drop audit F7) avec le découpage proposé —
`driver.rs` / `walker.rs`, `mod.rs` gardant le `mod`/`pub use` et les prédicats
partagés. L'entrée du ledger annonce « ≈407 lignes de production » : c'est le
chiffre à corriger là-bas. Les autres suivent le même patron quand on les touche.

## 2. Deux conventions de nommage à moitié respectées

- **Le suffixe `_check`** : dans `hir_checks/`, quatre modules le portent
  (`exception_check`, `closeable_check`, `range_check`, `async_check`) et dix-huit
  non (`double_await`, `flow`, `ownership`, `return_type`, `trait_conformance`,
  `type_circuit`, `closure_capture`, `enum_payload`, …). Le dossier dit déjà
  « check » ; le suffixe est redondant là où il
  est, et son absence ailleurs n'apprend rien. Uniformiser dans un sens ou dans
  l'autre — l'important est qu'un lecteur puisse prédire le nom.
- **`compute` vs `run`** : les analyses exposent tantôt l'un tantôt l'autre, sans que
  le nom dise si la passe mute. La convention utile est « `compute` = analyse
  read-only qui stampe, `run` = transform qui réécrit ». Le partage actuel dans
  `hir_analyses/` est de dix `compute*` contre quarante-six `run*`. Inscrit au
  ledger vivant (`.claude/roadmap/reference.md:332`, S4-002), avec la précision qui
  compte : un renommage **partiel** aggrave la situation, donc les passes hors
  périmètre doivent bouger dans le même geste.
