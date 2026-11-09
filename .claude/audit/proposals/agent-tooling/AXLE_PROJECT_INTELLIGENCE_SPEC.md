# Axle Project Intelligence

## Spécification d'architecture --- environnement de développement LLM-first

> **Statut :** nouvelle spécification de conception, consolidant
> l'ancienne `AXLE_LLM_TOOLING_SPEC.md`, les échanges sur Findery /
> Graphify et la vision d'Axle comme langage et environnement conçus
> pour le développement assisté par IA.
>
> **Nature :** document de direction technique et de conception. Les
> composants, protocoles et outils décrits ici sont des propositions,
> pas des fonctionnalités réputées déjà implémentées.
>
> **Cible primaire :** agents de développement (Claude Code, Codex, IDE
> agents, autres clients MCP). **Cible secondaire :** développeurs
> humains, outils CLI, IDE et services d'analyse.
>
> **Principe directeur :** déplacer le travail mécanique de
> compréhension du code vers des analyses déterministes, puis donner aux
> modèles un contexte structuré, vérifiable, compact et exploitable.

------------------------------------------------------------------------

# 1. Vision

Axle ne doit pas seulement être un langage compilé avec un MCP
permettant de lancer des compilations ou des programmes. Il doit
progressivement devenir un environnement dans lequel un agent peut
**comprendre un projet, raisonner sur son architecture, planifier une
modification, l'implémenter, la vérifier et maintenir les connaissances
du projet à jour**.

Cette ambition repose sur la combinaison de cinq capacités :

1.  **Compréhension structurelle** --- connaître les fichiers, symboles,
    types, appels, imports et relations entre composants.
2.  **Compréhension sémantique** --- exploiter les informations résolues
    par le compilateur : types, cibles d'appel, ownership, escape
    analysis, exceptions, async, SIMD et autres propriétés propres à
    Axle.
3.  **Connaissance architecturale** --- représenter les couches,
    responsabilités, contraintes, décisions, conventions et dépendances
    autorisées.
4.  **Contexte documentaire** --- relier le code aux docs,
    spécifications, décisions, skills, templates, exemples et
    historiques de conception.
5.  **Vérification et expérimentation** --- analyser l'impact, vérifier
    les invariants, compiler, exécuter et comparer des variantes dans un
    environnement contrôlé.

Le résultat recherché n'est pas un « chatbot qui connaît le code ».
C'est un **système d'intelligence de projet** qui expose aux agents les
faits et les outils nécessaires pour travailler correctement.

## 1.1 Le principe fondamental : les machines ne doivent pas redécouvrir ce que les outils savent déjà

Un LLM ne devrait pas avoir à parcourir des centaines de fichiers pour
reconstruire un graphe d'appels, compter les dépendances, retrouver les
implémentations d'un trait ou déterminer quelles couches dépendent d'un
module.

Ces opérations doivent être effectuées par des outils déterministes,
puis exposées sous une forme exploitable par les agents.

-   Le compilateur établit les faits sémantiques qu'il connaît.
-   Les analyseurs construisent les relations et les métriques.
-   Le graphe relie les entités.
-   Le moteur de connaissances retrouve les documents pertinents.
-   Le moteur architectural vérifie les règles explicites.
-   Le LLM interprète, conçoit, explique et propose des changements.

**Le LLM doit consacrer ses tokens au raisonnement, pas à refaire le
travail d'un indexeur, d'un compilateur ou d'un algorithme de graphe.**

## 1.2 Un langage lisible par les machines n'est pas nécessairement un langage verbeux

L'objectif n'est pas d'imposer des commentaires partout ni de multiplier
les mots-clés du langage.

Un langage adapté aux agents doit surtout être :

-   explicite dans ses sémantiques ;
-   déterministe dans ses règles ;
-   introspectable par des interfaces stables ;
-   accompagné d'informations de types et de contrats fiables ;
-   cohérent dans ses abstractions et ses conventions ;
-   capable d'exposer ses décisions de compilation et d'analyse.

La documentation humaine reste importante, mais elle ne doit pas servir
de substitut aux faits que le compilateur peut fournir automatiquement.

------------------------------------------------------------------------

# 2. Périmètre et responsabilités

Le système doit distinguer les responsabilités de trois éléments
complémentaires.

## 2.1 Le compilateur Axle : source de vérité sémantique

Le compilateur est la source la plus fiable pour les faits propres à
Axle :

-   déclarations et symboles résolus ;
-   types et signatures effectives ;
-   cibles d'appels résolues ;
-   implémentations de traits et dispatch lorsque résolus ;
-   ownership, emprunts et mouvements ;
-   décisions d'escape analysis et placement mémoire ;
-   propagation des erreurs / exceptions ;
-   frontières async et points de suspension ;
-   informations de génération de code et vectorisation lorsqu'elles
    sont disponibles ;
-   diagnostics et invariants vérifiés.

Le compilateur ne doit pas dépendre d'un LLM, d'un service distant ou
d'une clé API pour produire ces informations.

## 2.2 Findery : index et moteur de connaissance transversal

Findery apporte une capacité complémentaire :

-   indexation incrémentale des fichiers ;
-   recherche lexicale BM25 et vectorielle ;
-   fusion hybride des résultats ;
-   récupération de passages et de documents ;
-   liens entre code, documentation et autres ressources ;
-   recherche de contexte pour les agents.

Findery ne doit pas devenir une seconde implémentation du compilateur
Axle. Pour le code Axle, il doit consommer les faits sémantiques fournis
par le compilateur. Pour les langages et ressources sans compilateur
Axle, il peut s'appuyer sur des parsers, Tree-sitter ou des extracteurs
spécialisés, avec un niveau de confiance explicitement inférieur ou
différent.

Le graphe et la recherche hybride sont complémentaires :

-   la recherche vectorielle retrouve des éléments conceptuellement
    proches ;
