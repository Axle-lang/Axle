# AXLE_HIR_PROGRAM_IDTABLE_FREEZE — résiduel ouvert

> Rapport réduit à son seul item ouvert (statut 2026-07-04). Les 6
> autres findings sont résolus et retirés — preuves dans l'historique
> git de ce fichier.

## F2b — `assert_well_formed` n'est pas appelé côté codegen (S4, décision à prendre)

Le filet debug de densité des tables id-adressées (`HirProgram::assert_well_formed`)
est appelé en fin de sema (`orchestrate.rs:333`, debug-only). Aucun appel
symétrique à l'entrée de codegen (`compile_to_ir` / `prepare_user_module`) :
un `HirProgram` construit ou muté hors du pipeline sema (tests, futurs
consommateurs) entrerait en codegen sans re-vérification.

**Décision à prendre** : ajouter l'appel debug-only à l'entrée codegen
(coût nul en release), ou acter que le seul producteur légitime est le
pipeline sema et que le filet d'entrée est superflu. Rayon : 1 ligne +
1 phrase de doc, côté `axle_codegen`.
