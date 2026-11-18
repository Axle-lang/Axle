# `proposals/` — ce qui est proposé et pas construit

Un plan ici est **assez précis pour être exécuté** sans rouvrir la conception. Une idée qui
n'en est pas encore là vit au ledger (`.claude/roadmap/`). Un plan qu'on a décidé de ne pas
faire, ou de faire d'une façon qui ne se rouvre pas, vit dans [`../decisions/`](../decisions/README.md).

**Le statut est en tête de chaque plan, et c'est la première ligne à lire.** Aucun de ceux-ci
n'est construit en entier, et plusieurs ont vu une part de leur objet fermée par une autre
route — un plan qui ignore ça fait reconstruire ce qui existe.

Chaque sujet a son dossier, et chaque dossier son `README.md` : ce qu'il contient, dans quel
ordre le lire, et la question qui doit être tranchée avant de le reprendre.

## Par sujet

| Dossier | Sujet | Plans | Le plus près d'être exécuté |
|---|---|---|---|
| [`resource-audit/`](resource-audit/README.md) | **auditer la mémoire et le CPU d'un programme**, par l'analyse et par l'exécution, lisible par un agent | une campagne de six fiches | P0 : les défauts de mesure (§489–§495) |
| [`agent-tooling/`](agent-tooling/README.md) | ce qui donne à un agent un compilateur interrogeable : serveur MCP, sous-commandes d'analyse, intelligence de projet | trois specs qui se recouvrent | l'empreinte déterministe (A2) |
| [`editor-lsp/`](editor-lsp/README.md) | l'éditeur : hover de tier mémoire, inlay hints | un plan préparé | **tout le plan** — le plus près d'être exécuté de l'arbre |
| [`build-and-testing/`](build-and-testing/README.md) | construire plus vite, éprouver plus fort : build incrémental fin, fuzzing structuré | deux plans | les générateurs typés du fuzzing |
| [`codegen/`](codegen/README.md) | `axle_codegen` : reliquats de consolidation, dispatch de trait | quatre plans | les deux corrections locales de `coverage-gap-hardening` |
| [`memory/`](memory/README.md) | collections d'éléments possédés | un plan | — |
| [`concurrency/`](concurrency/README.md) | tâches, `Thread`, `Chan<T>`, annulation | deux plans | la porte d'abandon de `Thread` |
| [`language/`](language/README.md) | la surface que l'utilisateur écrit : propositions de syntaxe, bloc d'IR inline | deux plans | — |
| [`types-and-contracts/`](types-and-contracts/README.md) | bornes dans les types, contrats `@requires` / `@ensures`, itération multidimensionnelle | deux plans qui se recoupent | — |
| [`annotations/`](annotations/README.md) | le moteur d'annotations unifié (`axle_attr`) | une campagne de six rapports | — |
| [`sema-analyses/`](sema-analyses/README.md) | les décideurs des analyses de sema : qui écrit la mémoire de l'appelant, le format sérialisé du HIR | un plan | **tout le plan**, en cours |

## Par question

| Je veux… | Lire |
|---|---|
| savoir où passe la RAM / le CPU d'un programme | [`resource-audit/`](resource-audit/README.md) |
| exposer une capacité d'analyse à un agent (et ne pas la construire deux fois) | [`agent-tooling/`](agent-tooling/README.md), puis son README pour l'arbitrage |
| afficher le tier d'une allocation dans l'éditeur | [`editor-lsp/LSP_MEMORY_HOVER_prepared.md`](editor-lsp/LSP_MEMORY_HOVER_prepared.md) |
| comprendre pourquoi `ArrayList<Foo>` refuse un `Foo` by-value | [`memory/owned-collections.md`](memory/owned-collections.md) |
| ajouter `@requires` / un type borné | [`types-and-contracts/`](types-and-contracts/README.md) |
| toucher au dispatch de trait ou à la chaîne d'unwind | [`codegen/`](codegen/README.md) |
| ajouter une annotation de langage | [`annotations/`](annotations/README.md) (le moteur n'existe pas encore) |
| accélérer la compilation après une édition | [`build-and-testing/INCREMENTAL_BUILD_18_05_2026.md`](build-and-testing/INCREMENTAL_BUILD_18_05_2026.md) |

## Les deux arbitrages qui précèdent des sujets entiers

**`agent-tooling/`.** Trois documents parlent de la même ambition (un agent qui interroge le
compilateur) et **personne n'a tranché** quelle capacité est une sous-commande de `axle` et
laquelle est un outil MCP. Le dépôt sert déjà des agents par un serveur MCP, et la spec CLI
propose les mêmes capacités en sous-commandes. Une même capacité ne se construit pas deux fois.
C'est une décision de produit, pas de conception ; elle appartient à
[`../decisions/`](../decisions/README.md) le jour où elle est prise. Le détail et la carte
des recouvrements sont dans [`agent-tooling/README.md`](agent-tooling/README.md).

**`annotations/`.** Ce qui justifie le moteur, c'est ce qu'il débloque (réflexion, ORM), et ça
est une décision de langage. Sans elle, on construit un moteur pour un seul passager : les
annotations actuelles marchent, mal, mais elles marchent.

## Comment ranger un plan neuf

1. **Un sujet existe ?** Le plan entre dans son dossier ; son README gagne une ligne.
2. **Aucun sujet ne convient ?** Un dossier neuf, nommé en anglais pour ce qu'il *propose*
   (`resource-audit`, pas `profiling-stuff`), avec un `README.md` qui dit la thèse, le statut
   et l'ordre de lecture. Un dossier d'un seul plan est légitime tant qu'il a un README.
3. **Le plan devient du code** : sa fiche disparaît quand le dernier de ses constats est livré
   ou monté au ledger. Un résidu qui ne vivrait que dans une fiche supprimée serait un résidu perdu.
4. **Un nom de fichier** dit la question qu'il traite, pas sa date. Les plans datés dans leur
   nom (`…_18_05_2026`) sont antérieurs à cette règle et gardent leur nom tant que des liens
   les citent.