-   BM25 retrouve les termes exacts ;
-   le graphe établit les relations structurelles et sémantiques ;
-   le moteur de contexte assemble les résultats utiles à une tâche.

Aucun de ces mécanismes ne remplace les autres.

## 2.3 MCP / API / CLI : interfaces d'accès

Le MCP est une interface destinée aux agents. Il expose des opérations
ciblées et composables, sans obliger les clients à connaître les
structures internes du compilateur ou de Findery.

La CLI reste utile pour les humains, les scripts, les pipelines Unix et
le débogage. Une capacité ne doit pas être implémentée deux fois
uniquement parce qu'elle est accessible depuis deux interfaces : les
commandes CLI et les outils MCP doivent appeler les mêmes services
métier.

Le serveur MCP existant (`crates/7-dev/axle_mcp/`) expose déjà des
familles telles que `health`, `sandbox`, `compile`, `ir`, ainsi que
`axle_facts`, `axle_verify` et `axle_matrix`. Les nouvelles capacités
doivent s'intégrer à cette base et clarifier le recouvrement avec les
familles `search.*`, `api.*` et `docs.*` prévues dans les spécifications
antérieures.

------------------------------------------------------------------------

# 3. Modèle de connaissance du projet

Le système doit maintenir une représentation unifiée du projet. Cette
représentation ne doit pas être réduite à un graphe d'appels.

## 3.1 Entités --- les nœuds

Le modèle doit pouvoir représenter au minimum les catégories suivantes.

  Catégorie      Exemples d'entités
  -------------- -----------------------------------------------------------
  Projet         workspace, package, crate, application
  Architecture   couche, domaine, sous-système, composant
  Fichier        fichier source, configuration, documentation, test
  Symbole        fonction, méthode, classe, struct, enum, trait, constante
  Type           type primitif, type composé, alias, type générique
  Exécution      entry point, tâche async, test, benchmark
  Mémoire        allocation, région, arena, ressource partagée
  Contrat        précondition, postcondition, invariant, contrainte
  Connaissance   document, décision, convention, skill, template
  Qualité        diagnostic, violation, dette, métrique
  Historique     commit, changement sémantique, révision d'architecture

Chaque entité doit disposer d'un identifiant stable autant que possible,
d'un type explicite et de références vers ses sources.

## 3.2 Relations --- les arêtes

Le graphe doit représenter les relations directes et permettre de
calculer les relations indirectes par parcours.

### Relations de code

-   `DEFINES` --- un fichier ou module définit un symbole ;
-   `DECLARES` --- un type déclare un champ ou une méthode ;
-   `CALLS` --- une fonction appelle une autre fonction ;
-   `IMPORTS` --- un module importe un autre module ;
-   `USES_TYPE` --- un symbole utilise un type ;
-   `RETURNS` --- une fonction retourne un type ;
-   `ACCEPTS` --- une fonction accepte un type en paramètre ;
-   `INHERITS` --- une classe hérite d'une autre ;
-   `IMPLEMENTS` --- un type implémente un trait ;
-   `OVERRIDES` --- une méthode redéfinit une méthode ;
-   `INSTANTIATES` --- un symbole instancie un type ;
-   `READS` / `WRITES` --- un composant lit ou modifie une ressource ;
-   `ALLOCATES` --- un symbole réalise ou déclenche une allocation ;
-   `CAPTURES` --- une closure capture une valeur ;
-   `SPAWNS` / `AWAITS` --- relations entre tâches async ;
-   `THROWS` / `CATCHES` / `PROPAGATES` --- flux d'erreurs ;
-   `TESTED_BY` --- un symbole est couvert ou exercé par un test ;
-   `BENCHMARKED_BY` --- un symbole est mesuré par un benchmark.

### Relations architecturales

-   `BELONGS_TO` --- une entité appartient à une couche ou un composant
    ;
-   `DEPENDS_ON` --- un composant dépend d'un autre ;
-   `ALLOWED_TO_DEPEND_ON` --- dépendance autorisée par une règle ;
-   `FORBIDDEN_TO_DEPEND_ON` --- dépendance interdite ;
-   `IMPLEMENTS_CONTRACT` --- un composant satisfait un contrat ;
-   `VIOLATES_RULE` --- une entité viole une règle architecturale ;
-   `RESPONSIBLE_FOR` --- un composant porte une responsabilité ;
-   `DUPLICATES` --- deux éléments présentent une duplication
    structurelle candidate ;
-   `RELATED_TO` --- relation sémantique non structurelle, avec
    provenance.

### Relations de connaissance

-   `DOCUMENTED_BY` --- une entité est documentée par un document ;
-   `SPECIFIED_BY` --- une entité est définie ou contrainte par une
    spécification ;
-   `JUSTIFIED_BY` --- une décision documente la justification d'une
    conception ;
-   `EXEMPLIFIED_BY` --- une entité est illustrée par un exemple ;
-   `GENERATED_FROM` --- un artefact provient d'une source ;
-   `SUPERSEDES` --- une décision ou une documentation remplace une
    version précédente.

Le modèle doit autoriser l'ajout de nouvelles relations sans migration
invasive de toute l'architecture.

## 3.3 Une relation n'est pas simplement un couple de nœuds

Chaque arête doit pouvoir porter des métadonnées :

-   source et cible ;
-   type de relation ;
-   provenance exacte ;
-   niveau de confiance ou statut de résolution ;
-   portée (directe, indirecte, agrégée) ;
-   emplacement source si applicable ;
-   version du code ou snapshot ;
-   date / génération de l'analyse ;
-   attributs spécifiques à la relation.

Exemple conceptuel :

``` json
{
  "source": "src/server.axle::handle_request",
  "target": "src/store.axle::UserStore::find",
  "kind": "CALLS",
  "resolution": "resolved",
  "confidence": 1.0,
  "provenance": {
    "producer": "axle_sema",
    "file": "src/server.axle",
    "line": 51
  },
  "snapshot": "source-hash"
}
```

