# 06 — Phases, gardes, crates, risques, décisions ouvertes

## L'ordre, et pourquoi cet ordre

Chaque phase est **livrable seule** et laisse l'arbre vert. L'ordre suit une règle : *une
mesure qui ment empoisonne tout ce qui la lit*. On corrige donc d'abord ce qui fausse la
mesure, puis on rend la mesure lisible, puis on ajoute l'analyse qui la contrôle.

| Phase | Contenu | Prérequis | Garde (rouge sans le correctif) |
|---|---|---|---|
| **P0** | Les défauts qui faussent la mesure : `--features` appliqué (§489), dump écrit sous Windows sur échéance (§490), pile d'ombre réparée au `catch` (§491), allocations de la staticlib comptées (§42, §493.1) | — | test d'intégration d'échéance exigeant « where the time went » sur toutes les plateformes ; échantillon `catch` puis appel ; `frees == allocs` redevenu un gate sur le corpus marqué |
| **P1** | Crate `axle_profile` : `Report`, lecture du dump et de la table, repliement, rendus ASCII et JSON ; `axle profile --format` ; l'outil MCP `axle_profile` en mode **dynamique simple** (build avec hooks en processus, exécution sous plafonds) | P0 | les rendus sont des fonctions pures : un test par vue sur un `Report` figé, et un test de **parité** CLI ↔ MCP sur le même dump (§X1) |
| **P2** | Dump `axle-profile 2` : site (M2), série et pic (M3), pile native (M5), `hook_ns` (M6) ; vues `memory`, `timeline`, `peak`, `leaks`, `at=` | P1 | un échantillon dont le pic est connu : la vue `peak` nomme le bon site ; un échantillon qui fuit : `leaks` contient son site et sa pile |
| **P3a** | **Tranche minimale statique** : le tier de chaque allocation, par site, lu depuis les stamps (aucune plage). C'est la première étape de §X12 et le cas dégénéré du hover LSP | — (indépendante de P1) | le hover et `axle_cost mode=sites` rendent le même tier que `alloc_routing` pour tous les échantillons de `compile_pass/` |
| **P3b** | L'analyse de ressources : comptes `Poly`, boucles, plages `lo/hi`, vie des blocs, résumés par fonction, appels directs, `CostBlocker`, `assume` ; `axle_cost` complet | P3a, bump du blob (résumés stdlib) | oracle de P4 ; test de chaque règle de transfert, y compris le refus |
| **P4** | **L'oracle** : confinement de la mesure dans la plage sur le corpus marqué, non-vacuité (cliquet), mutation de l'analyse, invariance `calls` sous `-O0…-O3` | P2, P3b | la mutation (retirer le facteur de boucle) doit rendre la garde rouge — sans cela, la garde ne compte pas |
| **P5** | Compteurs d'exécution (M4) et `axle_listing` ; le travail statique `W` ; `axle_matrix stage=cost\|profile` | P2, P3b | un échantillon où le compte d'une ligne est connu ; la grille affiche le delta `-O0` contre `-O3` |
| **P6** | Entrées générées : harnais, générateurs typés, balayage, ajustement ; la recherche du pire cas | P1, P4 | un échantillon de complexité connue (linéaire, `n log n`, quadratique) classé correctement, et le mesuré contenu dans la plage statique |
| **P7** | Conteneurs et natifs : résumé géométrique de `ArrayList`, fichier de coûts des natifs, attribution par métadonnée `!axle.node` à `-O3` (optionnelle) | P3b | l'IR optimisé sans métadonnée est instruction pour instruction celui du build non annoté |

P3a est volontairement **indépendante** : elle livre de la valeur (le hover de tier, déjà
prêt) sans attendre le reste, et elle ne coûte rien à l'analyse complète, dont elle est le
premier étage.

## Les crates et la frontière des couches

Aujourd'hui le repliement du dump et son rendu vivent dans `axle_cli` ; le superviseur dans
`axle_bench`, qui n'a **par conception** aucune dépendance Axle interne ; `axle_mcp` ne lie ni
l'un ni l'autre. Trois façades ne peuvent pas partager du code qu'aucune d'elles ne possède.

