# `sema-analyses/` — les décideurs des analyses de sema

| Plan | Ce qu'il tranche | Statut |
|---|---|---|
| [`2026-11-18-callee-writes-and-schema-bundle.md`](2026-11-18-callee-writes-and-schema-bundle.md) | une réponse graduée à « cet appel écrit-il la mémoire de l'appelant », et le lot qui change le format sérialisé du HIR (`may_throw` porté une fois, provenance des verdicts de bornes, faits recalculés après les réécritures) | en cours d'exécution |

À lire d'abord : la ligne de statut du plan, puis le ledger (`refactor.md` §717, §718) pour ce
qui reste. Les inventaires qui l'ont motivé sont dans
[`../../decisions/2026-11-18-deciders-hir-analyses.md`](../../decisions/2026-11-18-deciders-hir-analyses.md).
