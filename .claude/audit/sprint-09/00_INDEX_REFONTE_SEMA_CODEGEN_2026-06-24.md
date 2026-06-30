# Refonte `sema` / `codegen` — kernel « constructeur de langage » (3 crates L0)

> **Date** : 24 juin 2026
> **Périmètre** : `crates/axle_sema`, `crates/axle_codegen`, avec `crates/axle_hir` / `crates/axle_common`. Lecture intégrale ciblée + `grep` ; chaque finding est sourcé `fichier:ligne`.
> **Mandat** : consolidation de l'existant. **Aucune feature.** Iso-sémantique — tests verts, programmes Axle valides compilent, programmes volontairement défectueux restent `result.is_failed` au même code d'erreur.
> **Thèse** : extraire de `sema` / `codegen` un **kernel de constructeurs de langage** — trois crates *bas niveau* (couche L0) qui encapsulent le **routage de passes**, le **moteur de dataflow / point fixe**, et la **construction d'IR**. `sema` et `codegen` deviennent des **couches d'application** qui se contentent d'*utiliser* ce kernel via ses API (passes, métriques, dataflow, IR-builder).

---

## 0. Le kernel — trois crates L0

```
  [L0] KERNEL DE CONSTRUCTION DE LANGAGE
  ┌─────────────────────────────────────────────────────────────────────────────────┐
  │  axle_sema_pass      ordonnanceur de passes générique                            │
  │                      (ordre, requires, gating, timing, hook post-run, métriques) │
  │  axle_sema_dataflow  moteur de point fixe monotone générique                     │
  │                      (treillis, fonction de transfert, solveur worklist,         │
  │                       sur CFG ou graphe d'appel, + métriques de convergence)     │
  │  axle_codegen_llvm   constructeur d'IR LLVM découplé du HIR                       │
  │                      (blocs, branches, φ, mémoire, losange, garde, appel runtime)│
  └─────────────────────────────────────────────────────────────────────────────────┘
        ▲ «use»                    ▲ «use»                    ▲ «use»
  axle_sema (politique : quelles passes, quels treillis)   axle_codegen (politique : quoi émettre)
```

> **Note de nommage** : les noms portent le **conscommateur** (`sema` / `codegen`) pour la
> lisibilité de l'arbre, mais le **code** reste agnostique d'Axle (aucune mention du HIR). Si une
> réutilisation cross-langage devient un objectif, un crate se renomme sans toucher au code.

---

## 1. État d'entrée — ce qui est DÉJÀ sain (pour ne pas auditer dans le vide)

```
  Tous les watchdogs CI (27)  ............................ 27 ✓   0 ✗
  Fichiers de production > 450 lignes  ................... 0   (les "gros" fichiers sont des tests)
  .unwrap() / panic! en production  ...................... 0
  Centralisation des messages d'erreur  ................. forte (284 sites `msg::*`, 9+21 modules)
  Constantes ABI / labels / seuils  ..................... déjà centralisées
  Découpage en fichiers thématiques  .................... déjà profond
```

Plusieurs exigences de la consigne sont **déjà satisfaites**. La dette réelle est
**architecturale et distribuée** : un même concept réimplémenté N fois, invisible aux watchdogs
ligne-à-ligne.

---

## 2. La cause racine, en une phrase

> Il n'existe pas de couche dédiée aux **mécaniques de construction de langage**. Ordonnancer
> des passes, résoudre un point fixe, construire de l'IR : ces mécaniques sont nées **dans**
> `sema` / `codegen`, mêlées à la politique Axle. Les faire évoluer exige de toucher mécanique
> **et** politique au même endroit, et la mécanique ne peut être ni réutilisée, ni réécrite
> isolément.

Quatre mesures, indépendantes, pointent vers cette cause :

| Symptôme | Mesure | Détail |
|---|---|---|
| Routage de passes codé **3 fois** | 15 + 23 + 13 | trois grammaires pour « exécuter une liste ordonnée de passes » |
| Point fixe **réinventé ~7 fois** | 4 call-graph + 3 CFG | worklist / treillis `meet` / intersection codés à la main par analyse |
| Construction d'IR **dispersée** | 219 + 203 ; 123 fichiers | `cg.mcg.builder.*`, `cg.context.*`, `use inkwell` |
| Helpers d'infra **mal placés** | 3 modules | couplés à `ProgramCodegen` |

---