**Proposition : une crate `axle_profile`**, dans `6-tools/`, qui porte :

- les types (`Report`, `Profile`, `FunctionTable`, `Measure`) ;
- la lecture du dump et de la table ;
- le repliement et le classement ;
- les rendus (ASCII, JSON, SVG via le rendu existant).

Elle ne lance rien, ne lit aucun processus, n'a aucune dépendance de compilateur au-delà du
vocabulaire de `axle_common`. `axle_cli`, `axle_bench` (pour décrire un rapport) et `axle_mcp`
en dépendent ; aucune flèche ne monte.

Coût de la décision, à payer en connaissance de cause : le dépôt dit « 26 crates » en
plusieurs endroits (`CLAUDE.md`, `ARCHITECTURE.md`, la page de disposition des crates, le
README des docs, des watchdogs qui énumèrent les crates). Une crate de plus déplace tous ces
nombres, et la vérification de couches (`check_layers.sh`) doit la connaître. L'alternative —
loger le code dans `axle_cli` et le faire lier par `axle_mcp` — tire tout le binaire dans le
serveur et inverse la règle « rien de `7-dev/` n'est une dépendance de `6-tools/` » dans le
mauvais sens pour le jour où `axle_cli` voudrait en dépendre. **Recommandation** : la crate.

Le reste suit les couches existantes :

