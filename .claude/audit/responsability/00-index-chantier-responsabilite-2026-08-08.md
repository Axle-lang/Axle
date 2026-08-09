# Index du chantier « responsabilité » — 2026-08-08

> Point d'entrée du dossier `.claude/audit/responsability/`.
> Ledger de reprise : si la session est coupée, on repart d'ici.
> Branche `enrichssment`. Antécédent : `.claude/roadmap/responsibility-audit.md`
> (audit codegen/runtime/kernels/HIR, phases P0…P5 — partiellement livré).

## La thèse du chantier

Trois affirmations, dans cet ordre de priorité :

1. **Le kernel est un moteur, pas une bibliothèque de commodités.** Comme un
   moteur de jeu : le jeu ne pilote aucune mécanique, il appelle des fonctions
   qui font tout le travail pour lui. Toute logique longue, algorithmique, ou
   qui voyage à travers plusieurs passes / plusieurs fichiers appartient au
   kernel. Le kernel n'a **droit à aucun trou** : c'est le pire endroit où un
   bug puisse vivre, parce que tout le reste s'appuie dessus.
2. **Sema décide, codegen transcrit.** Toute décision de forme (pile ou tas ?
   boucle déroulable ? index non négatif ? ce pointeur peut-il être nul ?) est
   prise par une passe sema et **stampée sur le HIR**. Codegen lit le champ et
   émet. Il ne redérive rien — surtout pas depuis la forme d'un type ou depuis
   un nom de symbole.
3. **Le HIR doit être extrêmement riche.** Une donnée calculée est écrite, pas
   jetée puis recalculée (parfois deux fois, parfois différemment). Bons enums,
   bons structs, match total. Un `--emit=hir` doit se lire comme un dossier
   d'instruction : quelle stratégie a été retenue pour X, par quelle passe, et
   **pourquoi**.

Corollaires de maintenance : responsabilités à leur place, doublons remplacés
par des helpers bien nommés, fichiers courts et rangés par thématique, zéro
string ou message d'erreur sauvage, matchs exclusifs sans `_`, et des tests qui
**échouent réellement sans le fix**.

## État d'avancement

| Lot | État | Commit | Porte |
|---|---|---|---|
| L0 — identité des `HirNodeId` | ✅ | `78aebf71f` | 5247 → garde vue rouge puis verte |
| L1 — fautes de sûreté mémoire | ✅ | `81660980a` | 5437 tests, corpus 78/78 |
| L2 — moteurs infaillibles par typage | ✅ | `b29c6e0c3` | 5576 tests |
| L3a — porteurs HIR | ✅ | `a781a868f` | 5636 tests, schéma 24→25 |
| L3b — sema écrit, codegen lit | ✅ | `8485e3df7` | 5708 tests |
| L4 — codegen arrête de décider | ✅ | `7e040837a` + `2cdb16268` | 5767 tests |
| L5 — sema pilote les moteurs | ✅ | `7415b5c3c` | 5821 tests |
| L6 — métadonnées LLVM | ✅ | `5a598ff20` | 5836 tests |
| L7 — hygiène, portes, watchdogs | ✅ | `4af096c12` | 5836 tests, corpus 78/78, gates 32/32, self-test 27/0 |

Les huit lots sont livrés. **Ce que les lots n'ont pas couvert** est en
`.claude/roadmap/remaining.md` §16.6 — le reliquat y vit désormais, pas ici :
un rapport est un instantané daté, le ledger vivant est `remaining.md`.

**Trouvailles qui n'étaient pas dans les rapports** (découvertes en exécutant) :

- **L0** — l'unicité des `HirNodeId` était violée, mais pas par le vecteur cherché :
  `wrap_nullable_param` / `wrap_implicit_widening` donnaient au `Cast` l'id de
  son propre opérande, qui survivait comme son enfant. Atteignable par tout
  élargissement numérique implicite. Le voisin `trait_box` mintait un id frais
  **en documentant pourquoi**.
- **L1** — E0740 marchait les constructeurs **natifs**, dont le corps vide est
  une déclaration et non un chemin de construction ; et comptait un `T[N]`
  statique — du stockage inline — comme un propriétaire de pointeur.
- **L2** — `Diamond::seal` aurait rejeté ce que `expr/logic.rs` acceptait :
  une branche vivante sans bloc de sortie vivant n'a pas d'incoming, et le
  site avait raison contre le moteur.