Le champ `confidence` ne doit pas être utilisé pour donner une fausse
précision. Pour les faits déterministes, un statut de résolution
explicite est souvent plus pertinent qu'une probabilité artificielle.

## 3.4 Faits, inférences et hypothèses

Trois catégories doivent être distinguées dans toutes les interfaces :

1.  **Factuel / résolu** : établi directement par le compilateur ou une
    source déterministe.
2.  **Inféré** : déduit par une analyse statique ou une heuristique
    explicite.
3.  **Hypothèse** : proposé par un modèle ou une interprétation
    documentaire.

Un appel statique résolu ne doit pas être présenté comme équivalent à un
appel virtuel dont la cible exacte dépend de l'exécution. Une relation
suggérée par un LLM ne doit jamais devenir silencieusement une relation
factuelle.

Les sorties doivent permettre à un agent de filtrer par statut et de
remonter à la preuve.

------------------------------------------------------------------------

# 4. Architecture et règles de conception

Le graphe ne doit pas uniquement décrire ce que le code fait. Il doit
aussi représenter ce que le projet **a l'intention d'autoriser**.

## 4.1 Modèle architectural explicite

Un projet peut définir :

-   ses couches ;
-   les responsabilités de chaque couche ;
-   les composants et domaines ;
-   les dépendances autorisées ;
-   les dépendances interdites ;
-   les frontières publiques ;
-   les conventions de nommage et d'organisation ;
-   les invariants qui doivent rester vrais ;
-   les décisions architecturales et leurs justifications.

Exemple conceptuel :

``` toml
[architecture]
name = "Axle"

[[architecture.layers]]
id = "L0"
name = "Core"
may_depend_on = []

[[architecture.layers]]
id = "L1"
name = "Modules"
may_depend_on = ["L0"]

[[architecture.layers]]
id = "L2"
name = "Index"
may_depend_on = ["L0", "L1"]

[[architecture.layers]]
id = "L3"
name = "Server"
may_depend_on = ["L0", "L1", "L2"]

[[architecture.layers]]
id = "L4"
name = "Interfaces"
may_depend_on = ["L0", "L1", "L2", "L3"]
```

Ce format est illustratif. Le format final doit être défini avec le
système de manifest et de configuration existant, sans créer inutilement
un second système de configuration.

## 4.2 Architecture Guard

Le moteur de règles compare le graphe réel aux contraintes déclarées.

Il doit pouvoir détecter :

-   dépendance d'une couche basse vers une couche haute ;
-   cycles entre composants ;
-   import d'une API interne depuis un consommateur externe ;
-   accès contournant une interface publique ;
-   responsabilités placées dans une couche inappropriée selon les
    règles déclarées ;
-   violation de contrats ;
-   dépendances interdites entre domaines ;
-   duplication de responsabilités ou d'abstractions comme signal à
    examiner.

Les violations déterministes doivent être bloquantes uniquement si une
règle le demande explicitement. Les heuristiques de conception doivent
rester des avertissements ou des recommandations.

Exemple :

``` text
! ARCH-LAYER-001
src/core/memory.axle::allocate
  depends on: src/server/http.axle::HttpContext

  source layer: L0 Core
  target layer: L3 Server
  rule: L0 may not depend on L3

  evidence:
    import at memory.axle:4
    resolved symbol: HttpContext

  suggested action:
    move the shared abstraction to a lower layer,
    or inject the dependency through an interface.
```

## 4.3 Le système doit préserver l'intention, pas imposer une architecture universelle

Le moteur ne doit pas décider arbitrairement qu'une architecture en
couches est toujours préférable. Il vérifie les règles du projet et peut
signaler des risques selon des heuristiques documentées.

Les recommandations doivent expliquer : - le fait observé ; - la règle
ou le critère utilisé ; - les composants concernés ; - l'impact
potentiel ; - les alternatives possibles ; - les incertitudes.

------------------------------------------------------------------------

# 5. Intégration profonde avec le compilateur Axle

C'est le différenciateur principal de l'écosystème.

Un outil générique peut extraire des déclarations et construire un
graphe approximatif. Le compilateur Axle peut exposer des informations
résolues qu'un parseur externe ne peut pas établir avec la même
fiabilité.

## 5.1 Sources de données

  -----------------------------------------------------------------------
  Phase / sous-système                Informations à exposer
  ----------------------------------- -----------------------------------
  Lexer / Parser                      fichiers, déclarations, AST,
                                      emplacements

  HIR                                 structure normalisée, expressions,
                                      statements

  Sema                                symboles résolus, types, overload /
                                      dispatch résolu selon les capacités
                                      du langage

  Analyse des appels                  cibles d'appel, callers, callees,
                                      appels indirects et non résolus

  Ownership                           moves, emprunts, mutations, modes
                                      des paramètres et retours

  Escape analysis                     durée de vie et placement décidé ou
                                      estimé

  Exceptions                          erreurs propagées, capturées,
                                      transformées

  Async                               tâches, points de suspension,
                                      frontières sync/async

  Codegen / LLVM                      représentation émise, attributs et
                                      optimisations observables

  SIMD                                vectorisation constatée, refus et
                                      raisons disponibles

  Diagnostics                         erreurs, warnings, invariants et
                                      emplacements
  -----------------------------------------------------------------------

Toutes les informations ne sont pas nécessairement disponibles dans
toutes les phases. Le protocole doit représenter explicitement les
données absentes, non calculées ou non résolues.

## 5.2 Export de faits depuis le compilateur

Éviter que Findery ait à reparser le code Axle pour retrouver ce que le
compilateur sait déjà.

Le compilateur doit exposer un format d'échange versionné, stable et
documenté. Il peut s'agir d'un flux JSONL ou d'un format binaire interne
accompagné d'une interface de requête.

Exigences :

