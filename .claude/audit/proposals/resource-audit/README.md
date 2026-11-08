# Audit total CPU / mémoire — lire un programme sans lire son IR

> **Statut : proposition, rien n'est construit.** Ce qui existe : `axle profile`
> (arbre d'appels instrumenté, deux flamegraphs SVG), `--alloc-stats` (tally global),
> `axle_trace` / `axle_why` / `axle_own` / `axle_facts` / `axle_matrix` (statique, côté
> compilateur), l'attribution IR → nœud HIR (`-O0`). Ce qui manque est dit dans
> [01-constat.md](01-constat.md). Les défauts de mesure qui doivent tomber **avant**
> (§489 à §495 du ledger) sont la phase 0 de [06-phases-et-risques.md](06-phases-et-risques.md).

## La demande, en une phrase

Qu'un agent puisse savoir **tout** ce que fait un programme de sa mémoire et de son CPU,
soit en l'**analysant** (plages d'octets par site, avec des variables symboliques pour le
dynamique), soit en le **lançant** sur des entrées générées comme le ferait un fuzzer ; qu'il
ait la pile d'appel et la correspondance instruction ↔ source ; qu'il le lise en **ASCII**,
sans SVG ; qu'il l'obtienne dans le serveur MCP, jusque dans `axle_matrix` — et que ce soit
au moins aussi utile que de lire de l'IR LLVM.

## La thèse

Un agent qui lit de l'IR paie des octets pour **reconstruire** des faits que le compilateur a
déjà : quel tier, combien d'octets, quelle boucle, quelle garde reste. L'IR est un mauvais
véhicule pour cela : ses noms ne survivent pas à `-O3` (`why ir:` est `-O0` par construction),
il n'a ni ligne source, ni raison, ni nombre d'exécutions. Le bon véhicule est un **listing
annoté par ligne** : pour chaque ligne et chaque nœud, ce que le compilateur a décidé
(tier, bornes, raison d'un refus), ce que ça coûte (octets, travail, appels) et, quand on a
couru, ce que ça a réellement coûté.

Deux sources, qui se **contrôlent l'une l'autre** :

```text
          statique (sema)                         dynamique (hooks + compteurs)
   plages symboliques par site                   mesures exactes pour CES entrées
   vraies pour TOUTES les entrées                vraies pour UNE exécution
   sûres mais larges                             étroites mais locales
             └──────────────  l'oracle  ──────────────┘
        mesuré ∈ plage statique, sinon l'une des deux ment
```

Ce contrôle croisé est l'idée centrale. Il transforme chaque exécution en test de
l'analyse statique, et chaque plage statique en explication de ce que l'exécution a vu.
Un écart n'est jamais « du bruit » : c'est une fuite, une allocation hors de portée du
compteur (§42), une analyse non sûre, ou une optimisation LLVM — et le rapport sait dire
laquelle.

## Les cinq principes

1. **Sema décide, le rapport transcrit.** Les faits de coût sont stampés par une analyse
   de sema, lus par le MCP, la CLI et le LSP. Aucun outil ne dérive un coût de la forme du
   HIR (CONV-001). Les octets passent par `AbiLayout`, la seule source de `sizeof`.
2. **Deux horloges.** Une horloge **logique** (comptes d'exécution, appels, allocations,
   octets) : déterministe, identique d'une machine à l'autre, citable dans une revue. Une
   horloge **murale** (ns) : bruitée, étiquetée `empirical_estimate`. Un agent raisonne sur
   la première et calibre avec la seconde.
3. **On ne promet que ce qu'on prouve.** Chaque grandeur est `exact`, `range`, `poly` ou
   `unknown(raison)` ; la raison est un enum typé avec son `what_would_unblock()`, comme
   les refus d'`axle_why`. Jamais un Big-O affirmé : un ajustement empirique est donné
   comme tel, avec sa plage de validité.
4. **Le rapport est une fonction d'un `Report`.** Un seul calcul, trois rendus (ASCII,
   JSON, SVG). C'est la forme de §X1 : le rendu ne recalcule rien.
5. **Mesurer ne doit pas mentir.** Les hooks perturbent l'optimiseur ; le rapport dit
   quand (`perturbation`), et la mesure par compteurs est restreignable à des fonctions
   nommées.

## Plan de lecture

| Fiche | Contenu |
|---|---|
| [01-constat.md](01-constat.md) | ce qui existe, ce qui manque, ce qu'un agent fait aujourd'hui à la place |
| [02-mesure-dynamique.md](02-mesure-dynamique.md) | quoi mesurer en plus, comment sans mentir, format `axle-profile 2`, pile d'appel et instruction |
| [03-analyse-statique.md](03-analyse-statique.md) | l'analyse de ressources : plages symboliques d'octets et de travail par site, par fonction, par appel ; sa sûreté |
| [04-surface-mcp-et-ascii.md](04-surface-mcp-et-ascii.md) | les outils, les modes, `axle_matrix` étendu, le listing annoté, les rendus ASCII |
| [05-entrees-et-oracle.md](05-entrees-et-oracle.md) | lancer un corps sur des entrées générées, balayage de tailles, recherche du pire cas, l'oracle statique ↔ dynamique |
| [06-phases-et-risques.md](06-phases-et-risques.md) | l'ordre de construction, les gardes, les crates, les risques, les décisions ouvertes, le critère d'acceptation côté agent |

Ordre de lecture : **cette page → 03 → 02 → 04 → 05 → 06** (01 si le contexte manque).

## Ce que ce plan recoupe, et ne doit pas reconstruire

| Entrée du ledger | Rapport |
|---|---|
| §X12 coût et complexité exposés aux agents | **cette fiche en est le plan.** Sa « première étape » (tier de stockage par symbole) est la tranche P3a. Son libellé `static_fact` / `empirical_estimate` est repris tel quel. |
| §X25 résumés de flux de valeurs | le **même** magasin de résumés interprocéduraux : un résumé par fonction, indexé par les clés d'interface canoniques. Une seule infrastructure, deux consommateurs. |
| §X28 détecteurs de performance | ils lisent les faits de coût ; ils ne les calculent pas. |
| §492 aucun outil MCP de profil | absorbé : `axle_profile` est l'outil de [04](04-surface-mcp-et-ascii.md). |
| §42 / §493 angle mort de la staticlib | **prérequis** : une mesure qui ignore une moitié des allocations fausse l'oracle. |
| §X1 / §93 / §234 un registre, deux façades | le `Report` est le premier cas d'usage concret ; la fiche ne tranche pas §234 mais lui fournit un cas. |
| [`../editor-lsp/LSP_MEMORY_HOVER_prepared.md`](../editor-lsp/LSP_MEMORY_HOVER_prepared.md) | le hover de tier est le cas **dégénéré** de l'analyse (un site, un tier, aucune plage). À livrer d'abord, elle ne perd rien. |
