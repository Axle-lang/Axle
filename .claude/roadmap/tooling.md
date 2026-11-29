# Tooling & infrastructure 🛠️

> Un des sept fichiers thématiques du ledger. Les numéros `§N.M` sont des
> **identifiants stables** : ils ne suivent pas l'ordre du document et ne changent
> pas quand une entrée bouge de fichier. La table qui dit dans quel fichier vit
> chaque id est dans [`README.md`](README.md).

*Outillage compilateur, LSP, CLI, tests d'infrastructure, benchmarks.*

---

## Index

| id | titre | sévérité | catégorie |
|---|---|---|---|
| `§332` | Ordre des phases : écoulement des perfs, perfs, nettoyage, puis fonctions CLI | 🟠 | Feuille de route et surface CLI à venir |
| `§333` | Pas de débogueur : ni DWARF (`-g`), ni adaptateur DAP | 🟡 | Feuille de route et surface CLI à venir |
| `§334` | Pas de playground web, et pas de cible WebAssembly | 🟡 | Feuille de route et surface CLI à venir |
| `§335` | La doc n'est ni embarquée dans le compilateur, ni versionnée, ni servie en `.md` aux agents | 🟡 | Feuille de route et surface CLI à venir |
| `§336` | Un hôte Windows doit installer à la main l'éditeur de liens système (CRT, SDK) | 🟡 | Feuille de route et surface CLI à venir |
| `§337` | Les changelogs ne sont pas publiés sur le site | 🟢 | Feuille de route et surface CLI à venir |
| `§338` | Surface de langage annoncée (macros, annotations, IR inline, JSON, intervalles) sans entrée de ledger | 🟢 | Feuille de route et surface CLI à venir |
| `§23.1` | Volumes de runner résiduels — le disque du VPS se remplit | 🟠 | Tests, fuzzing et CI |
| `§X8` | `axle test` : trancher §74, et décider d'abord où tournent les tests | 🟠 | Tests, fuzzing et CI |
| `§877` | `test_find_axle_lib_exhausted_search_reports_every_step` dépend de l'état de `target/` | 🟢 | Tests, fuzzing et CI |
| `§865` | Pas d'`axle fix` : une rupture de syntaxe se migre à la main | 🟠 | Feuille de route et surface CLI à venir |
| `§74` | Pas de `axle test` : un test utilisateur est un exemple à code de sortie | 🟡 | Tests, fuzzing et CI |
| `§88` | Codegen multiplateforme (MSVC / ELF / Mach-O) : les tests sont minces | 🟡 | Tests, fuzzing et CI |
| `§194` | Aucun test de bout en bout ne voit le `probe-stack` d'un thunk de `spawn` ou de `join` | 🟡 | Tests, fuzzing et CI |
| `§X9` | Profils de test : environnement, redirection réseau, serveurs à démarrer | 🟡 | Tests, fuzzing et CI |
| `§X13` | Suite d'évaluation agents, avec cliquet | 🟡 | Tests, fuzzing et CI |
| `§362` | Deux échantillons « parked then returned » fuient à `-O1` | 🟡 | Tests, fuzzing et CI |
| `§471` | Le formateur reconstruit commentaires, lignes vides et étendues depuis les octets | 🟡 | CLI, projet et chaîne de build |
| `§16.2` | Property-based tests (proptest) | — | Tests, fuzzing et CI |
| `§16.3` | Snapshot tests (insta) for LSP / diag / IR | — | Tests, fuzzing et CI |
| `§16.5` | Watchdog fixture coverage | — | Tests, fuzzing et CI |
| `§16.6` | Residue of the responsibility campaign | — | Tests, fuzzing et CI |
| `§15.3` | Fuzzing infrastructure (libFuzzer + sanitizers matrix) | — | Tests, fuzzing et CI |
| `§121` | Des sites attendent un enfant hors du watchdog, donc un échantillon qui ne rend pas la main fige encore la suite | — | Tests, fuzzing et CI |
| `§305` | Un thread hôte que le runtime n'a pas créé devient carrier 0 s'il lance la première tâche, et meurt avec ce que d'autres y ont parqué | — | Tests, fuzzing et CI |
| `§82` | `tests/http_server/README.md` §"What the numbers show" attend une mesure Linux | 🟡 | Benchmarks et mesure |
| `§X12` | Coût et complexité exposés aux agents : faits statiques, mesures, et §42 d'abord | 🟡 | Benchmarks et mesure |
| `§273` | `dijkstra_heap` lit son tas par un accès qui se tait hors bornes | 🟢 | Benchmarks et mesure |
| `§307` | Auditer le `.ll` d'un programme ou d'un corpus : la méthode n'existe que dans des scripts jetables | 🟡 | Benchmarks et mesure |
| `§18.2` | The named comparable suite | — | Benchmarks et mesure |
| `§18.4` | Dashboard residuals | — | Benchmarks et mesure |
| `§18.5` | Long-tail | — | Benchmarks et mesure |
| `§42` | Les deux côtés du compteur d'allocations ne couvrent pas les mêmes chemins | — | Benchmarks et mesure |
| `§492` | Aucun outil MCP de profil : un agent lit un rapport de terminal | 🟡 | Benchmarks et mesure |
| `§493` | Ce que l'arbre instrumenté ne voit pas | 🟡 | Benchmarks et mesure |
| `§494` | `axle profile --sample` : Windows ignore `--frequency` et `--timeout`, les autres plateformes n'ont rien | 🟢 | Benchmarks et mesure |
| `§496` | Auditer la mémoire et le CPU d'un programme : plan écrit, rien de construit | 🟠 | Benchmarks et mesure |
| `§X1` | Une seule déclaration d'outil, deux façades : trancher §234 sans doubler le code | 🟠 | Serveur MCP, introspection et outils pour agents |
| `§X2` | Les sorties d'outils ne disent pas leur âge : généraliser §92, §210, §255 | 🟠 | Serveur MCP, introspection et outils pour agents |
| `§X11` | MCP : les familles d'ancrage avant les familles d'analyse | 🟠 | Serveur MCP, introspection et outils pour agents |
| `§X20` | Doc et mémoire de projet : ce qui se calcule ne s'écrit pas | 🟠 | Serveur MCP, introspection et outils pour agents |
| `§X21` | Les effets dans les signatures publiques, pendant le chantier exceptions | 🟠 | Serveur MCP, introspection et outils pour agents |
| `§X22` | `view_expanded` et `context_pack` : la verbosité à la demande | 🟠 | Serveur MCP, introspection et outils pour agents |
| `§X25` | Résumés de flux de valeurs : la brique des revues de conception et de performance | 🟠 | Serveur MCP, introspection et outils pour agents |
| `§X28` | Détecteurs de performance : cache, vectorisation, sans compromis sur la qualité | 🟠 | Serveur MCP, introspection et outils pour agents |
| `§X4` | Taxonomie des codes de sortie (complète §93) | 🟡 | Serveur MCP, introspection et outils pour agents |
| `§X23` | findery × compilateur : découpage par le parser, expansion par le graphe | 🟡 | Serveur MCP, introspection et outils pour agents |
| `§X24` | Concevoir l'architecture en Axle : esquisses, couches, scénarios, conformance | 🟡 | Serveur MCP, introspection et outils pour agents |
| `§X26` | Catalogue de détecteurs de conception | 🟡 | Serveur MCP, introspection et outils pour agents |
| `§X27` | La boucle d'amélioration : conditions de convergence | 🟡 | Serveur MCP, introspection et outils pour agents |
| `§X29` | Les trouvailles agrégées priorisent le travail du compilateur | 🟢 | Serveur MCP, introspection et outils pour agents |
| `§X30` | Découper le travail multi-agents par partition du graphe | 🟢 | Serveur MCP, introspection et outils pour agents |
| `§92` | L'enveloppe MCP n'a pas d'empreinte déterministe | — | Serveur MCP, introspection et outils pour agents |
| `§93` | Aucune sortie machine sur la CLI | — | Serveur MCP, introspection et outils pour agents |
| `§210` | Le serveur MCP peut répondre depuis un binaire plus vieux que l'arbre, sans refuser | — | Serveur MCP, introspection et outils pour agents |
| `§234` | Une famille d'analyses exposée aux agents : sous-commande `axle` ou outil MCP ? | — | Serveur MCP, introspection et outils pour agents |
| `§X3` | Deux couches Salsa prévues, une de trop ? (§7 et §15.2) | 🟡 | Serveur de langage et éditeur |
| `§X17` | LSP : positions en unités UTF-16 | 🟡 | Serveur de langage et éditeur |
| `§7` | LSP Phase 5 | — | Serveur de langage et éditeur |
| `§7.1` | Editor distributions | — | Serveur de langage et éditeur |
| `§22.2` | `bincode` est mort : `stdlib_meta.bin` dépend d'un crate non maintenu | 🟠 | CLI, projet et chaîne de build |
| `§X5` | Gestionnaire de paquets : sources git, lockfile, graphe résolu | 🟠 | CLI, projet et chaîne de build |
| `§94` | Un symbole étranger lié deux fois, des deux côtés d'une frontière | 🟡 | CLI, projet et chaîne de build |
| `§193` | Rien ne refuse une image qui active les piles d'ombre (CET) | 🟡 | CLI, projet et chaîne de build |
| `§204` | Une construction croisée plie le stdlib et le runtime de l'hôte dans le module de la cible | 🟡 | CLI, projet et chaîne de build |
| `§255` | Le sous-module `smalt` est en retard, et rien ne le dit | 🟡 | CLI, projet et chaîne de build |
| `§X6` | Une dépendance peut apporter du code natif sans que rien ne le dise | 🟡 | CLI, projet et chaîne de build |
| `§57` | Sur un unix sans `futex`, l'attente des primitives de synchronisation est une sieste | 🟢 | CLI, projet et chaîne de build |
| `§274` | Les tags `llvm.ident` de rustc survivent dans un module sans code Rust | 🟢 | CLI, projet et chaîne de build |
| `§X7` | Vérifier le semver d'une bibliothèque avec la machinerie de R9 | 🟢 | CLI, projet et chaîne de build |
| `§X10` | `build` depuis un AST (génération par templates, SaaS) | 🟢 | CLI, projet et chaîne de build |
| `§X15` | Builds reproductibles | 🟢 | CLI, projet et chaîne de build |
| `§X16` | MD5 dans la stdlib | 🟢 | CLI, projet et chaîne de build |
| `§X18` | Toolchain épinglée par projet | 🟢 | CLI, projet et chaîne de build |
| `§X19` | Templates de projet depuis une source git | 🟢 | CLI, projet et chaîne de build |
| `§9` | CLI / tooling | — | CLI, projet et chaîne de build |
| `§15.2` | Incremental build / function-level cache | — | CLI, projet et chaîne de build |
| `§25` | Un hôte Windows ne peut pas lier pour Linux | — | CLI, projet et chaîne de build |
| `§129` | Un chemin cité hors des racines du gate échappe à `axle_doccheck` | 🟡 | Gates de documentation et de lint |
| `§150` | Le garde du seam d'environnement ne voit pas un lecteur qui ne cache pas | 🟡 | Gates de documentation et de lint |
| `§75` | La famille de warnings n'est pas déclarée, et rien ne l'émet | 🟢 | Gates de documentation et de lint |
| `§195` | Une méthode de classe stdlib portant `@link` échapperait à l'export des attentes | 🟢 | Gates de documentation et de lint |
| `§203` | `fact-write-outside-setter` ne connaît que les setters de `HirLocal` / `HirParameter` / `HirFunction` | 🟢 | Gates de documentation et de lint |
| `§X14` | `llms.txt` et doc condensée, tenus par `axle_doccheck` | 🟢 | Gates de documentation et de lint |
| `§26` | R9 ne voit pas ce qu'un `use` lie à travers un seam | — | Gates de documentation et de lint |
| `§209` | La table « les dix plus gros fichiers » de `sema/tree.md` est tenue à la main et ne se régénère pas | — | Gates de documentation et de lint |
| `§542` | Deux codes sans échantillon `compile_fail`, et deux diagnostics qui disent autre chose que la règle | 🟢 | Tests, fuzzing et CI |
| `§543` | Un éditeur lancé au plancher `-O0` retrouverait les transformations que `for_lsp` écarte | 🟢 | Serveur de langage et éditeur |
| `§878` | Coloration sémantique : `defaultLibrary` sans fait d'origine, ni opérateurs, ni `full/delta`, ni mots-clés quand l'analyse échoue | 🟡 | Serveur de langage et éditeur |
| `§544` | `axle toolchain install` n'a jamais été joué de bout en bout | 🟠 | CLI, projet et chaîne de build |
| `§545` | Aucun artefact ne montre l'IR du chemin élagué par `reach` | 🟡 | Tests, fuzzing et CI |
| `§634` | Les fichiers de `axle_codegen` et de son noyau que la vague de tests n'a pas couverts | 🟢 | Tests, fuzzing et CI |

---

## Feuille de route et surface CLI à venir

L'ordre de travail annoncé, et ce que la CLI et le site n'ont pas encore. Les trois premières phases tirent dans les autres fichiers du ledger ; la quatrième est ce fichier.

### §332 — Ordre des phases : écoulement des perfs, perfs, nettoyage, puis fonctions CLI 🟠

Quatre phases, dans cet ordre, chacune fermée avant la suivante :

1. **Écoulement des perfs** — écouler le reliquat de [`perf.md`](perf.md) et le catalogue de
   [`optimisations.md`](optimisations.md) qui est déjà établi et seulement non livré : les
   entrées dont le prérequis est levé passent d'abord, celles qui attendent un fait de sema
   restent. Sortie : plus aucune entrée de `perf.md` dont le blocage est levé.
2. **Perfs** — la phase d'optimisation proprement dite : réduire l'écart avec C++ et Rust, puis
   le dépasser. Se mesure avec `axle bench --compare cpp,rust`, jamais à l'œil (§18.2, §18.5,
   §82). Sortie : la suite nommée de §18.2 existe et le cliquet de §18.5 tient la position
   acquise.
3. **Nettoyage du code** — [`cleanup.md`](cleanup.md) puis [`refactor.md`](refactor.md), à
   comportement constant. Sortie : le chantier de `cleanup.md` clos, ses entrées supprimées.
4. **Fonctions CLI** — la surface de ce fichier : §X4, §93, §X8/§74, §X5, §333 à §337.
   Ordre proposé par dépendance, à confirmer : §X4 (codes de sortie, S, débloque §X5 et §X8) →
   §93 → §X8 → §X5 → §336 → §333 → §334 → §335 → §337.

Pourquoi cet ordre : une surface CLI figée avant l'optimisation gèle des formats (`--emit`,
rapports, lockfile) que les phases 1 à 3 font encore bouger ; l'inverse ne coûte rien. Le
nettoyage passe avant les fonctions parce qu'il touche les cinq crates du cœur que toute
sous-commande nouvelle traverse.

> **À reconfirmer :** « écoulement de perfs » est lu ici comme « écouler le reliquat de
> `perf.md` » ; si le sens voulu est autre, la phase 1 est à redéfinir.

Où chaque point de la feuille de route fonctionnelle vit :

| Point annoncé | Où |
|---|---|
| Réduire l'écart avec C++/Rust, puis le dépasser | phases 1 et 2 ; [`perf.md`](perf.md), [`optimisations.md`](optimisations.md) |
| Système de tests unitaires | §X8, §74, §X9 |
| Gestionnaire de paquets sur dépôt git | §X5, §X6, §X19 |
| Débogueur | §333 ; `-g` dans §9 ; DAP dans [`lsp-roadmap.md`](lsp-roadmap.md) |
| Profileur, compteurs matériels | existe (`axle profile`) ; compteurs dans §9 ; tableau de bord §18.4 |
| LSP VS Code à consolider, plugin JetBrains | §7.1, §7, [`lsp-roadmap.md`](lsp-roadmap.md) |
| Playground web, cible WebAssembly limitée | §334 |
| Docs embarquées, versionnées, lisibles par les agents | §335, §X14, §X11 |
| Setup de l'éditeur de liens système depuis Axle | §336, §25, §X18 |
| Changelogs sur le site | §337 |
| Macros, annotations, IR inline, JSON, intervalles numériques, GPU, runtime dynamique | §338 |

Ce qui figure comme livré dans la feuille de route (compilation Windows/Linux, banc embarqué,
flamegraph alpha, stdlib native puis réécrite en Axle, docs consolidées, documentation du
langage) n'a pas d'entrée : il n'y a rien d'ouvert à y suivre.

**Où** : ce dossier ; aucun code.
**Docs** : [`README.md`](README.md).
**Taille** : S (l'ordre), les phases portent leur propre taille.
**Dépendances** : aucune.

**Ce qui bloque** : rien pour poser l'ordre. Chaque phase se ferme sur ses propres sorties
ci-dessus, pas sur une date.

**Garde** : aucune mécanique ; l'entrée disparaît quand la phase 4 est ouverte.

### §333 — Pas de débogueur : ni DWARF (`-g`), ni adaptateur DAP 🟡

Aucun appel à `inkwell::debug_info::DebugInfoBuilder` n'existe côté codegen (§9) : ni table
ligne↔source, ni description de types, ni portée de variable. Sans DWARF, ni gdb, ni lldb, ni
`perf` n'ont rien à lire, et le profileur ne symbolise que par les symboles de l'exécutable.
Côté éditeur, l'extension VS Code ne contribue aucun débogueur (`package.json` sans section
`debuggers`, voir `lsp-roadmap.md`). Un débogueur est donc deux chantiers empilés : l'émission
(codegen) puis l'adaptateur (DAP, qui lance gdb/lldb ou parle à un stub).

**Où** : `crates/3-codegen/axle_codegen/` (émetteur de debug-info),
`crates/6-tools/axle_cli/src/cli_args.rs` (`-g`), `editors/vscode/package.json`.
**Docs** : `.claude/docs/codegen/binary/linker.md` ; [`lsp-roadmap.md`](lsp-roadmap.md).
**Taille** : L (DWARF), M (DAP). **Dépendances** : §9 (`--no-strip`), §X15 (les chemins absolus
du DWARF cassent la reproductibilité).

**Ce qui bloque** : décider quels faits sema portent la portée des variables, car un local que
l'inlining ou `inline_trivial` fait disparaître n'a plus de portée à décrire ; et les nœuds
synthétisés (`Span::RuntimeSynth`) n'ont pas de ligne source.

**Garde** : un échantillon compilé avec `-g` dont `llvm-dwarfdump --debug-line` rend une
table non vide pointant le `.axle`, et le même sans `-g` qui n'en rend aucune.

### §334 — Pas de playground web, et pas de cible WebAssembly 🟡

Le playground voulu suppose de pouvoir viser WebAssembly, ou de compiler côté serveur. Aucune
cible wasm n'existe : `target.rs` ne cite `wasm32` que dans un commentaire, les runtimes
(`axle_runtime`, `axle_stdlib`) sont des archives natives, et les tâches empilées changent de
pile par assembleur propre à l'architecture (`concurrency/stack/switch/`). Deux formes, à
trancher :

- **côté serveur** : le site envoie la source, un service compile et exécute en bac à sable.
  Aucun travail de cible, mais une surface d'exécution de code arbitraire à isoler ;
- **dans le navigateur** : le compilateur cible wasm et s'exécute dans la page. Il faut une
  cible `--target wasm32` limitée (sans `spawn` empilé, sans FFI libc) **et** un compilateur qui
  tourne dans le navigateur, ce que LLVM 21 lié statiquement rend lourd.

**Où** : `crates/3-codegen/axle_codegen/src/target.rs` (`TargetSpec`),
`crates/4-runtime/axle_runtime/src/concurrency/stack/switch/`, `web/apps/`.
**Docs** : `.claude/docs/overview/ports.md` (le mécanisme de cible).
**Taille** : L. **Dépendances** : §204 (la même frontière de cible pour les blobs), §88.

**Ce qui bloque** : la décision serveur ou navigateur, qui décide si la cible wasm est un
préalable ou un second chantier ; et ce qu'un « mode limité » refuse, qui doit être une liste
de diagnostics nommés, pas un échec au lien.

**Détail de la cible** : [`wasm.md`](wasm.md) (§585 à §591).

**Garde** : pour la cible, un échantillon `compile_pass` qui produit un module wasm valide
(`wasm-validate`) et un `compile_fail` par construction refusée en mode limité.

### §335 — La doc n'est ni embarquée dans le compilateur, ni versionnée, ni servie en `.md` aux agents 🟡

`docs/src/` est la source, rendue par `web/apps/docs` (`web/tools/gen-docs.ts` la régénère au
`prebuild`). Rien ne la met dans le binaire, rien n'en garde une version par release, et un agent
sans accès au site n'a que le dépôt. Trois demandes, un même manque :

- **embarquée** : `axle docs <sujet>` sert la page livrée avec ce binaire, dont le contenu est
  celui de la version qui l'embarque, comme le blob de la stdlib ;
- **versionnée** : le site garde les pages de chaque release ;
- **accessible en `.md`** : les sources telles quelles, sans passer par le rendu.

L'embarquée résout les deux autres pour un agent, et §X11 (`docs.concept`) en est la façade
MCP. Le piège est celui de §210 et §255 : une doc embarquée qui ne dit pas sa version est un
artefact qui ne dit pas son âge.