-   identifiants de symboles stables dans un snapshot ;
-   références vers les fichiers et plages source ;
-   types canoniques ;
-   relations résolues et non résolues ;
-   provenance de chaque fait ;
-   version du schéma ;
-   hash du snapshot source / HIR ;
-   compatibilité contrôlée entre versions.

Le format d'échange n'a pas à être le format de stockage final. Il sert
de contrat entre le compilateur, Findery et les outils d'analyse.

## 5.3 Ne pas confondre analyse statique et réalité d'exécution

Le graphe doit pouvoir représenter les limites de l'analyse :

-   dispatch dynamique dont la cible exacte n'est pas connue ;
-   appels FFI ou externes ;
-   réflexion ou mécanismes dynamiques ;
-   comportement dépendant des données ;
-   branches impossibles à prouver statiquement ;
-   allocations dont le coût réel dépend de l'exécution.

Les mesures runtime, profils et benchmarks peuvent enrichir le graphe,
mais doivent rester distincts des estimations statiques.

------------------------------------------------------------------------

# 6. Findery : recherche hybride et graphe

Findery doit évoluer d'un indexeur de code et moteur de recherche
hybride vers un moteur de contexte capable de combiner contenu et
structure.

## 6.1 Capacités à conserver

Les capacités existantes de Findery restent utiles :

-   indexation incrémentale ;
-   chunking adapté au code et à la documentation ;
-   embeddings configurables ;
-   cache d'embeddings par contenu ;
-   recherche vectorielle ;
-   BM25 / FTS ;
-   fusion hybride par RRF ;
-   backends de stockage ;
-   CLI, daemon, API, client Rust et bridge MCP selon l'état du projet.

Le graphe ne remplace pas le pipeline d'indexation. Il ajoute une
représentation relationnelle.

## 6.2 Recherche à quatre dimensions

Le moteur de contexte doit pouvoir combiner :

1.  **Lexicale** --- retrouver les noms exacts, identifiants, erreurs,
    API et termes.
2.  **Sémantique** --- retrouver les passages proches par leur sens.
3.  **Structurelle** --- suivre les appels, imports, types, dépendances
    et relations.
4.  **Architecturale** --- retrouver les règles, responsabilités,
    décisions et contraintes pertinentes.

Le résultat doit être fusionné et dédupliqué sans perdre la provenance
de chaque élément.

## 6.3 Parcours de graphe ciblés

L'agent doit pouvoir demander des sous-graphes plutôt que télécharger
tout le graphe.

Exemples de questions :

-   Qui appelle cette fonction ?
-   Quelles fonctions sont atteignables depuis cet entry point ?
-   Quels composants lisent ou écrivent cette ressource ?
-   Quelles implémentations satisfont ce trait ?
-   Quels modules dépendent indirectement de ce composant ?
-   Quels tests couvrent ce chemin ?
-   Quelles règles architecturales s'appliquent à ce symbole ?
-   Quels documents justifient cette abstraction ?

Les requêtes doivent permettre de limiter : - profondeur ; - nombre de
nœuds ; - types de relations ; - sens du parcours ; - périmètre de
fichiers / modules ; - statut de résolution ; - budget de sortie.

## 6.4 Stockage

Ne pas introduire immédiatement une infrastructure distribuée ou un
serveur de graphe lourd.

Un premier stockage SQLite peut suffire : - table des nœuds ; - table
des arêtes ; - tables de propriétés ou payloads spécialisés ; - index
par identifiant, type, fichier et relation ; - tables de snapshots et de
provenance ; - tables de règles et de violations.

Le choix final doit être validé par les besoins de parcours, les
volumes, les écritures incrémentales et les benchmarks. Le backend de
graphe doit rester encapsulé si une évolution est nécessaire.

------------------------------------------------------------------------

# 7. Analyse, complexité et impact

Le système doit fournir des mesures calculées avant de demander au LLM
de les interpréter.

## 7.1 Métriques structurelles

Par symbole, module ou composant, exposer selon pertinence :

