# `.claude/audit` — les campagnes, rangées par thème

> **Élagué le 9 octobre 2026.** Seize fiches sont parties : les campagnes dont le
> sujet est livré ou révolu **et** dont chaque constat encore ouvert a un foyer au
> ledger. Un rapport qui **cartographie des invariants**, **vérifie un contrat**
> ou **porte une conception** reste : son argument n'a pas d'autre porteur, et un
> résidu qui ne vivrait que dans une fiche supprimée serait un résidu perdu.

## Ce que ce dossier est, et n'est pas

Ces fiches sont des **snapshots datés**. Le travail ne se prend pas ici : il se prend
dans les ledgers vivants, [`roadmap/README.md`](../roadmap/README.md) pour la
correction et [`roadmap/optimisations.md`](../roadmap/optimisations.md) pour la perf. Une
fiche garde ce qu'un ledger ne peut pas porter — l'argument : pourquoi c'est un risque,
quelle forme de test le ferme, ce qui a déjà été essayé et écarté.

Corollaire : **un résidu qui ne vit que dans une fiche est un résidu perdu.** Quand une
campagne est traitée, ses constats ouverts montent au ledger et la fiche disparaît.

## Les trois dossiers qui ne sont pas des thèmes

La plupart des dossiers rangent des **campagnes d'audit** : quelqu'un a relu une part du
compilateur et en a tiré des constats. Trois ne font pas ça. Ils sont les étapes d'un
même chemin, et c'est le chemin qui les sépare — pas un classement par sujet :

```
  reviews/      →   decisions/   ou   proposals/   ou   roadmap/
  ce qu'on a        ce qui est        ce qui est      le travail
  observé           tranché           conçu           à prendre
```

Un utilisateur écrit des milliers de lignes d'Axle et raconte ce que ça lui a coûté
([`reviews/`](reviews/README.md)). Chaque constat sort ensuite par une porte et une
seule : une décision qu'on ne rouvre pas ([`decisions/`](decisions/README.md)), un plan
assez précis pour être exécuté ([`proposals/`](proposals/README.md)), une entrée de ledger —
ou rien, parce que la vérification l'a démenti.

C'est la seule description de cette frontière : le README de chacun des trois ne dit que
ce que son dossier contient, et ce qu'il faut savoir avant de le croire.

## Les thèmes

| Dossier | Contenu | Vérifié contre l'arbre |
|---|---|---|
| `contract/` | contrats sema↔codegen : quel fait sema stampe, quel site codegen le lit, et le canal par lequel les deux divergeraient | **oui** (2026-09-14) |
| `architecture/` | structure de `hir_builder` et de `hir_codegen` : ce que codegen décide encore, la coupe des dossiers et des fichiers, le vocabulaire AST ↔ HIR — trois fiches, chacune renvoyée par ses entrées du ledger (`§551` à `§560`) | **oui** (2026-11-11) |
| `concurrency/` | lowering `spawn` / coroutines / `await`, unwind et teardown async — cartographie d'invariants, pas liste de bugs | **oui** (2026-09-14) |
| `diagnostics/` | couverture du catalogue `E0xxx`, hints, **homogénéité de tournure des messages** | **oui** (2026-08-09) |
| `perf/sema-hir/` | passes HIR, une fiche par famille — **lire son README d'abord** : il porte la carte de ce qui reste | **oui** (2026-08-31) |
| `perf/{codegen,linker,runtime}/` | émission IR, édition de liens, `libaxle_runtime` — chaque fiche est un sujet ouvert qu'aucune entrée de `optimisations.md` ne porte | **oui** (2026-08-31) — les `fichier:ligne` ont dérivé, ce sont des indications de lieu |
| [`proposals/`](proposals/README.md) | plans **non construits**, un dossier par sujet, chacun avec son README : `resource-audit/` (mémoire et CPU), `agent-tooling/` (MCP, intelligence de projet), `editor-lsp/`, `build-and-testing/`, `codegen/`, `memory/`, `concurrency/`, `language/`, `types-and-contracts/`, `annotations/` | le statut est en tête de chaque plan |
| [`decisions/`](decisions/README.md) | le **registre** : ce qui est tranché et ne se rouvre pas, et où vit l'argument de chacun | **oui** (2026-09-14) |
| [`reviews/`](reviews/README.md) | la revue du langage vue depuis un projet qui s'en sert : la série du 14 octobre (synthèse et sept annexes), la RFC du 3 novembre (PDF) et deux revues de surface du 5 novembre ; l'index dit l'âge de chacune et ce qui a été retiré | **oui** (2026-11-07), sur les points périssables |
| `AXLE_PERF_DEBUG_GUIDE.md` | documentation vivante (inspection LLVM, profilage, debug), pas un audit — reste à la racine, référencée par `@debugger`, `@perf` et la roadmap | — |

## Sévérités

`S1` crash / UB / corruption mémoire / miscompile — `S2` bug de logique ou violation
d'architecture — `S3` convention / dette — `S4` nit.
