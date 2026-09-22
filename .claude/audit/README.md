# `.claude/audit` — les campagnes, rangées par thème

> **Réorganisé le 9 août 2026.** L'arborescence était chronologique (`sprint-03` …
> `sprint-12`). Une fois chaque campagne réduite à son résidu ouvert, le numéro de sprint
> ne renseigne plus rien : on cherche par sujet, pas par date. La date de la campagne
> reste dans le nom de chaque fiche.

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
  reviews/      →   decisions/   ou   design/   ou   roadmap/
  ce qu'on a        ce qui est        ce qui est      le travail
  observé           tranché           conçu           à prendre
```

Un utilisateur écrit des milliers de lignes d'Axle et raconte ce que ça lui a coûté
([`reviews/`](reviews/README.md)). Chaque constat sort ensuite par une porte et une
seule : une décision qu'on ne rouvre pas ([`decisions/`](decisions/README.md)), un plan
assez précis pour être exécuté ([`design/`](design/README.md)), une entrée de ledger —
ou rien, parce que la vérification l'a démenti.

C'est la seule description de cette frontière : le README de chacun des trois ne dit que
ce que son dossier contient, et ce qu'il faut savoir avant de le croire.

## Les thèmes

| Dossier | Contenu | Vérifié contre l'arbre |
|---|---|---|
| `contract/` | contrats sema↔codegen : quel fait sema stampe, quel site codegen le lit | **oui** (2026-09-14) |
| `memory/` | invariants porteurs du modèle mémoire (escape, drop, unicité du free) | **oui** (2026-08-09) |
| `concurrency/` | lowering `spawn` / coroutines / `await`, unwind et teardown async | **oui** (2026-09-14) |
| `diagnostics/` | couverture du catalogue `E0xxx`, hints, forme des messages | **oui** (2026-08-09) |
| `tests/` | lacunes de couverture et architecture des fixtures | **oui** (2026-08-09) |
| `quality/` | dette transverse **du compilateur** : doc-drift, code mort, duplication, traversée HIR, layout, casts, `unsafe`, config pipeline | **oui** (2026-08-09) |
| `perf/sema-hir/` | passes HIR, une fiche par famille — **lire son README d'abord** : il porte les faits qui cadrent tout le raisonnement | **oui** (2026-08-31) |
| `perf/{codegen,linker,runtime}/` | émission IR, édition de liens, `libaxle_runtime` | **oui** (2026-08-31) |
| [`design/`](design/README.md) | plans **non construits**, rangés par sujet : `language/` (concurrence, `const`, propositions de syntaxe), `annotations/` (la campagne `axle_attr`), `tooling/` (build incrémental, fuzzing, MCP, CLI LLM, hover LSP) | **oui** (2026-09-14) — le statut est en tête de chaque plan |
| [`decisions/`](decisions/README.md) | le **registre** : ce qui est tranché et ne se rouvre pas, ce qui reste à trancher, et où vit l'argument de chacun | **oui** (2026-09-14) |
| [`reviews/`](reviews/README.md) | le langage **vu depuis un projet qui s'en sert** — smalt, voxel-axle, netaudit, sdl3-axle. Lire la colonne « vérifiée » avant le contenu | partiellement — une des trois seulement |
| `stdlib/` | consolidation `axle_runtime` / `axle_stdlib` | non |
| `AXLE_PERF_DEBUG_GUIDE.md` | documentation vivante (inspection LLVM, profilage, debug), pas un audit — reste à la racine, référencée par `@debugger`, `@perf` et la roadmap | — |

La colonne « vérifié » est la seule qui compte pour savoir ce qu'on peut tenir pour vrai.
Un lecteur qui ignore quelle moitié a été contrôlée doit tout recontrôler ; les fiches
non vérifiées portent plusieurs semaines de glissement de lignes, donc leurs
`fichier:ligne` sont des indications de lieu, pas des adresses.

## Ce que les campagnes ont laissé

**Élaguées et parties au ledger.** Sprint-08 (74 rapports, clos), les blocs `contract/` /
`codegen-bugs/` / `perf` de sprint-11 (leur résidu est dans `roadmap/README.md` §« Sprint-11
remediation » et `optimisations.md`), les deux livrables structurels de sprint-06 (arbre
d'appel et architecture cible, dépassés par le scheduler L0), et le doc de conception du
reactor IOCP (réalisé via le crate `polling`).

**Le trou connu, refermé le 14 septembre 2026.** Les fiches de juillet 2026 de
`contract/` et `codegen-bugs/` n'avaient jamais été vérifiées contre l'arbre. Elles
l'ont été, constat par constat : une quinzaine étaient closes et sont parties, quatre
fiches sont tombées entières (`CODEGEN_FIELD_GEP`, `CODEGEN_VARARGS_ABI`,
`CONTRACT_NULLABLE_OPTION`, et le catalogue `decisions/SYNTAX_COHERENCE` réduit de
dix-neuf propositions à cinq), et plusieurs affirmations devenues fausses ont été
corrigées sur place — le tag RTTI n'est plus `TypeId.0`, le jeu de payloads d'enum
accepté s'est élargi, le plafond d'alignement ne peut plus fauter. Ce qui survit est
reproduit dans l'arbre.

Le précédent qui justifie l'exercice : une de ces fiches décrivait le lien non
structurel entre les sites qui *lisent* le seed de hachage et le prologue qui
l'*écrit*. C'est arrivé — les globales ont été lues six fois et écrites nulle part,
tout hachage se faisant contre la clé zéro, sans crash ni diagnostic. C'est gardé
aujourd'hui par `check_hash_seed_before_use.sh`, dont l'en-tête raconte l'accident. La
fiche l'avait vu quatre semaines avant, et personne ne l'avait lue.

`perf/` est sorti de ce trou : ses 25 fiches ont été re-vérifiées contre l'arbre le
31 août 2026, leurs `fichier:ligne` rafraîchis, et les constats fermés supprimés —
`PERF_RUNTIME_IO_REACTOR` en entier (le réacteur a un seam epoll/kqueue/IOCP
persistant, `axle_runtime/src/concurrency/io_poller.rs`, et plus aucun `poll(2)`).

**`codegen-bugs/` est close.** Ses onze fiches ont été reprises constat par constat.
Trois sont tombées à la vérification seule — un `drop()` ne peut pas lever, donc le
destructeur non pollé était inerte ; le commentaire sur l'identité CSE avait déjà été
corrigé ; et les deux préconditions de la copie de tranche sont tenues par sema, avec
leur raisonnement écrit, si bien que l'assertion réclamée aurait contredit le module.
Trois ont été corrigées, chacune avec sa garde : la garde « bloc ouvert » est passée aux
portes d'émission du kernel — toutes, y compris les cinq assistants partagés de la
famille arithmétique qui enveloppaient la réponse LLVM eux-mêmes et sortaient quinze
portes de sa portée, `ArrayElementCleanup::classify` est devenue exhaustive
pour que les deux tables d'ownership cassent ensemble, et les deux inits de prologue sans
garde ont chacune un test d'IR. Le reste est au ledger — `reference.md` §0.06 pour les
hypothèses portées par un invariant extérieur, `refactor.md` §6.7 pour les distinctions
qu'un type devrait porter.

Ordre utile pour le triage restant : `contract/` (le recouvrement avec la campagne de
responsabilité d'août est là où les constats déjà clos se concentrent), puis `bugs/`.

## Sévérités

`S1` crash / UB / corruption mémoire / miscompile — `S2` bug de logique ou violation
d'architecture — `S3` convention / dette — `S4` nit.