**Où** : `crates/6-tools/axle_cli/src/cli_args.rs` (sous-commande), `docs/src/`,
`web/tools/gen-docs.ts`, `crates/6-tools/axle_stdlib_drift/` (l'empreinte à réutiliser).
**Docs** : `.claude/docs/overview/doc-integrity.md` ; `docs/src/toolchain/cli.md`.
**Taille** : M (embarquée), M (versionnée). **Dépendances** : §X14, §X11, §X2 (l'en-tête de version).

**Ce qui bloque** : la taille ajoutée au binaire et si les pages sont comprimées ; et que les
blocs ` ```axle ` embarqués sont tenus par le gate `doc_blocks`, donc la copie livrée est une
copie qui compile.

**Garde** : `axle docs` rend, pour chaque page de `docs/src/`, le texte de cette page et la
version du binaire ; un build dont la doc embarquée diffère de `docs/src/` échoue.

### §336 — Un hôte Windows doit installer à la main l'éditeur de liens système (CRT, SDK) 🟡

LLD est lié dans le processus (`axle_codegen_kernel::lld::link`) : l'utilisateur n'installe pas
`lld-link.exe`. Reste ce qu'un lien MSVC demande en plus, les bibliothèques C d'exécution et du
SDK Windows, que `SETUP-WINDOWS.md` fait installer à la main par les Build Tools de Visual
Studio. Voulu : que `axle` les récupère lui-même (par exemple en pilotant `msvc-kit`, un
téléchargeur de la chaîne MSVC sans Visual Studio) et écrive les chemins pour le lien. Le dépôt
ne mentionne `msvc-kit` nulle part : c'est une piste, pas une dépendance.

**Où** : `crates/3-codegen/axle_codegen/src/binary/linker.rs` et `binary/linker/argv.rs`
(la ligne de lien et ses `/LIBPATH:`), `SETUP-WINDOWS.md`.
**Docs** : `.claude/docs/codegen/binary/linker.md`.
**Taille** : M. **Dépendances** : §25 (la même sonde de chaînes), §X18 (épingler la version).

**Ce qui bloque** : un téléchargement tiers que le compilateur ne doit pas faire sans que
l'utilisateur l'ait demandé (`axle setup`, jamais `axle build`) ; et le principe de §X5 : le
compilateur ne fait pas de réseau.

**Garde** : sur un hôte sans Visual Studio, `axle setup` puis `axle build` d'un `hello` rendent
un exécutable qui tourne ; `axle build` seul, sans `setup`, refuse avec un diagnostic qui nomme
la commande à lancer.

### §337 — Les changelogs ne sont pas publiés sur le site 🟢

`CHANGELOG.md` est écrit pour les utilisateurs du langage (Keep a Changelog), et aucune route de
`web/apps/landing/src/routes/` ni de `web/apps/docs` ne le rend. Il doit être **généré** depuis
le fichier, jamais recopié (§209) : une page par version, l'ancre stable.

**Où** : `CHANGELOG.md`, `web/apps/landing/src/routes/`, `web/tools/gen-docs.ts`.
**Docs** : aucune.
**Taille** : S. **Dépendances** : aucune.

**Garde** : la page liste chaque version de `CHANGELOG.md` ; en ajouter une sans régénérer
rougit le build du site.

### §338 — Surface de langage annoncée (macros, annotations, IR inline, JSON, intervalles) sans entrée de ledger 🟢

Annoncés pour après la production et absents de [`features.md`](features.md) : un système de
macros à la Rust ; des annotations définies par l'utilisateur (Java/TS) ; l'écriture d'IR LLVM
inline, lue et injectée par codegen ; des intervalles numériques à la Ada avec preuve exigée à
la compilation ; un runtime d'exécution dynamique qui importe des `.axle` au run. Deux autres ont
une trace : le GPU (spécifié, aucun code, `.claude/docs/gpu/`) et le JSON natif (`JsonValue`
attend l'allocation dynamique et les génériques, voir `features.md`).

Pas d'entrée détaillée ici : ce sont des changements de langage, qui relèvent de `features.md`
et d'une spécification (`@planner`) avant toute ligne de Rust. Cette entrée ne fait que garder
la liste jusqu'à ce que chacun ait la sienne.

**Où** : [`features.md`](features.md) ; `.claude/docs/gpu/`.
**Docs** : `.claude/docs/language.md`.
**Taille** : L chacun. **Dépendances** : phase 4 de §332 pour ce qui touche la CLI.

**Ce qui bloque** : une spécification par sujet. Les intervalles numériques demandent en plus
une preuve de sema (les analyses de bornes de `.claude/docs/sema/analyses/lowering-stamps/bounds-and-length.md` en sont le point de départ), les IR inline un contrat avec l'optimiseur.

**Garde** : aucune ; chaque sujet obtient la sienne quand il quitte cette liste.

---

## Tests, fuzzing et CI

Infrastructure de tests (propriétés, instantanés, fuzzing), couverture des gates, exécuteur de tests utilisateur et volumes de runner.

### §545 — Aucun artefact ne montre l'IR du chemin élagué par `reach` 🟡

Un build de binaire retire les corps que `main` n'atteint pas (`hir_passes::reach`), ce
qui change aussi les faits calculés sur tout le programme : moins d'appelants, moins
d'écrivains d'un champ. Toutes les sorties d'inspection (`--emit=llvm`, `llvm-raw`, `asm`,
`hir`, `decisions`) gardent au contraire tous les corps. L'IR du binaire n'est donc
visible nulle part, et les planchers IR des bancs (`bench_ir_floor`) mesurent le programme
non élagué. Seul le corpus exécuté exerce le chemin élagué.

**Repro** : un programme dont une fonction n'est appelée par personne ; `--emit=llvm` la
montre, le binaire ne la contient pas, et rien ne permet de lire l'IR du second.

**Pistes** : un drapeau d'inspection (`--emit=llvm --as-linked`, ou une variable
d'environnement lue par le pilote) qui demande `UnreachedBodies::Dropped` pour une sortie
texte ; puis une seconde colonne de planchers IR mesurée sous ce drapeau.

**Où** : `crates/6-tools/axle_cli/src/pipeline/emit.rs` (`EmitKind::unreached_bodies`),
`crates/6-tools/axle_cli/tests/integration/bench_ir_floor.rs`.
**Docs** : `.claude/docs/sema/transforms/reach.md`.

**Garde** : un test IR qui lit le module élagué d'un programme à fonction morte et n'y
trouve qu'une déclaration.

**Taille** : S pour le drapeau, M avec les planchers.

### §542 — Deux codes sans échantillon `compile_fail`, et deux diagnostics qui disent autre chose que la règle 🟢

Quatre écarts entre le catalogue des diagnostics et ce qui est prouvé ou affiché, relevés
en relisant les pages contre le code :

- **E0711** (`spawn` d'une méthode de classe-poignée de la stdlib,
  `hir_checks/unsupported_features.rs`) n'a aucun échantillon sous
  `tests/samples/compile_fail/` : rien ne tient le code ni le texte.
- **E0709** (champ typé par un trait dont un implémenteur est une classe) n'a pas
  d'échantillon non plus, et `compile_fail/oop/trait_typed_field.axle`, qui écrit exactement
  cette forme, attend **E0513**. Soit E0513 passe avant et E0709 est inatteignable pour cette
  forme, soit les deux pages (`errors/codes/unimplemented.md`, `language/traits-and-generics.md`)
  décrivent une règle que le compilateur n'applique pas. À trancher en réduisant le cas.
- **E0770** refuse aussi un type valeur (struct, enum) comme opérande de `synchronized`,
  mais son indice (`error/msg/async_rules.rs`) ne les nomme pas.
- **E0292** dit « this machine » alors que le plafond de voies suit `--target`,
  `--target-cpu` et `--target-features` (`axle_cli/src/pipeline/mod.rs`,
  `simd_capabilities`) : en compilation croisée le texte désigne la mauvaise machine.

**Repro** : `grep -rl E0711 tests/samples/compile_fail` ne renvoie rien ; la première ligne
de `tests/samples/compile_fail/oop/trait_typed_field.axle` est `// EXPECT_ERROR: E0513`.

**Garde** : un échantillon `compile_fail` par code (E0711, E0709 ou la suppression de sa
ligne au catalogue), un pour `synchronized` sur un struct, et un test du texte de E0292
construit avec une cible autre que l'hôte.

**Où** : `crates/2-sema/axle_sema/src/error/msg/{unsupported,async_rules,simd}.rs`,
`.claude/docs/errors/catalogue.md`, `.claude/docs/errors/codes/`.
**Taille** : S.

### 23.1. Volumes de runner résiduels — le disque du VPS se remplit 🟠

Ce qui reste est **côté runner**, hors de portée du dépôt, et s'accumule à
quatre endroits dont aucun ne se vide tout seul :

1. **Les couches des anciennes `$CI_REGISTRY_IMAGE/ci:latest`.** Le suspect
   principal. L'image CI est lourde (LLVM 21 + Rust + nightly + cargo-fuzz +
   llvm-tools) et republier `ci:latest` laisse la précédente sur le runner en
   couches non taguées, que rien ne retire. Aucun job du dépôt ne construit
   d'image — elles sont seulement tirées, et jamais élaguées.
   Parade : `docker image prune -af --filter "until=168h"` en cron.
2. **Volumes de cache dont le projet ou le slot n'existe plus.** Le
   `config.toml` du runner déclare bien `volumes = ["/cache"]` avec
   `disable_cache = false`, donc les volumes sont **nommés et bornés en
   nombre** (`runner-<token>-project-<id>-concurrent-<slot>-cache-<hash>`,
   soit projets × slots) — ce ne sont pas des volumes anonymes par job. Ce qui
   grossit est leur *contenu*, un zip par clé de cache, ce que les correctifs
   `target/` ci-dessus bornent. Restent ceux devenus orphelins :
   `docker run --rm -v /var/run/docker.sock:/var/run/docker.sock
   gitlab/gitlab-runner-helper:x86_64-latest clear-docker-cache`.
3. **`/var/run/docker.sock` monté dans chaque job.** Aucun pipeline d'ici ne
   s'en sert. Il donne à n'importe quel job un accès root à l'hôte via le
   daemon, et les couches que produirait un *autre* projet du runner tombent
   sur le même disque. À retirer du `config.toml` si rien n'en dépend.
4. **Le répertoire de build** (`/builds/<groupe>/<projet>`), réutilisé entre
   jobs. `GIT_CLEAN_FLAGS` vaut `-ffdx` par défaut, ce qui efface `target/` à
   chaque job ; si quelqu'un l'a mis à `-ffd` ou `none` sur ce runner, `target/`
   y grossit exactement comme il grossissait localement (209 Go mesurés sur
   la machine de dev, dont 66 Go de `incremental` sur 317 592 fichiers).

**Où** : hors dépôt (`config.toml` du runner, cron de l'hôte). Le seul producteur
d'image du dépôt est `.gitlab/docker/build-and-push.sh`, lancé à la main
(aucun job ne l'appelle).
**Docs** : aucune — l'entrée est côté exploitation. `.gitlab/docker/Dockerfile`
pour ce que contient l'image.
**Garde** : aucune côté dépôt ; la vérification est la mesure avant/après
(`docker system df -v`) relevée à chaque cron.
**Taille** : S. **Dépendances** : aucune.
**Ce qui bloque** : un accès root au runner ; rien dans le dépôt ne peut le faire.

À faire, dans l'ordre de rendement : relever lequel occupe le disque —
`docker system df -v` puis
`du -sh /var/lib/docker/overlay2 /var/lib/docker/volumes /builds` (overlay2 =
les images, volumes = les caches, /builds = les répertoires de travail) — puis
appliquer le cron. Rien de tout ça n'est versionné ici — d'où cette entrée plutôt qu'un
correctif.

### §865 — Pas d'`axle fix` : une rupture de syntaxe se migre à la main 🟠

Chaque rupture récente a été migrée par des scripts jetables qui lisaient les diagnostics : `let mut`
→ `var`, les marques `mut` / `own` à l'appel (E0798, plus de 500 sites dans les samples, les tests
Rust et la doc), `copy` (E0799). ludax en a encore 6 145 `let mut`, 4 703 paramètres `mut` dont les
appels doivent écrire `mut`, et D2 (§866) en ajoute (`extends`, `enum E as T`, `impl … for`).

**Cible** : `axle fix [--check] [chemins]` applique les corrections que le compilateur connaît déjà,
portées par la charge structurée des diagnostics (`SemanticErrorData`, déjà lue par le LSP) : chaque
diagnostic migrable déclare son remplacement (texte, étendue) ; `fix` les applique et relance jusqu'au
point fixe. Les mêmes corrections deviennent des actions rapides de l'éditeur.

**Où** : `crates/6-tools/axle_cli/src/commands/`, `crates/2-sema/axle_sema/src/error/diag.rs`
(`SemanticErrorData`), `crates/6-tools/axle_lsp` (actions rapides).
**Garde** : un corpus avant / après par rupture migrable, `fix` idempotent (une seconde passe ne change
rien).
**Taille** : M. **Dépendances** : §499 (politique de rupture), §866.

### §X8 — `axle test` : trancher §74, et décider d'abord où tournent les tests 🟠

§74 propose (a) attribut + runner intégré, (b) convention `tests/*.axle` +
assertions en stdlib, (c) rien. Proposition : **(b) maintenant, (a) ensuite**, avec
le même format de rapport. (b) fixe le runner, le rapport JSON et le code de sortie
(§X4) sans toucher au front-end ; (a) n'ajoute que la découverte (`@test`, cohérent
avec `@target` / `@vectorize`).

La décision qui conditionne les deux est **le modèle d'exécution**, et deux entrées
de ce fichier la tranchent presque :

- **§305** : un thread que le runtime n'a pas créé peut devenir carrier 0, prendre la
  tâche d'un autre test, mourir, et laisser un réveil posté dans l'inbox d'un mort. Un
  runner qui ferait tourner des tests Axle utilisateurs sur des threads qu'il crée
  lui-même reproduirait §305 chez l'utilisateur.
- **§150** : le runtime **cache** l'environnement à la première création de fil. Un
  runner qui changerait l'env entre deux tests d'un même processus ne serait pas vu.

Les deux plaident pour **un processus par test (ou par profil, §X9)**, exécuté par
`run_under_watchdog` (§121) : échéance, drainage des tuyaux, kill + reap, et un
`TimedOut` qui **nomme** le test. Coût : un lancement de processus par test — à
mesurer avant de l'optimiser.

**Constat (vérifié)** : aucune sous-commande `axle test` n'existe ; `run_under_watchdog` (`crates/6-tools/axle_cli/tests/integration/run.rs`) ne sert que le harnais de tests du dépôt, pas un utilisateur.

**Où** : `crates/6-tools/axle_cli/src/commands/` (nouvelle sous-commande), `crates/6-tools/axle_cli/tests/integration/run.rs` (exécuteur à généraliser).
**Docs** : `docs/src/toolchain/cli.md` ; `.claude/docs/overview/watchdogs.md`.
**Taille** : M.
**Première étape** : `axle test` qui lance chaque `tests/*.axle` dans un processus, par la convention (b), et rend le code de sortie de §X4.

**Garde** : un test utilisateur qui pend est rapporté par son nom et la suite rend
la main ; un test qui modifie l'env n'influence pas le suivant.

### §74. Pas de `axle test` : un test utilisateur est un exemple à code de sortie 🟡

Les sous-commandes de la CLI sont `New, Build, Run, Check, Ports, Fmt, Bench,
Profile` (`crates/6-tools/axle_cli/src/cli_args.rs`) — il n'y a pas de `Test`.
Un utilisateur qui veut tester sa bibliothèque écrit un programme qui rend un
code de sortie et le compare à la main.

À ne pas confondre avec `§16`, qui est l'infrastructure de test **du
compilateur**. Celle-ci est verte et complète ; c'est l'utilisateur du langage
qui n'a rien.

**Où** : `crates/6-tools/axle_cli/src/cli_args.rs` (l'énumération des sous-commandes),
`crates/6-tools/axle_cli/src/commands/` (un fichier par sous-commande).
**Docs** : `docs/src/toolchain/cli.md` (référence des sous-commandes).
**Garde** : une sous-commande `axle test` qui lance un fichier de test et rend le
verdict par nom ; un test dont un échec doit être rouge sans la découverte.
**Taille** : S pour (b), L pour (a). **Dépendances** : §X8 (trancher la forme et
l'endroit où tournent les tests).

**Ce qui le bloque** : la forme de la découverte, qui décide de tout le reste.
(a) Attribut + runner intégré (`@test fn …`, découverte par le compilateur,
rapport par nom) : c'est un chantier CLI **et** sema, et il ajoute une surface
de langage. (b) Convention + bibliothèque d'assertions : `tests/*.axle` compilés
et exécutés par la CLI, assertions en stdlib, aucun attribut nouveau — livrable
sans toucher au front-end. (c) Rien, et on écrit que l'exemple-qui-rend-un-code
est la méthode, ce qui est au moins une position plutôt qu'un silence.

### §88 — Codegen multiplateforme (MSVC / ELF / Mach-O) : les tests sont minces 🟡

La génération de code vise Windows MSVC, Linux ELF et macOS Mach-O. La job `test`
de `.github/workflows/ci.yml` lance `cargo test` sur ubuntu, macos et windows.
Ce qui n'est pas prouvé par cette matrice : que le corpus compile-et-exécute
(`cargo test -p axle_cli --test integration`) tourne sur les trois, et qu'un
échantillon exerce Mach-O au lieu de le compiler seulement.
> **À reconfirmer :** le contenu de la job `test` au-delà de `cargo test` (les
> lignes 54 à 60 de `ci.yml`) n'a pas été lu en entier.

**Où** : `.github/workflows/ci.yml` (job `test`), `.gitlab/ci/` (la CI GitLab).
**Docs** : `.claude/docs/codegen/binary/linker.md`.
**Garde** : un échantillon `compile_pass` dont l'exécution sur macOS et Windows est
comparée au résultat Linux ; rouge si l'un des trois diverge.
**Taille** : M. **Dépendances** : §25, §57.

**Ce qui le bloque** : l'élargissement de la matrice au corpus d'exécution. Les
écarts connus sont de ceux qu'une seule plateforme ne voit pas (§25, §57).

### §194 — Aucun test de bout en bout ne voit le `probe-stack` d'un thunk de `spawn` ou de `join` 🟡

`post_link::stamp_stack_probes` pose l'attribut `probe-stack` sur chaque
définition du module après le pliage, décidé par
`TargetSpec::probes_its_own_stack` ; le test de `post_link` le vérifie sur un
module construit à la main. Aucun test ne le vérifie sur les corps que le
compilateur synthétise vraiment — le thunk de `spawn`, la reprise d'un join, les
opérations d'arène — à partir d'une source.

**Ce qui bloque** : construire à la main le HIR d'un programme avec `spawn` et
`join` est lourd ; la voie raisonnable est un sample.

**Garde** : un `compile_pass` émis en `--emit=llvm` pour une cible Linux, où
chaque ligne `define` porte un groupe d'attributs contenant `"probe-stack"`.

### §X9 — Profils de test : environnement, redirection réseau, serveurs à démarrer 🟡

Prolonge §X8. Définir en TOML des contextes de test : variables d'environnement,
comportement réseau, serveurs (mock ou réels) à lancer.

```toml
[test.profile.unit]
env = { APP_ENV = "test" }
network = "deny"                     # tout trafic sortant refusé

[test.profile.integration]
env = { APP_ENV = "test" }
network = "redirect"
[test.profile.integration.net]
default = "127.0.0.1:18080"
hosts   = { "api.payment.example" = "127.0.0.1:18081" }
allow   = ["127.0.0.1", "localhost"]
tls     = { ca = "tests/certs/test-ca.pem" }
[test.profile.integration.server.mock_api]
command = "axle run tests/mock_api"
ready   = { tcp = "127.0.0.1:18080", timeout = "10s" }
```

**Mécanisme** : un seam dans `std/net`, au niveau de la résolution DNS et du
`connect`. Portable, sans privilège. Configuration lue **au démarrage du processus**
— compatible avec le cache d'env de §150, et une raison de plus pour le processus par
profil de §X8.

**Invariant de sécurité** : le hook n'existe **que dans une image de test**. Un binaire
livré ne doit avoir aucun moyen de rediriger son trafic, sinon une variable
d'environnement suffit à le détourner.

**Limites à écrire** :
- le code passant par FFI (une lib C qui ouvre ses sockets) contourne le seam, en
  `redirect` comme en `deny` ;
- HTTPS vers un mock demande une CA de test et la conservation du nom d'hôte pour le SNI ;
- UDP, connexions sur IP brute, conservation ou non du port d'origine : à décider ;
- `port = 0` avec injection de l'adresse réelle dans l'env, pour les exécutions
  parallèles ;
- le serveur lancé passe lui aussi par `run_under_watchdog` : un serveur orphelin qui
  garde son port est l'exact analogue de l'orphelin de §121 qui garde le verrou de
  `target/`.

**Constat (non recherché)** : la présence d'un seam réseau dans `std/net` n'a pas été vérifiée ; à reconfirmer avant tout chiffrage.

**Où** : `crates/5-stdlib/axle_stdlib/axle/` (`std/net`), `crates/4-runtime/` pour le connect.
**Docs** : `.claude/docs/stdlib/` ; `docs/src/recipes/` (réseau).
**Taille** : L.
**Première étape** : à définir après reconfirmation du seam `connect`.

**Ce qui le bloque** : §X8 ; la distinction image de test / image de release
(équivalent `cfg(test)`) à vérifier dans le code.

**Garde** : comme la garde de §274 (`grep rustc` sur le module émis), `nm` / `grep` du
symbole du hook sur un binaire release → rien. Et en profil `deny`, un test qui appelle
un hôte externe échoue avec un diagnostic qui nomme l'hôte.

### §X13 — Suite d'évaluation agents, avec cliquet 🟡

Sans mesure, « optimiser l'expérience agent » reste une intuition. Une cinquantaine de
tâches réalistes (« ajouter un endpoint HTTP », « réparer le port Linux d'un seam »,
« écrire le test d'intégration avec mock »), chacune avec un critère de réussite
**automatique**. Exécution avec et sans chaque outil MCP (ablation) ; métriques :
réussite, itérations, tokens, nombre de symboles inventés (comptés par `check`).

Même doctrine que §18.2 : une tâche n'entre que si une **solution de référence** est
commitée et passe son critère — une tâche cassée est pire qu'absente, elle se lit
comme un échec de l'agent. Et même cliquet que §18.5 : la CI échoue si le taux de
réussite baisse de plus de N points par rapport à la référence.

**Constat (à reconfirmer)** : aucune suite d'évaluation agent n'a été recherchée dans le dépôt ; le schéma de tâche reste à écrire.

**Où** : `tests/` (futur répertoire de tâches), `crates/7-dev/axle_mcp/tests/tools.rs` (référence des outils).
**Docs** : `.claude/docs/overview/watchdogs.md`.
**Taille** : L.
**Première étape** : dix tâches avec solution de référence verte, sans ablation.

**Garde** : chaque tâche a sa solution de référence verte en CI.

### §362 — Deux échantillons « parked then returned » fuient à `-O1` 🟡

Le balayage `ALLOC_BALANCED` construit à `-O2`, où l'optimiseur peut retirer ou
fusionner des allocations ; à `-O1`, deux échantillons marqués rendent moins de
blocs qu'ils n'en prennent :
`ownership/scalar_buffer_own_param_parked_then_returned_is_released_once` (4
allocations, 2 libérations) et
`ownership/scalar_buffer_parked_in_a_field_then_returned_is_released_once` (2
allocations, 1 libération). Un tampon rangé dans un champ puis rendu à l'appelant est
bien libéré une fois (le marqueur le prouve à `-O2`) ; à `-O1`, l'une des deux
libérations manque.

**Repro.** Temporairement, construire le balayage à `OptLevel::O1` (une ligne dans
`alloc_balanced::tally_of`) et lancer
`cargo test -p axle_cli --test integration alloc_balanced`.

**Où.** `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/bindings/parked_locals.rs`,
`returns_fresh.rs`.

**Garde.** Le balayage construit à `-O1` et vert.

---

**Mesuré à `HEAD` propre (`621c9d41f`, arbre neuf, sans aucune modification de travail).**
Le balayage est rouge sur cinq autres échantillons marqués, tous issus de la
boucle `for … of` et des exceptions, pas de la famille « string » :

| échantillon | allocations | libérations |
|---|---|---|
| `compile_pass/arrays/concat_chained_rvalue.axle` | 320 | 256 |
| `compile_pass/exceptions/unwind_edge_and_rethrow_tail_release_a_local_once.axle` | 2 | 1 |
| `compile_pass/loops/for_of_iterator_throws.axle` | 2 | 0 |
| `compile_pass/loops/for_of_mutates_collection.axle` | 10 | 17 |
| `compile_pass/loops/for_of_owning_collections.axle` | 14 | 19 |

Les trois premiers fuient, les deux derniers libèrent plus qu'ils n'allouent (une double
libération possible). **Repro** : `cargo test -p axle_cli --test integration alloc_balanced`.

### 16.2 Property-based tests (proptest)

Targets : AST↔HIR roundtrip stable, HIR→LLVM-IR emission
deterministic, `const_fold` idempotent, `escape::collector`
monotone in marking, type-inference deterministic across permuted
input order.

**Où** : `crates/2-sema/axle_sema/src/` (`const_fold`, `escape::collector`),
`crates/0-base/axle_hir/` (aller-retour AST↔HIR, émission HIR→IR).
**Docs** : `.claude/docs/sema/README.md`, `.claude/docs/codegen/README.md`.
**Garde** : chaque propriété est un test qui échoue sur une entrée permutée ou un
`const_fold` non idempotent ; aujourd'hui `proptest` n'apparaît dans aucun `Cargo.toml`.
**Taille** : M (infrastructure) + une cible par propriété.
**Dépendances** : §15.3 (le fuzz structuré ferait double emploi sur certaines cibles).

**Ce qui bloque** : rien d'externe ; il manque la dépendance `proptest` en
`dev-dependencies` et le choix des cibles.

### 16.3 Snapshot tests (insta) for LSP / diag / IR

Today no insta tests. Add for : LSP responses (hover / completion
output), diagnostic ariadne output (one snapshot per E-code), IR
dumps for critical samples (`try_catch_basic.axle` and friends).
Tripwire for refactors that silently change user-visible output.

**Où** : `crates/6-tools/axle_lsp/` (réponses hover / completion),
`crates/2-sema/axle_sema/src/error/` (sortie ariadne par code),
`tests/samples/compile_pass/try_catch_basic.axle` (IR).
**Docs** : `.claude/docs/lsp/README.md`, `.claude/docs/errors/README.md`.
**Garde** : un snapshot par code E0xxx qui casse quand le texte change sans
mise à jour ; aujourd'hui `insta` n'apparaît dans aucun `Cargo.toml`.
**Taille** : M. **Dépendances** : §7 (les réponses LSP changeront avec la couche
mémoïsée).

**Ce qui bloque** : rien ; les snapshots doivent attendre que le texte des
diagnostics soit stabilisé, sinon chaque retouche casse dix fichiers.

### 16.5 Watchdog fixture coverage

`tools/watchdogs/test_watchdogs.sh` is what separates "this gate found
nothing" from "this gate looks for nothing" — it runs a covered gate against
a fixture it must reject and one it must accept. **Most gates are not
covered.** The uncovered ones are green in CI on the strength of their
pattern never having been shown to fire. The harness prints the ratio it
achieves on every run, so the size of the gap is read off the run rather
than off a number written here, which would rot.

**Où** : `tools/watchdogs/test_watchdogs.sh`, `tools/watchdogs/fixtures/` (un dossier
par gate), `crates/7-dev/axle_internal_lint/` (les passes qui remplacent les
scanners de texte).
**Docs** : `.claude/docs/overview/watchdogs.md` (§ « Limits / Uncabled »).
**Garde** : pour chaque gate non couvert, une paire `bad/` `good/` câblée dans
`test_watchdogs.sh`, dont le `bad/` plante un motif que le gate ne voyait pas
encore. `check_platform_cross.sh` a son dossier de fixtures sous un shim
`rustup` sur `PATH` (`fixtures/platform_cross/bin`).
**Taille** : S par gate. **Dépendances** : §16.6 (le résidu de campagne se lit
dans les mêmes gates).

**Ce qui bloque** : rien ; l'ordre se lit à la priorité (un gate qui répond OK
sur un arbre vide d'abord).

The cost of that is measured, not hypothetical. The retired raw-builder gate
reported OK over 68 raw `cg.mcg.builder` calls because it grepped a dotted
chain on one line and rustfmt splits it across three.
`axle_internal_lint` `hir-read-outside-reading-surface` met the same trap on `cg.hir`: a single-line
grep saw 4 accesses where 14 were live, and one of the ten it missed
(`cg.hir` ending a line, the chain continuing below) was invisible to *two*
hand-written greps before the fixture forced the third pattern out.

The rule for closing the gap: a gate earns a fixture pair when it is next
touched, and the `bad` fixture must plant the shape the gate did **not**
previously see — a fixture that only replays what the pattern already caught
proves nothing. Write the pattern against the *rustfmt-formatted* shape of
what it forbids.

Priority order for the remaining gates, by what a blind spot costs: the ones
that answer OK over an empty tree, because those cannot tell "nothing is wrong"
from "nothing was read". `axle_internal_lint` `vestigial-handle`,
`axle_internal_lint` `single-libc-binding` and `check_platform_cross.sh` are what is left of
that list. The CONV-001 / CONV-002 gates and CONV-007 are gone from it because
they are no longer text scanners: they are `axle_internal_lint` passes, tested
against source held in the test, over a corpus whose emptiness is itself a
failure.

### 16.6 Residue of the responsibility campaign

**Deux tables `HirNodeId`-keyed sont encore double-écrites.** `nonneg_values`
(`crates/0-base/axle_hir/src/program/mod.rs`) et `discharged_faults` (même
fichier, écrite par `set_discharged_faults`) vivent sur `HirProgram` à côté du
champ que le fait occupe désormais sur son nœud. Leurs lecteurs restants sont
internes à sema, ce qui les a fait garder ; les retirer est une migration de
lecteurs, une table à la fois. Le danger est écrit dans
`crates/3-codegen/axle_codegen/src/hir_codegen/read/program.rs` : une entrée
indexée ne suit pas un sous-arbre cloné, et `inline_trivial` ou l'instanciation
générique renumérotent ce qu'ils copient, donc une allocation ou un `await`
copié perd ses nettoyages et chaque local possédé de la trame fuit sur cette arête
de déroulement.

> **À reconfirmer :** `assume_suppressed` et `call_site_unwind_cleanups` ne sont
> plus des champs de `HirProgram` (la seconde n'apparaît plus que comme fonction
> dans `hir_codegen/exceptions/post_call_check.rs`) ; le constat initial les comptait
> encore.

**Deux constats de sema-lowering sans lot.** `HirPattern::Unsupported(String)`
(`crates/0-base/axle_hir/src/pattern.rs`) — sema connaît la raison pour laquelle un
motif n'est pas supporté et la range dans une chaîne ; une raison typée doit
traverser la frontière serde du HIR, donc elle demande sa propre passe, avec le
tripwire `stdlib_meta.bin` en tête. Et un littéral `struct` peut omettre un champ
pointeur sans diagnostic, ce qui demande un E0xxx et ses samples.
> **À reconfirmer :** le second constat n'a pas été vérifié dans le code.

**Où** : `crates/0-base/axle_hir/src/program/mod.rs` (`nonneg_values`,
`set_discharged_faults`), `crates/0-base/axle_hir/src/pattern.rs`
(`HirPattern::Unsupported`), `crates/2-sema/axle_hir_facts/src/cfg/unwind.rs`
(`node_unwind_cleanups`).
**Docs** : `.claude/docs/sema/README.md`, `.claude/docs/memory/README.md`.
**Garde** : un test de `inline_trivial` ou d'instanciation générique sur un `await`
copié, qui exige que ses nettoyages survivent au clonage ; rouge sur une table
keyée qui perd l'entrée.
**Taille** : M par table. **Dépendances** : aucune.
**Ce qui bloque** : les lecteurs restants de chaque table sont sema-internes ; la
migration se fait une table à la fois, chacune avec sa preuve.

---

### 15.3 Fuzzing infrastructure (libFuzzer + sanitizers matrix)

Source : `.claude/audit/proposals/build-and-testing/FUZZING_18_05_2026.md`.
The base infra shipped. The `crates/axle_fuzz` workspace exists (excluded
from `--workspace`), with eight harnesses
(`fuzz_{lexer,parse,sema,codegen}`, `fuzz_runtime_{arena,refcount,
exception}`, `fuzz_hir_meta_roundtrip`) — ten in all, since
`crates/axle_fuzz_kernel` added `fuzz_sema_kernel` / `fuzz_codegen_kernel`,
property oracles for the two L0 kernels — the HIR structural oracle
(`fuzz_targets/invariants.rs`, `assert_hir_well_formed` riding
`HirVisit`), corpus seeding from `tests/samples` (`seed_corpus.sh`), and
a GitLab CI `fuzz` stage. The known-panic tickets the audit found (T1–T5)
are all fixed.

**Où** : `crates/axle_fuzz/fuzz_targets/` (harnais), `crates/axle_fuzz/seed_corpus.sh`,
`crates/axle_fuzz/regression/`, `.gitlab/ci/fuzz.yml` (le job `fuzz`).
**Docs** : `crates/axle_fuzz/README.md` (§ « CI »), `crates/axle_fuzz_kernel/README.md`.
**Garde** : chaque volet ci-dessous doit être rouge sans lui — une cible qui
trouve un crash injecté, ou un job CI qui échoue sur un sanitizer qui voit la faute.
**Taille** : L pour les générateurs, M pour la voie sanitizer, S pour le wrapper
`fuzz_roundtrip_source`. **Dépendances** : §0.2 (générateurs).

**Ce qui bloque** : les générateurs typés demandent une décision de design
(quels arbres d'AST sont légaux) ; la voie sanitizer demande une cible LLVM et un
runtime de sanitizer côté CI, que `.gitlab/ci/fuzz.yml` n'a pas (sous `.gitlab/`,
la seule mention de sanitizer est dans `.gitlab/docker/Dockerfile`).

Remaining, genuinely unbuilt:

- **Structured/type-directed generators** (`arbitrary`-based `ast_gen` /
  `hir_gen` / `ty_gen`) — the audit's largest deliverable; the shipped
  harnesses drive raw bytes through the real pipeline instead. (Also
  tracked in §0.2.)
- **`fuzz_roundtrip_source`** — the O0-vs-O3 differential **oracle exists**
  (`crates/6-tools/axle_cli/tests/integration/opt_floor_equivalence.rs`, exit
  code and stdout compared byte-for-byte across levels, in CI). What is missing
  is feeding it *fuzz-generated* sources instead of the curated corpus — a
  harness wrapper, not an oracle.
- **No sanitizer lane.** `.gitlab/ci/fuzz.yml` has no ASan/UBSan job, which
  blocks every runtime row of the audit's invariant catalogue — those name a
  sanitizer as their check. The heading of this entry promises a "sanitizers
  matrix" that its body never listed.
- **Triage tooling** : `triage.sh`, `classify.sh` et `update_regression.sh`
  n'existent pas. La promotion d'un crash minimisé vers une régression rejouée
  reste à faire ; le dossier `crates/axle_fuzz/regression/` existe et
  `seed_corpus.sh` le remet dans le corpus. Le crash vivant
  (`fuzz_hir_meta_roundtrip`, roundtrip instable) n'a **pas de graine
  committée** : en graver une demande un run qui le reproduit (une graine non
  vérifiée est une décoration).
- **Fuller oracle coverage** — only I-SEMA-3/5 and I-CG-3 are enforced today; the
  rest of the §5 invariant catalogue is aspirational.

### §121 — Des sites attendent un enfant hors du watchdog, donc un échantillon qui ne rend pas la main fige encore la suite

`crates/6-tools/axle_cli/tests/integration/run.rs` porte déjà la bonne garde :
`run_under_watchdog(exe, RUN_TIMEOUT)` borne l'attente, draine les deux tuyaux,
tue et récolte l'enfant à l'échéance, et rend un `RunOutcome::TimedOut` distinct
d'un code de sortie. Ce qui manquait n'était donc pas la garde, mais les sites
qui l'ignoraient en attendant l'enfant par un `Command::new(...).status()` ou un
`.output()` nu.

Le mode d'échec a été observé sur `net/http_loopback_chunked` construit en
`-O3` depuis `tbaa_o3.rs` : `utime=0 stime=0`, `wchan=wait_woken`, CPU figé sur
toute la fenêtre d'observation — un interblocage, pas une lenteur. Deux
orphelins du même échantillon, à 8514 s et 6136 s écoulées, établissent que ça
se reproduit. Le silence est le pire des symptômes : un échantillon qui ne
termine pas ne fait pas échouer un test, il fige le binaire d'intégration
entier, sans verdict et sans nommer l'échantillon — exactement ce à quoi
ressemble une suite qui tourne encore.

La cause de *cet* échantillon est `§117`, et c'est ce qui rend cette entrée
nécessaire plutôt que redondante : réparer `§117` ne répare pas la garde. Le
prochain échantillon qui ne rend pas la main reproduit exactement ceci, sur un
sujet sans rapport.

**Repro** : lancer la suite d'intégration avec un échantillon qui ne termine
pas ; elle ne rend jamais la main, et il faut tuer le binaire à la main. Pire,
le processus enfant survivant tient le verrou de `target/`, donc la course
suivante attend un verrou détenu par un test mort — deux pannes pour une.

**Ce qui reste** : les sites qui exécutent encore un binaire de test par un
`Command::new(exe).output()` nu, sans échéance — `incremental_workspace.rs` (les
trois `run` de l'artefact) et `stdlib_uses.rs` (quatre exécutions). Les autres
`.output()` de la suite (`alloc_stats.rs`, `profile_deadline.rs`,
`gather_prefetch_opt.rs`, `param_ref_attrs_opt.rs`, `print_nullable.rs`,
`root_extern_lib.rs`) attendent surtout un `axle build` : leur statut est à
reconfirmer un par un. `profile_deadline.rs` mesure l'écoulé et le compare à `PATIENCE`,
mais l'attente elle-même n'est pas bornée : le `--timeout` qu'il passe va au
binaire mesuré, il ne protège pas le test. La plupart de ces fichiers sont hors
de la suite du *definition of done*, donc le prix d'un blocage y est plus bas
que dans `tbaa_o3.rs` — c'est le même défaut, et il se referme de la même façon.

**La garde qui reste à poser** : router ces sites par `run_under_watchdog` et
faire du repli d'un `TimedOut` un échec qui nomme l'échantillon. Le meurtre n'est
pas un détail de politesse, c'est la moitié de la garde : sans lui l'orphelin
garde le verrou et la course suivante ne démarre pas.

---

### 305. Un thread hôte que le runtime n'a pas créé devient carrier 0 s'il lance la première tâche, et meurt avec ce que d'autres y ont parqué

Le premier thread qui lance une tâche construit le pool et se lie à la ligne 0
(`carrier/registry.rs`, `booting_row` → `bind_current_thread(CarrierId::new(0))`).
Un thread que le runtime n'a pas créé n'atteint jamais `thread_teardown::run` et
**ne retire jamais sa ligne**. Or la ligne 0 prend aussi la tâche d'un **autre**
appelant : elle se parque en notant pour domicile l'inbox du booteur, ce thread se
termine, et le réveil est posté dans **l'inbox d'un thread mort**. La tâche n'est
jamais reprise.

C'est ce qui faisait pendre `cargo test -p axle_stdlib` (le binaire de test lance ses
tests sur des workers libtest). Les deux tests qui lancent une tâche se marquent
maintenant `axle_runtime::test_support::stay_outside_the_pool()` : le harnais est
couvert, le runtime de production ne change pas.

**Ce qui reste ouvert** : un programme embarqué dont le premier `spawn` vient d'un
thread créé par un tiers (une bibliothèque C, un hôte) reproduit le défaut. Le thread
`main` d'un programme Axle l'évite, puisqu'il vit autant que le processus. Décider
**qui a le droit d'être carrier 0** est un arbitrage de conception, pas une
correction, et il y a trois voies :
- ne lier la ligne 0 qu'à un thread que le runtime possède — il faut alors un moyen
  de le reconnaître, que le drapeau `WORKER` ne donne que pour les threads créés
  par le runtime lui-même ;
- réserver la ligne 0 **toujours** : le thread qui boote ne sert plus de tâche, et
  le pool se réduit à ses pairs ;
- donner une glue de destruction à la liaison de la ligne 0, pour qu'une sortie de
  thread la retire et redistribue ce qui y était parqué.

**Où** : `crates/4-runtime/axle_runtime/src/concurrency/carrier/registry.rs`
(`booting_row`, `bind_current_thread`, et le test
`test_a_thread_that_is_no_worker_boots_as_carrier_zero`, qui fige le comportement
défectueux pour un thread non worker), `crates/4-runtime/axle_runtime/src/test_support.rs`
(`stay_outside_the_pool`).
**Docs** : `.claude/docs/concurrency/README.md`, `.claude/docs/concurrency/thread-world.md`.
**Taille** : M. **Dépendances** : aucune.

**Garde** : un test du registre qui boote le pool depuis un thread non marqué, le laisse
mourir, et assert qu'une tâche parquée par un autre thread est reprise.

---

### §877 — `test_find_axle_lib_exhausted_search_reports_every_step` dépend de l'état de `target/` 🟢

Au sein de `cargo test --workspace --no-fail-fast`, le test a compté 5 chemins de recherche là où il en
attend 6 (`axle_codegen/src/binary/lib_lookup_tests.rs:542`), puis a passé trois fois de suite seul
(`cargo test -p axle_codegen --lib -- lib_lookup`). La liste des candidats dépend donc de ce qui existe
sous `target/debug` (le dossier `lib/axle` ou un lien du binaire) au moment du run. **Repro** : la
suite complète juste après un `cargo build -p axle_cli` interrompu par le verrou sur `axle.exe`.
**Garde** : le test lui-même, une fois la liste attendue calculée depuis les mêmes sondes que le code.
**Taille** : S.

---

## Benchmarks et mesure

Le banc multi-langage est dans `crates/6-tools/axle_bench/` (`axle bench --compare cpp,rust`, `axle profile`) avec un corpus sous `tests/bench/` ; la CI produit `web/bench-input/<nom>.json` que le site rend sur `/benchmarks`. `http_server` est un harnais croisé à part sous `tests/http_server/`. Ce qui manque : la suite nommée, deux pièces de tableau de bord et le cliquet.

### §82 — `tests/http_server/README.md` §"What the numbers show" attend une mesure Linux 🟡

L'agenda de perf de la section — tampon de réponse réutilisable / sur la pile,
frame coroutine mutualisée — repose sur un écart que la seule mesure disponible
ne trouve plus : une exécution Windows (`windows.sh`, `-O3`, les trois serveurs
octet pour octet identiques, 0 erreur) met Axle à parité dans les deux régimes —
`ITERS=1.5M` → 819.6 rps contre C 814.9 / Rust 825.1 ; `ITERS=200k COUNT=10000`
→ 4196.0 rps contre C 4269.0 / Rust 4254.8, soit 1,7 % de C et non 2–3×. La
section porte un bandeau qui dit que l'agenda est une hypothèse, pas une liste de
tâches.

**Où** : `tests/http_server/README.md` (§ « What the numbers show — and the remaining
gap »), `tests/http_server/linux.sh`, `tests/http_server/windows.sh`.
**Docs** : `tests/http_server/README.md`.
**Garde** : la section réécrite cite une mesure Linux rejouée par `linux.sh` ; sans
elle, le bandeau reste la seule protection.
**Taille** : S. **Dépendances** : aucune.

**Ce qui le bloque** : une machine Linux. Rejouer `./linux.sh` et, si la parité
se confirme, réécrire la section sur la position mesurée et supprimer les
paragraphes d'agenda.

### §X12 — Coût et complexité exposés aux agents : faits statiques, mesures, et §42 d'abord 🟡

Ne jamais promettre un Big-O : c'est indécidable en général, et une réponse fausse
donnée avec assurance est pire que pas de réponse pour un agent. Deux sources,
étiquetées `"kind": "static_fact" | "empirical_estimate"` :

- **faits statiques** que le compilateur connaît déjà : tier de stockage, échappements,
  opérations de refcount, allocations dans une boucle, vectorisation appliquée ou non,
  bounds checks éliminés ou non (déjà résumés dans le hover LSP) ;
- **mesures** : balayage de tailles d'entrée par la machinerie de `bench` (déjà en
  JSON, déjà médiane ± MAD) et ajustement d'une courbe.

**Constat (vérifié)** : les compteurs d'allocation existent (`crates/4-runtime/axle_runtime/src/mem/stats/alloc_stats.rs`, `--alloc-stats`) ; `axle bench --baseline` rend déjà un intervalle bootstrap et « not significant » (`crates/6-tools/axle_bench/src/resample.rs`, `consts.rs`). Les faits statiques de tier sont stampés (`hir_analyses`).

**Où** : `crates/7-dev/axle_mcp/src/tools/` (outil), `crates/6-tools/axle_bench/src/`.
**Docs** : `.claude/docs/memory/` ; `.claude/docs/overview/introspection.md`.
**Taille** : M.
**Première étape** : exposer le seul fait statique « tier de stockage » par symbole, sans mesure.

**Ce qui le bloque** : **§42**. Le compteur d'allocations n'est juste qu'en
**différentiel**. Un outil qui exposerait `alloc_stats` en absolu rendrait à un agent
des déséquilibres qui ne veulent rien dire, avec l'air d'un fait.

**Garde** : l'outil refuse le mode absolu tant que le balayage `ALLOC_BALANCED` n'est
pas vert ; seul le différentiel (variante contre contrôle, même programme) est servi.

### §307 — Auditer le `.ll` d'un programme ou d'un corpus : la méthode n'existe que dans des scripts jetables 🟡

**Le fait.** L'audit qui a produit §308…§319 repose sur quatre lectures de LLVM
qu'aucun outil du dépôt ne fait :

1. `opt -passes='print<loops>' -disable-output` pour l'appartenance exacte des
   boucles (une approximation « intervalle de blocs » se trompe sur les boucles
   à sorties multiples).
2. `opt -passes='function(loop-simplify,lcssa,loop-vectorize)'
   -pass-remarks-output=… -pass-remarks-filter=loop-vectorize` pour le verdict du
   vectoriseur, boucle par boucle, avec sa raison (`CantIdentifyArrayBounds`,
   `TooManyUncountableEarlyExits`, `CantVectorizeLibcall`).
3. Relancer `default<O3>` sur la sortie `-O3` : tout ce qui bouge est un travail
   que le premier passage a laissé (§310).
4. Un décompte par fonction : instructions, trappes `axle_panic_*`, `assume`,
   accès `align 1`, stores sans `!tbaa`, `fptosi.sat`, `inttoptr`.

Ces lectures vivent dans des scripts Python jetables. Deux pièges déjà payés :
compter les trappes sans ancre rate les `tail call` de `-O2`/`-O3` (§304), et le
bloc d'entrée d'un `join_resume` ne s'appelle pas `entry`, ce qui fabrique de
faux « alloca hors du bloc d'entrée ».

**Où.** `crates/6-tools/axle_cli` (`--emit=llvm`), `crates/7-dev/axle_mcp`
(`axle_llvm`), `tools/`. LLVM 21 fournit `opt` et `llvm-mca` à côté de `llc`.

**Fait manquant.** Une commande contributeur (`7-dev/`, jamais une dépendance de
`6-tools/`) qui rend, pour un module et un niveau, la table par fonction et par
boucle, avec la raison du vectoriseur ; et une variante « avant / après » entre
deux niveaux ou deux commits, pour qu'une entrée de `perf.md` cite un delta
reproductible plutôt qu'un relevé à la main.

**Ce qui bloque.** `opt` n'est pas garanti sur la machine d'un contributeur (il
accompagne un LLVM complet, pas le seul `inkwell`). L'outil doit trouver
`LLVM_SYS_211_PREFIX` et refuser clairement sinon.

**Garde.** Un module de référence minuscule avec une boucle vectorisée et une
boucle refusée pour une raison connue ; la sortie de l'outil nomme les deux.

**Dépendances.** §X12.

---

### §273 — `dijkstra_heap` lit son tas par un accès qui se tait hors bornes 🟢

`tests/bench/graphs/dijkstra_heap/dijkstra_heap.axle` écrit `h.get(i) ?? 0` pour
lire le tas : un index hors bornes rend `0`, c'est-à-dire « distance 0, nœud 0 »,
l'entrée la plus prioritaire possible, et `set` rend `false` hors bornes sans que
le programme regarde. Un tel bug corromprait le résultat au lieu de paniquer. Le
C++ et le Rust équivalents doivent garder la même logique (la mesure compare le
même algorithme) : corriger les trois ensemble. L'empaquetage `packed % SHIFT` /
`packed / SHIFT` sur des signés oblige aussi LLVM à une correction de signe à
chaque `pop` ; `>> 20` et `& 0xFFFFF` disent la même chose sans.

**Où** : `tests/bench/graphs/dijkstra_heap/dijkstra_heap.axle` (lignes 46-47, `h.get(…) ?? 0`),
et ses jumeaux `dijkstra_heap.cpp` / `dijkstra_heap.rs`.
**Docs** : `crates/6-tools/axle_bench/README.md`.
**Taille** : S. **Dépendances** : §18.2 (la même règle de triplet).

**Garde** : les deux lignes imprimées (nœuds atteints, somme des distances) restent
identiques dans les trois langages après le changement.

### 18.2 The named comparable suite

`matmul_128`, `primes_sieve`, `string_concat`, `fibonacci_recursive`,
`nbody` (multi-language), plus the `ownership_chain` (move semantics),
`exception_polling` (try/catch overhead) and `arena_alloc` (arena vs
heap throughput) micros. None exists under those names.

Each entry is a three-language triple (`<name>.axle` + `.rs` + `.cpp`
under `tests/bench/<category>/<name>/`) plus a `manifest.json` blurb, and
is only landable once all three compile and agree on output — so it
belongs to a session that can build and run, not a no-build infra pass.
Do not commit a bench triple that has not been compiled and shown to
produce identical results across languages (a broken bench is worse than
a missing one: the runner reports it as a language-speed reading).

**Où** : `tests/bench/<catégorie>/<nom>/` (aucun des huit noms n'existe ; seuls
`tests/bench/euler/euler10_sum_primes_sieve` et `euler27_quadratic_primes` s'en
approchent), `crates/6-tools/axle_bench/`.
**Docs** : `docs/src/toolchain/cli.md` (§ `bench`), `crates/6-tools/axle_bench/README.md`.
**Garde** : à écrire — le runner refuse un triplet dont les sorties divergent entre
les trois langues ; un triplet fabriqué qui diverge doit être rejeté.
**Taille** : M par triplet. **Dépendances** : §18.5 (le ratchet lit ces références).
**Ce qui bloque** : une machine qui compile et lance les trois langues ; sans elle,
aucun triplet n'est landable.

### 18.4 Dashboard residuals

The `/benchmarks` route
(`web/apps/landing/src/routes/benchmarks/`) renders the per-category
tables from `web/bench-input/`. Still absent:

- Lazy-loaded SVG flamegraphs (don't bundle MB of SVG into the
  initial page) — which also needs a per-release flamegraph target.
- A methodology section + hardware-metadata header, so numbers stay
  interpretable across hardware refreshes.

**Où** : `web/apps/landing/src/routes/benchmarks/` (`+page.svelte`),
`web/bench-input/` (le JSON que CI produit).
**Docs** : `docs/src/toolchain/cli.md` (§ `bench`).
**Garde** : à écrire — la page rend une section méthodologie et un en-tête matériel
pour chaque JSON de `web/bench-input/` ; aujourd'hui `flamegraph`, `methodology` et
`hardware` n'apparaissent dans aucun fichier de la route.
**Taille** : S (la méthodologie), M (les flamegraphs paresseux).
**Dépendances** : §18.2.
**Ce qui bloque** : une cible flamegraph par release, que la CI ne produit pas.

### 18.5 Long-tail

- Ratchet : `cargo run -p axle_bench -- ratchet` fails CI if a
  benchmark regresses > N% vs the last published baseline.
- Continuous-perf graphs (perf-over-time per benchmark) on the
  dashboard so a regression has a single landing page.

**Où** : `crates/6-tools/axle_bench/src/` (la sous-commande `ratchet` n'y figure
pas : zéro occurrence du mot), `web/bench-input/`.
**Docs** : `crates/6-tools/axle_bench/README.md`.
**Garde** : à écrire — un test qui fabrique une baseline publiée plus rapide de N %
et exige que `ratchet` échoue ; rouge tant que la sous-commande n'existe pas.
**Taille** : M. **Dépendances** : §18.2, §18.4.
**Ce qui bloque** : une baseline publiée de référence à comparer et le choix du
seuil N.

---

### §42 — Les deux côtés du compteur d'allocations ne couvrent pas les mêmes chemins

`--alloc-stats` redirige onze entrées via
`axle_codegen::compiler::alloc_stats::ALLOC_STATS_REDIRECTS` (libc `malloc` / `calloc` /
`realloc` / `free`, le trio huge, `buffer_realloc`, la paire du recycleur de chaînes,
et la sortie), par `redirect_allocators`, qui réécrit les références **dans le module
LLVM**. Ce qui n'est pas couvert : un appel `libc::free` / `libc::malloc` que le code
Rust de `axle_runtime` fait lui-même (`coro/types.rs` libère le slot de résultat d'une
coroutine ainsi). L'archive est *liée*, pas fusionnée, donc ces appels ne sont jamais
comptés, alors que l'allocation correspondante, faite par le module, l'est. La table
du `ALLOC_STATS_REDIRECTS` et la doc `introspection.md` décrivent cette frontière.

Conséquence : le compteur sous-compte systématiquement les `frees`, et
`frees == allocs` **n'est pas un gate correct** aujourd'hui. Mesuré sur 198
échantillons du corpus : 41 équilibrés, 55 en déficit, 102 qui n'allouent rien.
La signature dit que ce ne sont pas 55 bugs distincts — 48 des déficits sont à
delta=1, et tout le sous-système `async` est à `N/0` (`async_fn_basic.axle` :
`allocs=1 bytes=4 frees=0`, le slot de résultat de coroutine que
`coro/types.rs:126` libère avec `libc::free`).

**Remesure requise.** Le partage ci-dessus vient d'une exécution ponctuelle, et le
corpus a grandi depuis : c'est un balayage `--alloc-stats` sur tout le corpus
qu'il faut refaire. Ce que la mesure doit montrer, pour que l'entrée tienne :
`frees == allocs` reste un gate incorrect aujourd'hui, le compte actuel
d'équilibrés / en déficit / sans allocation, et la signature `N/0` du sous-système
`async`.

**Ce que ça bloque.** Un gate d'équilibre sur tout le corpus : c'est la forme
qui nomme une fuite d'elle-même, là où chaque cas a été trouvé en le cherchant
un par un.
Le compteur reste juste en **différentiel** — une forme contre son contrôle sur
le même programme, ce que font les tests d'`alloc_stats` — et c'est la seule
lecture sur laquelle s'appuyer d'ici là.

**Pistes**, non tranchées : rediriger aussi côté runtime (une variante du
staticlib compilée contre les shims), ou faire remonter au compteur les
libérations que le runtime effectue lui-même (un appel explicite aux compteurs
depuis `axle_runtime`, qui les rendrait visibles sans dépendre du linkage).
La seconde ne demande pas de seconde archive et se teste seule.

### §492 — Aucun outil MCP de profil : un agent lit un rapport de terminal 🟡

`axle_mcp` expose 22 outils (`crates/7-dev/axle_mcp/src/tools/mod.rs`) et aucun ne
mesure l'exécution. `axle_trace` est le profileur du **compilateur**
(`axle_common::Profiler`, passes et temps) ; `axle_run` exécute sous échéance sans
`--profile-hooks`. Pour savoir où un programme passe son temps, un agent lance
`axle profile` et lit une sortie colorée faite pour un humain.

Le type de rapport est déjà `Serialize` (`ProfileReport`), mais :
- la CLI n'a pas de sortie machine (§93), donc pas de `--json` sur `profile` ;
- le superviseur est dans `axle_bench` et le repliement de l'arbre dans `axle_cli`
  (`profile_dump.rs`, `profile_map.rs`) ; `axle_mcp` ne dépend ni de l'un ni de l'autre ;
- `self_ns` n'est pas déterministe (§92), alors que `calls` l'est.

**Forme proposée** : un outil `axle_profile` (verdict d'abord, puis les `top` par
fonction avec `calls` en tête, `self_ns` et `peak_live` ensuite, bornés par
`max`), servi par le **même** `Report` que `--json` de la CLI (§X1), de sorte
qu'il n'y ait qu'une façon de replier. La partie mémoire n'est servie qu'en
différentiel (§X12, §42).

**Où** : `crates/7-dev/axle_mcp/src/tools/mod.rs`, `crates/6-tools/axle_cli/src/profile_dump.rs`,
`crates/6-tools/axle_bench/src/profile/mod.rs`.
**Docs** : `.claude/docs/overview/introspection.md` ; `.claude/docs/overview/profiler.md` (« Agents »).
**Taille** : M. **Dépendances** : §X1, §93.

**Ce qui le bloque** : où vit le repliement. Le sortir d'`axle_cli` vers
`axle_bench` (qui n'a, par conception, aucune dépendance Axle interne) viole sa
règle ; le mettre dans `axle_mcp` crée une seconde implémentation. Une crate
partagée, ou un `Report` d'`axle_cli` lib consommé par `axle_mcp`, reste à trancher
avec §X1 / §234.

**Garde** : le test de parité de §X1 — la façade CLI et la façade MCP rendent
le même `data` octet pour octet sur le même dump.

### §493 — Ce que l'arbre instrumenté ne voit pas 🟡

Le rapport dit « where the memory went » et nomme « chaque frame ». Quatre
angles morts, dont un seul est mesuré :

1. **Mémoire dans la staticlib** : chunks d'arène, blocs `Shared<T>`, blocs
   d'arguments de `spawn`, frames de coroutine, piles de tâches ne sont pas
   chargés — la moitié mémoire est un plancher (§42). La doc utilisateur le dit ;
   le rapport, lui, ne le dit pas.
2. **Stdlib** (*à reconfirmer*) : la stdlib est un bitcode prébâti ; si elle ne
   porte pas les hooks, `ArrayList.add` et consorts n'ont pas de frame, et leur
   temps est le `self_ns` de l'appelant. À établir avec `--emit=llvm` sur un
   programme qui appelle une collection.
3. **Un gestionnaire `SIGINT` utilisateur** est écrasé par `arm_once`
   (`libc::signal` sans chaînage vers la disposition précédente) sur unix.
4. **Les reprises d'`async fn`** (*à reconfirmer*) : chaque `poll` d'une coroutine
   passe-t-il par `emit_body` et compte-t-il comme un appel ?

**Où** : `crates/4-runtime/axle_runtime/src/profile/`, `crates/3-codegen/axle_codegen/src/hir_codegen/functions/emit_body.rs`.
**Docs** : `.claude/docs/overview/profiler.md` (Limits).
**Taille** : S pour établir 2 et 4, M pour 1.
**Ce qui le bloque** : 1 attend §42 ; 2 et 4 n'attendent qu'une lecture de l'IR.
**Garde** : pour 1, le rapport imprime le plancher (« n bytes allocated inside the
runtime are not attributed ») dès que le compteur de la staticlib existe ; pour 2
et 4, un échantillon dont le dump doit contenir la frame attendue.

### §494 — `axle profile --sample` : Windows ignore `--frequency` et `--timeout`, les autres plateformes n'ont rien 🟢

`blondie::trace_command` rend la main quand l'enfant sort : l'échéance ne borne pas
un échantillonnage ETW, et la fréquence n'est pas honorée (le noyau échantillonne à
son rythme). Hors Linux et Windows, `profile_program` rend une erreur. Les
compteurs matériels ne sont collectés nulle part (§9 « Compiler observability »).

**Où** : `crates/6-tools/axle_bench/src/profile/windows.rs`,
`crates/6-tools/axle_bench/src/profile/mod.rs`.
**Docs** : `docs/src/toolchain/cli.md` ; `.claude/docs/overview/profiler.md`.
**Taille** : M. **Dépendances** : aucune (le superviseur Windows sait maintenant demander l'arrêt par un événement nommé).
**Ce qui le bloque** : `blondie` n'expose pas d'arrêt ; il faudrait arrêter la
session depuis le superviseur ou remplacer la crate.
**Garde** : le même test d'échéance, lancé avec `--sample`, sur un hôte Windows
élevé.

### §496 — Auditer la mémoire et le CPU d'un programme : plan écrit, rien de construit 🟠

Un agent ne sait aujourd'hui ni borner la mémoire d'un corps, ni la mesurer site par site, ni
lire un profil sans terminal. Le plan (`.claude/audit/proposals/resource-audit/`, six fiches)
propose deux sources qui se **contrôlent l'une l'autre** : une analyse de ressources de sema
(plages `lo`/`hi` d'octets et de travail par site, avec des symboles pour le dynamique) et un
profileur étendu (sites, série et pic, compteurs d'exécution, pile), joints par un oracle
« mesuré ∈ plage statique », et servis par trois outils MCP (`axle_cost`, `axle_profile`,
`axle_listing`) plus `axle_matrix stage=cost|profile`, en ASCII borné et déterministe.

**Absorbe** §492 (l'outil MCP de profil) et la « première étape » de §X12. **Recoupe** §X25
(même magasin de résumés interprocéduraux) et §X28 (les détecteurs lisent les faits de coût).

**Où** : `crates/2-sema/axle_sema/src/hir_analyses/`, `crates/4-runtime/axle_runtime/src/profile/`,
`crates/7-dev/axle_mcp/src/tools/`, `crates/6-tools/axle_cli/src/profile_dump.rs`.
**Docs** : `.claude/audit/proposals/resource-audit/README.md` ; `.claude/docs/overview/profiler.md`.
**Taille** : L (huit phases livrables seules).
**Première étape** : P0 — fermer §42 : une mesure qui ment empoisonne l'oracle.

**Ce qui le bloque** : P0 d'abord ; la décision sur la crate `axle_profile` (27 crates) ; la
porte publique `type_sizes` de codegen ; et §234 / §X1 pour la forme des façades. Les sept
décisions qui reviennent à l'utilisateur sont listées à la fin de la fiche 06.

**Garde** : l'oracle de P4 — la plage statique contient la mesure sur le corpus `ALLOC_BALANCED`
(plancher 90), avec un cliquet de non-vacuité et une mutation de l'analyse qui doit le rougir.

---

---

## Serveur MCP, introspection et outils pour agents

Les outils par lesquels un agent interroge le compilateur : sorties machine, fraîcheur des réponses, familles d'analyses, et les propositions `§X` de vue dépliée, de détecteurs et de boucle d'amélioration. Les ids `§X` sont provisoires : à renuméroter dans la séquence du ledger et à reporter dans la table de `README.md`. Chaque entrée porte son constat, `vérifié` quand le code a été interrogé, `à reconfirmer` sinon.

### §X1 — Une seule déclaration d'outil, deux façades : trancher §234 sans doubler le code 🟠

§234 oppose sous-commande CLI et outil MCP, au motif que « construire les deux
garantit de les faire diverger ». C'est vrai si chaque famille est **codée** deux
fois ; c'est faux si les deux surfaces sont des **projections** d'un registre
unique.

Proposition : chaque analyse est une fonction `Query -> Report` déclarée une fois,
avec un schéma d'entrée et de sortie (serde + JSON Schema). Le serveur MCP expose
le registre en outils typés. La CLI expose **le même registre** par une seule
sous-commande générique (`axle query <outil> --json '…'`), pas par dix-sept
sous-commandes écrites à la main. Le rendu texte pour un humain est une fonction
du `Report`, jamais un second calcul.

Effet de bord utile : §93 (aucune sortie machine sur la CLI) se ferme par le même
mouvement pour toutes les analyses, puisque le `Report` est déjà du JSON.

**Constat (vérifié)** : le registre n'existe que côté MCP — `crates/7-dev/axle_mcp/src/tools/mod.rs` porte le catalogue `tools/list` (schémas écrits à la main en `json!`) et le dispatch `tools/call`. La CLI n'a aucune façade machine (§93) ni sous-commande générique : un outil s'écrit deux fois dès qu'on ajoute une façade CLI.

**Où** : `crates/7-dev/axle_mcp/src/tools/mod.rs`, `crates/7-dev/axle_mcp/src/tools/handlers/mod.rs`, `crates/6-tools/axle_cli/src/commands/`.
**Docs** : `.claude/docs/overview/introspection.md` ; `crates/7-dev/axle_mcp/README.md`.
**Taille** : M.
**Première étape** : extraire un type `Report` sérialisable (serde) pour un seul outil existant (`axle_check`), que le MCP et la CLI projettent depuis le même appel.

**Ce qui le bloque** : la décision de §234, reformulée en « surface unique **ou**
registre unique à deux façades ». `axle_mcp` lie déjà le compilateur en processus
(§93), donc la logique existe et se déplace plutôt qu'elle ne se réécrit.

**Garde** : pour chaque outil du registre, un test appelle les deux façades sur le
même fixture et compare le champ `data` octet pour octet. Une façade qui recalcule
au lieu de projeter est rouge.

### §X2 — Les sorties d'outils ne disent pas leur âge : généraliser §92, §210, §255 🟠

Trois entrées, un même mode d'échec, nommé par §255 : « un artefact qui ne dit pas
son âge ». §210 en donne le coût réel — un serveur MCP en retard typait `spawn` en
`Task<i32>` et faisait « échouer » tout `compile_pass/concurrency/` avec des
verdicts d'apparence normale.

Proposition : **toute** sortie machine — diagnostics JSON, rapports MCP,
`bench --format json`, futur graphe résolu, futur lockfile — porte un en-tête
`{format_version, compiler: {version, commit, fingerprint}, stdlib_fingerprint}`.
La brique existe (`axle_stdlib_drift::fingerprint`). Un consommateur (agent, CI,
cache) qui attend un autre état refuse : c'est `expect_fingerprint` de §92, étendu
de l'enveloppe MCP à tout format sorti par la toolchain.

**Constat (vérifié)** : l'empreinte source existe (`axle_stdlib_drift::fingerprint`, consommée par `crates/6-tools/axle_cli/src/stdlib_guard.rs`), mais l'enveloppe MCP (§92) n'en publie aucune ; `bench` et les diagnostics JSON n'ont pas d'en-tête de version.

**Où** : `crates/7-dev/axle_mcp/src/tools/mod.rs` (enveloppe), `crates/6-tools/axle_stdlib_drift/` (empreinte).
**Docs** : `.claude/docs/overview/watchdogs.md` ; `crates/7-dev/axle_mcp/README.md`.
**Taille** : S pour l'enveloppe MCP, M pour toutes les façades.
**Première étape** : ajouter `stdlib_fingerprint` à l'enveloppe MCP, lu depuis `axle_stdlib_drift::fingerprint`.

**Ce qui le bloque** : §92 (câblage de l'empreinte dans l'enveloppe MCP) en premier,
puisque c'est le seul consommateur qui existe déjà.

**Garde** : le binaire factice périmé de la garde de §210, étendu à chaque façade :
chacune refuse au lieu de répondre.

### §X11 — MCP : les familles d'ancrage avant les familles d'analyse 🟠

§234 note que `search.*`, `api.*` et `docs.*` restent non construites côté MCP. Elles
devraient passer **en premier**. Les modèles ont vu très peu d'Axle à l'entraînement :
leur échec dominant est l'API inventée et la syntaxe d'un autre langage, pas la
logique. §210 en montre déjà la forme — un serveur en retard qui croit à `Task<i32>` ;
un modèle entraîné sur une doc ancienne fera pareil sans serveur du tout.

Outils : `api.search`, `api.signature`, `docs.concept`, `error.explain(E…)` (le
catalogue de codes existe), et `idiom.from(rust | cpp | ts, motif)`.

**Constat (vérifié)** : aucun outil `api.*`, `docs.*`, `error.explain` ou `idiom.*` n'existe dans `crates/7-dev/axle_mcp/src/tools/` ; les outils s'appellent tous `axle_*`. Le catalogue d'erreurs existe (`.claude/docs/errors/README.md`, `ErrorCode::stable_id`).

**Où** : `crates/7-dev/axle_mcp/src/tools/` (nouvelles familles), `.claude/docs/errors/README.md` (source de `error.explain`).
**Docs** : `crates/7-dev/axle_mcp/README.md`.
**Taille** : M pour `error.explain` seul, L pour la famille complète.
**Première étape** : `error.explain(E…)` qui sert le texte du catalogue par `stable_id`.

**Idée** : la table d'idiomes existe presque. Chaque triple de benchmark de §18
(`.axle` + `.rs` + `.cpp`, même algorithme, **sorties vérifiées identiques**) est un
corpus aligné d'idiomes déjà validé. L'outil `idiom` peut l'indexer plutôt que de
s'appuyer sur des exemples écrits à la main.

**Garde** : chaque exemple servi par `idiom` / `docs.concept` passe `check` en CI. Un
exemple qui ne compile plus est rouge, pour ne pas rejouer §209 (une table tenue à la
main qui dérive).

### §X20 — Doc et mémoire de projet : ce qui se calcule ne s'écrit pas 🟠

Une mémoire de projet en `.md` écrite à la main finit par mentir, et ce fichier en
donne la preuve à répétition : §209 (une table qui dérive sans rougir), §129 (des
citations d'un fichier qui n'a jamais existé), §255 (un instantané qui ne dit pas son
âge). Une IA fait confiance à ce qu'elle lit.

Règle : séparer deux natures de connaissance.

- **Ce qui se calcule ne s'écrit jamais** : graphe d'appels, arborescence, dépendances,
  signatures, effets, métriques. Le compilateur le rend à la demande, exact.
- **Ce qui ne se calcule pas s'écrit, et s'ancre** : intention, invariants, décisions,
  alternatives rejetées.

Mécanismes proposés :

1. **`AXLE.md` par projet, à deux moitiés.** Les blocs générés (modules, points
   d'entrée, ports et seams, dépendances, hotspots) sont régénérés par la mécanique de
   `axle_doccheck -- --write`. Le reste est écrit à la main.
2. **Notes ancrées aux symboles.** Une note porte l'identifiant du symbole, l'empreinte
   de son contenu à l'écriture et sa provenance (`human` ou `model:<nom>, <date>`).
   Un outil `notes_stale` liste les notes dont le symbole a changé depuis. C'est §129
   étendu des chemins aux symboles.
3. **Doc générée par IA : brouillon, puis promotion.** `docs_draft(symbol)` écrit dans
   la zone des notes, avec la provenance, et sans inventer de « pourquoi » (la doc
   générée décrit le *quoi*). `docs_promote(symbol)` insère le doc-comment dans le
   source après relecture humaine.
4. **Faits calculés affichés comme doc** (« peut lever `IoError`, alloue au tas, 14
   appelants ») : automatiques, exacts, jamais périmés.
5. **Lints** : `missing_docs` limité aux éléments `pub` des bibliothèques, en
   avertissement ; et un lint « doc qui paraphrase » (tous les mots du doc-comment
   figurent déjà dans le nom et les paramètres).

**Le risque que tout ça tient fermé** : la boucle d'amplification. Une IA documente en
devinant une intention fausse ; l'IA suivante fait plus confiance à la doc qu'au code
et construit dessus. La provenance et la promotion par un humain cassent cette boucle.

**Constat (vérifié)** : aucun outil `notes_stale`, `docs_draft` ni `docs_promote` n'existe ; `axle_doccheck` tient les chemins, pas les symboles.

**Où** : `crates/7-dev/axle_doccheck/`, `crates/7-dev/axle_mcp/src/tools/`.
**Docs** : `.claude/docs/overview/doc-integrity.md`.
**Taille** : L.
**Première étape** : `notes_stale` sur une seule note ancrée à un symbole, sans génération.

**Ce qui le bloque** : des identifiants de symboles stables (§X1) ; §75 pour la
mécanique d'émission des warnings.

**Garde** : une note dont le symbole change d'empreinte apparaît dans `notes_stale` ;
un fixture `/// Gets the user name` sur `getUserName` déclenche le lint de paraphrase,
et un doc-comment qui dit *pourquoi* ne le déclenche pas.

### §X21 — Les effets dans les signatures publiques, pendant le chantier exceptions 🟠

Une IA qui lit un appel doit savoir ce qu'il peut faire **sans ouvrir le corps**. Les
exceptions possibles et le fait « peut se parquer » (déjà calculé et propagé, cf. §195
`@wait(parks)`) sont les deux effets qui comptent.

Proposition (syntaxe illustrative) :

```
pub fn loadConfig(path : string) : Config throws IoError, ParseError
```

Obligatoire et **vérifié** sur les fonctions `pub`, inféré pour les fonctions privées.
Le LSP propose « insérer les effets inférés », l'humain n'a rien à taper.

« Verbeux à la lecture, pas à l'écriture » : le source reste concis à l'intérieur des
corps ; c'est la frontière publique qui porte les contrats.

**Constat (vérifié)** : la surface s'écrit `: R ! E1, E2` (le parseur lit `Token::Not` dans `crates/1-frontend/axle_parser/src/declarations/functions.rs`) ; il n'existe pas de mot-clé `throws`, le mot ne sert que de nom de champ interne. La forme proposée ci-dessus est donc un **nouveau mot-clé** : la trancher contre `! E`. L'ensemble `may_throw` est calculé par sema (`crates/2-sema/axle_sema/src/hir_analyses/effects/may_throw.rs`).

**Où** : `crates/1-frontend/axle_parser/src/declarations/functions.rs`, `crates/2-sema/axle_sema/src/hir_analyses/effects/may_throw.rs`.
**Docs** : `.claude/docs/language/` ; `.claude/docs/errors/README.md`.
**Taille** : M.
**Première étape** : vérifier qu'une fonction `pub` ne déclare pas moins que son `may_throw`.

**Ce qui le bloque** : rien, et c'est ce qui rend l'entrée urgente : le mécanisme
d'exceptions est en cours de refonte, c'est le moment où l'ajout ne coûte presque rien.
Après la refonte, c'est une rupture de surface.

**Garde** : un fixture où une fonction `pub` déclare moins d'exceptions qu'elle n'en
propage → erreur ; un ajout d'exception dans un appelé profond rougit la signature
publique qui ne la déclare pas.

### §X22 — `view_expanded` et `context_pack` : la verbosité à la demande 🟠

Deux outils du registre (§X1) :

- **`view_expanded(symbol)`** : la fonction avec tout l'implicite rendu explicite —
  types inférés, effets, tier mémoire et échappements, nombre d'appelants. Une partie
  existe dans le hover du LSP.
- **`context_pack(symbol, budget_tokens)`** : tout ce qu'il faut pour travailler sur un
  symbole, dans un budget : vue dépliée, appelants et appelés les plus importants,
  tests qui l'exercent, notes ancrées (§X20). L'agent n'explore plus.

C'est la mise en œuvre de « l'heuristique avant l'IA » : le compilateur (gratuit,
exact) fait le travail de sélection, le LLM ne fait que ce qu'il est seul à savoir faire.

**Constat (vérifié)** : aucun `view_expanded` ni `context_pack` n'existe ; le hover LSP porte une partie du résumé (`crates/6-tools/axle_lsp/`).

**Où** : `crates/7-dev/axle_mcp/src/tools/`, `crates/6-tools/axle_lsp/src/`.
**Docs** : `.claude/docs/lsp/` ; `.claude/docs/overview/introspection.md`.
**Taille** : M pour `view_expanded`, L pour `context_pack`.
**Première étape** : `view_expanded` d'une fonction avec ses effets et son tier, sans budget.

**Ce qui le bloque** : §X1 (identifiants et registre).

**Garde** : `context_pack` respecte son budget à ±5 % ; deux appels sur le même état
rendent le même paquet octet pour octet (déterminisme, §X2).

### §X25 — Résumés de flux de valeurs : la brique des revues de conception et de performance 🟠

Les détecteurs de §X26 et §X28 posent tous la même question : **d'où vient cette
valeur, et qu'en fait-on vraiment ?** Le graphe d'appels ne suffit pas.

Pour chaque fonction, un résumé par paramètre : lu (quels champs), écrit, receveur
d'appel, **transmis** (vers quel appelé, quelle position), stocké dans un champ, rendu.
Pour chaque argument de chaque site d'appel, sa **provenance** : paramètre reçu, champ
d'un paramètre reçu, valeur calculée, constante.

Calcul du bas vers le haut du graphe d'appels, point fixe sur les composantes fortement
connexes. Même famille d'algorithme que l'analyse d'échappement, déjà monotone et à
point fixe (§16.2 en fait une propriété testée).

**Constat (vérifié)** : aucun résumé par paramètre ni provenance d'argument n'existe ; le seul calcul inter-procédural présent est `may_throw` (`crates/2-sema/axle_sema/src/hir_analyses/effects/may_throw.rs`), qui ne fait que propager un ensemble.

**Où** : `crates/2-sema/axle_sema/src/hir_analyses/effects/` (précédent point fixe), un futur module d'analyse.
**Docs** : `.claude/docs/sema/analyses/` (lowering-stamps, effects).
**Taille** : L.
**Première étape** : résumer un seul fait (« le paramètre est transmis à un appelé ») sur les composantes fortement connexes, sans l'exposer.

**Ce qui le bloque** : décider où vivent ces résumés (sema ou passe d'analyse dédiée)
et §X3 (dans quel moteur de requêtes ils sont mémoïsés).

**Garde** : les propriétés de §16.2 étendues — résumés déterministes sous permutation
de l'ordre d'entrée, monotones, stables par un renommage.

### §X28 — Détecteurs de performance : cache, vectorisation, sans compromis sur la qualité 🟠

Étendre la boucle de §X27 à la performance, avec une contrainte dure : **la qualité du
code ne se dégrade pas**. Elle s'exprime naturellement dans le critère de Pareto : la
performance devient un objectif de plus, et aucune métrique de conception (§X26) n'a le
droit de régresser pour la servir.

#### Hiérarchie des solutions — du meilleur au pire

1. **Le compilateur le fait seul, le source ne bouge pas.** Réordonner les champs d'un
   `struct` non exposé à C pour supprimer le padding, séparer champs chauds et froids
   d'un type privé qui ne sort pas du crate, choisir une disposition SoA pour une
   collection privée. La trouvaille devient alors une **opportunité d'optimisation pour
   le compilateur**, pas une demande faite au développeur (§X29).
2. **Refactor qui améliore la qualité *et* la performance** : les deux objectifs vont
   dans le même sens. Exemples :
   - groupe de données → `struct` : valeurs contiguës, une seule ligne de cache ;
   - donnée vagabonde supprimée → la promotion au tas disparaît (§X26) ;
   - `Shared<T>` diffus → propriétaire unique : plus d'opérations atomiques de compteur,
     plus de rebond de ligne de cache entre cœurs ;
   - obsession des primitives → type dédié à coût nul.
3. **Décision de performance exprimée par une annotation**, la forme du code restant
   lisible : `@layout(soa)` sur une collection, `@hot` / `@cold` sur des champs,
   `@align(cache_line)` contre le faux partage. Le source garde la forme « un objet = un
   élément » et le compilateur produit la disposition rapide. C'est la clé du « sans
   compromis » : la décision de performance vit dans un fait déclaratif, vérifiable,
   pas dans la forme du code. Prolonge les annotations de vectorisation existantes.
   🔍 Vérifier ce que porte déjà `/vectorisation/annotations`.
4. **Transformation qui coûte en lisibilité** (déroulage manuel, découpage en tuiles à la
   main) : rapportée avec le gain mesuré, **jamais appliquée automatiquement**.

#### Détecteurs

**Cache (L1/L2)** — faits exacts du compilateur, pondérés par le profil :
- **Taille et padding** d'un `struct` itéré dans une boucle chaude ; un élément qui
  chevauche deux lignes de 64 octets.
- **Champs chauds et froids** : quels champs sont lus dans les boucles chaudes. Un type
  de 120 octets dont la boucle ne lit que 12 gaspille l'essentiel de chaque ligne chargée.
- **Accès à pas non unitaire** : parcours d'un tableau 2D dans le mauvais ordre, accès à
  un seul champ d'un tableau de structures (candidat SoA).
- **Poursuite de pointeurs** : collection d'objets de classe (références vers le tas)
  parcourue dans une boucle chaude, là où des valeurs contiguës suffiraient.
- **Faux partage** : deux tâches (`spawn`) qui écrivent des champs différents d'une même
  ligne de cache. Le compilateur connaît les captures des tâches.
- **Ensemble de travail** d'un nid de boucles comparé à la taille du L2 de la machine
  cible (`std/sys/sysinfo`) : candidat au découpage en tuiles. Les tailles étant souvent
  dynamiques, ce détecteur est **empirique** (voir mesure ci-dessous).

**Vectorisation** — le compilateur sait *pourquoi* une boucle n'a pas été vectorisée
(remarques LLVM `loop-vectorize`, transformations HIR propres) ; il faut le rendre
lisible et relier chaque raison à un remède :
- **aliasing possible** entre deux paramètres → l'ownership le prouve souvent absent :
  transmettre le fait à LLVM ;
- **sortie anticipée** ou flux de contrôle dépendant des données → forme sans branche ;
- **appel non inlinable** dans le corps ;
- **disposition AoS** → SoA (annotation, point 3) ;
- **bounds checks non éliminés** → itération par plage de longueur connue (cf.
  `/optimisations/bounds-checks`) ;
- **réduction flottante** bloquée par l'associativité → annotation explicite d'accord
  pour réassocier ;
- **types mélangés** dans la boucle → conversions sorties de la boucle.

**Allocations et compteurs dans les boucles chaudes** : allocations (faits
d'échappement), clones de `Shared<T>` par itération, atomiques.

#### Mesure : la condition de convergence propre à la performance

Une métrique de conception est exacte ; une mesure de performance est **bruitée**. Une
boucle qui accepte une amélioration de 2 % dans le bruit fait une marche aléatoire.

- Toute proposition de performance est **pondérée par le profil** (`axle profile` donne
  déjà les fonctions chaudes avec fichier et ligne). Sans profil, pas de proposition qui
  touche au source : optimiser du code froid dégrade la qualité pour rien.
- Acceptation **seulement si le gain est significatif** : `axle bench --baseline` rend
  déjà un intervalle à 95 % et « not significant ». C'est le seuil d'acceptation de la
  boucle.
- Compteurs matériels (défauts de cache L1/L2, mauvaises prédictions de branche) pour
  expliquer *pourquoi* un gain arrive : c'est le wrapper de `perf stat` que §9
  « Compiler observability » décrit comme non construit. Disponible sous Linux
  seulement ; à dire.
- **Métadonnées matérielles** jointes à chaque mesure (§18.4) : la taille du L2 varie
  d'une machine à l'autre, une décision prise sur la machine de dev ne vaut pas pour la
  cible.
- Allocations : **différentiel uniquement** tant que §42 n'est pas fermée.

**Constat (vérifié)** : `axle bench --baseline` rend l'intervalle bootstrap et « not significant » (`crates/6-tools/axle_bench/src/resample.rs`) ; `axle profile` existe (`crates/6-tools/axle_bench/README.md`). Les compteurs matériels ne sont pas branchés.

**Où** : `crates/6-tools/axle_bench/src/`, `crates/6-tools/axle_cli/src/commands/`.
**Docs** : `.claude/docs/overview/introspection.md` ; `docs/src/recipes/` (profilage).
**Taille** : L.
**Première étape** : un détecteur de champs chauds sur un seul struct, pondéré par `axle profile`.

**Ce qui le bloque** : §X25 et §X27 ; le wrapper de compteurs matériels (§9) pour la
partie explicative ; les annotations de layout (point 3) sont une décision de langage.

**Garde** : chaque détecteur a sa paire de fixtures (ex. : un `struct` de 120 octets lu
sur 12 dans une boucle chaude → signalé ; le même lu en entier → tu) ; une proposition
dont le gain mesuré n'est pas significatif est refusée et enregistrée comme telle ; une
proposition de performance qui dégrade une métrique de §X26 est refusée par le critère
de Pareto, quel que soit son gain.

### §X4 — Taxonomie des codes de sortie (complète §93) 🟡

Aujourd'hui : `0` succès, `1` pour toute erreur utilisateur. Un agent ou une CI ne
peut pas distinguer « ton code ne compile pas » de « ta toolchain est
incohérente ». Le cas existe déjà : le CLI refuse avec la sortie `1` quand sa stdlib
est périmée (§210) — un agent qui lit `1` corrige son code au lieu de reconstruire.

Proposition :

| Code | Sens |
|------|------|
| 0 | succès |
| 1 | diagnostics sur le code utilisateur |
| 2 | usage CLI (option invalide, fichier introuvable) |
| 3 | dépendances / résolution / lockfile (§X5) |
| 4 | tests en échec (§X8) |
| 5 | toolchain incohérente (stdlib périmée, empreinte refusée §X2) |
| 101 | erreur interne du compilateur |

`axle run` : le code du programme doit rester distinguable d'un échec de build —
mécanisme à décider (code réservé, ou statut dans la sortie machine).

**Constat (vérifié)** : `crates/6-tools/axle_cli/src/commands/run.rs` (`exit_code_of`) rend le code du programme ou `1` sur signal ; aucune table de codes de `axle build` n'a été trouvée. Le `1` de la toolchain incohérente reste à reconfirmer.

**Où** : `crates/6-tools/axle_cli/src/commands/run.rs`, `crates/6-tools/axle_cli/src/stdlib_guard.rs`, `crates/6-tools/axle_cli/src/main.rs`.
**Docs** : `docs/src/toolchain/cli.md` (surface utilisateur) ; `.claude/docs/overview/introspection.md`.
**Taille** : S.
**Première étape** : un `enum ExitKind` à cinq variantes dans `axle_cli`, utilisé par la seule fonction de sortie.

**Ce qui le bloque** : changement cassant pour qui teste `!= 0` avec un sens précis ;
à annoncer.

**Garde** : la table en SSOT (un `enum`), et un test par code qui provoque la
situation et lit la sortie.

### §X23 — findery × compilateur : découpage par le parser, expansion par le graphe 🟡

findery (`ChocolatMilka/findery`) fait de la recherche hybride (vecteurs + BM25) et
découpe aujourd'hui le Rust et le Markdown.

1. **Découpage Axle par le vrai parser** : un morceau par fonction, classe ou méthode,
   clé = identifiant de symbole du compilateur ; les faits calculés (exceptions,
   parcage, allocations) en métadonnées filtrables.
2. **Recherche puis expansion** : `search_code` rend des identifiants de symboles,
   l'outil `expand` du MCP Axle ajoute appelants et appelés exacts. Deux serveurs
   séparés ; leur contrat est le format de l'identifiant.
3. **`findery drift`** : pour chaque passage de `.md` qui cite un symbole dont
   l'empreinte a changé depuis la dernière modification du passage (git), lister ce
   passage et les passages sémantiquement proches. Un LLM ne vérifie la contradiction
   que sur cette liste courte.

**Constat (à reconfirmer)** : findery est un outil externe au dépôt ; aucun outil `expand` n'a été vu dans `axle_mcp`. Ce qui vit côté Axle se limite aux outils `axle_*`.

**Où** : `crates/7-dev/axle_mcp/src/tools/` (sortie machine des symboles, à créer).
**Docs** : `.claude/docs/overview/introspection.md`.
**Taille** : M.
**Première étape** : une sortie JSON des symboles d'un fichier, sans recherche.

**Ce qui le bloque** : une sortie machine des symboles (`axle query symbols`, §X1).

**Garde** : un renommage de fonction ne change pas la clé du morceau (identifiant suivi
par le rename du LSP), donc ne déclenche aucun ré-embedding — cohérent avec la promesse
de findery « re-sync gratuit ».

### §X24 — Concevoir l'architecture en Axle : esquisses, couches, scénarios, conformance 🟡

L'architecture s'écrit **dans le langage**, comme un `.d.ts` en TypeScript, pas dans un
format séparé (DSL, PlantUML) qui devrait être traduit puis dériverait.

1. **`todo()` de type « jamais »**, accepté partout, pour compiler un corps incomplet.
2. **Corps squelettes** : le corps d'une fonction esquissée ne contient que ses appels.
   Le graphe d'appels se calcule comme sur du code réel, et le corps squelette d'un
   point d'entrée est un diagramme de séquence. Les effets (§X21) se propagent déjà :
   on voit dès l'esquisse où un `DbError` doit être traduit.
3. **Couches déclarées dans `axle.toml`** (`[architecture] layers`, `limits`), vérifiées
   par `axle check` : une couche ne dépend que de celles déclarées avant elle.
   ⚠️ Vocabulaire : « port » est déjà pris (backends par OS) ; un patron hexagonal devra
   employer un autre mot.
4. **Scénarios** : un cas d'usage déclaré est-il réalisable par un chemin du graphe,
   d'un point d'entrée jusqu'aux effets nécessaires ?
5. **Métriques** : fan-in, fan-out, instabilité, abstraction, distance à la séquence
   principale (R. C. Martin), cycles, cohésion (LCOM), largeur d'interface ; plus les
   métriques propres à Axle : `Shared<T>` qui traverse des frontières, exceptions non
   traduites aux frontières de couche, parcage dans les couches basses.
6. **`axle arch freeze`** puis contrôle de **conformance** en CI : une nouvelle
   dépendance absente de la référence, une couche remontée, une limite dépassée doivent
   être acceptées explicitement.

Outils : `arch_check`, `arch_score`, `arch_scenario`, `arch_diff`, `arch_render`
(Mermaid, classes et séquences), `arch_conformance`.

**Constat (à reconfirmer)** : aucun `todo()` de type « jamais » n'a été recherché dans le langage ; les `todo!` de Rust sont bannis du code de production (CONV-023), ce qui n'est pas la même chose.

**Où** : `crates/1-frontend/axle_parser/`, `crates/2-sema/axle_sema/`.
**Docs** : `.claude/docs/language/` ; `.claude/docs/sema/`.
**Taille** : M.
**Première étape** : une expression `todo()` acceptée par le parseur et typée « jamais ».

**Ce qui le bloque** : `todo()` dans le langage ; §X1.

**Garde** : un fixture d'esquisse avec un import qui remonte une couche → rouge ; le
même graphe sans l'import → vert ; un scénario sans chemin → rapporté avec le maillon
manquant.

### §X26 — Catalogue de détecteurs de conception 🟡

Chaque détecteur est une fonction pure sur les faits (§X25, graphe, échappements, git).

| Détecteur | Signal | Proposition | Nom usuel |
|---|---|---|---|
| Donnée vagabonde | transmise sur N niveaux, jamais lue | la fournir là où elle est utilisée | *tramp data* |
| Argument dérivable | à tous les sites, `b` vaut `a.x` alors que `a` est passé | retirer `b` | *redundant parameter* |
| Éventail vers les enfants | un gestionnaire passe la même valeur à beaucoup de ses composants | la stocker dans le gestionnaire ou l'injecter à la construction | — |
| Paramètre qui devrait être un champ | même valeur à presque toutes les méthodes d'une instance | injection par le constructeur | *constructor injection* |
| Groupe de données | valeurs toujours ensemble dans les signatures (support, ordre, provenance) | un `struct` | *data clump* |
| Obsession des primitives | même validation refaite sur un primitif à plusieurs entrées | un type dédié | *primitive obsession* |
| Envie de fonctionnalité | une méthode lit plus de champs d'une autre classe que de la sienne | déplacer la méthode | *feature envy* |
| Chaîne de messages | `a.b().c().d()` répété | une méthode qui cache le chemin | Déméter |
| Intermédiaire inutile | une classe qui ne fait que déléguer | la supprimer | *middle man* |
| Argument drapeau | un booléen qui choisit entre deux comportements | deux fonctions | *flag argument* |
| Paramètre mort ou constant | jamais lu, ou même valeur partout | le retirer | — |
| Promotion due à la structure | une valeur promue au tas seulement parce qu'elle traverse une chaîne de transmissions | corriger la chaîne ; gain mesuré par l'échappement | — |
| `Shared<T>` diffus | un compteur de références qui traverse beaucoup de frontières | un propriétaire unique et des emprunts | — |
| Couplage de modification | deux entités modifiées ensemble dans la plupart des commits sans dépendance visible | rapprocher ou expliciter | *shotgun surgery* |

**Les détecteurs se contredisent, par nature.** L'argument dérivable propose de passer
`order` ; la loi de Déméter propose de passer `customer`. Et la façon la plus
« efficace » de satisfaire à la fois la donnée vagabonde et le groupe de données est un
objet `Context` passé partout : un objet-dieu. Aucun détecteur ne décide seul (§X27).

Chaque trouvaille est un objet structuré : détecteur, confiance (fait structurel
certain ou suggestion), preuve (sites d'appel consultables), portée (fonctions, sites,
crates), risque (rupture d'API `pub`), gain chiffré, proposition (avec un nom de type
proposé par le LLM — c'est là qu'il est meilleur que le compilateur).

**Constat (vérifié)** : aucun détecteur de conception n'existe ; `axle_doccheck` et `axle_internal_lint` sont des gardes de conformité, pas des détecteurs de conception.

**Où** : futur crate d'analyse sous `crates/7-dev/` (aucun emplacement choisi).
**Docs** : `.claude/docs/overview/crate-layout.md` (où placer un nouveau crate).
**Taille** : L, un détecteur à la fois : S.
**Première étape** : un seul détecteur (« paramètre mort ») sur les résumés de §X25.

**Ce qui le bloque** : §X25.

**Garde** : la doctrine de §16.5 — chaque détecteur a une paire de fixtures, un cas
qu'il doit signaler et un cas **voisin** qu'il doit taire (ex. : passer `customer`
séparément pour respecter Déméter ne déclenche pas « argument dérivable » quand `Order`
vient d'une autre couche). Et le taux de refus en revue est mesuré par détecteur : au-delà
d'un seuil, recalibrer ou désactiver. Un détecteur qui crie au loup est un détecteur
qu'on fait taire (§129).

### §X27 — La boucle d'amélioration : conditions de convergence 🟡

« Plusieurs boucles, et ça tend à s'améliorer » n'est vrai qu'avec quatre gardes.

1. **Critère de Pareto** : une proposition est **simulée** (application dans l'overlay
   du moteur de requêtes, tous les détecteurs relancés) et retenue seulement si
   l'objectif global baisse **et** qu'aucune métrique ne se dégrade au-delà d'une
   tolérance. C'est ce qui refuse l'objet `Context`.
2. **Mémoire des refus** : une proposition refusée est enregistrée avec sa raison,
   ancrée à l'empreinte des symboles. Elle ne revient que si ce code change. Sans ça,
   deux détecteurs font et défont la même transformation indéfiniment.
3. **Préservation du comportement** : `axle test` + l'oracle différentiel `-O 0` contre
   `-O 3` (`opt_floor_equivalence.rs`, déjà en CI). Les transformations mécaniques
   (paramètre mort, extraction de struct) peuvent être prouvées sûres par construction.
4. **Arrêt** : gain par itération sous un seuil, nombre maximal d'itérations, ou budget
   de tokens.

Avec ces gardes, l'objectif décroît strictement à chaque itération acceptée et ne peut
pas osciller.

**Trois modes, un moteur** :
- **conception** : sur les esquisses (§X24), avant l'implémentation ;
- **revue de PR** : seulement le **delta** (trouvailles introduites ou aggravées) ;
- **évolutif** : dette suivie dans le temps avec un **cliquet** (comme §18.5).

**Application** : automatique pour les transformations prouvées sûres, validation
humaine pour le reste. À trancher.

Outils : `design_findings(scope, since?)`, `design_simulate`, `design_apply`,
`design_reject(finding, raison)`, `design_trend`.

**Constat (vérifié)** : aucune boucle `design_findings` / `design_simulate` n'existe ; l'overlay de requêtes dépend de §X3 (Salsa non construit).

**Où** : futur outil du registre `crates/7-dev/axle_mcp/src/tools/`.
**Docs** : `.claude/docs/overview/introspection.md`.
**Taille** : L.
**Première étape** : `design_reject` seul, avec mémoire ancrée à l'empreinte du symbole.

**Ce qui le bloque** : §X26 ; l'overlay du moteur de requêtes (§X3).

**Garde** : un fixture où deux détecteurs se contredisent ne produit aucune oscillation
sur 20 itérations ; une proposition refusée ne revient pas tant que le symbole garde son
empreinte.

### §X29 — Les trouvailles agrégées priorisent le travail du compilateur 🟢

Les trouvailles de niveau 1 de §X28 (« le compilateur pourrait le faire seul ») ne sont
pas des demandes faites aux utilisateurs : ce sont des **optimisations manquantes**.
Agrégées sur le corpus (`tests/samples`, `tests/bench`, smalt), elles disent laquelle
implémenter en premier : « réordonnancement automatique des champs : 41 types concernés,
dont 9 dans des boucles chaudes ».

Même principe pour les raisons de non-vectorisation les plus fréquentes : elles
désignent la transformation HIR qui rapporterait le plus.

**Constat (à reconfirmer)** : aucun rapport agrégé n'existe ; l'agrégation dépend de §X28.

**Où** : `tests/samples/`, `tests/bench/`, `crates/6-tools/axle_bench/src/`.
**Docs** : `.claude/docs/overview/watchdogs.md`.
**Taille** : S après §X28.
**Première étape** : compter, sur `tests/samples/`, les types à champs non ordonnés.

**Garde** : le rapport agrégé est régénéré, jamais tenu à la main (§209).

### §X30 — Découper le travail multi-agents par partition du graphe 🟢

Plusieurs agents en parallèle (le flux actuel en lance jusqu'à huit) qui reçoivent des
fichiers se marchent dessus et concluent chacun de leur côté. Proposition : le
compilateur partitionne le graphe d'appels en communautés (fortement liées entre elles,
faiblement liées aux autres) ; chaque agent reçoit une communauté et son `context_pack`
(§X22) ; une étape finale confronte les conclusions et fait remonter **les désaccords**.

Tous interrogent le même MCP, donc §210 (serveur périmé) est un prérequis : huit agents
sur un binaire en retard, ce sont huit verdicts faux qui se confirment entre eux.

**Constat (à reconfirmer)** : aucun partitionnement du graphe d'appels n'existe ; le serveur MCP sert le binaire release (§210).

**Où** : `crates/7-dev/axle_mcp/src/tools/` (futur outil de partition).
**Docs** : `.claude/docs/overview/introspection.md`.
**Taille** : L.
**Première étape** : partitionner un seul module (fortement connexe) et le rendre en JSON.

**Ce qui le bloque** : §210, §X2, §X22.

**Garde** : deux exécutions sur le même état produisent la même partition.

---

### 92. L'enveloppe MCP n'a pas d'empreinte déterministe

`crates/7-dev/axle_mcp` rend `verdict` / `summary` / `data` / `truncated` et rien
d'autre. L'empreinte que la spec appelle A2 gate trois comportements annoncés :
`flow.guard` (anti-boucle), un cache adressé par contenu invalidé par la version
du compilateur, et `expect_fingerprint` (un agent qui dit sur quel état il croit
travailler). La brique existe et n'est pas câblée — `axle_stdlib_drift::fingerprint`,
que `crates/7-dev/axle_mcp/src/tools/health.rs` utilise déjà pour la fraîcheur du stdlib.

Source : [`../audit/proposals/agent-tooling/AXLE_MCP_SERVER_FEATURE_SPEC_2026-06-19.md`](../audit/proposals/agent-tooling/AXLE_MCP_SERVER_FEATURE_SPEC_2026-06-19.md) §1.

**Où** : `crates/7-dev/axle_mcp/src/tools/health.rs` (consommateur),
`crates/6-tools/axle_stdlib_drift/src/lib.rs` (la brique, `fingerprint` inclus par `#[path]`).
**Docs** : `.claude/docs/overview/introspection.md`.
**Taille** : M. **Dépendances** : §X11, §X2.

### 93. Aucune sortie machine sur la CLI

`--format json` ne vit que sur `axle bench` ; `axle check` ne prend que `input` /
`--target` / `--features`, et aucun `--emit` ne sort en JSON. Les diagnostics
typés existent, mais **dans le serveur MCP**, qui lie le compilateur en processus
(`axle_mcp::compile::diag`) — donc le bénéficiaire d'un `axle --format=json`
n'est pas MCP, qui n'en a pas besoin, mais le scripting, la CI et une intégration
éditeur qui ne veut pas lier le compilateur.

---

### 210. Le serveur MCP peut répondre depuis un binaire plus vieux que l'arbre, sans refuser

`~/.claude.json` lance le serveur `axle` par `./target/release/axle-mcp`. La recette
de rebuild affichée par `axle_restart` est désormais la release : `REBUILD_COMMAND`
vaut `cargo build --release -p axle_mcp` (`crates/7-dev/axle_mcp/src/tools/health.rs`,
testé à `tests/tools.rs`). Reste la moitié qui ne se règle pas par une recette : un
serveur en retard continue de répondre.

C'est un piège silencieux, pas une simple tracasse : le compilateur est **lié
dans le binaire**, donc un serveur en retard rend des verdicts qui ont l'air
normaux et sont faux. Constaté de première main — un `axle-mcp` du 2026-09-30
servi alors que HEAD était du 2026-10-06, soit après le commit `one Future<T>` :
le serveur typait `spawn` en `Task<i32>` (nom qui n'existe plus dans l'arbre,
`E0014 Undefined type: Task`) et refusait `await` sur des handles qu'il croyait
être des threads, ce qui faisait « échouer » tout `compile_pass/concurrency/`.
Le CLI, lui, refuse de rendre un verdict quand sa stdlib est périmée (sortie 1,
« built from an older standard library ») — donc la voie MCP est la seule à
mentir en silence.

**Repro** : `ps -eo cmd | grep axle-mcp` montre `./target/release/axle-mcp` ;
`stat -c %y target/release/axle-mcp` contre `git log -1 --format=%ci`.

**Où** : `crates/7-dev/axle_mcp/src/tools/health.rs` (`REBUILD_COMMAND`,
`source_drift` et le verdict `Degraded`), `crates/6-tools/axle_cli/src/stdlib_guard.rs`
(le refus équivalent du CLI).
**Docs** : `.claude/docs/overview/introspection.md`.
**Garde** : un test qui fabrique un binaire `axle-mcp` en retard par rapport à HEAD et
exige que les outils d'analyse refusent, pas seulement `axle_doctor` qui passe en
`Degraded` ; rouge aujourd'hui, puisque `health.rs` ne compare que la source du stdlib.
**Taille** : M. **Dépendances** : §92 (l'empreinte qui dirait quel binaire répond).

**Ce qui bloque** : la comparaison binaire / HEAD n'a pas de source fiable — le
drift actuel ne lit que la source du stdlib. Le CLI refuse déjà (sortie 1, « built from
an older standard library ») ; le serveur ne fait que signaler.

---

### 234. Une famille d'analyses exposée aux agents : sous-commande `axle` ou outil MCP ?

Le dépôt sert déjà les agents par un **serveur MCP** (`crates/7-dev/axle_mcp/` :
familles `health`, `sandbox`, `compile`, `ir`, plus `axle_facts` / `axle_verify` /
`axle_matrix`). Une spec d'outillage CLI concevait la même capacité en
sous-commandes (`axle tree`, `docs`, `calls`, `types`, `ownership`, `escape`,
`exceptions`, `async`, `simd`, `compare`, `since`, `hotzones`, `whatif`, `reach`,
`dups`, `doc-gen`, `scaffold`…) — **aucune de ces commandes n'existe**. Les deux
surfaces ne se recouvrent pas complètement, mais elles recouvrent la même
intention : rendre à un agent une analyse sémantique du programme.

**L'arbitrage n'a jamais été tranché : une même capacité se sert-elle en
sous-commande CLI ou en outil MCP ?** C'est une **décision de produit**, pas de
conception — une sous-commande est scriptable, sans client ni protocole, et marche
pour un humain comme pour un agent qui a un shell ; un outil MCP est consommé par
un agent sans shell, typé et découvert par le client. Construire les deux garantit
de les faire diverger : chaque famille recodée deux fois, et deux réponses qui
cessent de s'accorder.

**Où** : `crates/7-dev/axle_mcp/src/tools/mod.rs` (registre des outils MCP),
`crates/6-tools/axle_cli/src/cli_args.rs` (sous-commandes).
**Docs** : `.claude/docs/overview/introspection.md`.
**Garde** : à écrire après l'arbitrage — un test qui échoue quand une même famille
existe dans les deux surfaces.
**Taille** : S pour l'arbitrage, L pour le portage. **Dépendances** : §X1, §X11.

**Ce qui la fermerait** : choisir la surface unique, puis y porter les familles
non construites — `search.*` / `api.*` / `docs.*` sont d'ailleurs déjà recensées
comme restées non construites côté MCP. La spec CLI est un draft
([`../audit/proposals/agent-tooling/AXLE_LLM_TOOLING_SPEC.md`](../audit/proposals/agent-tooling/AXLE_LLM_TOOLING_SPEC.md)),
dont l'en-tête dit lui-même « recouvrement à trancher avant de reprendre ».

---

### Dépendances entre les ajouts et l'existant

| Ajout | Bloqué par | Débloque |
|---|---|---|
| §X1 registre unique | décision §234 | §93, §X11, §X12 |
| §X2 empreintes | §92 | §X5 (lockfile), §X13 |
| §X3 Salsa unique | décision @arch avant §15.2 Phase 1 | LSP (§7), §X1 |
| §X4 codes de sortie | — | §X5, §X8, §X18 |
| §X5 paquets | §X4, racine virtuelle de `axle new --workspace` (décision à prendre) | §X6, §X7, §X19 |
| §X8 `axle test` | §74 (forme), §121 (exécuteur), §305 (modèle) | §X9, §X13 |
| §X9 profils de test | §X8 | — |
| §X10 build depuis AST | format de `--emit ast`, formatter | SaaS |
| §X11 ancrage MCP | §X1 | §X13 |
| §X12 coût | §42 | — |
| §X16 MD5 | — | — |

---

### Dépendances (suite)

| Ajout | Bloqué par | Débloque |
|---|---|---|
| §X20 doc et mémoire | §X1, §75 | §X22, §X23 |
| §X21 effets en signature | refonte des exceptions (fenêtre en cours) | §X22, §X24 |
| §X22 vue dépliée, context_pack | §X1 | §X30, §X13 |
| §X23 findery × compilateur | §X1 | §X20 (drift) |
| §X24 esquisses d'architecture | `todo()`, §X1 | §X26 en mode conception |
| §X25 résumés de flux | §X3 | §X26, §X28 |
| §X26 détecteurs de conception | §X25 | §X27 |
| §X27 boucle | §X26, overlay (§X3) | §X28 |
| §X28 détecteurs de performance | §X25, §X27, §9 (compteurs), §42 | §X29 |
| §X30 multi-agents | §210, §X2, §X22 | — |

---

## Serveur de langage et éditeur

Le périmètre détaillé du serveur est dans `lsp-roadmap.md` ; ici, les décisions d'architecture et de positions qui le traversent.

### §543 — Un éditeur lancé au plancher `-O0` retrouverait les transformations que `for_lsp` écarte 🟢

`SemaPipeline::build` choisit `PipelineConfig::for_lsp()` quand aucun code n'est émis, puis,
si les passes optionnelles sont coupées, remplace **toute** la table par
`TransformsToggle::floor()`. Le plancher garde chaque transformation de palier `Lower`, et
trois d'entre elles (`CtorInline`, `FactoryInline`, `SelfTailCall`) sont dans la liste
`SPAN_REWRITING` que `for_lsp()` désactive parce que l'index de positions de l'éditeur ne
peut pas les suivre. La page `.claude/docs/sema/pipeline/config.md` dit que l'éditeur au
plancher « drops both sets » ; le code fait l'inverse pour ces trois-là.

Latent : `axle_lsp` ne coupe jamais les passes optionnelles. Le jour où une option
d'éditeur le permet, le survol et l'aller-à-la-définition résolvent vers des nœuds que
l'utilisateur n'a pas écrits.

**Repro** : un test de `hir_passes/pipeline.rs` qui construit la configuration pour
(aucun code émis, passes optionnelles coupées) et vérifie qu'aucune transformation de
`SPAN_REWRITING` n'est active.

**Où** : `crates/2-sema/axle_sema/src/hir_builder/pipeline/orchestrate.rs` (`build`),
`crates/2-sema/axle_sema/src/hir_passes/pipeline.rs` (`SPAN_REWRITING`, `floor`). À
trancher aussi : une transformation `Lower` que l'éditeur désactive est-elle vraiment
obligatoire, ou son palier est-il faux ?

**Garde** : le test du repro. **Taille** : S.

### §878 — Coloration sémantique : quatre manques connus 🟡

La légende annonce le modificateur `defaultLibrary` et le serveur ne l'émet jamais. Les trois
autres manques :

- **`defaultLibrary`** : sema ne stampe une origine que pour une classe
  (`ClassFacts.origin`, `StdlibValue` / `StdlibHandle`). Un trait, une énumération, un
  struct et une fonction de la bibliothèque standard n'en portent aucune ; en déduire une
  de la source du span serait une heuristique, pas un fait. **Repro** : survoler `ArrayList`
  (classe) puis un trait de la stdlib, et lire ce que chacun dit de son origine.
- **Opérateurs** : aucun token pour `+`, `==`, `?.`, `=>`, `::` ; la grammaire TextMate les
  colore seule. Le lexeur les sépare déjà, il manque la décision de légende (`operator`).
- **`semanticTokens/full/delta`** : non servi, le vecteur complet part à chaque frappe.
- **Analyse absente** : quand `report.analysis` est `None`, `semantic_tokens::build` rend un
  vecteur vide, donc plus aucun mot-clé coloré alors que la couche lexicale n'a besoin que du
  texte. **Repro** : un fichier dont une déclaration échoue avant que sema ne rende un HIR.

**Où** : `crates/6-tools/axle_lsp/src/semantic_tokens/` (`mod.rs`, `lexical.rs`, `legend.rs`).
**Docs** : `.claude/docs/lsp/semantic-tokens.md`.
**Garde** : pour le dernier point, un test qui demande les tokens d'un document sans analyse
et attend ses mots-clés. **Taille** : M.

### §X3 — Deux couches Salsa prévues, une de trop ? (§7 et §15.2) 🟡

§15.2 dit : « Distinct from LSP Phase 5 (LSP has its own Salsa layer) ». Deux
moteurs de requêtes sur le même front-end, ce sont deux définitions de « ce qui a
changé », deux familles de bugs d'invalidation, et un MCP / une future API AST
publique qui devront choisir sur lequel s'appuyer.

**Pour unifier** : la seule différence structurelle visible est que le LSP a besoin
d'une surcouche de buffers non sauvegardés (limitation documentée : un changement
dans un autre fichier n'est vu qu'à la sauvegarde). C'est une **entrée** de plus,
pas un moteur de plus.
**Contre** : le batch voudra persister ses mémos sur disque, pas le LSP ; profils
mémoire différents ; l'écart de calendrier (§7 : 1-2 semaines, §15.2 : multi-semaines).

**Constat (vérifié)** : aucune couche Salsa n'existe dans le code ; la seule trace est `.claude/roadmap/lsp-roadmap.md` (« P0 — Phase 5 : Salsa incremental layer », non construite).

**Où** : `crates/6-tools/axle_lsp/`, futur module batch sous `crates/6-tools/axle_cli/`.
**Docs** : `.claude/docs/lsp/` ; `.claude/audit/proposals/build-and-testing/INCREMENTAL_BUILD_18_05_2026.md` (design §15.2).
**Taille** : décision S (écrire l'ADR), implémentation L.
**Première étape** : une page de décision de `@arch` comparant les deux spécifications, sans code.

**Ce qui le bloque** : lire la spec LSP §6-10 et le design de §15.2 côte à côte,
décision `@arch`. La Phase 0 de §15.2 n'existe que sur papier : c'est le moment le
moins cher pour trancher.

**Garde** (si unifié) : une même requête interrogée par un test LSP et un test batch
voit la même invalidation sur une édition de corps seul.

### §X17 — LSP : positions en unités UTF-16 🟡

Limitation documentée : les semantic tokens se décalent sur une ligne contenant des
caractères multi-octets. Cause probable : par défaut, les positions LSP sont en
**unités de code UTF-16**, pas en octets. Négocier `positionEncoding: "utf-8"`
(LSP 3.17) avec les clients qui le supportent, convertir en UTF-16 pour les autres.

**Constat (vérifié)** : la conversion colonne UTF-16 ↔ octets existe (`crates/0-base/axle_diagnostics/src/source.rs`, `column_utf16_to_bytes` / `span_to_lsp_range`) ; le décalage des semantic tokens n'a pas été reproduit, **à reconfirmer**.

**Où** : `crates/6-tools/axle_lsp/src/conversions.rs`, `crates/0-base/axle_diagnostics/src/source.rs`.
**Docs** : `.claude/docs/lsp/` ; `.claude/roadmap/lsp-roadmap.md`.
**Taille** : S.
**Première étape** : reproduire le décalage sur une ligne avec `é` avant tout changement.

**Ce qui le bloque** : vérifier que ce n'est pas déjà suivi dans `lsp-roadmap.md` ; si
oui, fusionner cette entrée là-bas.

**Garde** : snapshots (§16.3) de semantic tokens sur des lignes avec `é`, un emoji
(hors BMP : deux unités UTF-16) et du CJK.

### 7. LSP Phase 5

Salsa incremental layer (spec §6-10) for O(uses) reference
lookups and sub-300-ms re-analysis on files > 1 kLOC. The
ancillary items that remain are enumerated in
[`lsp-roadmap.md`](lsp-roadmap.md).

**Où** : `crates/6-tools/axle_lsp/src/analysis.rs` (`analyze_once`, qui relance
le pipeline du début à la fin), `crates/6-tools/axle_lsp/src/dispatch.rs` (le
magasin de documents qui reçoit chaque `didChange`).
**Docs** : `.claude/docs/lsp/README.md` (§ « Limits / Uncabled »).
**Garde** : à écrire — un test de réanalyse qui compte les passes relancées après
un `didChange` sur un fichier de plus de 1 kLOC ; rouge tant que `analyze_once`
reconstruit tout, vert une fois les requêtes mémoïsées.
**Taille** : L. **Dépendances** : §X3 (décider s'il n'y a qu'une seule couche
Salsa, celle du LSP ou celle du front-end), §15.2.

**Ce qui bloque** : rien d'externe. Le travail est une conception à trancher
(quelle couche Salsa, quelles requêtes mémoïsées) plus une réécriture de
`analysis.rs`.

**Known navigation gap.** `await all futures` (the sugar spelling) can never
resolve to `JoinCreate`: sema stamps it with the exact same span as its
wrapping `Await`. Not fixable inside `axle_lsp`; tracked with the root cause in
[`lsp-roadmap.md`](lsp-roadmap.md) §"P1 — Navigation completeness" for
`@arch`/`@dev`.

### 7.1 Editor distributions

Client-side editor packagings, distinct from the server-side LSP work
(see [`lsp-roadmap.md`](lsp-roadmap.md)).

- **VSCode extension — marketplace publishing.** `editors/vscode/`
  ships the extension itself (`package.json`, the TextMate grammar
  `syntaxes/axle.tmLanguage.json`, and `src/extension.ts` spawning the
  `axle-lsp` binary via `vscode-languageclient`) and builds a `.vsix`.
  What is left is publishing it, gated on the syntax-coherence sweep
  (§15.5) stabilising the surface.
- **JetBrains plugin** — IntelliJ Platform SDK plugin built on
  the platform's LSP API (≥ 2023.2). Covers IDEA, PyCharm,
  GoLand, RustRover transparently.

---

---

## CLI, projet et chaîne de build

Sous-commandes, modèle de projet, dépendances, cross-compilation, cache incrémental et édition de liens.

### §22.2 — `bincode` est mort : `stdlib_meta.bin` dépend d'un crate non maintenu 🟠

**Où** : `crates/0-base/axle_hir` (`stdlib_metadata`), `crates/5-stdlib/axle_stdlib/build.rs`.
**Garde** : `stdlib_metadata()` doit décoder le blob après le remplacement (un test de round-trip existant).
**Taille** : S si `wincode`, M si `rkyv`. **Dépendances** : tripwire §7 (`CURRENT_SCHEMA_VERSION`).
> **À reconfirmer :** la version exacte de `bincode` dans le `Cargo.toml` du workspace.

`bincode 3.0.0` n'est pas une version : c'est une pierre tombale. Le crate
publie un `lib.rs` qui ne contient qu'une erreur de compilation volontaire et
un README annonçant l'arrêt du développement. `2.0.1` reste fonctionnel — nous
y sommes — mais plus rien n'arrivera derrière.

Ce qui en dépend chez nous : la sérialisation de `stdlib_meta.bin`
(`axle_hir::stdlib_metadata`, encodé par `axle_stdlib/build.rs`, décodé au
démarrage du CLI) et les round-trips de `axle_hir` (`verdict::abi`,
`stdlib_metadata`, `HirFunction`). Le blob est
régénéré à chaque build, donc un changement de format n'est pas un problème de
compatibilité ascendante — c'est un remplacement mécanique, pas une migration
de données.

Trois successeurs proposés en amont, à trancher :

- **`wincode`** — compatible bincode, donc le moins de friction : le format et
  l'API se transposent presque littéralement.
- **`postcard`** — même esprit, choix de format différents (pensé embarqué).
- **`rkyv`** — désérialisation zero-copy. C'est celui qui changerait quelque
  chose pour nous : `stdlib_metadata()` est sur le chemin de démarrage de
  *chaque* invocation du compilateur, et le décodage y est du travail pur.

Mesurer d'abord ce que coûte le décodage au démarrage : si c'est négligeable,
`wincode` est la réponse et le chantier tient dans un commit ; si c'est
visible, `rkyv` justifie le sien.

### §544 — `axle toolchain install` n'a jamais été joué de bout en bout 🟠

`axle toolchain install` lance `axle-toolchain` (lié à `xwin`), qui télécharge depuis
Microsoft les bibliothèques d'import du SDK Windows et du runtime MSVC, puis vérifie et
met en place le sysroot. Les tests couvrent tout ce qui ne touche pas au réseau ; le
téléchargement lui-même n'a été exécuté par personne : il demande d'accepter la licence
de Microsoft, ce qu'un test ou un agent ne fait pas à la place de l'utilisateur.

Trois choses à vérifier sur une machine vierge (Windows Sandbox), dans cet ordre :

1. **`axle.exe` démarre-t-il ?** Le symptôme rapporté après installation du MSI est « il
   ne se passe rien, sans message », ce qu'un lien refusé n'explique pas : LLD écrit son
   rapport. S'il ne démarre pas, la cause est ailleurs (une DLL manquante, le PATH) et
   passe avant le reste.
2. **Le filtre des paquets tient-il ?** Seuls `CrtLibs`, `SdkLibs` et `Ucrt` sont demandés
   à `xwin`, pour ne pas télécharger les en-têtes. Si son étape de disposition suppose un
   paquet d'en-têtes, l'installation échoue : retirer le filtre (`serves_a_link`) est le
   repli, au prix du volume.
3. **Le sysroot produit est-il complet ?** `axle toolchain install` refuse et nomme ce
   qui manque si la disposition ne contient pas les dix bibliothèques.

**Repro** : sur une image sans Visual Studio, installer le MSI, puis
`axle toolchain install` et `axle toolchain status`.

**Où** : `crates/6-tools/axle_toolchain/src/fetch.rs`,
`crates/6-tools/axle_cli/src/commands/toolchain/install.rs`,
`packaging/windows/axle.wxs.in`.
**Docs** : `.claude/docs/codegen/binary/system-libs.md`,
`docs/src/getting-started/install.md`.

**Garde** : la séquence du repro finit par « Link probe ok ». À automatiser le jour où
un job de CI installe un paquet et compile avec.

**Taille** : S pour la vérification ; M si le filtre doit changer.

### §X5 — Gestionnaire de paquets : sources git, lockfile, graphe résolu 🟠

Dépendances par chemin seulement, ni source distante ni lockfile.

Principes :

- **Le compilateur ne fait jamais de réseau.** Le gestionnaire résout, récupère,
  vérifie, écrit `axle.lock` et un **graphe résolu** (chemin, features activées,
  arêtes par crate). Compilateur, LSP et MCP ne lisent que ce graphe.
- **Le contrat avant l'implémentation** : formats de `axle.toml` (sources git),
  `axle.lock` et du graphe résolu, versionnés (§X2). Le langage d'implémentation
  devient réversible.
- **Source git générique** (`git = "…"`, `tag` / `rev` / `branch`), pas GitHub en
  dur : le dépôt est sur GitLab, et les entreprises ont des serveurs internes. Première
  version : appeler le binaire `git` (pas de protocole git ni de TLS à écrire).
- **Lockfile** : commit exact + **SHA-256** du contenu + features résolues. En texte
  (TOML), jamais dans un format binaire interne — §22.2 montre ce que coûte une
  dépendance de sérialisation qui meurt, et un lockfile est relu par des versions
  différentes de l'outil.
- La clé de `build_cache::workspace_key` (§15.2) doit **plier le lockfile** : une
  dépendance qui change de commit doit reconstruire.
- `--locked` (refus si le lockfile devrait changer, obligatoire en CI) et `--offline`.

**Décisions prises** :
1. **`axle build` récupère ce que le lock nomme et rien d'autre.** Il télécharge les
   commits déjà inscrits dans `axle.lock` s'ils manquent, et ne re-résout jamais : la
   résolution n'a lieu que sur `axle deps add` / `update`. `--locked` et `--offline`
   restent.
2. **Une seule version d'un paquet par build.** Deux demandeurs incompatibles sont une
   erreur qui les nomme tous les deux. La duplication peut s'ajouter plus tard ; l'inverse
   casserait des paquets publiés.
3. **Écrit en Rust**, dans une crate à côté de `axle_project`. Le compilateur, le LSP et le
   MCP ne lisent que le lock et le graphe résolu.
4. **Les sous-commandes vivent sous `axle deps`** et nulle part ailleurs : `add`, `remove`,
   `update`, `fetch`, `tree`, `outdated`, `vendor`, `fork`. Aucune ne se mêle à `build`,
   `run` ou `check`.

**Forme retenue** :

```toml
[dependencies]
mathx = { path = "../mathx" }
smalt = { git = "https://github.com/x/smalt", version = "^0.3" }   # plage, résolue sur les tags
json  = { git = "ssh://git@git.corp/libs/json.git", tag = "v1.4.2" }
fast  = { git = "…", rev = "a1b2c3d" }
edge  = { git = "…", branch = "main" }
```

- **Plages** : la grammaire du pin `[package] axle` (`0.19`, `>=0.19.3`, `=0.19.0`), plus
  `^` et `~`.
- **Version contre commit** : une version est un tag `vX.Y.Z` du dépôt. Le résolveur liste
  les tags, prend le plus haut qui satisfait la plage, et inscrit dans le lock le commit
  exact et le SHA-256 du contenu. Un tag déplacé chez l'auteur est détecté et refusé.
- **Compilateur exigé par une dépendance** : son `[package] axle` est lu à la résolution.
  Une exigence non satisfaite est une erreur qui nomme les deux versions ; en résolution
  par plage, la version la plus haute compatible avec le compilateur courant est
  préférée, avec une note.
- **`axle deps vendor`** copie les sources dans `vendor/` pour un build hors ligne.
  **`axle deps fork <nom>`** clone la dépendance dans `vendor/<nom>` comme vrai dépôt git
  (`origin` = le fork, `upstream` = l'original) et bascule le manifeste dessus.
- **Stockage** : un cache global par utilisateur, un checkout par commit.

**Constat (vérifié)** : les dépendances sont par chemin seulement (`docs/src/toolchain/manifest.md`, clé `path` obligatoire) ; aucun `axle.lock` ni résolution de source git n'existe. `axle new --workspace` existe (`crates/6-tools/axle_cli/src/commands/new.rs`), donc la racine scaffoldée est un point de départ, et son lecteur reste à décider.

**Où** : `crates/6-tools/axle_project/src/` (modèle de projet et `axle.toml`), `crates/6-tools/axle_cli/src/commands/new.rs`.
**Docs** : `docs/src/toolchain/manifest.md` ; `.claude/docs/overview/crate-layout.md`.
**Taille** : L.
**Première étape** : écrire le contrat de `axle.lock` (texte TOML, sans résolution réseau) et le faire lire par `axle_project`.

**Ce qui le bloque** : la racine virtuelle de `axle new --workspace` et l'absence de `-p <membre>` ; un gestionnaire de paquets en a besoin (`axle add -p core foo`). Ça penche vers racine virtuelle + `-p`, décision à prendre avant l'écriture du lockfile.

**Garde** : `--locked` sur un lockfile désaccordé → sortie 3 ; deux résolutions d'un
même lockfile → mêmes commits ; contenu altéré → checksum refusé, nommé.

### 94. Un symbole étranger lié deux fois, des deux côtés d'une frontière 🟡

`@link(symbol = "s")` déclare que cette fonction **est** `s`. Deux déclarations du
même symbole sont deux signatures que le linker résout vers un seul corps : si
elles divergent sur la largeur d'un paramètre ou sur qui possède le tampon
rendu, la divergence est une miscompilation sans diagnostic d'aucun côté.

Trois paires existent aujourd'hui (la quatrième, `memcpy`, a disparu : `libc_memcpy`
n'est plus déclaré qu'une fois, dans `libc/mem.axle`). Aucune n'était visible pour
`axle_internal_lint` `single-libc-binding`, qui construisait sa table canonique avec
`canonical[sym]=file` — un doublon *dans* `std/ffi` écrasait donc son propre
prédécesseur — et qui ne lisait que l'arbre de la stdlib.

**Deux signatures différentes, dans `std/ffi` :**

| symbole | `libc/cstr.axle` | `libc/mem.axle` |
|---|---|---|
| `strlen` | `(s : string) : i64` | `libc_strlen(s : ptr) : i64` |

> **État :** la ligne `memcpy` n'existe plus comme paire : seul
> `libc_memcpy(dst : ptr, src : ptr, n : i64) : ptr` est déclaré, dans `libc/mem.axle`.

Ça ressemble à une commodité typée : passer une `string` là où libc veut un
`char*`. Que ce soit sûr repose sur ce que `string` devient à la frontière — si
elle se réduit au pointeur de son tampon d'octets, les deux émettent le même
appel machine, et sinon l'une des deux passe l'en-tête. **Personne ne l'a
écrit.** La réponse est dans l'ABI, pas dans l'emplacement des déclarations, et
c'est pour ça que ce n'est pas une règle de lint.

**Deux crates, même signature :** `fflush` et `fputs` sont liés à la fois par
`axle_runtime/axle/console.axle` et par `axle_stdlib/axle/ffi/libc/fs.axle`. Les
signatures concordent ici, donc rien ne casse ; ce qui n'est décidé nulle part
est de savoir si les deux surfaces FFI doivent en partager une.

**Où** : `crates/5-stdlib/axle_stdlib/axle/ffi/libc/cstr.axle`,
`crates/5-stdlib/axle_stdlib/axle/ffi/libc/mem.axle`,
`crates/5-stdlib/axle_stdlib/axle/ffi/libc/fs.axle`,
`crates/4-runtime/axle_runtime/axle/console.axle`,
`crates/7-dev/axle_internal_lint/src/passes/single_libc_binding.rs` (`CANONICAL_TREE`).
**Docs** : `crates/5-stdlib/axle_stdlib/axle/ffi/README.md`, `docs/src/interop/ffi.md`.
**Garde** : le fixture `tests/passes.rs` qui doit rejeter une seconde liaison de
`fflush` hors de `std/ffi`, et celui qui doit accepter la liaison canonique seule.
**Taille** : S. **Dépendances** : aucune.

**Repro** : `cargo run -p axle_internal_lint -- --rule single-libc-binding`
après avoir retiré le `CANONICAL_TREE` / `SUBJECT_CRATE` du filtre de
`passes/single_libc_binding.rs` — les quatre paires reviennent.

**La garde à poser une fois tranché** : si la commodité typée est sûre, la règle
gagne une exception nommée (une seconde liaison dont la signature ne diffère que
par `string` contre `ptr`) et un test qui la fixe ; si elle ne l'est pas, la
liaison en trop disparaît et la règle s'élargit à `std/ffi` lui-même.

---

### §193 — Rien ne refuse une image qui active les piles d'ombre (CET) 🟡

La bascule de tâche est un `ret` sur une pile que le matériel n'a pas vue
appeler : avec les piles d'ombre utilisateur de CET actives, le premier retour
de bascule lève `#CP` et tue le processus. L'invariant est écrit (en-tête de
`stack/switch/mod.rs` : l'image ne doit pas porter `/CETCOMPAT` sur Windows, ni
la propriété `SHSTK` sur Linux), et rien ne le vérifie — le runtime ne sonde
pas, la CLI n'a aucune garde sur sa ligne de lien.

**Où** : `crates/4-runtime/axle_runtime/src/concurrency/stack/switch/mod.rs`,
`crates/3-codegen/axle_codegen/src/binary/linker/argv.rs` (ligne de lien).
**Docs** : `.claude/docs/runtime/modules/concurrency.md` (« What the switch does not carry »).
**Taille** : S pour le gate (a), M pour la sonde (b). **Dépendances** : §194.

**Repro** : lier un programme Axle avec `/CETCOMPAT` sur une machine Windows 11
compatible CET (ou, sous Linux, glibc avec SHSTK actif et tous les objets
porteurs de la propriété), puis faire un `spawn` → `#CP` à la première bascule.

**Ce qui bloque** : les deux gardes bon marché sont hors du runtime — (a) un
gate qui vérifie que la CLI ne passe jamais `/CETCOMPAT` ni `-z shstk` ; (b) une
sonde au démarrage du porteur (Windows : `GetProcessMitigationPolicy`,
`ProcessUserShadowStackPolicy` ; Linux : `arch_prctl(ARCH_SHSTK_STATUS)`) qui
abandonne avec un diagnostic nommé — dont les constantes restent à établir.

**Garde** : pour (a), un fixture que le gate doit rejeter (une ligne de lien
avec `/CETCOMPAT`) et un qu'il doit accepter.

### §204 — Une construction croisée plie le stdlib et le runtime de l'hôte dans le module de la cible 🟡

`stdlib.bc` et `runtime.bc` sont compilés une fois, pour la cible du
compilateur qui les embarque. `axle build --target x86_64-unknown-linux-gnu` sur
un hôte Windows les plie tels quels dans un module Linux : les avertissements de
triplet et de data layout s'affichent, et chaque `@target(os = …)` du stdlib
garde le bras de l'hôte — le `.ll` appelle `@_getpid` sur Linux.

**Repro** : `pidrepro.axle` contenant
`use std::sys::process::pid; fn main() : i32 { if pid() > 0 { return 0; } return 1; }`,
puis `axle build pidrepro.axle --target x86_64-unknown-linux-gnu --emit=llvm` sur
Windows ; le module émis appelle `@_getpid`.

**Où** : `crates/3-codegen/axle_codegen/src/compiler/fold.rs` (le pliage des blobs),
`crates/0-base/axle_hir/src/stdlib_metadata/mod.rs`, `crates/5-stdlib/axle_stdlib/build.rs`.
**Docs** : `.claude/docs/overview/ports.md`.
**Taille** : M. **Dépendances** : §25 (la même frontière de cible).

**Ce qui bloque** : un seul blob par build du compilateur. Une construction
croisée demande des blobs par cible, ou une compilation du stdlib par cible.
Refuser un blob dont le triplet n'est pas celui de `--target` dans
`compiler/fold.rs` casserait toutes les constructions croisées d'aujourd'hui.

**Garde** : un test d'émission qui construit pour une `--target` autre que
l'hôte et vérifie que les appels du module plié sont ceux de cette cible.

---

### §255 — Le sous-module `smalt` est en retard, et rien ne le dit 🟡

`tests/programs/smalt` est épinglé à un commit du **2026-10-02** quand
`origin/main` est au **2026-10-12** : 21 334 lignes de `.axle` contre 41 598,
**zéro** `let mut` contre 345, sans les exemples GPU. Aucun gate ne compare les
deux et le dépôt ne dit nulle part de quel commit il s'agit.

**Le coût est mesuré, et c'est le pire mode d'échec : une mesure fausse tenue avec
confiance.** Deux relectures du langage faites la même semaine se contredisent sur
le même dépôt — l'une lit le sous-module et conclut que la 0.17 interdit `let mut`
(`0` occurrence), l'autre lit `origin/main` et conclut que la bibliothèque a migré
(`345`) — et la contradiction s'attribue au **langage** au lieu de l'instantané.
C'est la même famille que la dérive de la stdlib (`axle_stdlib_drift`) et du
binaire MCP (§210) : un artefact qui ne dit pas son âge.

**Où** : `tests/programs/smalt` (sous-module), `.gitmodules`.
**Docs** : `CLAUDE.md` (§2, `tests/programs/`) ; aucune page de `.claude/docs/` ne nomme le sous-module.
**Taille** : S. **Dépendances** : aucune.
> **À reconfirmer :** les deux dates et les deux comptes (`21 334` / `41 598`, `0` / `345`)
> viennent d'une lecture antérieure ; ils ne sont pas revérifiés ici.

**Ce qui le bloque** : le sous-module n'a pas de fetch automatique, donc un gate
local ne peut comparer qu'à un `origin/main` **déjà récupéré** — assez pour
attraper un retard de quinze commits, pas pour garantir la fraîcheur. La version
honnête est donc plus faible qu'un gate : une note qui donne le commit épinglé et
sa date, à l'endroit où le sous-module est utilisé, plus un avertissement quand
`HEAD` a divergé de `origin/main` local. À trancher entre les deux avant d'écrire.

**Garde** : pour l'avertissement, un test qui fabrique un sous-module en retard et
vérifie que le gate le dit — et, pour la note, la date dans le fichier qui cite le
corpus.

### §X6 — Une dépendance peut apporter du code natif sans que rien ne le dise 🟡

Un paquet git peut déclarer `[link] libs`, des blocs `extern "C"` et des
`@link(symbol = …)`. §94 montre ce que coûte un symbole étranger lié deux fois avec
des signatures divergentes : une miscompilation sans diagnostic d'aucun côté. Dans un
écosystème, deux paquets qui lient `strlen` l'un en `string`, l'autre en `ptr`, c'est
§94 hors du dépôt, là où `single-libc-binding` ne regarde pas.

Proposition :
- `axle deps --native` : par paquet, les bibliothèques liées et les symboles étrangers
  déclarés (lecture d'audit en entreprise : « qu'est-ce que ce paquet lie ? »).
- La règle de §94 portée au **graphe résolu** : deux liaisons du même symbole avec des
  signatures différentes entre paquets sont refusées, ou au minimum signalées — selon
  ce que §94 décide de la commodité `string` / `ptr`.

**Constat (vérifié)** : aucun graphe résolu ni lecture de `[link]` par paquet n'existe ; le `[link]` de la racine est lu par `axle_project`.

**Où** : `crates/6-tools/axle_project/src/` (lecture de `[link]`), futur `axle deps --native`.
**Docs** : `docs/src/toolchain/manifest.md` (section `[link]`).
**Taille** : M.
**Première étape** : lister, pour un seul projet, les bibliothèques et symboles déclarés (lecture seule, sans graphe).

**Ce qui le bloque** : §X5 (pas de graphe à lire) et la décision de §94.

**Garde** : fixture de deux paquets liant `strlen` avec `string` et `ptr` → rouge ;
mêmes signatures → vert.

### §57 — Sur un unix sans `futex`, l'attente des primitives de synchronisation est une sieste 🟢

Le repli est exercé par la matrice de tests de la CI (`.github/workflows/ci.yml`,
`macos-latest` inclus) : la sieste est donc observable, pas seulement théorique.

`concurrency/sync/platform/unix_futex.rs` ne parque un thread que sous Linux
(`SYS_futex`). Le repli des autres unix — macOS d'abord — est une sieste de
`FALLBACK_NAP` (200 µs) et un `wake` vide. `Condvar::wait` sans borne revient
donc toutes les 200 µs : les workers du pool d'offload, une fois parqués,
reprennent le mutex de la file, revérifient, et se rendorment, pour toute la vie
d'un programme qui a déchargé une opération une fois. `Pool::wait_for_completion`
et `RawMutex::lock_contended` se dégradent de la même façon.

Le repli juste est `pthread_mutex_t` + `pthread_cond_t` (dans `libc`, sans `std`),
ou `__ulock_wait` / `__ulock_wake` sur Darwin.

**Où** : `crates/4-runtime/axle_runtime/src/concurrency/sync/platform/unix_futex.rs`
(`FALLBACK_NAP`, le repli `cfg(not(target_os = "linux"))`).
**Docs** : `.claude/docs/concurrency/README.md`.
**Garde** : un test du runtime qui compte les tours de `worker_loop` sur un pool
sans travail pendant une durée fixe, sur une cible non Linux ; rouge tant que le
repli naps.
**Taille** : M. **Dépendances** : §88.

**Ce qui le bloque** : rien de structurel ; le repli est un choix à faire (un
`pthread_cond_t` ou `__ulock_wait` / `__ulock_wake` sur Darwin) et le garde ci-dessus
le verrouille sur la jambe macOS de la matrice.

---

### §274 — Les tags `llvm.ident` de rustc survivent dans un module sans code Rust 🟢

Le module émis porte `!llvm.ident = !{!2, !2, !2, !2, !2}` avec « rustc version
1.94.1 » cinq fois : du bitcode du runtime est lié puis éliminé, et ses
métadonnées restent. Sans conséquence ; sale. L'effacer à la finalisation du module
(`post_link`) ou ne pas fusionner la métadonnée.

**Où** : `crates/3-codegen/axle_codegen/src/post_link.rs` (finalisation du module).
**Docs** : `.claude/docs/codegen/README.md`.
**Taille** : S. **Dépendances** : aucune.

**Garde** : `grep rustc` sur le module émis ne trouve rien.

### §X7 — Vérifier le semver d'une bibliothèque avec la machinerie de R9 🟢

`ports::surface` compare déjà la surface publique de deux ports d'un même seam. La
même question se pose **entre deux versions** d'une bibliothèque : une fonction `pub`
retirée ou dont la signature change exige une version majeure. Proposition :
`axle api-diff <rev>` (ou outil du registre §X1) qui extrait la surface publique —
`pub` **et** atteignable depuis la clôture de `lib.axle` — à deux révisions et
classe l'écart (patch / mineure / majeure).

**Constat (vérifié)** : `crates/6-tools/axle_project/src/ports/surface.rs` compare la surface de ports d'un même seam (arité comprise), pas deux révisions d'une bibliothèque.

**Où** : `crates/6-tools/axle_project/src/ports/surface.rs` (la comparaison à extraire).
**Docs** : `.claude/docs/overview/ports.md`.
**Taille** : M.
**Première étape** : extraire la fonction de comparaison de surface hors de `ports/`, sans la changer.

**Ce qui le bloque** : extraire la comparaison de surface de son contexte « seam » ;
§26 montre déjà sa limite sur les valeurs liées par `use`, qui vaut ici aussi.

**Garde** : fixture qui retire une fonction `pub` avec un bump mineur → rouge.

### §X10 — `build` depuis un AST (génération par templates, SaaS) 🟢

Cas d'usage : une interface SaaS construit un programme à partir de templates et
demande un binaire sans passer par du texte source. Surface : `axle build --from-ast
<fichier.json | ->`.

- **Format public distinct du format interne.** `stdlib_meta.bin` et les round-trips
  HIR (§22.2) peuvent changer à chaque build ; un format d'entrée public, non. JSON
  versionné, tolérant aux champs inconnus.
- **Sema complète** : l'AST reçu n'est pas une source de confiance. Un AST mal formé
  donne un diagnostic, jamais un ICE.
- **Traçabilité** : champ optionnel `origin` (`{template, slot}`) reporté dans les
  diagnostics, sinon une erreur ne pointe nulle part.
- **Aller-retour AST → source** par le printer du formatter, pour relire et rejouer tout
  build généré.
- **SaaS multi-tenant** : `[link]`, `extern "C"` et `@link` désactivés ou en liste
  blanche ; limites de ressources du compilateur.
- **Alternative à comparer** : générer du source texte et appeler `axle build`. Plus
  simple et débogable. Le build depuis AST se justifie pour la validité structurelle par
  construction ou le coût du parsing à grande échelle.

**Constat (vérifié)** : aucune entrée JSON d'AST n'existe ; `axle_ast` (`crates/7-dev/axle_mcp/src/tools/handlers/mod.rs`) n'est qu'une vue filtrée d'une source.

**Où** : `crates/6-tools/axle_cli/src/commands/` (nouvelle option), `crates/0-base/axle_ast/` (format à figer).
**Docs** : `docs/src/toolchain/cli.md`.
**Taille** : L.
**Première étape** : un aller-retour `--emit ast` vers JSON versionné, sans l'accepter en entrée.

**Ce qui le bloque** : le format actuel de `--emit ast` (dump de débogage ou format
stable ?) ; un arbre qui garde les commentaires pour le printer.

**Garde** : la propriété de §16.2 (« AST↔HIR roundtrip stable ») étendue au point fixe
source → AST JSON → source → AST JSON ; un harness `fuzz_ast_json` à côté des dix
existants (§15.3).

### §X15 — Builds reproductibles 🟢

Le lockfile (§X5), le cache (§15.2) et les agents supposent tous « même entrée, même
binaire ». §274 montre déjà une fuite de métadonnées (cinq `llvm.ident` rustc) ; le
`-g` de §9 apportera des chemins absolus dans le DWARF ; les horodatages et l'ordre
d'itération sont les suspects habituels.

**Constat (à reconfirmer)** : aucun test de reproductibilité n'a été recherché ; §274 (`llvm.ident`) est la seule fuite connue dans les entrées.

**Où** : `crates/6-tools/axle_cli/src/pipeline/` (sortie binaire), `tools/watchdogs/`.
**Docs** : `.claude/docs/overview/watchdogs.md`.
**Taille** : M.
**Première étape** : un script de comparaison d'empreintes de deux builds dans deux répertoires.

**Garde** : construire deux fois, dans deux répertoires différents, et comparer les
empreintes des binaires. Prérequis d'un cache partagé entre machines et de la
confiance dans le lockfile.

### §X16 — MD5 dans la stdlib 🟢

Une implémentation MD5 locale, annoncée plus rapide que les implémentations C++ et
Rust. À faire entrer selon la doctrine de §18.2 : un triple `md5.axle` / `.rs` /
`.cpp` aux sorties identiques (les condensats), un `manifest.json`, et des références
**optimisées** — OpenSSL (assembleur dédié), crate `md-5` (RustCrypto) — à flags et
`--target-cpu` équivalents, sur plusieurs tailles (64 o, 4 Ko, 1 Mo, 100 Mo).

Identifier d'où vient le gain : MD5 est séquentiel par bloc (Merkle–Damgård), un seul
flux se vectorise mal ; un gain fort vient en général de l'overhead sur petits messages
ou du **multi-buffer** (plusieurs messages en parallèle en SIMD). Ça dit dans quels cas
il tient.

Doc : MD5 est **cassé cryptographiquement**. Usages légitimes : ETag, déduplication,
clés de cache non adversariales, compatibilité. **Jamais** pour le lockfile (§X5), une
signature ou un mot de passe.

**Ce qui le bloque** : vérifier ce que portent déjà `std/text/hashing` et
`std/text/checksum`.

**Constat (vérifié)** : `std/text/hashing` est FNV-1a (`docs/src/recipes/strings-text.md`) ; aucun MD5 dans `crates/5-stdlib/`. Un MD5 n'existe que comme programme utilisateur (`tests/programs/md5/`, non versionné).

**Où** : `crates/5-stdlib/axle_stdlib/` (nouveau module `std/text/`), `tests/programs/md5/` (base de comparaison).
**Docs** : `.claude/docs/stdlib/` ; `docs/src/recipes/strings-text.md`.
**Taille** : M.
**Première étape** : un module `md5` en Axle pur, vérifié sur les vecteurs du RFC 1321.

**Garde** : vecteurs du RFC 1321 ; triple aux sorties identiques ; une lecture de perf
publiée seulement depuis un run CI, jamais depuis une machine de dev.

### §X18 — Toolchain épinglée par projet 🟢

En équipe, chacun doit compiler avec le même `axle`. Un fichier d'épinglage à la racine
(équivalent `rust-toolchain.toml`) et un installeur qui le respecte. Le CLI sait déjà
refuser une stdlib périmée ; il saurait de même refuser une version différente de celle
épinglée, avec le code de sortie 5 de §X4.

**Constat (vérifié)** : aucun fichier d'épinglage pour un projet utilisateur n'existe ; `rust-toolchain.toml` ne pinne que la toolchain du dépôt lui-même (`CLAUDE.md`, §4).

**Où** : `crates/6-tools/axle_cli/src/` (lecture de l'épinglage), `crates/6-tools/axle_project/src/` (manifeste).
**Docs** : `docs/src/toolchain/manifest.md`.
**Taille** : S.
**Première étape** : un champ `axle = "<version>"` lu par `axle_project` et refusé par la CLI avec le code de §X4.

**Ce qui le bloque** : la distribution multi-plateforme (§88 ; macOS n'est pas une
cible, cf. §57 ; MSI Windows non signé).

**Garde** : un projet épinglé sur une autre version refuse avec un message qui nomme
les deux versions.

### §X19 — Templates de projet depuis une source git 🟢

`axle new --template <source git>` réutilise la récupération de §X5, et sert aussi de
socle aux templates du SaaS (§X10).

**Constat (vérifié)** : `axle new` existe (`crates/6-tools/axle_cli/src/commands/new.rs`, `new_command`, `scaffold_crate`), sans option `--template` ni récupération git.

**Où** : `crates/6-tools/axle_cli/src/commands/new.rs`, `crates/6-tools/axle_project/src/`.
**Docs** : `docs/src/getting-started/projects.md`.
**Taille** : S après §X5, M sinon.
**Première étape** : `axle new --template <répertoire local>` qui copie puis relit le manifeste.

**Dépendances** : §X5 pour la source git.

**Garde** : un scaffold dont le texte n'est jamais relu par le chargeur. Brancher le texte émis par le scaffold sur le chargeur
(`Manifest::load` sur le résultat dans un répertoire temporaire), pour chaque template
du dépôt officiel.

---

### 9. CLI / tooling

> Scoping note: the flags below (`--sanitize`, `-g` DWARF, `--no-strip`,
> the valgrind memcheck hook, the musl lib-list) all bottom out in
> **`axle_codegen`** — the linker invocation (`binary/linker.rs`
> `link_to_executable`, whose Unix link line is assembled by
> `binary/linker/argv.rs::unix`) and the instrumentation / debug-info emitters —
> not in `axle_cli`. They are CLI-*surfaced* but codegen-*owned*, so a
> pure-CLI pass cannot land them without a matching codegen change (add
> the flag to `PipelineOptions`, thread it through `make_compiler`, and
> implement the behaviour in the codegen linker/emitter). Tracked here as
> the driver-side entry points; the mechanism is a codegen item.
>
> **Où** : `crates/6-tools/axle_cli/src/cli_args.rs` (surface),
> `crates/3-codegen/axle_codegen/src/binary/linker.rs`,
> `crates/3-codegen/axle_codegen/src/binary/linker/argv.rs` et
> `binary/linker/flags.rs` (`elf_strip_flag`, `LINKER_STRIP_DEBUG`).
> **Docs** : `.claude/docs/codegen/binary/linker.md`, `docs/src/toolchain/cli.md`.
> **Garde** : chaque sous-entrée ci-dessous doit être rouge sans sa fonctionnalité
> (un échantillon qui échoue sans le drapeau, ou un test du sélecteur pur).
> **Taille** : S pour `--no-strip` (le mécanisme existe), M pour `--sanitize`, L pour `-g`.
> **Dépendances** : §74 pour les hooks de test, §16.5 pour les gates.

##### Sanitizers

- [ ] `--sanitize=address` / `=undefined` / `=thread`. (codegen: pass
      `-fsanitize` instrumentation + link the sanitizer runtime.)

##### Debug info & assertions

- [ ] `-g` / `--debug-info` — émettre DWARF (via
      `inkwell::debug_info::DebugInfoBuilder`, dont aucun appel n'existe
      encore côté codegen : ni table ligne↔source, ni description de
      types, ni portée de variable). Sans ça la symbolisation gdb /
      lldb / `perf` n'a rien à lire. (codegen emitter.)
- [ ] `--no-strip` — ne pas strip les symboles du binaire final. Le
      mécanisme existe déjà mais n'a pas de surface CLI : la décision est
      prise par `binary/linker/flags.rs::elf_strip_flag`, pilotée par la
      sentinelle d'environnement `AXLE_DEBUG_INFO` que `axle profile`
      pose. Reste à la remonter en drapeau.
- [ ] Macro `debug_log(msg)` ou `@Debug` annotation no-op en release.
- [ ] Syntaxe `assert(cond, msg)` native.
- [ ] Hook `cg::memcheck::freelike_block(ptr, 0)` lors de
      `arena_reset` pour valgrind.

##### Tests stress (fixtures missing)

- `concurrency/` race fixtures (multiple spawns sharing a local,
  memory-barrier observability)
- `linker_timeout` mock (blocked on the timeout machinery).

##### Link-target coverage

- **musl / non-glibc Unix unsupported** — `binary/linker/argv.rs::unix`
  hardcodes `-lrt -lutil` and assumes glibc CRT objects; musl folds
  those symbols into libc. Needs per-target lib lists or a documented
  wrapper path.

##### Workflow

- The cross-pass invariants suite (14 tests) in
  `crates/2-sema/axle_sema/tests/invariants.rs`. Add more as new pass
  orderings ship.

##### Compiler observability + profiling tooling

Source : `.claude/audit/AXLE_PERF_DEBUG_GUIDE.md`.

- **`tracing` migration.** Replace ad-hoc `eprintln!` in compiler
  internals (≈60 sites across `crates/`, outside tests) with `tracing`
  macros + a `RUST_LOG`-filtered subscriber — `axle_lsp` already
  depends on both — so users can selectively enable per-pass /
  per-crate diagnostic output without recompiling.
- **Hardware-counter collection wrapper.** §10 of the guide
  documents how to read `perf stat` (cache misses, branch
  mispredicts, TLB faults) but provides no tooling to auto-collect
  and correlate with the existing flamegraph harness. A `cargo
  run -p axle_bench -- profile` wrapper is the natural home.

---

### 15.2 Incremental build / function-level cache

Source : `.claude/audit/proposals/build-and-testing/INCREMENTAL_BUILD_18_05_2026.md`.
Multi-week. Query system + fingerprinting that lets a re-compile after a
body-only edit skip parse/sema/codegen for unchanged functions. The target
architecture is Salsa-style: content-hash inputs, per-`FunctionId`
memoization. Phase 0 design is done on paper. Distinct from LSP Phase 5
(LSP has its own Salsa layer §7) — this is for the batch
compiler.

**Où** : `crates/6-tools/axle_cli/src/build_cache.rs` (`workspace_key`,
`build_project_command`), `crates/6-tools/axle_cli/tests/integration/incremental_workspace.rs`.
**Docs** : `crates/6-tools/axle_cli/README.md` (§ « Build cache (`--incremental`) »).
**Garde** : le test d'intégration `incremental_workspace.rs` tient le cache
existant ; le chantier ajoute un test qui modifie le corps d'une seule fonction et
exige que les autres ne soient pas réémises — rouge aujourd'hui.
**Taille** : L. **Dépendances** : §7 (ne pas payer deux fois la couche de requêtes),
§X3.

**Ce qui bloque** : la granularité fine n'existe pas — la clé est par workspace et
le front-end tourne avant la vérification de clé. Il faut une couche de
fingerprints par `FunctionId` avant de dimensionner quoi que ce soit.

**Reste (le vrai chantier §15.2)** :
- **Per-crate keying** — the workspace branch *is* wired
  (`build_project_command` → `build_cache::workspace_key`, which folds every
  member's source and its position in the dependency order). What is missing is
  the finer grain: editing one crate still rebuilds the workspace.
- **Skip parse/sema too** — the first slice still runs `resolve()`
  (lex+parse of every module) before the key check; only codegen+link
  are skipped. A pre-resolve input-fingerprint (raw file bytes + import
  graph) would skip the front-end as well.
- **Per-`FunctionId` memoization** — the real Salsa-style target: a
  body-only edit recompiles one function, not the whole unit. Needs the
  query/fingerprint layer, unbuilt.
- **Cache eviction / GC** — `.axle-cache/` grows one stamp per distinct
  output name; no pruning of stale stamps yet (cheap — a few bytes each —
  but unbounded over a project's lifetime).
- **Measure before sizing.** Every phase split so far is *estimated*, from
  code size and from other compilers. `axle build --timings` exists
  (`axle_common::Profiler`); take a real reading before dimensioning the
  query system.

### §25 — Un hôte Windows ne peut pas lier pour Linux

Tout croise **sauf l'édition de liens**. Mesuré sur cette machine :

- le codegen émet de l'ELF x86-64 depuis Windows, sans rien de plus ;
- `cargo build -p axle_stdlib -p axle_runtime --target x86_64-unknown-linux-gnu`
  passe tel quel — ce sont des archives, aucun linker n'est en jeu.
  Les deux `.a` ELF existent.

C'est le driver de liens qui s'arrête, pour deux raisons distinctes dans
[`binary/linker.rs`](../../crates/3-codegen/axle_codegen/src/binary/linker.rs) :

1. `find_on_path` fait `dir.join(name)` sur les noms nus `cc` / `gcc` /
   `clang`. Sur Windows un exécutable est `clang.exe`, jamais `clang` :
   la sonde ne peut structurellement rien trouver, même avec LLVM sur le
   `PATH`. Le message conseille alors `sudo apt install gcc`.
2. La ligne de liens Unix ne porte **ni `--target` ni `--sysroot`** — elle
   suppose que l'hôte *est* la cible. Le fichier le dit lui-même :
   « this code path is gated on `target.is_windows() == false`, which
   never holds on a non-Unix host targeting Unix ».

**Où** : `crates/3-codegen/axle_codegen/src/binary/linker.rs` (`find_on_path`,
`locate_ld_lld`), `crates/3-codegen/axle_codegen/src/binary/linker/argv.rs`.
**Docs** : `.claude/docs/codegen/binary/linker.md`.
**Garde** : un test de `find_on_path` avec une extension Windows (`clang.exe`) et une
ligne de liens Unix attendue avec `--target` ; le test existant ne couvre que l'absence.
**Taille** : M. **Dépendances** : §X18 (toolchain épinglée), §X6.

Ce qu'il faudrait : PATHEXT dans la sonde, un `--target` dérivé de la
cible, et un `--sysroot` que l'utilisateur fournit (ou `zig cc`, qui
embarque la glibc et les CRT). Pour un programme qui nomme des
bibliothèques natives — smalt nomme `X11` et `asound` — il faut de
toute façon les `.so` de la cible : ça reste à la charge de qui croise.

**Ce que ça vaut.** Peu, en pratique : un binaire ELF croisé ne se *lance*
que sous Linux, donc la machine Linux est nécessaire de toute manière, et
là le build natif est une commande. La valeur est ailleurs — un CI qui
produit les artefacts Linux depuis un runner Windows, et un
`axle build --target` qui ne ment pas sur ce qu'il sait faire.

---

## Gates de documentation et de lint

`axle_doccheck`, `axle_internal_lint` et les watchdogs : ce qu'ils ne voient pas encore.

### §129 — Un chemin cité hors des racines du gate échappe à `axle_doccheck` 🟡

`axle_doccheck` ne retient comme *claim* un span entre backticks que s'il
commence par l'une des sept racines du dépôt (`crates/7-dev/axle_doccheck/src/checks/paths.rs`,
constante `ROOTS`) — `crates/`, `tools/`, `tests/`,
`docs/`, `web/`, `.claude/`, `.github/` (`crates/7-dev/axle_doccheck/src/checks/paths.rs`, constante `ROOTS`).
C'est ce qui rend la vérification **close** : un span qui commence par l'une
d'elles affirme sans ambiguïté qu'un fichier existe, là où `foo/bar` en prose
n'affirme rien.

Le coût est apparu en clair : trois citations d'un fichier qui n'a jamais existé
ont survécu à un run vert — `crates/4-runtime/axle_runtime/src/concurrency/coro/io.rs`,
`crates/4-runtime/axle_runtime/src/concurrency/thread/os_thread.rs`, et
`.claude/docs/concurrency/README.md`, toutes nommant `native/net/async_io_sys.rs`
(le vrai découpage est `native/net/async_io.rs` +
`native/net/sys/{sys_unix,sys_windows}/`). Les trois sont corrigées ; rien ne
tient la correction. Repère qui les a laissées passer : aucun de ces spans ne
commence par une racine, donc aucun n'a été examiné.

**L'asymétrie, et c'est elle qui rend le trou surprenant.** Le résolveur sait
déjà lire un chemin relatif à une crate : `paths.rs:43-50` essaie le répertoire
de la crate en second, pour la raison que « a comment inside a crate addresses
its own crate too ». Mais `as_path_claim` refuse ces spans **avant** que le
résolveur les voie — la moitié qui résout accepte ce que la moitié qui détecte
ne reconnaît pas.

**Pourquoi ce n'est pas un simple élargissement.** Admettre tout span qui résout
sous la crate crierait au loup sur la prose module-relative : un commentaire dans
`axle_runtime/src/` qui écrit `concurrency/task.rs` désigne
`src/concurrency/task.rs`, et le gate le signalerait comme absent. C'est
précisément l'échec que la page de doc-integrity dit vouloir éviter — un gate qui
crie au loup est un gate que quelqu'un fait taire.

**Ce qu'il faut trancher avant d'écrire la garde** : quelles formes sont des
claims (une extension de fichier source ? un premier segment qui existe déjà
quelque part dans le dépôt ?) et lesquelles restent de la prose. La garde doit se
voir rouge sur les trois sites ci-dessus, et **verte** sur un commentaire
module-relatif légitime — les deux moitiés, ou elle ne vaut rien.

### §150 — Le garde du seam d'environnement ne voit pas un lecteur qui ne cache pas 🟡

`env_read_is_primed` tient deux moitiés : aucun fichier hors de sa table n'appelle
`os_env::{is_set, read_ascii}`, et `os_thread::spawn` appelle le `prime` de chaque
ligne. Une ligne est une **paire** — le fichier lecteur, et le prime qui répond de
lui — précisément pour qu'on ne puisse pas ajouter l'un sans l'autre.

**Où** : `crates/7-dev/axle_internal_lint/tests/passes.rs` (règle `EnvReadIsNotPrimed`),
`crates/4-runtime/axle_runtime/src/exception/verbose.rs` et `host/llc.rs` (`prime`).
**Garde** : un fixture de lecteur qui relit sans cache, à rejeter.
**Taille** : M. **Dépendances** : aucune.
> **À reconfirmer :** l'état de `os_env::read_ascii` dans le seam (le lint a gagné
> des règles de forme sur `Cached` ; la forme `os_env::cached` n'est pas vérifiée).

**Le trou** : une ligne dont le fichier appelle bien `os_env`, dont le `prime` est
bien appelé, et qui **relit** pourtant l'environnement à chaque fois. Les deux
moitiés restent vertes et l'invariant du seam — chaque lecteur cache, puis plus
personne n'interroge l'environnement — est violé : `prime()` force un appel à la
fonction de lecture, il ne force pas cette fonction à cacher.

**Repro** : donner à `host/cpu_count.rs` un `from_env()` qui appelle
`os_env::read_ascii` sans consulter de cache, garder `cpu_count::prime()` dans
`concurrency/thread/os_thread.rs`, puis `cargo test -p axle_internal_lint` — vert. La
première création de fil lit, et chacune des suivantes refait un parcours de
`environ` : la fenêtre de `setenv` que le seam existe pour fermer est rouverte
au moment précis où le processus a le plus de fils.

**Ce qui le bloque** : « cette fonction cache-t-elle ? » est une propriété de
flux, pas de forme. Le proxy structurel — l'appel au seam doit être précédé du
chargement d'un `static` dans le même corps — décrit la forme que les quatre
lecteurs ont aujourd'hui et se tairait sur un cinquième écrit autrement. Un proxy
qui se tait sur une écriture correcte finit par être élargi jusqu'à ne plus rien
dire.

**Ce qui le fermerait** : déplacer la garde de la porte vers la **forme**, comme
le dépôt le fait déjà pour les tables gelées. `os_env` expose une lecture qui rend
la valeur *avec* son cache — `os_env::cached(name, |buf| …)`, le `static` porté par
la fonction elle-même — et le seam cesse d'offrir un `read_ascii` nu. Un lecteur
ne peut alors plus s'écrire sans cache : il n'y a pas d'appel qui le permette.

**Garde qui le tiendrait fermé** : les quatre lecteurs réécrits sur
`os_env::cached`, l'ancien `read_ascii` retiré du seam, et les deux moitiés
d'`env_read_is_primed` inchangées. Supprimer la porte est ce qui rend la règle
tenable, là où une troisième passe ne peut que décrire la forme qu'elle espère.

### §75. La famille de warnings n'est pas déclarée, et rien ne l'émet 🟢

**Où** : `crates/6-tools/axle_lsp/src/lints.rs` (seule émission d'avertissement
d'inutilisé, `axle.unused` / `axle.unused-mut`, côté éditeur) ;
`crates/2-sema/axle_sema/src/hir_builder/stmt/block.rs` (E0021 `unreachable_code`).
**Docs** : `.claude/docs/lsp/lints.md`.
> **À reconfirmer :** `.claude/roadmap/docs.md` (§17) affirme que le `ErrorCode` de
> sema porte encore `W0101…` « jamais émis » ; le retrait décrit ci-dessous est à
> confronter à ce fait avant de toucher au code.
**Taille** : M. **Dépendances** : aucune.

Trois avertissements avaient un code et aucun producteur : code inatteignable
(`W0101`), variable inutilisée (`W0102`), fonction morte (`W0103`). Les codes
vivaient dans le `ErrorCode` d'`axle_diagnostics`, que rien ne lisait hors de la
crate et qui a été retiré — **la famille n'est plus déclarée du tout**, et la
question qu'elle posait reste entière.

La conséquence se mesure ailleurs : un `use` que rien n'utilise ne coûte rien à
personne et ne se voit jamais. Un paramètre nommé `_` ne lie aucun nom et peut
se répéter, mais tant que l'avertissement de paramètre inutilisé n'existe pas,
`_` n'éteint rien : le jour où il existera, c'est `_` qui devra le taire.

**Ce qui le bloque** : rien de conceptuel, mais les trois ne se décident pas au
même endroit — l'atteignabilité et la variable inutilisée demandent le HIR bâti,
la fonction morte le graphe d'appels résolu. Les livrer ensemble n'a aucun
intérêt ; le premier qui part fixe la mécanique d'émission que les deux autres
réutilisent.

### §195 — Une méthode de classe stdlib portant `@link` échapperait à l'export des attentes 🟢

`build_modules/wait_export.rs` retrouve le propriétaire d'une fonction importée
par `link_symbol ?? mangle(chemin, nom)`. Pour une méthode, l'importeur
synthétise son symbole par `mangle_method` et ignore le `link_symbol` de
l'export : une méthode de classe du stdlib qui porterait `@link` ne serait pas
retrouvée, et son fait `@wait(parks)` ne se propagerait pas à ses appelants. Il
n'en existe aucune aujourd'hui.

**Où** : `crates/5-stdlib/axle_stdlib/build_modules/wait_export.rs` (`link_symbol`
de l'export), `crates/0-base/axle_common/src/abi/` (`mangle_method`).
**Docs** : `.claude/docs/stdlib/README.md`, `.claude/docs/concurrency/README.md`.
**Taille** : S. **Dépendances** : aucune.
**Ce qui bloque** : rien ; aucune méthode `@link` n'existe, donc la règle est une
garde prospective.

**Ce qui le fermerait** : soit une assertion dans `wait_export` qu'aucune
méthode propre ne porte de `link_symbol`, soit la synthèse de méthode native
qui honore le `link_symbol` de l'export.

**Garde** : l'assertion, rouge sur une méthode `@link` ajoutée à un fixture du
build.

### §203 — `fact-write-outside-setter` ne connaît que les setters de `HirLocal` / `HirParameter` / `HirFunction` 🟢

**Où** : `crates/7-dev/axle_internal_lint/src/passes/hir_fields.rs`,
`crates/7-dev/axle_internal_lint/src/passes/confine/table.rs`.
**Docs** : `.claude/rules/CONVENTIONS.md` (CONV-040).
**Garde** : `tests/passes.rs`, source à rejeter et source à accepter (ci-dessous).
**Taille** : S. **Dépendances** : aucune.

La règle CONV-040 d'`axle_internal_lint` dérive son sujet des méthodes
`set_<fait>` déclarées par un `impl` inhérent sur `NODE_STRUCTS`
(`impl_target_is_node` dans `crates/7-dev/axle_internal_lint/src/passes/hir_fields.rs`),
et ne voit une écriture que sur une expression qu'elle sait être un nœud — un
appel `current_local` / `current_param` / `current_fn` ou un identifiant lié à
l'un d'eux (`is_hir_node_expr` dans
`crates/7-dev/axle_internal_lint/src/passes/confine/walk.rs`). Trois setters existent hors de
ces trois structs : `HirSpawn::set_result` (écrit par
`hir_analyses::thread_result_release`), `HirJoinCreate::set_elem_drop`
(`hir_analyses::join_release`) et `HirProgram::set_uses_arena`
(`hir_analyses::arena_usage`). Une affectation nue `spawn.result = …` hors de
ces passes passerait sans rouge ; seule la relecture la tient.

**Ce qui bloque** : le sujet est un ensemble de **noms de champ**, pas de
couples (struct, champ). Ajouter `HirSpawn` / `HirJoinCreate` / `HirProgram` à
`NODE_STRUCTS` ferait de chaque `.result` / `.elem_drop` / `.uses_arena` un
fait, quel que soit le type du receveur, et élargirait du même coup les deux
autres règles qui lisent cette liste (CONV-001, CONV-004). Et l'ancre ne
reconnaît pas ces nœuds : un `HirSpawn` arrive par un motif
`HirExprKind::Spawn(spawn)`, un `HirProgram` par un paramètre `&mut
HirProgram`, ni l'un ni l'autre par un accesseur. Il faut une table de setters
par struct et une ancre par struct (motif de variante, paramètre typé).

**Garde** : dans `tests/passes.rs`, une source qui écrit `spawn.result = …` sous
`if let HirExprKind::Spawn(spawn) = &mut e.kind` hors du dossier déclarant,
que la règle doit refuser, et la même écriture par `spawn.set_result(…)`
qu'elle doit accepter.

### §X14 — `llms.txt` et doc condensée, tenus par `axle_doccheck` 🟢

Un `llms.txt` et une version condensée de la doc, pensée pour être chargée dans un
contexte d'agent. **Générés**, jamais tenus à la main (§209), avec des exemples
compilés comme en §X11, et vérifiés par la même mécanique de blocs générés
qu'`axle_doccheck -- --write`.

**Constat (vérifié)** : aucun `llms.txt` ni doc condensée n'existe ; `axle_doccheck` vérifie les chemins cités (`crates/7-dev/axle_doccheck/`), pas une génération.

**Où** : `crates/7-dev/axle_doccheck/`, `docs/`.
**Docs** : `.claude/docs/overview/doc-integrity.md`.
**Taille** : S.
**Première étape** : générer `llms.txt` à partir des titres de `docs/src/`, vérifié par `axle_doccheck`.

**Garde** : un ajout de page de doc sans régénération rougit, comme l'inventaire.

### §26 — R9 ne voit pas ce qu'un `use` lie à travers un seam

R9 ([`ports::surface`](../../crates/6-tools/axle_project/src/ports/surface.rs))
compare un champ et une valeur de haut niveau **seulement** s'ils portent
`pub` : sans la marque, ce sont l'état et les nombres du port, et deux
ports en tiennent de différents par construction.

Pour un champ, l'exclusion est maintenant tenue par sema — un fichier
portable qui lit `seam.champ` non-`pub` prend E0004 sur toutes les cibles
([`sema/checks/visibility.md`](../docs/sema/checks/visibility.md)). Pour
une **valeur**, non : elle se lie par un `use`, que rien ne gouverne à
l'intérieur d'un crate. Un fichier portable qui lie une valeur qu'un seul
port déclare n'est donc pas pré-signalé par R9 ; l'erreur n'arrive qu'au
build de l'autre cible, et c'est précisément l'avance que R9 vend.

Fermer ce reste veut dire comparer les noms réellement importés à travers
le seam — `classify_leaf`
([`use_paths.rs`](../../crates/6-tools/axle_project/src/use_paths.rs)) les
a déjà en main, mais `seams` devrait passer de `BTreeSet<(PathBuf,
String)>` à une carte portant ces noms, à travers `use_paths` → `graph` →
`merge` → `ports::audit` → `ports::surface` et le CLI.

**Où** : `crates/6-tools/axle_project/src/ports/surface.rs` (`seam_surface_gaps`,
`seams`), `crates/6-tools/axle_project/src/ports/audit.rs` (`seam_coverage`),
`crates/6-tools/axle_project/src/use_paths.rs` (`classify_leaf`).
**Docs** : `.claude/docs/overview/ports.md`, `.claude/docs/sema/checks/visibility.md`.
**Repro** : un fichier portable qui lie une valeur (`use` d'un nom que seul un port
déclare) — la compilation passe sur la cible de ce port et échoue sur l'autre, sans
que R9 le signale avant.
**Garde** : un test de `seam_surface_gaps` avec ce `use` dans un seul port ; rouge
tant que le `use` n'est pas comparé à travers le seam.
**Taille** : M. **Dépendances** : aucune.
**Ce qui bloque** : rien ; le signal est déjà porté par `classify_leaf`, il manque
la carte `seams` à passer de `BTreeSet` à un type qui garde les noms.

### 209. La table « les dix plus gros fichiers » de `sema/tree.md` est tenue à la main et ne se régénère pas

**Où** : `.claude/docs/sema/tree.md`, `crates/7-dev/axle_doccheck` (`--write`, `stale-inventory`).
**Taille** : S. **Dépendances** : aucune.

`.claude/docs/sema/tree.md` porte le même fait deux fois : une table écrite à la
main (les dix plus gros fichiers de `src/`) et, plus bas, le bloc d'inventaire
généré. Seul le second est vérifié — `stale-inventory` ne lit que les blocs
encadrés, et `axle_doccheck -- --write` ne réécrit que ceux-là. La table avait
donc dérivé sans que rien ne rougisse : `error/code.rs` y portait 631 quand le
fichier en mesurait 649, `async_lowering/segments.rs` y portait un chemin devenu
faux (le fichier est passé dossier), et sa légende affirmait « as the watchdog
measures it » alors qu'elle comptait « les lignes au-dessus du premier module de
test en ligne » — la mesure que l'en-tête de `file_length.rs` décrit
explicitement comme fausse.

**Ce qui a été corrigé** : les dix lignes et la légende, qui dit maintenant
quelle mesure elle rapporte et que l'autorité est le gate.

**Ce qui reste** : rien ne la régénère, donc la même dérive recommencera au
prochain fichier qui grossit. La générer (une seconde passe sur le même registre
que l'inventaire) ou la supprimer au profit du seul inventaire, qui porte déjà
les comptes.

**Garde** : une fois générée, la calibration habituelle de l'inventaire (un
fichier ajouté, une ligne de plus) ; aujourd'hui aucun gate ne lit cette table.

---

### §418 — Le scan natif de `build.rs` ne vérifie que le nom et l'arité : ni les types de paramètres, ni l'ordre, ni le type de retour

`extract_axle_native_symbols` ne récupère que le nombre de paramètres et le
nombre de `*mut AxleException` ; `arity_issue` ne compare que des comptes. Un
shim `f(a : i64, b : i32)` contre une déclaration `f(a : i32, b : i64)` passe :
même arité. Un shim retournant `i32` pour une déclaration `: i64` retourne la
moitié haute non initialisée du registre à l'appelant ; un retour pointeur nul
pour un `AxleString` n'est vu nulle part. Un `own`/`borrow` non reflété est
pareillement invisible — le contrat de `handles::with` repose entièrement sur
la confiance dans le codegen. Le build.rs panique (garde du mangling, connu)
mais le mangle ne porte pas les types.

**Où** : `crates/5-stdlib/axle_stdlib/build_modules/native_scan.rs` (`RustSig` = `{ param_count, exc_ptr_count }`, `arity_issue`).

**Ce qui bloque** : les types de paramètres sont lisibles dans le `.rs` du shim
(syn : `syn::ReturnType`, `Pat::Type`) et dans la déclaration `.axle` que le
scan parse déjà — la porte est d'étendre `RustSig` à la liste des types et de
la comparer. Le retour pointeur nul demande une politique (`Option<NonNull>`
ou un garde doc).

**Garde** : un fixture inversé (`i32`/`i64` permutés) que le build doit refuser
— aujourd'hui il passe.

**Dépendances** : §417 (l'autre garde manquante de la même frontière).

---

### §471 — Le formateur reconstruit commentaires, lignes vides et étendues depuis les octets : l'AST ne les porte pas

`axle_fmt` re-scanne la source pour les commentaires (`Trivia`), recule sur les
octets pour retrouver le début d'un membre (`decl_start` / `prev_boundary` /
`lead_start`), et l'étendue d'une déclaration n'était pas dans l'AST :
`Declaration.span` est un marqueur de largeur zéro, si bien qu'un commentaire
de fin n'était attaché que lorsque le marqueur tombait sur sa ligne. Toute
déclaration qu'une règle de mise en page déploie (un `use`, une fonction)
décrochait alors son commentaire au second passage — sept fichiers du corpus
n'étaient plus un point fixe.

**Où** : `crates/6-tools/axle_fmt/src/{comments,source}.rs`,
`crates/6-tools/axle_fmt/src/lower/decls/member_span.rs`,
`crates/0-base/axle_ast/src/declaration/mod.rs`,
`crates/1-frontend/axle_parser/src/declarations/mod.rs`.

**Docs** : `.claude/docs/fmt/ast-trivia.md` (le design en trois phases).

**État** : phase 1 terminée — `Declaration.extent` et les spans de
`FunctionDecl` / `ConstructorDecl` / `DestructorDecl` sont posés par le parser,
et `member_span.rs` n'est plus que trois accesseurs : `decl_start`,
`method_start`, `prev_boundary`, `lead_start` et leurs scanners d'octets sont
supprimés. Reste la phase 2, le flux de trivia porté par `Program`.

**Garde** : `tests/preserves_the_program.rs` (point fixe sur le corpus du
dépôt) et les tests de format par règle.

**Taille** : M.

---

### §501 — Les balayages du corpus refont les mêmes compilations 🟠

Trois tests du binaire d'intégration parcourent les 1 730 échantillons à
`EXPECTED_EXIT` à tour de rôle et pendant plusieurs minutes : l'équivalence entre
une et quatre unités de génération (`codegen_unit_equivalence`), celle entre `-O0`,
`-O1` et `-O2` (`opt_floor_equivalence`), le décompte d'allocations
(`alloc_balanced`). Ils sont `#[ignore]` pour que `--test integration` reste
rapide, mais ils pèsent encore, ensemble, la plus grande part d'un run complet.

**Mesuré** (hôte Windows, 24 cœurs logiques) : le binaire complet prend 532 s, et
86 s sans ces trois-là. Un balayage n'occupe qu'environ un cinquième de la machine
(la charge moyenne mesurée tourne autour de 22 %) ; la création de processus
plafonne à quelques centaines par seconde et ne gagne qu'un facteur 4 à 5 de 8 à 24
fils. Un échantillon coûte, hors processus, ~50 ms de compilation et de liaison et
~35 ms d'exécution ; un binaire release du compilateur n'en gagne pas plus de 4 %,
donc le coût n'est pas dans le code Rust.

**Ce qui est refait** : par échantillon, six compilations avec liaison et une
dizaine d'exécutions, dont la compilation `-O1` à une unité, identique en trois
endroits (corpus d'exécution, plancher d'optimisation, équivalence d'unités).

**Ce qui bloque** : `compile_sample_to_exe_with` rend un `ScratchExe` possédé,
supprimé à sa chute, et son commentaire dit pourquoi : deux builds qui partagent un
chemin s'exécutent l'un l'autre. Mémoïser une compilation entre suites demande de
décider qui possède l'exécutable et quand il disparaît ; les répétitions de
`opt_floor_equivalence` servent à détecter les échantillons instables, donc les
réduire change la couverture.

**Où** : `crates/6-tools/axle_cli/tests/integration/{support,parallel,codegen_unit_equivalence,opt_floor_equivalence,alloc_balanced}.rs`.

**Docs** : `.claude/skills/axle-guide-tests/SKILL.md`.

**Repro** : `cargo test -p axle_cli --test integration -- --ignored`, comparé à la
même commande sur un seul des trois.

**Garde** : le temps de `-- --ignored`, relevé avant et après.

**Taille** : M.

---

---

### §550 — Aucun profil d'un programme réel sans droits d'administrateur 🟡

**Le fait.** Sous Windows, `axle profile --sample` demande un shell Administrateur, et le profil
instrumenté rend le programme méconnaissable : chaque petite méthode (`Vec3.plus`, un accesseur)
devient un appel compté, le rapport classe en tête des fonctions qui n'existent plus dans le
binaire `-O 3`. Sur le jeu de Ludax, cela a coûté une demi-journée : trois hypothèses fausses de
suite sur « ce qui coûte 400 ns par rayon sous l'eau » (la hauteur du fluide, la longueur du rayon,
les sections uniformes), tranchées seulement en ajoutant des compteurs à la main dans la boucle
(115 itérations par rayon, 13 passages par le chemin lent), puis en les retirant.

**Ce qu'il faut.** Un échantillonneur qui tourne dans le processus lui-même, sans élévation (un fil
qui suspend les autres à intervalle fixe et lit leur compteur ordinal, résolu par la table des
symboles que le compilateur écrit déjà), sorti par `axle run --sample` ; ou, à défaut, des compteurs
de boucle à la demande (`@count` sur une boucle, rapport à la sortie) qui ne changent pas
l'inlining.

**Garde.** Sur `tests/bench/game_numerics/gap_dda`, le rapport nomme la boucle de `walk` et donne
plus de 80 % des échantillons à ses lignes, sans droits particuliers.

**Dépendances.** §494.

### §567 — Le journal `--emit decisions` ne nomme ni la fonction ni la ligne d'un verdict 🟡

**Le fait.** `axle build --emit decisions` sur le jeu `games/blockland` de Ludax écrit 91 865
verdicts (`axle 0.20.0-dev cc52237`, `-O 3`). Chacun est repéré par un numéro :

```text
inline_decision [inline] function 138 declined(BodyTooLarge) — shrink the body, or mark the function `inline` to ask anyway: expanded body is 51 statement(s)
loop_unroll [trip count] node 19900 applied(GatherBodyLatencyBound): a cheap call-free body with a non-affine read overlaps its cache misses
loop_bounds_hoist [bounds check] node 2675 declined(LoopContainsCall) — hoist the call, or accept the per-iteration guard: a call that can free or reallocate the array
```

Ni nom de fonction, ni fichier, ni ligne : seuls 145 des 91 865 enregistrements citent un nom, dans
leur message. Pendant l'audit d'IR du 2026-11-12 (`perf.md`), trois questions sont donc restées
sans réponse lisible : pourquoi `McTracer.resolve` n'est pas inliné dans la boucle de marche
(`perf.md` §547), quel verdict a posé `unroll.count 8` sur les quatre boucles de
`McLight.copyNibble` (`optimisations.md` §2.3), et lesquelles des 1 280 boucles refusées par
`LoopContainsCall` sont celles du rendu. Par ailleurs aucune passe ne journalise la paire inc/dec
d'un alias `Shared` (`perf.md` §565) : le journal a `param_rc_convention` et `thread_locality`,
rien pour `refcount_pair_is_net_zero`.

**Ce qu'il faut.** Le nom qualifié de la fonction et `fichier:ligne` sur chaque enregistrement
texte, et un filtre (`--emit decisions=McTracer.trace`, ou une option de la sous-commande) ; un
verdict pour la paire de refcount d'un alias, avec la prémisse qui manque.

> **À reconfirmer :** `perf.md` §6.8 dit que `decision_json` imprime « les deux localisateurs » ;
> si la sortie JSON porte déjà nom et ligne, le manque se réduit au journal texte et au filtre.

**Garde.** Un test de la CLI : sur un échantillon à deux fonctions, chaque ligne du journal
contient le nom de sa fonction et un numéro de ligne.

**Dépendances.** §307 (la méthode d'audit du `.ll`), `perf.md` §565, §547.

### §634 — Les fichiers de `axle_codegen` et de son noyau que la vague de tests n'a pas couverts 🟢

Une vague de tests a couvert 46 fichiers des deux crates (`ops/`, `alloc/`, `types/`, `read/`,
`mem/`, `loops/`, `binary/` côté codegen ; `builder/`, `attributes/`, `metadata/`, `cond_branch/`
côté noyau). Le même relevé (120 lignes ou plus, moins d'un test pour 60 lignes) sort encore les
familles `exceptions/`, `concurrency/`, `builtins/`, `ctx/`, `expr/`, `assignment/`,
`vector_builtins/`, `stmt/` et `labels/`. Pour le noyau le relevé par fichier trompe : ses tests
vivent dans `src/tests/`, et c'est la couverture par porte qu'il faut lire.

Les lecteurs d'IR partagés (`function_body`, `block_text`, `defining_line`, `position_of`,
`compile_errors`) sont dans `hir_codegen::test_support` ; `alloc/arena_inline.rs`,
`alloc/arena_ops.rs`, `alloc/shape_tests.rs` et `aggregates/array/concat.rs` en gardent une copie
locale, et les montages de programme (`ProgramCodegen` nu, classe à un champ) sont encore refaits
par module.

**Repro** : pour chaque `.rs` des deux crates, le nombre de lignes contre le nombre de `#[test]`.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/`,
`crates/3-codegen/axle_codegen_kernel/src/`.

**Pistes** : une vague par famille, dans un `<nom>_tests.rs` voisin ; les copies locales des
lecteurs d'IR remplacées par ceux de `test_support` ; un montage de programme partagé.

**Garde** : chaque test rougit sous une mutation d'une ligne du code testé.

**Taille** : L.

### §771 — Le test réseau du port fermé échoue quand un autre test reprend le port 🟢

`native::net::sys::tests::test_connect_to_a_closed_port_is_an_error`
(`crates/5-stdlib/axle_stdlib/native/net/sys/mod.rs`) ouvre une écoute sur le port 0, lit le port
attribué, ferme l'écoute, puis attend qu'une connexion à ce port échoue. Entre la fermeture et la
connexion, un autre test du même binaire peut recevoir ce port : la connexion réussit et le test
échoue (« a closed port must refuse the connection »). Vu une fois dans `cargo test --workspace` ;
5 exécutions seules, 5 vertes.

**Pistes** : garder l'écoute ouverte avec un arriéré nul n'est pas portable ; plutôt viser une
adresse sans écoute garantie (port réservé par le test, ou `127.0.0.1` d'un autre préfixe de
boucle sous Linux), ou sérialiser les tests réseau du binaire.

**Garde** : le test vert 50 fois de suite sous `cargo test -p axle_stdlib --lib` en parallèle.

### §825 — Cent soixante-dix-huit liens rustdoc internes ne résolvent pas, et aucune porte ne le voit 🟡

`cargo doc -p axle_hir -p axle_sema -p axle_hir_facts -p axle_sema_kernel --no-deps
--document-private-items` imprime 178 `warning: unresolved link` (2026-11-22). `axle_doccheck`
résout les chemins cités d'un commentaire, pas ses liens rustdoc entre crochets : un lien vers une
méthode supprimée (`CtorFieldInit::report_missing`, corrigé) ou un champ déplacé
(`HirProgram::sharing_witnesses`, corrigé) passe toutes les portes.

| Exemple | Où |
|---|---|
| `HirProgram::nonneg_values`, `extend_nonneg_values`, `loop_guard_ranges` | `axle_sema` |
| `MAX_INHERITANCE_DEPTH`, `is_assignable`, `ProvenRange::ProvenButInert` | `axle_sema` |

**Correctif visé** : corriger les 178, puis faire de `RUSTDOCFLAGS="-D rustdoc::broken_intra_doc_links"
cargo doc --no-deps --document-private-items` une ligne de la définition de done et de la CI.

**Garde** : la ligne CI, vue rouge sur un lien cassé exprès.

**Taille** : M.

### §857 — Le plancher d'IR des benchmarks en O2 n'est tenu que sous Windows 🟡

`bench_ir_floor::test_bench_ir_o2_stays_at_the_floor` ne tourne que sur un hôte Windows
(`#[cfg(windows)]`). Même feuilles natives hors ligne (`NativeLeaves::OutOfLine`), le module O2
d'un hôte Linux diffère de la table : l'inliner y atteint le bitcode du runtime
(`RUNTIME_BITCODE`), compilé pour la machine qui a construit le compilateur. Le plancher O1 et le
test des pièges O1/O2 tournent partout.

**Piste** : mesurer sans les blobs compilés sur l'hôte, ou tenir une table par hôte, mesurée sur
chacun, puis rendre le test à tous les hôtes.

**Garde** : le test O2 sans son `#[cfg(windows)]`, vert sur la CI Linux et sous Windows.

**Taille** : S.

---

## Open items consolidated from the audits

Open findings the `.claude/audit/` and `.claude/ideas/` documents carried, verified against the
code when they were moved here. Each entry names the guard that keeps it fixed.

### §880 — Informational wording-conformance report for the sema diagnostic factories 🟢

The sema factories (`SemanticError::*`, minted by `def_error!`) phrase their messages in several ways: "cannot X", "X is not allowed", "X rejected", with or without a subject, with different final punctuation. The style guide in `.claude/docs/errors/README.md` states the pattern, but nothing reports the messages that deviate from it. The message-construction rules (CONV-008, CONV-009) are checked by `axle_internal_lint` (`diag-message-inline`), not the wording.

Repro: `grep -rn '"cannot ' crates/2-sema/axle_sema/src/error/msg/` lists messages in a phrasing outside the pattern; a message starting with a capital letter breaks the style guide's first rule.

MISSING FACT: a listing of the factories whose wording deviates from the style guide. It is informational: no CI gate, and no mass rewrite is asked for.

**Guard**: a fixture pair for the report script (a deviating message is listed, a conforming one is not), and the report exits 0 in CI.
**Where**: `crates/2-sema/axle_sema/src/error/msg/*.rs`, `crates/2-sema/axle_sema/src/error/diag.rs` (`def_error!`), `.claude/docs/errors/README.md` (style guide), `crates/7-dev/axle_internal_lint/src/passes/diag_message_inline.rs`.
**Size**: S
**Source**: `.claude/audit/diagnostics/AXLE_DIAGNOSTICS_QUALITY_ERRORCODE_COVERAGE_2026-06-19.md`, section 1.

### §910 — `--emit=ownership` flow view and the `strict-ownership` lint (move and tier visibility) 🟡

REPRO: a class moved into an `own` parameter or a field (`h.w = mine;`) gives `mine`'s buffer away silently; the move is reported only at the next use as E0501, on the later line. No emit kind shows the transfer lines or the tier of each allocation: `grep 'emit=ownership'` finds nothing in `crates/` and `.claude/roadmap/`; the `--emit` kinds are the ones of `CLAUDE.md` §4 (`ast, hir, llvm, …`). The lint `strict-ownership` (per-file, `axle.toml`) does not exist (grep `strict-ownership` in `crates/`: empty).

**Guard**: an `axle build --emit=ownership` golden on a two-line move sample (the output names both the move line and the use line), and an E0501 diagnostic that points at both lines; red before the emit kind is added.

**Where**: `crates/6-tools/axle_cli/src/commands/` (emit kinds), `crates/2-sema/axle_sema` ownership flow (E0501 labels), `crates/6-tools/axle_cli` manifest for the lint.

**Size**: M

**Source**: `.claude/audit/decisions/2026-11-23-syntax-review-v0.23.md`, section 3.4 (fuites 2 and 3, remedies 2 and 3). The `--emit=ownership` view is cited by the review's section 0 row 5.

### §945 — Two codegen watchdogs guard the single unwind chain and the single refcount release 🟢

Nothing forces `return`, `throw` and loop exits to read the same cleanup chain, nor forces the last-drop diamond (`icmp eq …, 1` + `SHARED_FREE`) to be produced by `alloc/refcount/dec.rs::emit_refcount_dec_with_drop` alone. The plan proposes `check_single_unwind_chain.sh` and `check_refcount_release_single.sh`, each with a reject and an accept fixture under `tools/watchdogs/fixtures/<gate>/`, wired into `test_watchdogs.sh`.

Repro: a second copy of the diamond written in `alloc/array_free.rs` would pass every test today.

**Guard**: the two gates themselves, each proven red on its reject fixture before being trusted.

**Where**: `tools/watchdogs/check_single_unwind_chain.sh` and `tools/watchdogs/check_refcount_release_single.sh` (new); `tools/watchdogs/lib/test_boundary.sh`; `tools/watchdogs/test_watchdogs.sh`.

**Size**: S

**Source**: `.claude/audit/proposals/codegen/codegen-unwind-consolidation.md` (new watchdogs).

### §961 — The MCP envelope publishes no deterministic fingerprint, so the anti-loop guard and the content-addressed cache cannot exist 🟡

The envelope carries `verdict`, `summary` and `truncated` but no fingerprint of `(normalised input + compiler version)`. Three things depend on it: `flow.guard` (detecting an agent that re-emits the same call), a content-addressed cache whose invalidation is `compiler_version = hash(binary + stdlib metadata)`, and the conditional write `expect_fingerprint` on mutating tools. The building block already exists: the stdlib content stamp `STDLIB_SOURCE_FINGERPRINT`, checked at CLI startup and used by the build cache (`crates/6-tools/axle_cli/src/build_cache.rs`); it is not wired into the MCP envelope.

Repro: two identical `axle_check` calls in one session return two envelopes with no common key, so no guard can say they are the same call.

**Guard**: a test that the same input gives the same fingerprint across two runs and changes when the compiler version changes; a test that `expect_fingerprint` refuses a stale write.

**Where**: `crates/7-dev/axle_mcp/src/` (the envelope and the tools that mutate); `crates/6-tools/axle_cli/src/build_cache.rs` (the stamp to reuse).

**Size**: M

**Source**: `.claude/audit/proposals/agent-tooling/AXLE_MCP_SERVER_FEATURE_SPEC_2026-06-19.md` (§1).

### §962 — The MCP read parameters `format`, `select`, `cursor`, `depth` are not implemented 🟢

Only `budget` exists on some tools. Without `select` an introspection tool returns either too much or too little, and without `format` the verdict cannot be asked alone (axiom A1: verdict first, data on demand).

Repro: `axle_hir` returns the whole dump of a function; there is no argument to project a field or to paginate it.

**Guard**: a test per parameter on one introspection tool, asserting that the default answer is the verdict only and that `select` returns exactly the requested fields.

**Where**: `crates/7-dev/axle_mcp/src/tools/` and the argument types of the handlers.

**Size**: M

**Source**: `.claude/audit/proposals/agent-tooling/AXLE_MCP_SERVER_FEATURE_SPEC_2026-06-19.md` (§2).

### §963 — `axle check` has no `--format json`; only `axle bench` does 🟢

The spec asked for `axle --format=json` (diagnostics and `--emit` in JSON) as the reliability condition of the tooling. The CLI does not have it: `axle check` takes only `input`, `--target`, `--features`. The MCP server does not need it (it links the compiler in-process), so the beneficiary is scripting, editor and CI integration.

Repro: `axle check file.axle --format json` is refused by the argument parser.

**Guard**: a CLI integration test that `axle check --format json` prints one JSON diagnostic per error and nothing else on stdout.

**Where**: `crates/6-tools/axle_cli/src/cli_args.rs`; the command `crates/6-tools/axle_cli/src/commands/`.

**Size**: S

**Source**: `.claude/audit/proposals/agent-tooling/AXLE_MCP_SERVER_FEATURE_SPEC_2026-06-19.md` (§4).

### §965 — The three `fuzz_runtime_*` targets are not wired into a CI job 🟢

`fuzz_runtime_arena`, `fuzz_runtime_refcount` and `fuzz_runtime_exception` build
and run locally, but `.gitlab/ci/fuzz.yml` defines jobs only for the front-end
targets (`fuzz:lexer`, `fuzz:parse`, `fuzz:sema`, `fuzz:codegen`,
`fuzz:hir_meta_roundtrip`). The missing fact is a job per runtime target, gated
like the others (`$CI_PIPELINE_SOURCE == "schedule"` or `$RUN_FUZZ == "true"`),
so an arena or refcount regression is seen by the scheduled run.

**Guard**: a scheduled `fuzz:runtime_*` job that goes red on an injected arena or refcount fault.
**Where**: `.gitlab/ci/fuzz.yml`.
**Size**: S.
**Source**: `crates/axle_fuzz/README.md:L100-L104` ("The three `fuzz_runtime_*` targets are buildable locally but not wired into a CI job yet").

### §974 — The agent-tooling programme is unbuilt: doc generation, scaffolding, the project graph and the Architecture Guard exist only in draft specs 🟡

`axle doc-gen` (six subcommands) and `axle scaffold` (five subcommands, plus `status`) are not built: there is no `UnimplementedError`, no `SCAFFOLD` marker and no `doc-gen` string in `crates/`, `docs/` or `.claude/docs/`. Their design lives only in `AXLE_LLM_TOOLING_SPEC.md` §6 and §7. The subcommand-family question is ledger §234 (its arbitration), not this entry.

- **Repro (absent)**: `axle doc-gen plan src/` and `axle scaffold --from x.scaffold.tree` are unknown subcommands (the binary exposes `new`, `build`, `run`, `check`, `ports`, `fmt`, `bench`, `profile`).
- **Guardrails to keep (the design, in order)**: `--dry-run` by default, `--write` explicit; an `anchor_hash` check between `pack` and `apply`, mismatch skips with `!`; re-parse of the file in memory before writing, a failing patch is rejected; per-file atomicity; a backup under a timestamped folder with `rollback`; refusal on files not under version control (`--force` overrides); a size limit on an inserted doc (default 30 lines); idempotence of a second `apply`.
- **Scaffold grammar to keep**: the kinds `fn`, `field`, `const`, `let`, `class`, `struct`, `enum`, `trait`, `exception`, `import`, `constructor` (mandatory, not inferred); inheritance inline on the class line; enum variants inline when they fit in 80 columns, a tree otherwise; `*.scaffold.tree` file conventions; stubs `throw UnimplementedError(...)` so that `axle build` succeeds at once; the `// SCAFFOLD: implement this` marker read by `axle status`.
- **Open decisions of the draft (not settled)**: D4 file order in a scaffold (declared order or alphabetical); D6 where a serialised HIR per commit is stored (`.axle/cache/hir/<sha>.bin`) and how it is evicted; D7 whether `project_style` comes from `.axle/docstyle.toml`, statistics, or both.
- **Project-intelligence items, not started (`AXLE_PROJECT_INTELLIGENCE_SPEC.md`)**: a compiler export of facts with a schema version and provenance (§5.2); an Architecture Guard reading a declared `[architecture.layers]` table with `may_depend_on` rules and `ARCH-*` diagnostics (§4.1, §4.2) — the internal `tools/watchdogs/check_layers.sh` checks the compiler's own crates, not a user project; a relational graph store with edges carrying provenance and resolution status (§3, §6.4); snapshots and symbol identity across renamings (§11, §18.1); `what-if`, semantic diff and hotzones over HIR snapshots (§7.4, §14).
- **Repro (absent)**: `graph_query`, `analyze_architecture` and `project_overview` are not MCP tools; the MCP registry (`crates/7-dev/axle_mcp/src/tools/mod.rs`) holds `health`, `sandbox`, `compile`, `ir`, `axle_facts`, `axle_verify`, `axle_matrix`.
- **Guard**: a test that `axle scaffold --dry-run` on the example tree lists the 8 files and 23 entities; a test that `apply` refuses on an `anchor_hash` mismatch; for the Architecture Guard, a fixture where a layer-0 module imports a layer-3 symbol must produce one `ARCH-*` diagnostic and a fixture that respects the layers must produce none.
- **Where**: `crates/6-tools/axle_cli/src/cli_args.rs`, `crates/6-tools/axle_cli/src/commands/` (no file yet); manifest reading in `crates/6-tools/axle_project/src/manifest.rs`.
- **Size**: L.
- **Source**: `.claude/audit/proposals/agent-tooling/AXLE_LLM_TOOLING_SPEC.md` §6.6, §7.2, §7.3, §9.3 (D4, D6, D7); `.claude/audit/proposals/agent-tooling/AXLE_PROJECT_INTELLIGENCE_SPEC.md` §3 to §7, §11, §14, §18.

### §977 — Codegen is split per unit, not per function, and `mcg.functions` is keyed by index 🟡

Missing fact: the bitcode of one function cannot be cached, because `emit_body` writes into the module of its unit, and `ModuleCg::functions` is indexed by `FunctionId.0`. The unit split (`axle_codegen/src/units.rs`, `compiler/parallel.rs`, `--codegen-units`) already gives one LLVM context per unit; it is not the per-function granularity the cache needs.
Static reading (not run): `crates/3-codegen/axle_codegen/src/hir_codegen/ctx/module_cg.rs` (private `functions: Vec<Function<'ctx>>`, written only by `declare_function`, frozen after pass 2); `hir_codegen/functions/emit_body.rs`.
Minimal repro to write: a build with `--codegen-units 2` whose unit boundary moves when one body grows; the object of the other unit must be byte-identical (to check).

**Guard**: the byte-identity test `crates/6-tools/axle_cli/tests/integration/codegen_unit_equivalence.rs` stays green; a new test checks that a per-function bitcode is identical across two builds of an untouched function (to write).
**Where**: `crates/3-codegen/axle_codegen/src/hir_codegen/ctx/{module_cg,program_codegen}.rs`, `hir_codegen/functions/{declare,emit_body}.rs`, `crates/3-codegen/axle_codegen/src/units.rs`.
**Size**: L (the most invasive of the blockers; depends on §975 for stable keys).
**Source**: `.claude/audit/proposals/build-and-testing/INCREMENTAL_BUILD_18_05_2026.md` §4 B-05, B-09; see also `.claude/roadmap/tooling.md` §15.2.

### §988 — `AXLE_SAMPLE_FILTER` filters nothing in the integration suite 🟡

`AXLE_SAMPLE_FILTER=globals cargo test -p axle_cli --test integration` ran 544 tests: no filter applied. The non-vacuity guard described in the session memory did not show.

MINIMAL REPRO: the command above, counting the tests run.

**Guard**: the integration harness asserts that a non-empty filter selects at least one sample and fewer than all.
**Where**: `crates/6-tools/axle_cli/tests/integration/` (the sample filter).
**Size**: S
**Source**: `.claude/audit/reviews/language-review-findings-2026-11.md` (§6, §7 item 7)

### §989 — Six `control_flow/` samples have no `EXPECTED_EXIT`, so their exit code is not held 🟡

`defer_println`, `defer_with_throw`, `synchronized_body`, `synchronized_early_return`, `try_catch_basic` and `try_catch_polymorphic_runtime` run without a declared exit code.

**Guard**: the watchdog (or the harness) rejects a sample that carries no `EXPECTED_EXIT`, with a fixture it must reject.
**Where**: `tests/samples/control_flow/`, `tools/watchdogs/` (fixtures).
**Size**: S
**Source**: `.claude/audit/reviews/language-review-findings-2026-11.md` (§6, §7 item 7)