- **L3** — **`Interval::is_nonneg` rend `true` sur ⊥**, et sema s'en sert pour
  élider la garde signée de `Div`/`Mod` (`range/eval.rs:272`,
  `positive_range.rs:78`). Une garde ponctuelle existe sur **un** site
  (`eval.rs:231`, « ⊥ vacuously fits any length »), pas sur les deux autres.
  Le prouveur unique refuse ⊥ ; **la bascule des deux consommateurs est L5**.
- **L3** — `diff_ub` lit les deux stores côte à côte sans jamais marcher à
  travers un intervalle : un plancher déposé et une relation ne composaient
  pas, alors que le contrat du store affirmait l'inverse.

**Dette datée, à solder en L5** : les tables `HashNodeId`-keyées restent en
double écriture (`div_guard_safe`, `loop_invariant_divisors`, `nonneg_values`,
`assume_suppressed`, `inlined_ctor_sites`, `discharged_faults`,
`call_site_unwind_cleanups`) — chacune garde des lecteurs internes à sema.

## Par où commencer

**`synthese-p0-verifies-et-ordre-de-bataille-2026-08-08.md`** — croisement des
six rapports : les P0 revérifiés par lecture directe du code, celui qui a été
nuancé, les six motifs systémiques, la contradiction à trancher en premier
(l'identité des `HirNodeId`), et l'ordre de bataille unifié avec ses
dépendances. Les six rapports ci-dessous sont le détail ; celui-là est la carte.

## Les six rapports

| # | Rapport | Périmètre |
|---|---|---|
| 1 | `sema-lowering-hir-builder-drift-2026-08-08.md` | `axle_sema` : `hir_builder`, `hir_checks`, `assignability`, `pretty`, `error`, `lib.rs` |
| 2 | `sema-passes-analyses-duplication-et-ordonnancement-2026-08-08.md` | `axle_sema` : `hir_analyses`, `hir_passes`, `hir_shared`, tests + invariants |
| 3 | `sema-kernel-moteurs-sous-pilotes-2026-08-08.md` | `axle_sema_kernel` ligne à ligne + comment sema le pilote |
| 4 | `codegen-architecture-responsabilites-hir-codegen-2026-08-08.md` | `axle_codegen` : architecture cible de `codegen/` + `hir_codegen/`, sites où codegen décide |
| 5 | `codegen-kernel-moteurs-et-metadata-llvm-2026-08-08.md` | `axle_codegen_kernel` ligne à ligne + `optimization/**` + métadonnées LLVM manquantes |
| 6 | `hir-appauvri-champs-manquants-et-hygiene-2026-08-08.md` | `axle_hir` champ par champ, doctrine `Stamped<T>`, couches, inventaires transverses |

Chaque rapport est autoportant et suit la même structure : périmètre →
cartographie exhaustive → constats priorisés (`P0` sûreté, `P1` structure,
`P2` hygiène) avec preuve `fichier:ligne` et garde associée → architecture
cible en ASCII → plan algorithmique (arbre d'appel, chaque cas traité) →
ordre de bataille → hors périmètre.

## Règles de reprise

- **Un rapport = un propriétaire.** Ne pas écrire dans le rapport d'un autre
  agent ; ajouter un rapport thématique si un sujet déborde.
- **Aucune modification de `crates/`, `tools/`, `tests/` dans la phase d'audit.**
  Les rapports décrivent la correction ; l'implémentation est une phase à part,
  livrée par tranches vertes.
- **Une garde par constat.** Un constat sans test ou watchdog qui échoue sans
  le fix n'est pas clos — il est seulement décrit.
- **Un watchdog non testé est une décoration** : toute nouvelle porte arrive
  avec sa fixture rejetée *et* sa fixture acceptée, câblées dans
  `tools/watchdogs/test_watchdogs.sh`.

## Vérification par phase

`cargo fmt --all --check` · `cargo clippy --workspace --all-targets` ·
`cargo test --workspace -j 2` · les watchdogs · `test_watchdogs.sh` ·
`cargo test -p axle_cli --test integration` (le corpus compile-and-run, seule
tripwire fiable contre un double-free : il se voit au code de sortie).

> Note poste : `cargo test --workspace` sans `-j 2` échoue ici en
> `os error 1455` (fichier de pagination insuffisant).