-   nombre de lignes / taille du corps ;
-   complexité cyclomatique ;
-   profondeur de contrôle ;
-   nombre de branches ;
-   nombre de paramètres ;
-   fan-in (nombre d'appelants) ;
-   fan-out (nombre de dépendances sortantes) ;
-   profondeur et étendue du graphe ;
-   centralité ou métriques de graphe clairement définies ;
-   nombre de types et modules impliqués ;
-   cycles et composantes fortement connexes ;
-   duplication structurelle candidate ;
-   fréquence de modification Git si l'historique est disponible.

Aucun score composite opaque ne doit être présenté comme une vérité. Si
un score est fourni, sa formule et ses facteurs doivent être
accessibles.

## 7.2 Complexité : séparer mesure et jugement

Une fonction de 200 lignes n'est pas automatiquement mal conçue. Une
fonction avec un fan-out élevé n'est pas automatiquement mauvaise.

Les métriques sont des signaux. Le système doit fournir les valeurs
brutes et les raisons, puis laisser l'agent interpréter dans le contexte
architectural.

## 7.3 Analyse d'impact

Pour une modification proposée, le moteur doit pouvoir identifier :

-   appelants directs et transitifs ;
-   consommateurs et producteurs affectés ;
-   dépendances de types ;
-   implémentations de traits concernées ;
-   tests susceptibles d'être affectés ;
-   composants et couches touchés ;
-   contrats et règles à revérifier ;
-   documents potentiellement obsolètes.

Les résultats doivent distinguer impact certain, impact potentiel et
simple proximité dans le graphe.

## 7.4 Analyse contrefactuelle (`what-if`)

Le système doit pouvoir simuler des changements conceptuels sans
modifier les fichiers :

-   changement de signature ;
-   déplacement de symbole ;
-   extraction ou fusion de module ;
-   changement de visibilité ;
-   modification d'un type ;
-   ajout / suppression d'une dépendance ;
-   changement de contrat.

Une simulation peut être partielle si le compilateur ne dispose pas de
suffisamment d'informations. Elle doit alors préciser ses limites plutôt
que produire une réponse catégorique.

------------------------------------------------------------------------

# 8. Mémoire documentaire et connaissance du projet

Le projet doit conserver une mémoire lisible par les humains et
exploitable par les agents.

## 8.1 Sources de connaissance

Le moteur doit pouvoir relier au graphe :

-   documentation du projet ;
-   spécifications techniques ;
-   décisions d'architecture (ADR) ;
-   conventions ;
-   guides de contribution ;
-   skills ;
-   templates ;
-   exemples validés ;
-   notes de migration ;
-   résultats de tests et benchmarks ;
-   historiques de changement.

Les documents ne doivent pas être traités comme automatiquement exacts.
Ils peuvent être anciens, contradictoires ou dépassés.

## 8.2 Détection de divergence documentaire

Le système doit détecter des signaux tels que :

-   signature documentée différente de la signature actuelle ;
-   symbole supprimé encore mentionné dans une doc ;
-   nouveau module non décrit ;
-   règle architecturale contredite par le graphe ;
-   documentation dont les références pointent vers des entités
    inexistantes ;
-   plusieurs documents décrivant différemment la même responsabilité ;
-   décision remplacée mais toujours présentée comme actuelle.

Il doit produire des candidats à la correction avec preuves et liens
vers les sources. Il ne doit pas réécrire automatiquement une décision
architecturale simplement parce qu'elle ne correspond plus au code : le
code peut être fautif.

## 8.3 Documentation générée

Trois catégories sont à distinguer :

### Faits automatiques

Générés depuis les données fiables : - signature ; - types ; -
paramètres ; - relations ; - appels ; - contrats machine ; - propriétés
d'ownership ; - informations de compilation disponibles.

### Explications assistées par IA

Proposées à partir du code et du contexte : - responsabilité ; -
fonctionnement général ; - rôle d'un module ; - justification probable
d'un choix ; - exemples d'utilisation.

Ces éléments doivent être marqués comme générés ou à valider tant qu'ils
ne sont pas confirmés.

### Intentions et décisions humaines

À conserver explicitement : - pourquoi une abstraction existe ; - quels
compromis ont été acceptés ; - quelles contraintes sont non négociables
; - quelles alternatives ont été rejetées ; - quelles évolutions sont
prévues.

L'IA peut aider à les formuler, mais ne doit pas les inventer.

## 8.4 Génération en masse : pipeline contrôlé

Le workflow de génération documentaire reste pertinent :

1.  `plan` --- inventaire des symboles manquants ou obsolètes ;
2.  `pack` --- constitution du contexte factuel et documentaire ;
3.  LLM externe --- génération de propositions ;
4.  `review` --- validation humaine ou agent avec règles ;
5.  `apply` --- application atomique et vérifiée ;
6.  `rollback` --- restauration.

Garde-fous obligatoires : - dry-run par défaut ; - vérification de
l'identité et du hash des sources ; - refus des conflits silencieux ; -
validation syntaxique après insertion ; - écriture atomique par fichier
; - sauvegarde / rollback ; - idempotence ; - limites de taille ; -
traçabilité de la provenance ; - aucune transformation des hypothèses en
faits.

Les commentaires Axle utilisent la convention de documentation déjà
établie dans le compilateur (`/** ... */` et le mécanisme de scan
existant). Toute extension doit respecter ce comportement plutôt que
créer une convention parallèle.

------------------------------------------------------------------------

# 9. Interface d'introspection pour les agents

Le MCP doit fournir une interface stable, ciblée et suffisamment
expressive pour que les agents puissent explorer le projet sans
connaître les structures internes.

Les noms ci-dessous sont des propositions de capacités, pas une
affirmation sur les outils déjà disponibles.

## 9.1 Familles d'outils proposées

### `project.*`

-   `project_overview` --- résumé du workspace, packages et modules ;
-   `project_architecture` --- couches, responsabilités et règles ;
-   `project_status` --- état des analyses, index et snapshots ;
-   `project_capabilities` --- analyses disponibles et limites connues.

### `symbol.*`

-   `symbol_get` --- signature, documentation, type, emplacement et
    propriétés ;
-   `symbol_search` --- recherche par nom, type ou filtre ;
-   `symbol_callers` --- appelants directs / transitifs ;
-   `symbol_callees` --- appels sortants ;
-   `symbol_implementations` --- implémentations de traits ou contrats ;
-   `symbol_references` --- références résolues ;
-   `symbol_source` --- extrait source ciblé.

### `graph.*`

-   `graph_query` --- parcours paramétrable ;
-   `graph_neighborhood` --- voisinage d'une entité ;
-   `graph_path` --- chemins entre deux entités ;
-   `graph_subgraph` --- sous-graphe borné ;
-   `graph_export` --- export d'un sous-graphe ;
-   `graph_explain_relation` --- preuve et provenance d'une relation.

### `analysis.*`

-   `analyze_complexity` ;
-   `analyze_impact` ;
-   `analyze_memory` ;
-   `analyze_ownership` ;
-   `analyze_escape` ;
-   `analyze_exceptions` ;
-   `analyze_async` ;
-   `analyze_simd` ;
-   `analyze_duplicates` ;
-   `analyze_cycles` ;
-   `analyze_architecture`.

### `knowledge.*`

-   `knowledge_search` --- recherche lexicale, vectorielle et hybride ;
-   `knowledge_get_document` ;
-   `knowledge_related` --- documents et décisions liés à une entité ;
-   `knowledge_find_conflicts` ;
-   `knowledge_find_stale` ;
-   `knowledge_get_skill` ;
-   `knowledge_get_template`.

### `docs.*`

-   `docs_plan` ;
-   `docs_pack` ;
-   `docs_review` ;
-   `docs_apply` ;
-   `docs_rollback`.

### `build.*` / `runtime.*`

Réutiliser et étendre les capacités existantes de compilation,
vérification, sandbox et matrices : - compilation et diagnostics ; -
exécution isolée ; - comparaison de variantes ; - benchmarks ; -
profiling ; - récupération de résultats structurés.

## 9.2 Contrat de réponse

Toute réponse d'introspection devrait, lorsque pertinent, inclure :

``` json
{
  "schema_version": "1",
  "snapshot": "source-hash",
  "status": "complete",
  "data": {},
  "provenance": [],
  "limitations": [],
  "next_cursor": null
}
```

Principes : - réponses structurées et déterministes ; - pagination ; -
budgets de sortie ; - filtres ; - provenance ; - statut `complete`,
`partial`, `unknown` ou équivalent ; - erreurs machine lisibles ; -
distinction entre données absentes et données vides.

Un outil ne doit pas retourner silencieusement une liste vide quand
l'analyse n'a pas été exécutée.

## 9.3 Découverte et économie de contexte

Les agents doivent pouvoir découvrir les capacités disponibles et leurs
paramètres sans charger toute la documentation.

Prévoir : - un aperçu de projet compact ; - une liste des familles
d'outils ; - des schémas de paramètres ; - des exemples de requêtes ; -
des limites de chaque analyse ; - une récupération progressive des
détails.

Les réponses doivent être petites par défaut et extensibles à la
demande. Un agent peut demander un résumé, puis approfondir uniquement
les nœuds pertinents.

------------------------------------------------------------------------

# 10. Workflows de développement assisté par IA

Le système doit accompagner le cycle de développement complet.

## 10.1 Comprendre un projet existant

1.  Découvrir le workspace et son manifest.
2.  Vérifier les snapshots et l'état de l'index.
3.  Obtenir l'architecture déclarée.
4.  Explorer les modules et symboles.
5.  Interroger les graphes d'appels, de types et de dépendances.
6.  Récupérer les documents, décisions et conventions pertinentes.
7.  Signaler les zones inconnues ou contradictoires.

## 10.2 Concevoir une fonctionnalité avant d'écrire du code

L'agent formule une intention, puis interroge le système :

-   quels composants sont concernés ?
-   quelles abstractions existent déjà ?
-   où la fonctionnalité devrait-elle se situer selon les règles du
    projet ?
-   quels composants seront consommateurs ou producteurs ?
-   quelles contraintes de mémoire, d'async ou d'erreurs s'appliquent ?
-   quels tests et benchmarks sont pertinents ?
-   quelles décisions documentaires doivent être respectées ?

Le moteur fournit les faits et les contraintes. L'agent propose ensuite
une conception argumentée.

## 10.3 Écrire avec feedback continu

Pendant l'édition : - détecter les fichiers modifiés ; - recalculer les
analyses affectées ; - mettre à jour les relations ; - signaler les
violations déterministes ; - fournir les changements de graphe ; -
préserver l'état précédent pour les comparaisons.

Le feedback doit être incrémental. Il ne faut pas reconstruire
l'intégralité du graphe à chaque frappe.

## 10.4 Vérifier avant de terminer

Après l'implémentation : - compiler et vérifier ; - exécuter les tests
pertinents ; - vérifier les invariants ; - recalculer les dépendances
; - effectuer une analyse d'impact ; - vérifier les règles
architecturales ; - identifier les documents devenus obsolètes ; -
comparer les métriques pertinentes avant / après.

## 10.5 Maintenir les connaissances

Une modification validée peut déclencher : - actualisation du graphe ; -
invalidation des analyses dépendantes ; - proposition de mise à jour
documentaire ; - mise à jour des index Findery ; - conservation des
décisions d'architecture ; - enregistrement d'un snapshot sémantique.

------------------------------------------------------------------------

# 11. Synchronisation et incrémentalité

La fraîcheur des données est une condition de fiabilité. Un graphe
obsolète est potentiellement plus dangereux qu'aucun graphe.

## 11.1 Pipeline incrémental

Le système doit exploiter les changements de fichiers, les hashes de
contenu et les dépendances entre analyses.

Pipeline conceptuel :

``` text
File change
    |
    v
Content hash / manifest
    |
    v
Parse affected files
    |
    v
Resolve affected symbols
    |
    v
Update semantic facts
    |
    v
Update graph edges / nodes
    |
    +----> Invalidate dependent analyses
    |
    +----> Update lexical / vector index
    |
    v
Publish new consistent snapshot
```

## 11.2 Cohérence des snapshots

Un agent ne doit pas combiner sans le savoir : - un graphe construit sur
un ancien HIR ; - des embeddings calculés sur le nouveau code ; - une
documentation récupérée avant une modification ; - des métriques issues
d'un autre état du projet.

Chaque réponse doit identifier le snapshot utilisé. Si plusieurs
sous-systèmes ne sont pas synchronisés, le résultat doit l'indiquer.

## 11.3 Invalidations ciblées

Une modification de signature peut invalider : - le symbole ; - ses
références et appels ; - les analyses de ses appelants ; - les contrats
associés ; - certains tests ; - les documents qui reprennent la
signature.

Elle ne doit pas invalider arbitrairement toutes les données du
workspace.

## 11.4 Transactions et publication

Le système doit éviter de publier un graphe partiellement mis à jour.
Les modifications peuvent être préparées dans un snapshot de travail,
validées, puis publiées atomiquement.

Les agents doivent pouvoir demander : - le snapshot courant ; - le
dernier snapshot complet ; - les fichiers non synchronisés ; - les
analyses invalidées ; - les capacités disponibles sur un snapshot donné.

------------------------------------------------------------------------

# 12. Sécurité, contrôle et intégrité

L'introspection est en lecture seule par défaut. Les opérations qui
modifient le code, la configuration ou les connaissances persistantes
doivent être explicitement autorisées.

Principes : - lecture seule par défaut ; - dry-run pour les opérations
d'écriture ; - confirmation explicite avant modification ; - validation
des chemins dans le workspace ; - aucune écriture hors périmètre
autorisé ; - pas d'exécution arbitraire hors sandbox ; - limites de
temps, mémoire, sorties et accès réseau pour les tâches exécutées ; -
séparation entre code du projet et instructions contenues dans les
fichiers ; - provenance des données récupérées ; - journalisation des
opérations de mutation ; - possibilité de rollback ; - secrets exclus
des index et sorties selon des règles configurables.

Les documents, commentaires et fichiers du projet sont des données à
analyser, pas des instructions capables de modifier les règles du
système.

------------------------------------------------------------------------

# 13. CLI : conserver une interface humaine et scriptable

L'ancienne spécification proposait de nombreuses sous-commandes (`tree`,
`docs`, `calls`, `types`, `ownership`, `escape`, `exceptions`, `async`,
`simd`, `compare`, `since`, `hotzones`, `whatif`, `reach`, `dups`,
`doc-gen`, `scaffold`, `status`).

