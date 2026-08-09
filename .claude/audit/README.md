# `.claude/audit` — les campagnes, rangées par thème

> **Réorganisé le 9 août 2026.** L'arborescence était chronologique (`sprint-03` …
> `sprint-12`). Une fois chaque campagne réduite à son résidu ouvert, le numéro de sprint
> ne renseigne plus rien : on cherche par sujet, pas par date. La date de la campagne
> reste dans le nom de chaque fiche.

## Ce que ce dossier est, et n'est pas

Ces fiches sont des **snapshots datés**. Le travail ne se prend pas ici : il se prend
dans les ledgers vivants, [`roadmap/remaining.md`](../roadmap/remaining.md) pour la
correction et [`roadmap/optimisations.md`](../roadmap/optimisations.md) pour la perf. Une
fiche garde ce qu'un ledger ne peut pas porter — l'argument : pourquoi c'est un risque,
quelle forme de test le ferme, ce qui a déjà été essayé et écarté.

Corollaire : **un résidu qui ne vit que dans une fiche est un résidu perdu.** Quand une
campagne est traitée, ses constats ouverts montent au ledger et la fiche disparaît.

## Les thèmes

| Dossier | Contenu | Vérifié contre l'arbre |
|---|---|---|
| `contract/` | contrats sema↔codegen : quel fait sema stampe, quel site codegen le lit | partiel (2026-08-09) |
| `bugs/` | correction front-end — sema, types, ownership, dispatch, monomorphisation | partiel |
| `codegen-bugs/` | correction codegen — HIR → LLVM IR, par sous-système | non |
| `memory/` | invariants porteurs du modèle mémoire (escape, drop, unicité du free) | **oui** (2026-08-09) |
| `concurrency/` | lowering `spawn` / coroutines / `await`, unwind et teardown async | **oui** (2026-08-09) |
| `diagnostics/` | couverture du catalogue `E0xxx`, hints, forme des messages | **oui** (2026-08-09) |
| `tests/` | lacunes de couverture et architecture des fixtures | **oui** (2026-08-09) |
| `quality/` | dette transverse : doc-drift, code mort, duplication, traversée HIR, layout, casts, `unsafe`, config pipeline | **oui** (2026-08-09) |
| `perf/sema-hir/` | passes HIR, une fiche par famille — **lire son README d'abord** : il porte les faits qui cadrent tout le raisonnement | **oui** |
| `perf/{codegen,linker,runtime}/` | émission IR, édition de liens, `libaxle_runtime` | `linker/` oui ; `codegen/` et `runtime/` non |
| `design/` | plans **non construits** : moteur d'annotations, build incrémental, serveur MCP, outillage LLM, jemalloc, fuzzing | statut vérifié en tête de chaque plan |
| `decisions/` | décisions prises **contre** la proposition d'origine, à ne pas rouvrir | **oui** (2026-08-09) |
| `stdlib/` | consolidation `axle_runtime` / `axle_stdlib` | non |
| `AXLE_PERF_DEBUG_GUIDE.md` | documentation vivante (inspection LLVM, profilage, debug), pas un audit — reste à la racine, référencée par `@debugger`, `@perf` et la roadmap | — |

La colonne « vérifié » est la seule qui compte pour savoir ce qu'on peut tenir pour vrai.
Un lecteur qui ignore quelle moitié a été contrôlée doit tout recontrôler ; les fiches
non vérifiées portent plusieurs semaines de glissement de lignes, donc leurs
`fichier:ligne` sont des indications de lieu, pas des adresses.

## Ce que les campagnes ont laissé

**Élaguées et parties au ledger.** Sprint-08 (74 rapports, clos), les blocs `contract/` /
`codegen-bugs/` / `perf` de sprint-11 (leur résidu est dans `remaining.md` §« Sprint-11
remediation » et `optimisations.md`), les deux livrables structurels de sprint-06 (arbre
d'appel et architecture cible, dépassés par le scheduler L0), et le doc de conception du
reactor IOCP (réalisé via le crate `polling`).

**Le trou connu : sprint-12 n'a jamais été trié.** Les fiches de juillet 2026 —
`contract/`, `codegen-bugs/`, `bugs/`, `perf/{codegen,linker,runtime}/` — n'ont **aucun**
constat dans les ledgers, et aucune passe de remédiation ne les a suivies. Une trentaine
sur cinquante-trois n'ont pas été re-vérifiées. C'est le travail qui reste, et il a un
précédent : une de ces fiches décrivait le lien non structurel entre les sites qui
*lisent* le seed de hachage et le prologue qui l'*écrit*. C'est arrivé — les globales ont
été lues six fois et écrites nulle part, tout hachage se faisant contre la clé zéro, sans
crash ni diagnostic. C'est gardé aujourd'hui par `check_hash_seed_before_use.sh`, dont
l'en-tête raconte l'accident. La fiche l'avait vu quatre semaines avant, et personne ne
l'avait lue.

Ordre utile pour le triage : `contract/` d'abord (le recouvrement avec la campagne de
responsabilité d'août est là où les constats déjà clos se concentrent), puis
`codegen-bugs/`, `bugs/`, et le reste de `perf/`.

## Sévérités

`S1` crash / UB / corruption mémoire / miscompile — `S2` bug de logique ou violation
d'architecture — `S3` convention / dette — `S4` nit.
