# Index — Campagne de consolidation `sema` / `codegen` / `hir` (sprint-08)

> **Campagne** : 21 juin 2026 · **Périmètre** : `crates/axle_sema`,
> `crates/axle_codegen`, `crates/axle_hir`.
> **Volume initial** : 74 rapports, ~439 findings (dont 9 S1).

## État

Le sprint est **clos**. Les 74 rapports d'origine sont traités et
retirés au fil des passes (l'historique git de ce dossier porte les
preuves finding par finding) ; la dernière vague — chaînage OO des
destructeurs, SSOT `self_ptr`, `module.verify()` sur tous les chemins
d'émission, `HirLoopMeta`, dettes de tests — a fermé les 16 derniers.

Ne subsistent que **3 fiches de résiduels** non bloquants, chacune
réduite à ses seuls items ouverts :

| Fiche | Résiduel | Nature |
|---|---|---|
| `AXLE_HIR_PROGRAM_IDTABLE_FREEZE` | `assert_well_formed` non appelé à l'entrée codegen | Décision à prendre (1 ligne debug-only, ou acter le filet sema-seul) |
| `AXLE_HIR_STDLIB_METADATA_SERDE` | Lookups métadonnées O(M) | Perf S4 — mesurer via `--timings` avant d'indexer |
| `AXLE_SEMA_TESTS_COVERAGE` | Couverture unitaire (drop_insertion/emit_dec, flow E0504-05, index_signedness annexes) | Dette de tests additive, pour `@tests` |

Sévérités : **S1** crash / sûreté-mémoire · **S2** drift de contrat ou
miscompile latent · **S3** convention / dette de test · **S4** info /
cosmétique.
