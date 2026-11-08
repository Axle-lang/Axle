# `build-and-testing/` — compiler plus vite, éprouver plus fort

| Fichier | Objet | Statut |
|---|---|---|
| [`INCREMENTAL_BUILD_18_05_2026.md`](INCREMENTAL_BUILD_18_05_2026.md) | système de queries à granularité `FunctionId` (empreintes, invalidation rouge/vert, cache disque) | une **première tranche grossière existe** (`axle build --incremental`, un cache d'artefact entier) ; la granularité fine, non. Suivi ledger `§15.2` |
| [`FUZZING_18_05_2026.md`](FUZZING_18_05_2026.md) | générateurs structurés (`ast_gen` / `hir_gen` / `ty_gen`), différentiel `-O0` contre `-O3`, scripts de triage, couverture du catalogue d'invariants | les cibles octet-à-octet et les deux oracles de kernel tournent ; les quatre pièces de ce plan, non. Suivi ledger `§15.3` |

Les deux ont des dates dans leur nom ; ils les gardent tant que le ledger les cite.

## Ce qui les relie à `resource-audit/`

- Les **générateurs typés** de `FUZZING` (§1) et ceux des entrées générées de
  [`../resource-audit/05-entrees-et-oracle.md`](../resource-audit/05-entrees-et-oracle.md) sont le
  même besoin — construire une valeur d'un type donné. Les écrire une fois.
- Le **différentiel `-O0` contre `-O3`** de `FUZZING` (§2) est un cousin de l'invariance des
  compteurs de l'oracle : `calls` doit être égal à tous les niveaux.
- Le build incrémental réduit le coût d'un balayage de tailles (un programme recompilé par taille
  si la taille est compilée en dur ; l'évité si elle arrive par `argv`, comme le plan le propose).
