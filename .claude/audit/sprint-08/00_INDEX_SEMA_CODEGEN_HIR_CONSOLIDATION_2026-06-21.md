# Sprint-08 — clos (tombstone)

> **Campagne** : 21 juin 2026 · **Périmètre** : `crates/axle_sema`,
> `crates/axle_codegen`, `crates/axle_hir`.
> **Volume initial** : 74 rapports, ~439 findings (dont 9 S1).

Consolidation `sema` / `codegen` / `hir` **entièrement traitée**. Les
74 rapports sont résolus et retirés au fil des passes ; les preuves
finding par finding vivent dans l'historique git de ce dossier.

Les trois derniers résiduels sont clos le 2026-07-04 :

- **`assert_well_formed` à l'entrée codegen** — câblé dans
  `compiler/pipeline.rs::compile_module` (debug-only, miroir du check
  de fin de sema).
- **Lookups métadonnées O(M)** — mesurés (`--timings`, mario3d :
  sema 9 ms total, les lookups n'apparaissent pas comme ligne
  distincte) ; indexation déclinée, non justifiée.
- **Couverture unitaire** — livrée : `drop_insertion`
  (`emit_dec` + `walker_ops`) + 2 tripwires d'invariants, couples
  E0504/E0505 dans `ownership/flow`, et `loop_shape` /
  `call_effects` / `alloc_routing::strategy`.

Rien d'ouvert. Ce fichier ne subsiste que comme repère ; il peut être
retiré au prochain nettoyage du dossier `audit/`.
