# `agent-tooling/` — un compilateur qu'un agent peut interroger

> **Le serveur existe ; ces trois documents disent ce qu'il lui reste à devenir.** Le dépôt
> sert déjà des agents par `crates/7-dev/axle_mcp` (catalogue publié par `tools::list_json`).
> Les trois specs ci-dessous se recouvrent, et **aucune décision n'a tranché** laquelle
> gouverne. Les lire dans le désordre fait construire une capacité aux deux endroits.

## Les plans

| Fichier | Objet | Statut |
|---|---|---|
| [`AXLE_MCP_SERVER_FEATURE_SPEC_2026-06-19.md`](AXLE_MCP_SERVER_FEATURE_SPEC_2026-06-19.md) | le **reste** de la spec du serveur MCP (axiomes, familles non construites) | le serveur existe ; A3 (honnêteté de la toolchain) et A4 (plafond, timeout, bac à sable) sont construits ; A2 (empreinte déterministe) et ce qui en dépend, non |
| [`AXLE_LLM_TOOLING_SPEC.md`](AXLE_LLM_TOOLING_SPEC.md) | sous-commandes `axle` d'analyse sémantique pour agents (`ownership`, `escape`, `exceptions`, `simd`…) | draft ; **aucune commande n'existe** ; le serveur sert déjà, pour une seule source, les pendants de `axle_own`, `axle_why`, `axle_facts` |
| [`AXLE_PROJECT_INTELLIGENCE_SPEC.md`](AXLE_PROJECT_INTELLIGENCE_SPEC.md) | l'environnement LLM-first complet : graphe de projet, index (Findery), garde d'architecture, mémoire documentaire, familles d'outils | proposition de direction ; **se déclare le consolidant** de la spec précédente |

## Qui recouvre quoi

| Capacité | MCP (spec serveur) | Sous-commande (spec LLM) | Intelligence de projet |
|---|---|---|---|
| compiler, vérifier, exécuter, comparer | construit | — | « réutiliser et étendre » |
| décisions du compilateur (`why`, `own`, `facts`) | construit, **une source** | proposé, vue par projet | `analysis.*` |
| vue **par projet** et par signature | non | proposé (`--summary`, `--from main`) | `project.*`, `symbol.*`, `graph.*` |
| recherche, API, docs, idiomes | non construit | proposé | `knowledge.*`, `docs.*` |
| mémoire / CPU d'un programme | **non** | non | cite `analyze_memory` et `runtime.profiling` sans les concevoir → [`../resource-audit/`](../resource-audit/README.md) |
| garde d'architecture, impact, what-if | non | non | proposé |

La spec d'intelligence de projet est la plus large ; elle dit elle-même qu'elle consolide la
spec LLM. Si c'est vrai, la spec LLM devient une annexe (ses commandes, ses formats) et ne
doit plus être reprise seule.

## La question qui précède la reprise

*Cette famille est-elle une sous-commande de `axle` ou un outil MCP ?* C'est une décision de
produit : elle va dans [`../../decisions/README.md`](../../decisions/README.md) le jour où
elle est prise. Le ledger la porte comme `§234`, avec la proposition `§X1` (un registre
d'outils, deux façades, une projection de la même fonction `Query -> Report`).

## Ordre de lecture

**Cette page → la spec serveur (ce qui reste) → l'intelligence de projet (la direction) → la
spec LLM (les commandes)**, en gardant en tête que les deux dernières se chevauchent.
