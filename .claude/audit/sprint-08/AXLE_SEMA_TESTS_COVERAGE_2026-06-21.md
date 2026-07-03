# AXLE_SEMA_TESTS_COVERAGE — résiduels ouverts

> Rapport réduit à ses items ouverts (statut 2026-07-04). Les findings
> résolus sont retirés — preuves dans l'historique git de ce fichier.
> Propriétaire naturel : `@tests`.

## Résiduels de couverture unitaire (S3/S4, additifs purs)

1. **`drop_insertion`** : `emit_dec.rs` et `walker_ops.rs` n'ont aucun
   test unitaire propre (le cœur — terminates, returns_fresh,
   handle_stmt, collectors — est couvert). Les deux tripwires
   d'intégration proposés par l'audit (ordre inc-avant-dec sur
   self-assign ; stamp de cleanup présent sur chaque site may-throw)
   ne sont pas dans `crates/axle_sema/src/tests/invariants.rs`.
2. **`ownership::flow`** : E0504/E0505 sont verrouillés par samples
   (via le harnais `EXPECT_ERROR`), mais aucun couple positif/négatif
   unitaire n'existe dans `hir_checks/ownership/flow/`.
3. **`index_signedness`** : `stamp.rs` et `nonneg.rs` sont couverts
   (7 tests chacun) ; `loop_shape.rs`, `call_effects.rs` et
   `strategy.rs` sont à 0 test.