| Pièce | Crate | Couche |
|---|---|---|
| analyse de coût (`hir_analyses/cost/`) | `axle_sema` | L2 |
| types de coût (`Poly` réutilisé, `Range`, `CostBlocker` dans le vocabulaire de décision) | `axle_hir` (vocabulaire) et `axle_sema_kernel` (algèbre) | L1 / L0 |
| porte `type_sizes`, émission des sites et des compteurs | `axle_codegen` (+ le noyau pour la mécanique brute d'inkwell) | L3 |
| constantes partagées (chunk d'arène, en-tête `Shared`, pile par défaut, modèle de poids) | `axle_common::limits` et `axle_common::cost_model` | L1 |
| portes qui comptent, dump v2, série, pic | `axle_runtime` | L3 |
| outils `axle_cost`, `axle_profile`, `axle_listing`, `axle_matrix` étendu | `axle_mcp` | L4 / 7-dev |

## Ce qu'il faut documenter dans la même livraison (CONV-035)

- `.claude/docs/overview/profiler.md` (existe) : passer de « le profileur instrumenté » à la
  chaîne complète ; ses lignes `Limits / Uncabled` se ferment une à une avec P0.
- `.claude/docs/overview/introspection.md` : les trois nouveaux outils et la vue `listing`.
- `.claude/docs/sema/analyses/` : une page de l'analyse de ressources (ses règles de
  transfert, ses `CostBlocker`, sa politique de sûreté), liée depuis l'index des analyses.
- `.claude/docs/runtime/modules/memory.md` : les portes comptées.
- `docs/src/toolchain/cli.md` : `--format`, les vues, les plafonds.
- `CHANGELOG.md` : `Added` pour chaque surface visible de l'utilisateur ; `Fixed` pour P0.
- Le ledger : chaque entrée §489–§495 qu'une phase ferme **disparaît** ; §492 disparaît avec P1.

## Les risques, par ordre de gravité

| Risque | Pourquoi | Parade |
|---|---|---|
| **Une plage fausse lue avec confiance** | un agent fait confiance au nombre ; une borne trop basse est pire que pas de borne | l'oracle (P4) en CI ; `unknown` plutôt qu'un chiffre non prouvé ; `loose` marqué ; chaque transfert est sûr ou `Top` |
| **L'instrument modifie le programme** | les compteurs interdisent la vectorisation ; les hooks changent l'inlining | `perturbation` dans le rapport, compteurs `off` par défaut, restriction à des fonctions nommées |
| **Plages inutilement larges** | `[0, +∞)` est sûr et inutile | cliquet de non-vacuité sur le corpus ; la largeur est un résultat suivi, pas une honte |
| **Dérive de `sizeof`** | une seconde table de tailles diverge de la structure émise | aucune taille côté sema ; une seule porte (`AbiLayout`) |
| **Table indexée par `HirNodeId`** | les ids de nœud ne sont pas un index sûr (re-matérialisation, id 0) | stockage par fonction ; le nœud est une donnée, pas une clé |
| **Le blob de stdlib** | bincode positionnel : un champ de plus sans bump = mauvais décodage | bump de `CURRENT_SCHEMA_VERSION`, entrée de `METADATA_VERSIONS.md`, `PINNED_SCHEMA_VERSION` |
| **Coût de compilation** | l'analyse tourne sur tout le programme | opt-in par `AnalyzeOptions`, jamais dans `axle build` par défaut ; rangée `Optimise` |
| **Machine gelée par un balayage** | une exécution qui alloue sans borne | plafond mémoire obligatoire, objet Job / `RLIMIT_AS`, défaut bas |
| **Non-déterminisme** | threads, pic, temps | champs murals isolés, `nondeterministic` dans le rapport, oracle sur totaux seulement |
| **Trois façades qui divergent** | §234 | un `Report`, des rendus purs, un test de parité |
| **LLVM retire des allocations** | la mesure optimisée tombe sous la borne basse | l'oracle se mesure à `-O0` ; l'écart `-O0` / `-O3` est rapporté comme le gain de LLVM |

## Ce que ce plan refuse

- **Affirmer un Big-O.** Un ajustement est `empirical_estimate`, avec la plage où il a été fait.
- **Un verdict sur le temps mural.** Il est dans le rapport, jamais dans `verdict`.
- **Corriger automatiquement.** L'outil dit où et pourquoi (`what_would_unblock`), il ne réécrit rien.
- **Une taille calculée en sema.** Un seul `sizeof`.
- **Un deuxième ordonnanceur ou un registre d'attributs.** Les passes passent par la table existante ; les coûts des natifs sont des **données**, pas une annotation de langage.
- **Reconstruire l'index de projet.** Les graphes d'appel et de dépendances relèvent de la spécification d'intelligence de projet ; ce plan y apporte les familles `analyze_memory` et `profile`, qui y sont nommées sans conception.

## Les décisions qui reviennent à l'utilisateur

1. **Une crate `axle_profile` de plus (27), ou le code dans `axle_cli` ?** Recommandation : la crate.
2. **Composition du harnais** : accepter pour l'instant « le source n'a pas de `main` », ou ouvrir
   une porte d'AST pour retirer `main` et injecter le harnais ?
3. **`!axle.node` à `-O3`** : accepte-t-on une compilation d'inspection dont l'IR diffère du
   build livré (avec la garde de P7), ou s'arrête-t-on au niveau fonction ?
4. **Fichier de coûts des natifs** : un fichier de données par module (recommandé), ou attendre le
   moteur d'annotations ?
5. **Où vit le seuil du plafond mémoire par défaut** (1 GiB proposé) : dans l'outil, ou dans la
   configuration du serveur ?
6. **Familles ou noms plats** pour le serveur MCP : ce plan garde `axle_*` ; l'adoption des
   familles de la spécification d'intelligence de projet renomme quatre outils.
7. **Le niveau d'ambition de `worst`** : se limiter au pire cas *statique* (la chaîne la plus
   coûteuse du graphe d'appels), ou inclure la recherche guidée par compteurs de P6.

## Critère d'acceptation, côté agent

« Aussi utile que lire de l'IR » se mesure. Cinq questions, chacune répondue par **un appel**
et moins de 2 000 jetons de sortie, sur un programme qu'aucun des deux n'a vu :

1. Quels sites de cette fonction peuvent allouer plus de 1 MiB, et pour quelle valeur de `n` ?
2. Cette fonction fuit-elle, et combien au plus ?
3. Quel est le pic de cette exécution, et qui le tient ?
4. Pourquoi cette boucle chaude alloue-t-elle ?
5. Qu'est-ce que `-O3` a retiré de cette fonction ?

Le protocole est celui des suites d'évaluation d'agents de §X13 : mêmes questions, une fois par
lecture d'IR et une fois par l'outil, jugées sur la justesse et le coût en jetons. Si l'outil
ne bat pas la lecture d'IR sur la justesse et sur le coût, le plan n'a pas atteint son but.