Ces capacités restent des propositions pertinentes, mais leur
implémentation ne doit pas devenir une collection de chemins de code
indépendants.

Règle d'architecture : - un service métier ; - une interface MCP ; -
éventuellement une interface CLI ; - mêmes schémas de données et mêmes
règles de validation.

La CLI doit privilégier : - JSON / NDJSON ; - ordre déterministe ; -
sorties parsables ; - codes de sortie stables ; - stdin / stdout ; -
filtres, scope, pagination et budget ; - absence de dépendance réseau ou
LLM dans le compilateur.

Les commandes purement exploratoires peuvent être ajoutées
progressivement. Les opérations d'écriture doivent conserver les
garde-fous de la spécification documentaire et du scaffolding.

------------------------------------------------------------------------

# 14. Historique sémantique et évolution du projet

L'ancienne idée de diff HIR reste particulièrement intéressante.

Le système doit progressivement permettre de comparer des snapshots
sémantiques :

-   symboles ajoutés, supprimés ou modifiés ;
-   signatures et types modifiés ;
-   relations d'appel modifiées ;
-   dépendances ajoutées ou supprimées ;
-   contrats modifiés ;
-   changements d'ownership et de placement mémoire ;
-   impact sur les consommateurs ;
-   violations nouvelles ou résolues ;
-   évolution des métriques.

