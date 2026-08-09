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

Ce n'est **pas** une violation de CONV-017 : le watchdog ne compte que les lignes de
production, et ces fichiers passent. C'est un smell de convention, et son coût est de
navigation, pas de correction.

Le cas de `drop_insertion` est déjà inscrit au ledger vivant
(`.claude/roadmap/README.md`, « Sprint-11 remediation », drop audit F7) avec le
découpage proposé — `driver.rs` / `walker.rs`, `mod.rs` gardant le `mod`/`pub use` et
les prédicats partagés. Les autres suivent le même patron quand on les touche.

## 2. Deux conventions de nommage à moitié respectées

- **Le suffixe `_check`** : dans `hir_checks/`, certains modules le portent
  (`exception_check`, `closeable_check`, `range_check`, `async_check`), d'autres non
  (`double_await`, `flow`, `ownership`, `return_type`, `trait_conformance`,
  `type_circuit`). Le dossier dit déjà « check » ; le suffixe est redondant là où il
  est, et son absence ailleurs n'apprend rien. Uniformiser dans un sens ou dans
  l'autre — l'important est qu'un lecteur puisse prédire le nom.
- **`compute` vs `run`** : les analyses exposent tantôt l'un tantôt l'autre, sans que
  le nom dise si la passe mute. La convention utile est « `compute` = analyse
  read-only qui stampe, `run` = transform qui réécrit ». Inscrit au ledger vivant
  (`roadmap/README.md`, S4-002), avec la précision qui compte : un renommage **partiel**
  aggrave la situation, donc les passes hors périmètre doivent bouger dans le même
  geste.
