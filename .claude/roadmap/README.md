# Ledger — le travail ouvert, par thème

Ce dossier **est** le ledger. Le fichier monolithique qui portait ce nom a été
scindé en sept sujets : ses 2 500 lignes entremêlaient tout, et personne ne lit
un fichier de 2 500 lignes pour savoir ce qui reste sur les exceptions. Ce qui
est ici n'est que l'index — les entrées vivent dans les sept fichiers ci-dessous.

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

Chaque fichier thématique s'ouvre sur un tableau d'index (id, titre, sévérité ou coût, zone) et regroupe ses entrées par catégorie ; chaque entrée porte les lignes **Où** (chemins vérifiés), **Docs** (la page de `.claude/docs` à lire d'abord), **Ce qui bloque**, **Garde** et, selon le fichier, **Repro**, **Taille**, **Sévérité** ou **Coût**, et **Dépendances**. Une ligne `> **À reconfirmer :**` marque ce qu'aucune lecture du code n'a encore confirmé.

Un chantier en cours a son fichier à lui : [`cleanup.md`](cleanup.md) — la
simplification des cinq crates du cœur (`axle_hir`, `axle_sema`,
`axle_sema_kernel`, `axle_codegen`, `axle_codegen_kernel`), avec les trouvailles,
leur lot et leur preuve.

Une spec de chantier vit ici le temps d'être codée, et **part avec lui**. Ce qui
en survit est ce qui reste ouvert, replié dans le fichier thématique qui le
concerne — un fait résolu ne reste pas dans le ledger, sinon la seule façon de
savoir ce qui reste est de tout relire.

## Comment lire un `§N.M`

Les numéros sont des **identifiants stables** : ils ne suivent pas l'ordre du
document, ne se renumérotent pas, et **ne changent pas** quand une entrée déménage
d'un fichier à l'autre. C'est ce qui permet à une entrée du ledger d'en citer une
autre — `§5.11.5` renvoie au même sujet quel que soit le rangement — et à la table
ci-dessous de rester la seule à bouger.

Un `§N.M` se cite **dans ce dossier-ci, et nulle part ailleurs** : ni dans un
commentaire de code, ni dans un test, ni dans un sample. Le fichier bouge, l'entrée
disparaît quand le travail est fait, et le code, lui, survit aux deux — l'invariant
va dans le commentaire avec ses propres mots, la référence va dans le message de
commit (CONV-031).

La table ci-dessous dit où chaque id vit aujourd'hui. C'est le seul endroit à mettre
à jour quand une entrée bouge.

| id | Sujet | Fichier |
|---|---|---|
| `§0.0` | `AsyncDropKind::of_value` rend `None` pour un tableau : un résultat écarté fuit | [`bugs.md`](bugs.md) |
| `§0.2` | — Reliquat de session (ordre de reprise) | [`reference.md`](reference.md) |
| `§0.05` | Adoptions déférées et résidus des campagnes front-end | [`refactor.md`](refactor.md) |
| `§0.06` | Hypothèses latentes, saines aujourd'hui | [`reference.md`](reference.md) |
| `§0.07` | Narrowing casts — what the proof does not reach yet | [`features.md`](features.md) |
| `§1` | Context & ground rules | [`reference.md`](reference.md) |
| `§3.1` | Why it matters | [`features.md`](features.md) |
| `§3.2` | What blocks pure-Axle collections (LANGUAGE features) | [`features.md`](features.md) |
| `§3.3` | Migration state — what is pure Axle, what stays native | [`features.md`](features.md) |
| `§3.4` | Mid-term enabler: `axle_runtime::syscall` layer | [`features.md`](features.md) |
| `§3.5` | Long-term enabler: lambdas | [`features.md`](features.md) |
| `§3.7` | Pure-Axle (regular/heap) stdlib classes | [`features.md`](features.md) |
| `§4.1` | Des handles dans une classe utilisateur : tag ou génération d'abord | [`features.md`](features.md) |
| `§5.6` | Match exhaustiveness beyond `bool` | [`features.md`](features.md) |
| `§5.7` | Loose-numeric `Return` / `CallArgument` (design discussion) | [`features.md`](features.md) |
| `§5.13` | Les flux socket sont des handles, et n'ont pas besoin de l'être | [`features.md`](features.md) |
| `§5.8` | Scalar-optimisation transform follow-ups | [`perf.md`](perf.md) |
| `§5.9` | Async — remaining ergonomic & cooperative work | [`features.md`](features.md) |
| `§5.10` | Field reclaim still flow-insensitive | [`features.md`](features.md) |
| `§5.11` | Trait / generics surface — residual edges | [`features.md`](features.md) |
| `§5.12` | Overload resolution — no ambiguity detection | [`features.md`](features.md) |
| `§6.0` | Métadonnées LLVM — les leviers bloqués côté moteur | [`perf.md`](perf.md) |
| `§6.1` | Tier arène — élargir la promotion du graphe possédé (Phase 3) | [`perf.md`](perf.md) |
| `§6.2` | Sema → HIR enrichment (move decisions out of codegen) | [`perf.md`](perf.md) |
| `§6.3` | LLVM metadata polish (sprint-01 LLVM_EMISSION_GAPS) | [`perf.md`](perf.md) |
| `§6.4` | Codegen perf (open) | [`perf.md`](perf.md) |
| `§6.5` | Codegen emission shape | [`perf.md`](perf.md) |
| `§6.8` | Le temps de build est le backend LLVM, et le backend est les bounds-checks | [`perf.md`](perf.md) |
| `§6.9` | Le plancher d'un binaire : ce qui reste après le sevrage | [`perf.md`](perf.md) |
| `§6.10` | La densité d'une hiérarchie de classes est laissée sur la table | [`perf.md`](perf.md) |
| `§6.11` | Le LTO inter-langage : inliner le cache d'allocation | [`perf.md`](perf.md) |
| `§6.12` | LLVM-EH stricte (re-open when inkwell exposes funclets) | [`features.md`](features.md) |
| `§6.6` | Other open codegen items | [`refactor.md`](refactor.md) |
| `§6.7` | Deferred-with-rationale (each has a doc-comment at source) | [`refactor.md`](refactor.md) |
| `§6.1b` | Tier arène — dette résiduelle | [`perf.md`](perf.md) |
| `§7` | LSP Phase 5 | [`tooling.md`](tooling.md) |
| `§7.1` | Editor distributions | [`tooling.md`](tooling.md) |
| `§8` | SIMD — follow-ups | [`features.md`](features.md) |
| `§9` | CLI / tooling | [`tooling.md`](tooling.md) |
| `§10` | Maintenance refactors | [`refactor.md`](refactor.md) |
| `§10.1` | Oversize files (> 450 LoC) — split needed | [`refactor.md`](refactor.md) |
| `§10.2` | Folder re-clustering proposed | [`refactor.md`](refactor.md) |
| `§10.4` | Visibility refactor | [`refactor.md`](refactor.md) |
| `§10.5` | Pipeline build vs CLI duplication | [`refactor.md`](refactor.md) |
| `§10.6` | DRY helpers (sprint-01 P3 items) | [`refactor.md`](refactor.md) |
| `§10.7` | Naming + visibility opportunistic cleanups | [`refactor.md`](refactor.md) |
| `§10.8` | Runtime — SSOT mémoire | [`refactor.md`](refactor.md) |
| `§11.1` | Conventions consolidées (rappel) | [`reference.md`](reference.md) |
| `§11.2` | Stdlib modules outstanding | [`features.md`](features.md) |
| `§11.3` | Open API decisions | [`reference.md`](reference.md) |
| `§12` | Resumption checklist | [`reference.md`](reference.md) |
| `§13` | Invariants to preserve | [`reference.md`](reference.md) |
| `§14` | Tripwires | [`reference.md`](reference.md) |
| `§15.1` | Exception capture `!` postfix + `Result<T, E>` / `Option<T>` | [`features.md`](features.md) |
| `§15.2` | Incremental build / function-level cache | [`tooling.md`](tooling.md) |
| `§15.3` | Fuzzing infrastructure (libFuzzer + sanitizers matrix) | [`tooling.md`](tooling.md) |
| `§15.4` | Async follow-ups — reactor, scheduler, lifted gates | [`features.md`](features.md) |
| `§15.5` | Syntax coherence sweep — résidu | [`features.md`](features.md) |
| `§15.6` | Stdlib Rust→Axle migration — detailed plan | [`features.md`](features.md) |
| `§15.7` | LSP handler taxonomy (optional) | [`refactor.md`](refactor.md) |
| `§15.8` | Sema↔codegen contract P0 violations | [`refactor.md`](refactor.md) |
| `§15.9` | Perf opportunities catalogue (sprint-02 PERF_AUDIT) | [`perf.md`](perf.md) |
| `§16.2` | Property-based tests (proptest) | [`tooling.md`](tooling.md) |
| `§16.3` | Snapshot tests (insta) for LSP / diag / IR | [`tooling.md`](tooling.md) |
| `§16.5` | Watchdog fixture coverage | [`tooling.md`](tooling.md) |
| `§16.6` | Residue of the responsibility campaign | [`tooling.md`](tooling.md) |
| `§17` | Documentation debt | [`docs.md`](docs.md) |
| `§18.2` | La suite comparable nommée | [`tooling.md`](tooling.md) |
| `§18.4` | Résidus du tableau de bord | [`tooling.md`](tooling.md) |
| `§18.5` | Longue traîne | [`tooling.md`](tooling.md) |
| `§19` | Multi-crate / workspaces — follow-ups | [`features.md`](features.md) |
| `§20` | Entiers non signés — surface stdlib manquante | [`features.md`](features.md) |
| `§21.8` | `T \| null` sur un type valeur possédant une ressource | [`features.md`](features.md) |
| `§22.2` | `bincode` non maintenu — `stdlib_meta.bin` à migrer (wincode / postcard / rkyv) | [`tooling.md`](tooling.md) |
| `§22.4` | Deux descentes HIR→CFG hors de `cfg::descent`, retenues par deux obstacles distincts | [`refactor.md`](refactor.md) |
| `§24` | Aucune orthographe CLI pour éteindre une feature | [`features.md`](features.md) |
| `§23.1` | Volumes de runner résiduels — le disque du VPS se remplit (côté runner) | [`tooling.md`](tooling.md) |
| `§25` | Un hôte Windows ne peut pas lier pour Linux — la sonde de driver ignore PATHEXT, la ligne de liens n'a ni `--target` ni `--sysroot` | [`tooling.md`](tooling.md) |
| `§26` | R9 ne voit pas ce qu'un `use` lie à travers un seam | [`tooling.md`](tooling.md) |
| `§27` | La confidentialité des champs s'arrête au seuil du stdlib | [`features.md`](features.md) |
| `§28` | Un littéral de struct initialise un champ que le site ne voit pas | [`features.md`](features.md) |
| `§29` | `&param` ne compte pas comme une mutation pour E0281 | [`features.md`](features.md) |
| `§31` | `int_eval` dérive un fait partagé depuis `hir_builder` | [`refactor.md`](refactor.md) |
| `§32` | `HirProgram` porte des tables annexes | [`refactor.md`](refactor.md) |
| `§35` | Une dérivation à l'échelle du programme est refaite jusqu'à neuf fois | [`refactor.md`](refactor.md) |
| `§38` | Un champ `static` est une constante, pas encore du stockage mutable | [`features.md`](features.md) |
| `§42` | Les deux côtés du compteur d'allocations ne couvrent pas les mêmes chemins | [`tooling.md`](tooling.md) |
| `§57` | Sur un unix sans `futex`, l'attente des primitives de synchronisation est une sieste | [`tooling.md`](tooling.md) |
| `§70` | `ptr<T>` n'est pas un type de première classe : ni auto-déréférencement, ni `p + n` | [`features.md`](features.md) |
| `§71` | Aucun bloc ne porte de valeur, donc `unsafe` n'est pas une expression | [`features.md`](features.md) |
| `§72` | Un appel `extern "C"` n'est pas une opération unsafe | [`features.md`](features.md) |
| `§73` | Aucune assertion à la compilation (`static_assert`) | [`features.md`](features.md) |
| `§74` | Pas de `axle test` : un test utilisateur est un exemple à code de sortie | [`tooling.md`](tooling.md) |
| `§75` | La famille de warnings est déclarée et jamais émise | [`tooling.md`](tooling.md) |
| `§77` | Pas de surcharge d'opérateurs | [`features.md`](features.md) |
| `§78` | Un enum à payload ne peut pas en porter un autre | [`features.md`](features.md) |
| `§79` | Pas de visibilité de répertoire ni de port | [`features.md`](features.md) |
| `§80` | Un type LLVM est minté au site de lowering, pas demandé au mapper | [`refactor.md`](refactor.md) |
| `§81` | Collections qui possèdent un élément de classe : la machinerie de reclaim se ferme d'un bloc | [`refactor.md`](refactor.md) |
| `§82` | `tests/http_server/README.md` attend une mesure Linux | [`tooling.md`](tooling.md) |
| `§83` | Un champ typé trait ne porte pas de propriété | [`features.md`](features.md) |
| `§84` | Modernisation des enums : ce qui bloque encore | [`features.md`](features.md) |
| `§86` | `axle_mutex_destroy` n'a pas de producteur | [`features.md`](features.md) |
| `§88` | Codegen multiplateforme : les tests sont minces | [`tooling.md`](tooling.md) |
| `§89` | Des flux fichiers asynchrones (`readAsync` / `writeAsync`) | [`features.md`](features.md) |
| `§92` | L'enveloppe MCP n'a pas d'empreinte déterministe | [`tooling.md`](tooling.md) |
| `§93` | Aucune sortie machine sur la CLI | [`tooling.md`](tooling.md) |
| `§94` | Un symbole étranger lié deux fois, des deux côtés d'une frontière | [`tooling.md`](tooling.md) |
| `§95` | Aucune mesure de dérive du tas dans la durée | [`perf.md`](perf.md) |
| `§108` | Un handle dont l'index sort en `i64` garde sa place de registre | [`bugs.md`](bugs.md) |
| `§112` | Un motif de `match` ne couvre ni un tuple ni un littéral flottant | [`features.md`](features.md) |
| `§116` | Un trait générique ne lie pas ses arguments de type, donc `Iterator<T>` n'est pas implémentable | [`features.md`](features.md) |
| `§117` | Une lecture ou une écriture de fichier bloquante tient le porteur | [`features.md`](features.md) |
| `§119` | Un `Shared<T>` qui ne franchit aucun fil paie quand même le chemin partagé | [`perf.md`](perf.md) |
| `§121` | Des sites attendent un enfant hors du watchdog, donc un échantillon qui ne rend pas la main fige encore la suite | [`tooling.md`](tooling.md) |
| `§125` | `Console::print*` paie un aller-retour par appel, et la moitié numérique n'en paie aucun | [`perf.md`](perf.md) |
| `§127` | L'entrée du programme : la conception est arrêtée, rien n'est construit | [`features.md`](features.md) |
| `§129` | Un chemin cité hors des racines du gate échappe à `axle_doccheck` | [`tooling.md`](tooling.md) |
| `§130` | Un `Thread` qu'on ne joint pas garde sa place de registre pour toujours | [`features.md`](features.md) |
| `§139` | Le pool d'offload plafonne : au-delà, les orthographes bloquantes s'y mettent en file | [`features.md`](features.md) |
| `§145` | L'injecteur est un `Mutex<VecDeque>` unique, pris par chaque `spawn` de trame | [`perf.md`](perf.md) |
| `§146` | La fin d'un job d'offload coroutine réveille tous les porteurs parqués sur sa condvar | [`perf.md`](perf.md) |
| `§148` | Un `spawn` réparti suivi d'un `await` coûte ~44× le même aller-retour local | [`perf.md`](perf.md) |
| `§149` | Le porteur qui boote ne court aucune des tâches qu'il lance | [`perf.md`](perf.md) |
| `§150` | Le garde du seam d'environnement ne voit pas un lecteur qui ne cache pas | [`tooling.md`](tooling.md) |
| `§165` | Un handle de tâche est un `i64` nu dans tout le runtime | [`refactor.md`](refactor.md) |
| `§168` | Depuis la réservation des porteurs, une équipe de tâches lancée en rafale se tasse de nouveau | [`perf.md`](perf.md) |
| `§174` | Quatre résultats de `Thread` restent en fuite par choix (tuple, alias, slot de trait, `async fn`) | [`bugs.md`](bugs.md) |
| `§179` | La fin d'un job d'offload ne réveille pas un porteur parqué sur sa file d'événements | [`perf.md`](perf.md) |
| `§180` | Une échéance de tâche n'est pas retirée quand la tâche repart avant elle | [`perf.md`](perf.md) |
| `§181` | Un `close()` diffuse l'abandon à tous les fils qui ont une boucle d'événements | [`perf.md`](perf.md) |
| `§182` | Un `ServerSocket.accept()` bloquant garde un ouvrier d'offload et se réveille toutes les 50 ms | [`perf.md`](perf.md) |
| `§183` | Une lecture ou une écriture sur un socket en mode bloquant prend toujours un ouvrier, un `Vec` et une copie | [`perf.md`](perf.md) |
| `§184` | Une résolution de nom bornée coûte un ouvrier, un fil détaché et un canal | [`perf.md`](perf.md) |
| `§185` | Une tâche qui n'alloue rien dans l'arène mint quand même son `ArenaSlot` | [`perf.md`](perf.md) |
| `§186` | `build_by_trait` est dérivé trois fois par compilation | [`perf.md`](perf.md) |
| `§187` | La taille du pool de porteurs ignore le quota CPU d'un cgroup | [`perf.md`](perf.md) |
| `§188` | `io_abandon` tient un index socket → clés à côté de celui du réacteur | [`refactor.md`](refactor.md) |
| `§189` | La règle d'export des attentes est écrite une fois par script de build | [`refactor.md`](refactor.md) |
| `§190` | La politique de taille du pool de porteurs vit dans `host/cpu_count.rs` | [`refactor.md`](refactor.md) |
| `§191` | Des noms de symboles runtime écrits en clair dans des messages d'invariant | [`refactor.md`](refactor.md) |
| `§192` | `axle_coro_is_done` ne dit pas la question qu'il pose | [`refactor.md`](refactor.md) |
| `§193` | Rien ne refuse une image qui active les piles d'ombre (CET) | [`tooling.md`](tooling.md) |
| `§194` | Aucun test de bout en bout ne voit le `probe-stack` d'un thunk de `spawn` ou de `join` | [`tooling.md`](tooling.md) |
| `§195` | Une méthode de classe stdlib portant `@link` échapperait à l'export des attentes | [`tooling.md`](tooling.md) |
| `§199` | Une lecture ou une écriture de flux en mode bloquant réveille son ouvrier toutes les `POLL_SLICE_MILLIS` au repos | [`perf.md`](perf.md) |
| `§200` | Le graphe des modules du runtime n'est tenu qu'en paires : ses cycles longs ne sont vus par rien | [`refactor.md`](refactor.md) |
| `§201` | Des modules racine du runtime vivent dans un dossier qui a son `mod.rs` | [`refactor.md`](refactor.md) |
| `§203` | `fact-write-outside-setter` ne connaît que les setters de `HirLocal` / `HirParameter` / `HirFunction` | [`tooling.md`](tooling.md) |
| `§204` | Une construction croisée plie le stdlib et le runtime de l'hôte dans le module de la cible | [`tooling.md`](tooling.md) |
| `§208` | L'injecteur cherche la plus ancienne tâche d'un porteur en balayant la file | [`perf.md`](perf.md) |
| `§209` | La table « les dix plus gros fichiers » de `sema/tree.md` est tenue à la main et ne se régénère pas | [`tooling.md`](tooling.md) |
| `§210` | Le serveur MCP tourne sur le binaire release, et la recette de rebuild documentée construit le debug | [`tooling.md`](tooling.md) |
| `§212` | Le moteur d'invariants n'a pas de forme « un champ ≤ une constante » | [`perf.md`](perf.md) |
| `§213` | Le noyau de différences ne sait pas énoncer un invariant de produit | [`perf.md`](perf.md) |
| `§217` | Cinq branches de garde de refcount par itération, et pourquoi LLVM les garde | [`perf.md`](perf.md) |
| `§228` | La discipline de traversée HIR : trou de walk, audit de `matches!`, parité de descente | [`refactor.md`](refactor.md) |
| `§229` | `for_lsp()` est une liste d'exclusion, et un commentaire a survécu à sa fonction | [`refactor.md`](refactor.md) |
| `§230` | La boucle `for … of` n'exprime pas ce que `while` couvre encore | [`features.md`](features.md) |
| `§232` | Moteur d'annotations unifié (`axle_attr`) — conception non construite, jamais prise | [`features.md`](features.md) |
| `§234` | Une famille d'analyses exposée aux agents : sous-commande `axle` ou outil MCP ? | [`tooling.md`](tooling.md) |
| `§241` | Les traits réservés de `collections.axle` décrivent un contrat qu'aucun conteneur livré n'honore | [`refactor.md`](refactor.md) |
| `§251` | Aucun label de boucle | [`features.md`](features.md) |
| `§252` | Un mot réservé est réservé partout, et le diagnostic ne le dit pas | [`features.md`](features.md) |
| `§253` | Aucun paramètre par défaut | [`features.md`](features.md) |
| `§254` | Aucune découverte automatique des modules | [`features.md`](features.md) |
| `§255` | Le sous-module `smalt` est en retard, et rien ne le dit | [`tooling.md`](tooling.md) |
| `§257` | Un wrap d'exception perd la cause, et rien ne convertit à la propagation | [`features.md`](features.md) |
| `§263` | L'échec doit voyager dans le flot de valeurs, plus dans un état par thread | [`features.md`](features.md) |
| `§267` | Trois parcours des cadres `catch`, trois relations de couverture | [`refactor.md`](refactor.md) |
| `§268` | `HirCallTarget::Constructor` n'a plus de producteur, et la résolution par nom ne voit que le premier constructeur | [`refactor.md`](refactor.md) |
| `§269` | Rien ne dit qu'une fonction ne s'exécute qu'une fois | [`perf.md`](perf.md) |
| `§271` | Des comptes de références atomiques dans du code qui ne sort jamais du thread | [`perf.md`](perf.md) |
| `§272` | Une base de pointeur qui vient d'un `i64` perd la provenance, et ses accès sont `align 1` | [`perf.md`](perf.md) |
| `§273` | `dijkstra_heap` lit son tas par un accès qui se tait hors bornes | [`tooling.md`](tooling.md) |
| `§274` | Les tags `llvm.ident` de rustc survivent dans un module sans code Rust | [`tooling.md`](tooling.md) |
| `§276` | Le balayage `ALLOC_BALANCED` est rouge à HEAD sur un échantillon « string » | [`tooling.md`](tooling.md) |
| `§362` | Deux échantillons « parked then returned » fuient à `-O1` | [`tooling.md`](tooling.md) |
| `§366` | La valeur qu'un local `dyn Trait` réaffecté remplace n'est pas libérée | [`bugs.md`](bugs.md) |
| `§371` | Les objets d'une classe sans destructeur rangés dans un `T[]` ne sont libérés par personne : seul le tampon l'est | [`bugs.md`](bugs.md) |
| `§364` | Une case de tableau `Shared<U>[]` écrasée ne décrémente pas l'ancienne valeur ; un littéral `[new T(), …]` n'en libère pas les éléments | [`bugs.md`](bugs.md) |
| `§280` | Un handle de tâche abandonné fuit à la recopie par affectation et dans un `Future<T>[]` drainé en partie | [`bugs.md`](bugs.md) |
| `§281` | Un mot réservé est réservé partout, sans contexte grammatical | [`bugs.md`](bugs.md) |
| `§286` | La liste des types affichables est écrite deux fois | [`refactor.md`](refactor.md) |
| `§287` | `ctor_field_init::super_required` re-dérive deux faits de `ctor_check` | [`refactor.md`](refactor.md) |
| `§288` | Un `return` passe toujours par `lower_into_slot`, et seul `bounded_reads` pèle le `NullableWrap` | [`refactor.md`](refactor.md) |
| `§289` | L'unicité d'un symbole C (E0778) se vérifie par crate, la doc dit « par programme » | [`refactor.md`](refactor.md) |
| `§365` | Dix faits de sema s'écrivent encore sans porte `set_*` | [`refactor.md`](refactor.md) |
| `§292` | Aucune constante associée à un type | [`features.md`](features.md) |
| `§293` | `mut` sur un paramètre porte deux sens | [`features.md`](features.md) |
| `§294` | Le défaut de visibilité d'un membre de `class` est la classe, pas le fichier | [`features.md`](features.md) |
| `§295` | Un littéral de tableau ne décaye pas en position d'argument | [`features.md`](features.md) |
| `§296` | L'initialiseur d'un `static` refuse une constante nommée | [`features.md`](features.md) |
| `§297` | `drop()` nomme le destructeur par le mot de Rust pour « libérer » | [`features.md`](features.md) |
| `§298` | `@upsert` : cinq rôles publics pour une sonde d'idiome | [`features.md`](features.md) |
| `§299` | La nomenclature des modules du stdlib : bégaiement et fourre-tout | [`features.md`](features.md) |
| `§300` | `Thread` absent du prélude | [`features.md`](features.md) |
| `§301` | Les familles d'erreurs « proches du bug » exigent une déclaration | [`features.md`](features.md) |
| `§302` | Ergonomie de surface : les propositions de la seconde revue | [`features.md`](features.md) |
| `§304` | À `-O1`, l'inliner duplique les bornes vives et rien ne les replie | [`perf.md`](perf.md) |
| `§305` | Un thread hôte que le runtime n'a pas créé devient carrier 0 s'il lance la première tâche, et meurt avec ce que d'autres y ont parqué | [`tooling.md`](tooling.md) |
| `§306` | `floorDiv` garde un `sdiv` suivi de sa correction de signe là où un `ashr` suffit | [`perf.md`](perf.md) |
| `§307` | Auditer le `.ll` de voxel et des benchmarks : la méthode, ses scripts et ses pièges | [`tooling.md`](tooling.md) |
| `§308` | Un champ de `self` lu à travers un pointeur brut est rechargé à chaque itération | [`perf.md`](perf.md) |
| `§309` | Une sortie vers `axle_panic_*` suffit à écarter une boucle du vectoriseur (le verdict d'appelé stable est livré, reste les appelés qui bouclent ou passent par un trait) | [`perf.md`](perf.md) |
| `§310` | `default<O3>` n'est pas à point fixe : une seconde passe replie encore des gardes (la queue vectoriseur est livrée) | [`perf.md`](perf.md) |
| `§312` | `floorToInt() as i32` paie une conversion saturante 64 bits suivie d'une troncature | [`perf.md`](perf.md) |
| `§315` | L'indexation `i32` par un `i64` coûte `shl 32` / `ashr` avant le `gep` | [`perf.md`](perf.md) |
| `§316` | Les agrégats passés par valeur multiplient les `extractvalue` et le bruit SLP | [`perf.md`](perf.md) |
| `§317` | Du bruit d'IR que personne ne lit : `fadd contract 0.0`, `assume` à `-O3`, `vectorize.enable=false` à `-O1` | [`perf.md`](perf.md) |
| `§319` | `main` libère tout juste avant `__axle_exit(0)` | [`perf.md`](perf.md) |
| `§322` | TBAA : un élément de tableau et un champ de même type partagent une feuille | [`perf.md`](perf.md) |
| `§323` | Le niveau par défaut `-O1` laisse 1,1× à 2,7× sur le code numérique | [`perf.md`](perf.md) |
| `§324` | `f64x8.fma` devient huit appels `fma` de la libm à la cible de base | [`perf.md`](perf.md) |
| `§325` | `StringBuilder._reserve` ne se replie pas en `realloc` dans la stdlib livrée | [`perf.md`](perf.md) |
| `§328` | Une classe qui a une base paie toujours le `memset` pré-constructeur : un `throw` alloue par `calloc` | [`perf.md`](perf.md) |
| `§329` | `has_buffer_realloc` : un repli retire `!invariant.load` à tout le programme | [`perf.md`](perf.md) |
| `§330` | Pas de multiversion des boucles auto-vectorisées (base v2 contre CPU moderne) | [`perf.md`](perf.md) |
| `§332` | Ordre des phases : écoulement des perfs, perfs, nettoyage, puis fonctions CLI | [`tooling.md`](tooling.md) |
| `§333` | Pas de débogueur : ni DWARF (`-g`), ni adaptateur DAP | [`tooling.md`](tooling.md) |
| `§334` | Pas de playground web, et pas de cible WebAssembly | [`tooling.md`](tooling.md) |
| `§335` | La doc n'est ni embarquée dans le compilateur, ni versionnée, ni servie en `.md` aux agents | [`tooling.md`](tooling.md) |
| `§336` | Un hôte Windows doit installer à la main l'éditeur de liens système (CRT, SDK) | [`tooling.md`](tooling.md) |
| `§337` | Les changelogs ne sont pas publiés sur le site | [`tooling.md`](tooling.md) |
| `§338` | Surface de langage annoncée (macros, annotations, IR inline, JSON, intervalles) sans entrée de ledger | [`tooling.md`](tooling.md) |
| `§340` | Deux classes génériques qui se nomment sur leur paramètre sont refusées | [`bugs.md`](bugs.md) |
| `§342` | Un local déclaré avant un `try` quand le site est un `throw`, ou dans le `try` extérieur, fuit au-delà d'un `finally` | [`bugs.md`](bugs.md) |
| `§344` | Le récepteur fuit quand le résultat est une projection de lui-même | [`bugs.md`](bugs.md) |
| `§345` | Les arêtes de supertrait génériques n'ont pas d'arguments de type, et un slot de contrat nommant une classe générique n'est pas lié | [`bugs.md`](bugs.md) |
| `§346` | Lire la liaison d'un `for … of` après `set.remove(k)` est un use-after-free que le compilateur ne refuse pas | [`bugs.md`](bugs.md) |
| `§347` | `elementAt(slot)` est public et non validé sur `ArrayList`, `HashSet` et `HashMap` | [`bugs.md`](bugs.md) |
| `§351` | Une occurrence imbriquée d'une instance générique est réécrite en nom puis relue dans la table de noms de la crate : l'aller-retour par une chaîne est la fragilité | [`bugs.md`](bugs.md) |
| `§354` | Un défaut de trait d'une dépendance dont le corps nomme autre chose que `self`, ses paramètres et leurs membres est refusé | [`bugs.md`](bugs.md) |
| `§356` | `huge_calloc` peuple de force une mapping que `calloc` laisserait paresseuse | [`perf.md`](perf.md) |
| `§358` | Un tampon de cadre pèse sur la pile d'une fonction récursive | [`perf.md`](perf.md) |
| `§359` | La croissance de `ArrayList` clone le garde de sa copie dans chaque appel inliné | [`perf.md`](perf.md) |
| `§360` | Les bornes de `main` dans `dijkstra_heap` survivent à `-O3` | [`perf.md`](perf.md) |
| `§368` | Un trait appliqué ou générique garde son `switch` par site | [`perf.md`](perf.md) |
| `§372` | Les méthodes de classe se choisissent sur la classe réelle, `@override` exigé (comportement Java/JS) | [`features.md`](features.md) |
| `§373` | La cible de base `x86-64-v2` active `+fast-shld-rotate` : chaque rotation devient un `shld` | [`perf.md`](perf.md) |
| `§458` | `print` d'une `string` à NUL intérieur s'arrête au NUL | [`bugs.md`](bugs.md) |
| `§459` | Une écriture dans un champ inliné du parent n'invalide pas son cache de load | [`bugs.md`](bugs.md) |
| `§460` | La garde « un natif qui lève déclare son `!` » ne suit pas les helpers d'un autre module | [`perf.md`](perf.md) |
| `§463` | `check_platform_cross` échoue au lieu de SKIPPER quand la cible manque au toolchain épinglé | [`tooling.md`](tooling.md) |
| `§461` | Transférer un payload d'enum hors de son scruté est refusé, pas déplacé | [`bugs.md`](bugs.md) |
| `§380` | La condition d'une boucle est hors du fixpoint du lattice de propriété : un use-after-consume est accepté | [`bugs.md`](bugs.md) |
| `§383` | Les bras `catch` repartent de l'état pré-`try` : une consommation faite dans le `try` est invisible du handler | [`bugs.md`](bugs.md) |
| `§384` | `FieldStoreRule::Constructor` clé `(classe, champ)` sans identité de récepteur : fuite de la valeur déplacée d'un autre objet | [`bugs.md`](bugs.md) |
| `§385` | Le doc de `HashMap.getOrDefault` affirme que `get` lève, `get` retourne `null` | [`bugs.md`](bugs.md) |
| `§386` | `__axle_tls_read` retourne `0` à la fois pour EOF et pour des arguments invalides | [`bugs.md`](bugs.md) |
| `§387` | `printf` : une directive sans argument est silencieusement avalée | [`bugs.md`](bugs.md) |
| `§388` | `size()` tronque en `i32` sur les trois collections | [`bugs.md`](bugs.md) |
| `§389` | Le durcissement FFI des flux est asymétrique : lecture bornée à 64 Ko, écriture non bornée | [`bugs.md`](bugs.md) |
| `§390` | Les closures sont classées « non-aliasing » dans `aliased_operands` — demande de vérification | [`bugs.md`](bugs.md) |
| `§391` | Le cache de spill d'argument tableau est clé sur `HirNodeId` : un sous-arbre cloné peut relire un spill périmé | [`bugs.md`](bugs.md) |
| `§392` | Un spawn à résultat boxé paie un poll d'exception même quand la cible est prouvée non-throwing | [`optimisations.md`](optimisations.md) |
| `§393` | La chaîne de catch construit une cascade `icmp eq`/`or` en O(sous-classes) par clause | [`optimisations.md`](optimisations.md) |
| `§394` | Un récepteur de type valeur-tableau se répand dans une alloca d'entrée par site d'accès | [`optimisations.md`](optimisations.md) |
| `§395` | `ArrayList.removeAt` réalloue tout le tampon à chaque suppression | [`perf.md`](perf.md) |
| `§396` | `indexOf` / `lastIndexOf` sont des scans naïfs O(n·m), et `charAt(i)` est O(n) | [`perf.md`](perf.md) |
| `§397` | Deux dérivations indépendantes de « qui peut lever » | [`refactor.md`](refactor.md) |
| `§398` | `InstantiationKey::of` = `format!("{args:?}")` : une clé de cache par Debug-format | [`refactor.md`](refactor.md) |
| `§399` | Le walker du lattice de propriété est un arbre, pas un CFG | [`refactor.md`](refactor.md) |
| `§400` | La correction mémoire des collections vit dans sema, sans garde-filet dans leur crate | [`refactor.md`](refactor.md) |
| `§401` | La couverture de catch est comptée par noms (sema) et par ids (codegen) | [`refactor.md`](refactor.md) |
| `§402` | Le scoring d'overload classe « Exact » un argument `Nullable<C>` contre un paramètre `C` non-nullable | [`bugs.md`](bugs.md) |
| `§403` | Overload de méthode : les candidats `Widened` sont à égalité et le premier déclaré gagne, sans ambiguïté | [`bugs.md`](bugs.md) |
| `§404` | `throw make();` produit deux E0005 pour une seule cause | [`bugs.md`](bugs.md) |
| `§405` | `exception-and-return.md` promet un E0001 narrowing que le code n'émet pas | [`bugs.md`](bugs.md) |
| `§406` | `jsonValidate` : récursion mutuelle sans garde de profondeur → stack overflow sur entrée non fiable | [`bugs.md`](bugs.md) |
| `§408` | branch-outline perd l'écriture d'un local externe jamais lu dans la région | [`bugs.md`](bugs.md) |
| `§409` | `union_storage` plafonne l'alignement à 8 : payload d'enum vectoriel sous-aligné | [`bugs.md`](bugs.md) |
| `§410` | Or-patterns : les payloads des branches suivantes sont chargés même après un match antérieur | [`bugs.md`](bugs.md) |
| `§412` | `Random.nextRangeI32/I64` tire par modulo : biais de `2^64 mod span` (l’hypothèse « hors intervalle » est réfutée par la mesure) | [`bugs.md`](bugs.md) |
| `§413` | `parseBool` accepte des orthographes non documentées (`"1"`, `"yes"`, `"no"`) | [`bugs.md`](bugs.md) |
| `§414` | TLS : tous les échecs indistinguables, `port as u16` wrappé, timeout négatif non spécifié | [`bugs.md`](bugs.md) |
| `§415` | `LocalDateTime.plusDays` wrappe alors que la politique documentée du module temps est la saturation | [`bugs.md`](bugs.md) |
| `§416` | `parseIso8601` accepte un point décimal sans aucun chiffre | [`bugs.md`](bugs.md) |
| `§417` | `#[axle_native]` : aucun filet panic → exception devant l'ABI C | [`bugs.md`](bugs.md) |
| `§418` | Le scan natif de `build.rs` ne vérifie que le nom et l'arité : ni les types de paramètres, ni l'ordre, ni le type de retour | [`tooling.md`](tooling.md) |
| `§420` | Les cinq classes io tiennent un `FILE*` sans déclarer `__release` : fuite de fd au dernier drop | [`bugs.md`](bugs.md) |
| `§422` | `SubProcess.getStdout` / `getStderr` : un NUL écrit par l'enfant lève l'exception non déclarée | [`bugs.md`](bugs.md) |
| `§423` | `readAsync` : un 0x00 envoyé par le pair lève `ILLEGAL_ARGUMENT` (classe non déclarée) depuis le poller | [`bugs.md`](bugs.md) |
| `§424` | `port as u16` sans garde sur `Socket` et `ServerSocket` : -1 devient 65535, 65536 devient 0 | [`bugs.md`](bugs.md) |
| `§425` | `parseF64` accepte `inf`/`NaN` et convertit l'overflow en infini | [`bugs.md`](bugs.md) |
| `§426` | `program.lambdas` est une table morte en prod, et dix-sept consommateurs plus quatre pages docs y rattachent des faits | [`refactor.md`](refactor.md) |
| `§427` | `Nullable<T> as ptr` est classé Reinterpret sur la foi d'un commentaire faux : erreur interne sur un programme accepté | [`bugs.md`](bugs.md) |
| `§428` | `tail` marqué sur un appel may_throw dont la poll/unwind-arm relit ensuite le frame du caller | [`bugs.md`](bugs.md) |
| `§429` | `FrameLengths` estampe `Const` sans re-vérifier `rebound`, contrairement au chemin voisin `Complete` | [`bugs.md`](bugs.md) |
| `§430` | Le code de sortie Windows d'un enfant mort par faute rend un `i32` négatif, incohérent avec unix | [`bugs.md`](bugs.md) |
| `§431` | `CountDownLatch` construit avec un compte négatif naît ouvert, sans doc | [`bugs.md`](bugs.md) |
| `§432` | Deux doc-intros de passes promettent ce que le code refuse | [`bugs.md`](bugs.md) |
| `§433` | L'instanciation générique perd les snapshots d'unwind : les locaux possédés du frame fuient sur le chemin levant des génériques stdlib | [`bugs.md`](bugs.md) |
| `§435` | Un launch refusé laisse les raises co-owned orphelins et le bloc d'args fui | [`bugs.md`](bugs.md) |
| `§436` | Upsert : une affectation imbriquée dans la valeur d'update échappe à `mentions_local` — la fusion peut insérer sous une clé périmée | [`bugs.md`](bugs.md) |
| `§437` | Fission : une écriture d'un énoncé voisin sur un local lu par la borne ou la valeur de remplissage rend le bulk op faux | [`bugs.md`](bugs.md) |
| `§438` | `CallSites` ne réécrit pas les appels async qui vivent dans les listes d'unwind-cleanup | [`bugs.md`](bugs.md) |
| `§439` | Un appel de méthode async dispatché par trait ne devient jamais un `CoroCreate` | [`bugs.md`](bugs.md) |
| `§440` | Des awaits dans des positions eager non descendues atteignent la machine en suspensions inline non documentées | [`bugs.md`](bugs.md) |
| `§441` | Upsert : la fusion ne rapproche pas les `throws` des rôles émis — faux E0005 sur un programme correct | [`bugs.md`](bugs.md) |
| `§442` | `realloc_idiom` dépose `range.hi` comme « preserved » sans vérifier `range.lo == 0` | [`bugs.md`](bugs.md) |
| `§443` | Le label `join.len.gep` nomme deux instructions : le GEP du header et le load de la longueur | [`bugs.md`](bugs.md) |
| `§444` | `permute` panique sur une table de slots plus courte que les champs, au lieu de l'erreur typée que son propre commentaire annonce | [`bugs.md`](bugs.md) |
| `§445` | L'ordre des cleanups sur l'arête break/continue contredit la propriété de `cleanup_chain` | [`bugs.md`](bugs.md) |
| `§446` | Aucun garde codegen contre deux entrées de teardown au même champ de frame | [`bugs.md`](bugs.md) |
| `§447` | `normalize` : « the ONLY await shape » contredit par son propre code | [`bugs.md`](bugs.md) |
| `§448` | `tail_is_statically_empty` : l'arithmétique du commentaire se trompe sur le span inclusif | [`bugs.md`](bugs.md) |
| `§449` | `loop_bounds_hoist` est déclaré `StampPass` « n'ajoute jamais » mais réécrit `check` et retargete `call.target` | [`refactor.md`](refactor.md) |
| `§450` | Trois arêtes `requires` manquantes dans le schedule : l'ordre dépend de la déclaration, pas du contrat | [`refactor.md`](refactor.md) |
| `§451` | `cold_if_arms` : une onzième écriture de production sans porte (le compte de §365 a bougé) | [`refactor.md`](refactor.md) |
| `§452` | `set_declared_array_uninit_ok` : deux écrivains du même fait dans deux phases sans arête entre elles | [`refactor.md`](refactor.md) |
| `§453` | `returns_fresh_alloc` : trois écrivains dans trois phases, dont un effaceur, sans arête déclarée | [`refactor.md`](refactor.md) |
| `§454` | Le handover lit la preuve `returns_owned_string` avant qu'elle ne soit complète | [`refactor.md`](refactor.md) |
| `§455` | `EnumeratedCalls` déclare les constructeurs complets que ne liste aucune marche | [`refactor.md`](refactor.md) |
| `§456` | `sole_class_bodies` : une rangée de dispatch absente vaut accord sur le corps unique | [`refactor.md`](refactor.md) |
| `§457` | La table des faits sema→codegen (passe 4 GLM, 2026-11-01) | [`reference.md`](reference.md) |
| `§462` | Une plage inclusive paie un `icmp` + `br` de wrap par itération | [`perf.md`](perf.md) |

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
| `../rules/CONVENTIONS.md` | la constitution de code (CONV-001…044) |