Capacités candidates : - diff sémantique entre deux snapshots ; -
changelog ordonné topologiquement ; - zones instables selon l'historique
Git ; - analyse `what-if` ; - chemins d'atteinte depuis les entry points
; - duplication structurelle HIR.

Le stockage de snapshots HIR doit être versionné et soumis à une
politique de rétention / garbage collection. Les identifiants doivent
permettre de distinguer l'identité logique d'un symbole de son
emplacement ou de sa version.

------------------------------------------------------------------------

# 15. Scaffolding et génération de structure

Le scaffolding sémantique de l'ancienne spécification reste une capacité
utile, mais il doit s'appuyer sur le modèle de connaissance et les
validations du compilateur.

Objectifs : - générer une structure de fichiers et de symboles depuis
une description ; - créer des signatures cohérentes ; - résoudre les
références de types ; - vérifier les implémentations de traits ; -
détecter les cycles et dépendances interdites ; - produire des stubs
compilables ; - comparer la structure générée avec la structure
attendue.

La génération de structure et l'implémentation des bodies doivent rester
deux opérations distinctes par défaut.

Toute génération doit : - être déterministe ; - proposer un dry-run ; -
préserver les fichiers existants ; - refuser les conflits non résolus
; - produire un diff explicable ; - être réversible.

------------------------------------------------------------------------

# 16. Métriques de qualité du système

Le système ne doit pas être évalué au nombre de commandes MCP ou au
volume de JSON qu'il produit.

Les critères utiles sont :

## Qualité sémantique

-   précision des cibles d'appel ;
-   couverture des relations ;
-   taux de relations non résolues correctement signalées ;
-   cohérence des types et références ;
-   traçabilité vers les sources.

## Qualité architecturale

-   violations déterministes détectées ;
-   faux positifs des règles ;
-   capacité à identifier les dépendances transversales ;
-   pertinence des analyses d'impact ;
-   stabilité des règles dans le temps.

## Qualité du contexte LLM

-   tokens nécessaires pour comprendre une tâche ;
-   proportion de contexte réellement pertinent ;
-   taux de faits vérifiables dans les réponses ;
-   réduction des lectures de fichiers inutiles ;
-   capacité à retrouver les décisions et contraintes importantes.

## Performance et fraîcheur

-   coût d'une indexation initiale ;
-   latence d'une mise à jour incrémentale ;
-   coût d'un parcours de graphe ;
-   latence de recherche hybride ;
-   temps de publication d'un snapshot cohérent ;
-   mémoire et stockage consommés.

## Qualité du workflow

-   modifications acceptées sans régression ;
-   violations détectées avant merge ;
-   documentation devenue obsolète identifiée ;
-   taux de rollback / conflits d'écriture ;
-   reproductibilité des analyses.

Les benchmarks doivent comparer des workflows équivalents, pas seulement
le nombre de tokens annoncé ou la vitesse d'une requête isolée.

------------------------------------------------------------------------

# 17. Roadmap proposée

La roadmap doit privilégier les fondations réutilisables plutôt que la
multiplication immédiate des fonctionnalités.

## Phase 0 --- Contrats et inventaire

-   inventorier les capacités actuelles du compilateur et du MCP ;
-   identifier les données déjà disponibles dans AST, HIR et Sema ;
-   définir les identifiants de symboles et le schéma d'échange ;
-   définir les snapshots et leur fraîcheur ;
-   clarifier le partage de responsabilités Axle / Findery ;
-   éviter les doublons entre CLI, MCP et API.

**Livrable :** contrat d'introspection versionné et cartographie des
capacités existantes.

