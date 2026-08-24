# Ledger — le travail ouvert, par thème

Ce dossier **est** le ledger. Il n'y a plus de `roadmap/README.md` : ses 2 500 lignes
étaient sept sujets dans un seul fichier, et personne ne lit un fichier de 2 500
lignes pour savoir ce qui reste sur les exceptions.

## Les sept fichiers

| Fichier | Ce qu'on y met |
|---|---|
| [`bugs.md`](bugs.md) | ce qui crashe, corrompt la mémoire ou miscompile |
| [`features.md`](features.md) | capacités langage / stdlib nouvelles |
| [`perf.md`](perf.md) | débit — sain par omission aujourd'hui |
| [`refactor.md`](refactor.md) | dette iso-comportement, aucune surface observable |
| [`tooling.md`](tooling.md) | compilateur-outillage, LSP, CLI, tests d'infra, benchmarks |
| [`docs.md`](docs.md) | dette documentaire interne |
| [`reference.md`](reference.md) | pas du travail : invariants, tripwires, conventions, checklists |

À côté, deux catalogues qui ne sont pas des listes de tâches :
[`optimisations.md`](optimisations.md) (le catalogue par **fait manquant** : ce
que le compilateur pourrait établir et n'établit pas, avec le prérequis qui
bloque chacun) et [`lsp-roadmap.md`](lsp-roadmap.md) (le périmètre LSP).

Une spec de chantier vit ici le temps d'être codée, et **part avec lui**. Ce qui
en survit est ce qui reste ouvert, replié dans le fichier thématique qui le
concerne — un fait résolu ne reste pas dans le ledger, sinon la seule façon de
savoir ce qui reste est de tout relire.

## Comment lire un `§N.M`

Les numéros sont des **identifiants stables** : ils ne suivent pas l'ordre du
document, ne se renumérotent pas, et **ne changent pas** quand une entrée déménage
d'un fichier à l'autre. C'est ce qui permet à un commentaire de code ou à une fiche
d'audit de citer `§6.3` sans se périmer au prochain rangement.

La table ci-dessous dit où chaque id vit aujourd'hui. C'est le seul endroit à mettre
à jour quand une entrée bouge.