## 3. Les rapports de la refonte (jeu complet, autonome)

| # | Fichier | Objet |
|---|---|---|
| 00 | `00_INDEX_REFONTE_SEMA_CODEGEN_2026-06-24.md` | ce document : cadrage, kernel, état d'entrée |
| 01 | `01_AUDIT_PROBLEMES_COMPLET_2026-06-24.md` | inventaire sourcé : routage ×3, point fixe ×7, dispersion IR, états illégaux, dette mémoire |
| 02 | `02_ARCHITECTURE_KERNEL_CONSTRUCTEURS_2026-06-24.md` | architecture cible : les 3 crates L0, schémas ASCII avant/après, réorg dossiers, nommage |
| 03 | `03_PLAN_ALGORITHMIQUE_ARBRE_APPEL_2026-06-24.md` | arbre d'appel cible sema + codegen, une fonction par cas, exhaustivité |
| 04 | `04_CATALOGUE_DOUBLONS_HELPERS_2026-06-24.md` | doublons massifs → helpers, classes porteuses d'état, constantes |
| 05 | `05_SURETE_MEMOIRE_MODELE_CLEANUP_2026-06-24.md` | « aucune merde mémoire » : double-free/fuites, modèle de cleanup unique |
| 06 | `06_KERNEL_DATAFLOW_FIXPOINT_2026-06-24.md` | **dédié** : `axle_sema_dataflow`, recensement des analyses migrables, treillis/transfert par analyse, métriques |

Lecture : **00 → 01 → 02 → 06 → 03 → 04 → 05** (le 06 détaille le pilier dataflow introduit au
02, à lire juste après l'architecture).

---

## 4. Comment la refonte répond à la consigne

| Consigne | Réponse | Rapport |
|---|---|---|
| Réduire complexité & dette | routage unifié (−≈430 L) ; point fixe unifié (~7 réécritures → 1 moteur) ; 123 → ~12 fichiers inkwell | 01, 02, 06 |
| Nouveaux crates + logique partagée | 3 crates L0 (`axle_sema_pass`, `axle_sema_dataflow`, `axle_codegen_llvm`) | 02 |
| Lib interne pour simplifier sema/codegen | `Schedule`, `solve`, `FnBuilder` : API étroites réutilisées partout | 02, 06 |
| Sema bas niveau / générique sur lequel axle_sema construit | kernel = passes + dataflow + métriques ; axle_sema fournit les treillis | 02, 06 |
| Accès aux API de passes / métriques | `axle_sema_pass` (timing par passe) + `axle_sema_dataflow` (itérations, convergence) | 02, 06 |
| Muter le langage sans toucher 100 fichiers | passe = 1 ligne ; analyse = 1 treillis ; nœud HIR = compilateur force le traitement | 02, 03, 06 |
| Conversion Rust → Axle | surface kernel étroite, fermée, sans dépendance Axle | 02 |
| Réutilisable autres langages | kernel paramétré, ne mentionne jamais le HIR | 02 |
| Aucune merde mémoire | modèle de cleanup unique ; `#![forbid(unsafe_code)]` en L0 | 05 |
| Optimiser le HIR avant LLVM | passe d'optim = 1 ligne de table, ordre vérifié | 02, 03 |
| Détecter doublons → helpers | catalogue sourcé + helpers nommés | 04 |
| Classes porteuses d'état + appels chaînés | `FnBuilder` / `Schedule` / le solveur portent l'état | 02, 04 |

---

## 5. Invariants de la refonte (à ne jamais casser)

1. **Iso-sémantique** : aucun `compile_pass` / `compile_fail` ne change de couleur ; codes
   `E0xxx` inchangés. **Critique pour le dataflow** : un treillis migré doit accepter/rejeter
   exactement les mêmes programmes (l'ownership est une analyse de sûreté).
2. **Ordre des passes préservé** : exécution en ordre de table déclarée, jamais re-trié.
3. **Contrat fondateur** : *sema décide, codegen transcrit*. `axle_codegen_llvm` ne lit jamais
   le HIR.
4. **Frontières de couche** : le kernel L0 ne dépend que de `axle_common` (et `inkwell` pour
   `axle_codegen_llvm`). Aucune dépendance montante.
5. **Migration incrémentale** : chaque étape laisse l'arbre compilable et tous les watchdogs
   verts. `axle_sema_dataflow` migré **une analyse à la fois** (le plus risqué — fait en dernier).