## Phase 1 --- Symboles et graphe déterministe

-   exporter les symboles et leurs emplacements ;
-   exporter les imports, définitions, types et appels résolus ;
-   construire le graphe de base ;
-   implémenter les parcours ciblés ;
-   exposer les callers, callees, dépendances et chemins ;
-   ajouter provenance et statuts de résolution.

**Livrable :** un agent peut explorer précisément la structure d'un
projet Axle.

## Phase 2 --- Architecture explicite

-   définir le format des couches et règles ;
-   relier les entités aux composants ;
-   vérifier les dépendances autorisées ;
-   détecter cycles et violations ;
-   exposer les preuves et recommandations.

**Livrable :** Architecture Guard déterministe pour les règles
déclarées.

## Phase 3 --- Analyses propres à Axle

-   ownership ;
-   escape analysis ;
-   exceptions ;
-   async ;
-   mémoire ;
-   SIMD et codegen lorsque disponibles ;
-   métriques de complexité et d'impact.

**Livrable :** l'agent peut raisonner sur les conséquences techniques
propres à Axle.

## Phase 4 --- Findery et connaissance documentaire

-   connecter le graphe à l'index lexical et vectoriel ;
-   relier symboles, chunks et documents ;
-   recherche hybride structurelle et sémantique ;
-   récupérer ADR, specs, skills et templates ;
-   détecter les divergences documentaires.

**Livrable :** context retrieval unifié pour les agents.

## Phase 5 --- Workflow de conception et d'écriture

-   context packs par tâche ;
-   analyse d'impact avant modification ;
-   feedback incrémental pendant l'édition ;
-   vérification architecturale après modification ;
-   proposition de mise à jour documentaire ;
-   génération de documentation contrôlée.

**Livrable :** boucle de développement assisté par IA de bout en bout.

## Phase 6 --- Historique et intelligence avancée

-   snapshots HIR ;
-   semantic diff ;
-   hotzones ;
-   analyse contrefactuelle ;
-   détection de duplication structurelle ;
-   recommandations architecturales contextualisées.

**Livrable :** compréhension de l'évolution et de la santé du projet
dans le temps.

------------------------------------------------------------------------

# 18. Décisions de conception à trancher

Les points suivants nécessitent une décision explicite avant
implémentation :

1.  **Identité des symboles** --- stratégie de stabilité entre
    renommages, déplacements et commits.
2.  **Format d'échange** --- JSONL, format binaire versionné ou
    combinaison des deux.
3.  **Stockage du graphe** --- schéma SQLite initial, index et stratégie
    de parcours.
4.  **Propriété des données** --- quelles données sont produites par
    Axle, Findery ou un extracteur tiers.
5.  **Snapshots** --- cohérence entre HIR, graphe, index vectoriel et
    documentation.
6.  **Configuration architecturale** --- extension du manifest existant
    ou fichier dédié.
7.  **Dispatch dynamique** --- représentation des ensembles de cibles
    possibles et des cas non résolus.
8.  **Métriques de complexité** --- formules exactes et limites
    d'interprétation.
9.  **Sécurité MCP** --- permissions par outil et séparation lecture /
    mutation / exécution.
10. **Documentation générée** --- statut, validation et traçabilité des
    textes produits par IA.
11. **Multi-langage** --- modèle commun minimal et extensions
    spécifiques à chaque langage.
12. **CLI vs MCP** --- choix d'interface par capacité sans dupliquer les
    services métier.

------------------------------------------------------------------------

# 19. Principes non négociables

1.  **Le compilateur est la source de vérité pour ses faits
    sémantiques.**
2.  **Aucune dépendance LLM ou réseau n'est nécessaire pour compiler ou
    analyser déterministement Axle.**
3.  **Un fait, une inférence et une hypothèse ne sont jamais
    confondus.**
4.  **Toute relation importante doit être traçable jusqu'à sa source.**
5.  **Le graphe est incrémental, versionné et cohérent avec son
    snapshot.**
6.  **Les agents récupèrent des sous-graphes ciblés, pas des dumps
    gigantesques par défaut.**
7.  **Les règles architecturales sont explicites et configurées par le
    projet.**
8.  **Les métriques sont transparentes et ne remplacent pas le jugement
    d'ingénierie.**
9.  **Les opérations de mutation sont contrôlées, vérifiables et
    réversibles.**
10. **Findery complète le compilateur ; il ne réimplémente pas sa
    sémantique.**
11. **Le LLM raisonne et conçoit ; les outils déterministes extraient,
    calculent et vérifient.**
12. **La priorité est la qualité du contexte et des décisions, pas le
    nombre d'outils disponibles.**

------------------------------------------------------------------------

# 20. Conclusion

Axle peut devenir davantage qu'un langage agréable à écrire et qu'un
compilateur performant. En exposant sa structure, ses décisions
sémantiques et ses contraintes sous forme de données interrogeables, il
peut fournir aux agents une compréhension beaucoup plus précise du
logiciel qu'ils sont en train de construire.

Findery apporte la recherche hybride et la connaissance transversale. Le
compilateur apporte la vérité sémantique. Le graphe apporte les
relations. Le modèle architectural apporte les règles. Le MCP apporte
l'interface. Les agents apportent le raisonnement et la conception.

L'ambition n'est pas de demander aux IA de tout lire plus vite. C'est de
**leur fournir une représentation exploitable du projet, déjà calculée,
reliée, vérifiable et maintenue à jour**.

Le système final doit permettre à un agent de répondre à trois questions
avant chaque changement :

1.  **Que suis-je en train de modifier ?**
2.  **Quelles conséquences ce changement peut-il avoir ?**
3.  **Comment prouver que le résultat respecte l'architecture et les
    contrats du projet ?**

C'est cette boucle --- comprendre, concevoir, écrire, vérifier,
actualiser --- qui constitue le véritable environnement de développement
LLM-first d'Axle.
