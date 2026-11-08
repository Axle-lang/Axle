# `editor-lsp/` — ce que l'éditeur pourrait montrer

| Fichier | Objet | Statut |
|---|---|---|
| [`LSP_MEMORY_HOVER_prepared.md`](LSP_MEMORY_HOVER_prepared.md) | hover de tier mémoire sur chaque allocation + inlay hints (`: stack` / `: arena` / `: heap` / `: shared`) | **non construit, prémisses intactes, directement applicable** — le plus près d'être exécuté de tout ce dossier |

Le plan est écrit pour être appliqué sans re-vérifier : six petites éditions dans trois fichiers
existants, un module neuf, un fichier de tests. Il ne demande **aucun** changement de HIR, de sema
ni de capacités du serveur : le tier est déjà stampé (`alloc_routing`), l'éditeur le lit.

## Où il se raccorde ailleurs

C'est le **cas dégénéré** de l'analyse de ressources de
[`../resource-audit/`](../resource-audit/README.md) : un site, un tier, aucune plage. Le livrer
d'abord ne perd rien à ce plan, qui en fait sa tranche P3a. Le jour où l'analyse de coût existe,
le hover gagne une ligne (« `≤ 8·n + 16` octets »), sans changer de forme.

Les extensions volontairement hors périmètre (CodeLens « N allocations », modificateurs de jetons
sémantiques, cache incrémental) relèvent de la feuille de route LSP : `.claude/roadmap/lsp-roadmap.md`.