| id | Sujet | Fichier |
|---|---|---|
| `§0` | ACTIVE WORKLIST — UAF / leak teardown blockers | [`bugs.md`](bugs.md) |
| `§0.0` | Kernel L0 / `hir_shared` — résidus ouverts | [`bugs.md`](bugs.md) |
| `§0.0.2` | `len_source` se documentait comme optionnelle et laissait tomber la garde de bornes | [`bugs.md`](bugs.md) |
| `§0.0.3` | Réécrire la forme d'allocation après `drop_insertion` free une adresse de pile | [`bugs.md`](bugs.md) |
| `§0.0.4` | `drop_insertion` n'émet rien pour un local de classe resté sur le tas | [`bugs.md`](bugs.md) |
| `§0.0.5` | `free(obj.champ)` hors de `drop()` libère deux fois | [`bugs.md`](bugs.md) |
| `§0.0.6` | Un `use` non enraciné en `std` n'est vérifié par personne | [`bugs.md`](bugs.md) |
| `§0.0.7` | `resolve_import` calcule le bon module et le jette | [`bugs.md`](bugs.md) |
| `§0.0.8` | Un builtin de prélude nu masque une fonction utilisateur | [`bugs.md`](bugs.md) |
| `§0.0.9` | Un builtin `void` se lie à une locale typée | [`bugs.md`](bugs.md) |
| `§0.1` | Sprint-08 drop/refcount — end-to-end sample proof (deferred) | [`bugs.md`](bugs.md) |
| `§0.2` | — Reliquat de session (ordre de reprise) | [`reference.md`](reference.md) |
| `§0.05` | Sprint-11 bug residuals — fix pass (état) | [`bugs.md`](bugs.md) |
| `§0.06` | Sprint-11 perf review — latent soundness hazards (deferred) | [`bugs.md`](bugs.md) |
| `§1` | Context & ground rules | [`reference.md`](reference.md) |
| `§2` | Open runtime bugs | [`bugs.md`](bugs.md) |
| `§3` | Native → Axle migration (strategic) | [`features.md`](features.md) |
| `§3.1` | Why it matters | [`features.md`](features.md) |
| `§3.2` | What blocks pure-Axle collections (LANGUAGE features) | [`features.md`](features.md) |
| `§3.3` | Migration state — what is pure Axle, what stays native | [`features.md`](features.md) |
| `§3.4` | Mid-term enabler: `axle_runtime::syscall` layer | [`features.md`](features.md) |
| `§3.5` | Long-term enabler: lambdas | [`features.md`](features.md) |
| `§3.7` | Pure-Axle (regular/heap) stdlib classes | [`features.md`](features.md) |
| `§4.1` | Handles cycle of life (P1) | [`bugs.md`](bugs.md) |
| `§4.2` | Migration `handles::with(...)` → `with_or_*` | [`refactor.md`](refactor.md) |
| `§5` | Sema work | [`features.md`](features.md) |
| `§5.6` | Match exhaustiveness beyond `bool` | [`features.md`](features.md) |
| `§5.7` | Loose-numeric `Return` / `CallArgument` (design discussion) | [`features.md`](features.md) |
| `§5.8` | Scalar-optimisation transform follow-ups | [`perf.md`](perf.md) |
| `§5.9` | Async — remaining ergonomic & cooperative work | [`features.md`](features.md) |
| `§5.10` | Field reclaim still flow-insensitive | [`features.md`](features.md) |
| `§5.11` | Trait / generics surface — residual edges | [`features.md`](features.md) |
| `§5.12` | Overload resolution — no ambiguity detection | [`features.md`](features.md) |
| `§6.0` | Métadonnées LLVM — les leviers bloqués côté moteur | [`perf.md`](perf.md) |
| `§6.1` | LLVM-EH stricte (re-open when inkwell exposes funclets) | [`features.md`](features.md) |
| `§6.1` | Tier arène — élargir la promotion du graphe possédé (Phase 3) | [`perf.md`](perf.md) |
| `§6.2` | Sema → HIR enrichment (move decisions out of codegen) | [`perf.md`](perf.md) |
| `§6.3` | LLVM metadata polish (sprint-01 LLVM_EMISSION_GAPS) | [`perf.md`](perf.md) |
| `§6.4` | Codegen perf (open) | [`perf.md`](perf.md) |
| `§6.5` | Codegen emission shape | [`perf.md`](perf.md) |
| `§6.6` | Other open codegen items | [`refactor.md`](refactor.md) |
| `§6.7` | Deferred-with-rationale (each has a doc-comment at source) | [`refactor.md`](refactor.md) |
| `§6.1b` | Tier arène — dette résiduelle | [`perf.md`](perf.md) |
| `§7` | LSP Phase 5 | [`tooling.md`](tooling.md) |
| `§7.1` | Editor distributions | [`tooling.md`](tooling.md) |
| `§8` | SIMD — follow-ups | [`features.md`](features.md) |
| `§9` | CLI / tooling | [`tooling.md`](tooling.md) |
| `§10` | Maintenance refactors | [`refactor.md`](refactor.md) |
| `§10.1` | Oversize files (> 400 LoC) — split needed | [`refactor.md`](refactor.md) |
| `§10.2` | Folder re-clustering proposed | [`refactor.md`](refactor.md) |
| `§10.3` | Architectural rewrites (gros chantiers) | [`refactor.md`](refactor.md) |
| `§10.4` | Visibility refactor | [`refactor.md`](refactor.md) |
| `§10.5` | Pipeline build vs CLI duplication | [`refactor.md`](refactor.md) |
| `§10.6` | DRY helpers (sprint-01 P3 items) | [`refactor.md`](refactor.md) |
| `§10.7` | Naming + visibility opportunistic cleanups | [`refactor.md`](refactor.md) |
| `§10.8` | Runtime — SSOT mémoire | [`refactor.md`](refactor.md) |
| `§11.1` | Conventions consolidées (rappel) | [`reference.md`](reference.md) |
| `§11.2` | Stdlib modules outstanding | [`features.md`](features.md) |
| `§11.3` | Open API decisions | [`reference.md`](reference.md) |
| `§11.4` | Known gaps (cosmetic / dependent) | [`reference.md`](reference.md) |
| `§12` | Resumption checklist | [`reference.md`](reference.md) |
| `§13` | Invariants to preserve | [`reference.md`](reference.md) |
| `§14` | Tripwires | [`reference.md`](reference.md) |
| `§15` | Audit-driven strategic chantiers | [`features.md`](features.md) |
| `§15.1` | Exception capture `!` postfix + `Result<T, E>` / `Option<T>` | [`features.md`](features.md) |
| `§15.2` | Incremental build / function-level cache | [`tooling.md`](tooling.md) |
| `§15.3` | Fuzzing infrastructure (libFuzzer + sanitizers matrix) | [`tooling.md`](tooling.md) |
| `§15.4` | Async follow-ups — reactor, scheduler, lifted gates | [`features.md`](features.md) |
| `§15.5` | Syntax coherence sweep (85 propositions) | [`features.md`](features.md) |
| `§15.6` | Stdlib Rust→Axle migration — detailed plan | [`features.md`](features.md) |
| `§15.7` | LSP handler taxonomy (optional) | [`refactor.md`](refactor.md) |
| `§15.8` | Sema↔codegen contract P0 violations | [`refactor.md`](refactor.md) |
| `§15.9` | Perf opportunities catalogue (sprint-02 PERF_AUDIT) | [`perf.md`](perf.md) |
| `§16` | Testing infrastructure | [`tooling.md`](tooling.md) |
| `§16.1` | Concurrency / race fixtures | [`tooling.md`](tooling.md) |
| `§16.2` | Property-based tests (proptest) | [`tooling.md`](tooling.md) |
| `§16.3` | Snapshot tests (insta) for LSP / diag / IR | [`tooling.md`](tooling.md) |
| `§16.4` | Fuzz harness integration | [`tooling.md`](tooling.md) |
| `§16.5` | Watchdog fixture coverage | [`tooling.md`](tooling.md) |
| `§16.6` | Residue of the responsibility campaign | [`tooling.md`](tooling.md) |
| `§17` | Documentation debt | [`docs.md`](docs.md) |
| `§18` | Multi-language benchmark infrastructure | [`tooling.md`](tooling.md) |
| `§18.1` | Phase A — `axle-benchmarks` repository init | [`tooling.md`](tooling.md) |
| `§18.2` | Phase B — Initial benchmark suite | [`tooling.md`](tooling.md) |
| `§18.3` | Phase D / E — CI pipeline | [`tooling.md`](tooling.md) |
| `§18.4` | Phase F — `/performance` dashboard | [`tooling.md`](tooling.md) |
| `§18.5` | Phase G — Long-tail | [`tooling.md`](tooling.md) |
| `§19` | Multi-crate / workspaces — follow-ups | [`features.md`](features.md) |
| `§20` | Entiers non signés — surface stdlib manquante | [`features.md`](features.md) |
| `§21.7` | Cast d'`enum` vers un entier sensible à l'ordre de déclaration | [`bugs.md`](bugs.md) |
| `§21.8` | `T \| null` sur un type valeur possédant une ressource | [`bugs.md`](bugs.md) |
| `§21.9` | `==` entre deux `struct` : accepté par sema, sans lowering | [`bugs.md`](bugs.md) |
| `§22.2` | `bincode` non maintenu — `stdlib_meta.bin` à migrer (wincode / postcard / rkyv) | [`bugs.md`](bugs.md) |
| `§22.3` | Deux recouvrements de longueur devenus redondants (gather_prefetch, len_source) | [`refactor.md`](refactor.md) |
| `§23.1` | Volumes de runner résiduels — le disque du VPS se remplit (côté runner) | [`tooling.md`](tooling.md) |

## Comment ajouter une entrée

Un id neuf, jamais réutilisé — même si l'ancien porteur est clos. Le fichier
thématique reçoit la section, la table ci-dessus reçoit sa ligne.

Ce qui compte dans une entrée n'est pas la description du manque, c'est **ce qui le
bloque** : le prérequis absent, le fait que sema ne stampe pas, la mesure qui dit de
ne pas le construire. Une entrée qui dit seulement « X serait bien » se relit dans six
mois sans qu'on sache pourquoi personne ne l'a fait.

Et une entrée qu'on ferme s'en va. L'historique vit dans `git log` ; un ledger qui
garde ce qui est fait concurrence celui qui garde ce qui reste, et le lecteur ne sait
plus dans lequel il est.

## Où vit le reste

| Chemin | Rôle |
|---|---|
| [`../audit/README.md`](../audit/README.md) | les campagnes d'audit, par thème — l'argument derrière une ligne de ledger |
| `../docs/` | les specs internes du compilateur (la conception, pas le reste-à-faire) |
| `../../CLAUDE.md` | navigation, build, test, délégation |
| `../rules/CONVENTIONS.md` | la constitution de code (CONV-001…036) |
