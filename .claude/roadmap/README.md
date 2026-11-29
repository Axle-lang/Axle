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

Le chantier WebAssembly a le sien : [`wasm.md`](wasm.md) — ce qu'il faut pour qu'une
cible wasm existe (pointeurs, back-end, runtime, mode limité), avec ce qui est vérifié et
ce qui ne l'est pas. Son chapeau est `§334`.

La conversion du runtime vers Axle a le sien : [`runtime-conversion.md`](runtime-conversion.md) — un
inventaire fichier par fichier de ce qui pourrait s'écrire en Axle, ce que chaque lot exige du
langage, et ce qui doit rester en Rust.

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
| `§836` | Une `async fn` annulée fuit une valeur que libère un drapeau de libération | [`bugs.md`](bugs.md) |
| `§862` | Un champ tableau dont la valeur entre une fois dans un littéral de struct ne libère plus jamais ce qu'un stockage déplace | [`bugs.md`](bugs.md) |
| `§841` | Une valeur rangée après coup dans un champ qu'un littéral de struct porte reste parfois sans libération | [`bugs.md`](bugs.md) |
| `§842` | La charge d'un champ enum d'un struct n'est jamais libérée | [`bugs.md`](bugs.md) |
| `§843` | L'environnement d'une fermeture passée directement en argument n'est jamais libéré en `-O 0` | [`bugs.md`](bugs.md) |
| `§772` | Un accesseur qui rend un champ de son receveur fait fuir le receveur en `-O 0` | [`bugs.md`](bugs.md) |
| `§775` | Quatre refus silencieux ou non prouvés dans `drop_insertion` : fuite ou lecture non démontrée | [`bugs.md`](bugs.md) |
| `§824` | Fuites que la relecture de `main..fix/ledger-sweep` a sondées | [`bugs.md`](bugs.md) |
| `§829` | Soupçons de la seconde relecture de la branche, à sonder | [`bugs.md`](bugs.md) |
| `§0.2` | — Reliquat de session (ordre de reprise) | [`reference.md`](reference.md) |
| `§0.05` | Adoptions déférées et résidus des campagnes front-end | [`refactor.md`](refactor.md) |
| `§716` | Les décideurs de stockage encore hors du centre (reste du lot D) | [`refactor.md`](refactor.md) |
| `§753` | Le nettoyage de la revue du diff de `fix/ledger-sweep` n'est pas fini | [`refactor.md`](refactor.md) |
| `§792` | Ce que la revue de `hir_checks`, `codegen`, `lint` et `cli/tests` a laissé | [`refactor.md`](refactor.md) |
| `§798` | Ce que la lecture HIR/IR de blockland a laissé : `-O1`, TBAA de l'en-tête, `huge_free`, `unzeroed_alloc`, appels non liés, emplacement de retour (`§798`–`§803`) | [`perf.md`](perf.md) |
| `§804` | Ce que la lecture IR des benchs a laissé : contenu des tableaux, faits de l'appelant, champs, relations, signe des divisions, inlining `-O1`, zéros, collections, borne atomique, gardes hors `Index`, exactitude d'un index prouvé sans precheck (`§804`–`§817`) | [`perf.md`](perf.md) |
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
| `§492` | Aucun outil MCP de profil : un agent lit un rapport de terminal | [`tooling.md`](tooling.md) |
| `§493` | Ce que l'arbre instrumenté ne voit pas | [`tooling.md`](tooling.md) |
| `§494` | `axle profile --sample` : Windows ignore `--frequency` et `--timeout`, les autres plateformes n'ont rien | [`tooling.md`](tooling.md) |
| `§496` | Auditer la mémoire et le CPU d'un programme : plan écrit, rien de construit | [`tooling.md`](tooling.md) |
| `§497` | Aucun `assert` d'exécution, et la seule primitive d'abandon dur est un `extern "C"` du module `ffi/` | [`features.md`](features.md) |
| `§498` | `dyn Trait` est un marqueur qui ne change rien au dispatch | [`features.md`](features.md) |
| `§499` | Aucune politique de rupture, et rien ne mesure ce que les ruptures cassent | [`features.md`](features.md) |
| `§507` | Un agrégat n'a qu'un propriétaire : pas de copie implicite, `own` pour transférer, `share` pour partager | [`features.md`](features.md) |
| `§508` | Trois optimisations dépendent du programme entier, donc changent sans que la ligne change | [`features.md`](features.md) |
| `§509` | Un getter qui renvoie un champ possédé fuit l'objet entier, sans diagnostic | [`features.md`](features.md) |
| `§510` | Le contrôle bas niveau s'arrête à `extern "C"` | [`features.md`](features.md) |
| `§511` | La concurrence expose deux points d'entrée pour un thread, et un `join` qui jette sur le chemin heureux | [`features.md`](features.md) |
| `§512` | La même intention a plusieurs formes d'appel dans la stdlib | [`features.md`](features.md) |
| `§513` | `type X = Y` crée un type distinct, pas un alias | [`features.md`](features.md) |
| `§514` | Des règles du langage que la doc n'écrit pas | [`docs.md`](docs.md) |
| `§515` | Un type valeur ne se partage pas : `share a` sur un struct est la porte voulue, et elle ne marche pas | [`bugs.md`](bugs.md) |
| `§501` | Les balayages du corpus refont les mêmes compilations | [`tooling.md`](tooling.md) |
| `§503` | `ArrayRepeat.uninit_ok` est un `bool` là où `NewArray.data_init` est un `DataInit` | [`refactor.md`](refactor.md) |
| `§504` | `HirAllocStrategy` redit `DataInit` avec le vocabulaire de libc | [`refactor.md`](refactor.md) |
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
| `§362` | Deux échantillons « parked then returned » fuient à `-O1` | [`tooling.md`](tooling.md) |
| `§535` | Une valeur rangée derrière un trait, ou une boîte de conversion vers un trait, n'est pas libérée | [`bugs.md`](bugs.md) |
| `§536` | Le chemin d'exception laisse une allocation sans libération | [`bugs.md`](bugs.md) |
| `§537` | Le client HTTP laisse des tampons sans libération | [`bugs.md`](bugs.md) |
| `§538` | Une tâche, un lancement ou sa valeur de résultat n'est pas libéré | [`bugs.md`](bugs.md) |
| `§539` | Une chaîne ou un élément partagé avec un conteneur n'est pas libéré | [`bugs.md`](bugs.md) |
| `§696` | Un local déplacé vers un paramètre `own` sur une seule branche n'est pas libéré sur l'autre chemin | [`bugs.md`](bugs.md) |
| `§542` | Deux codes sans échantillon `compile_fail`, et deux diagnostics qui disent autre chose que la règle | [`tooling.md`](tooling.md) |
| `§543` | Un éditeur lancé au plancher `-O0` retrouverait les transformations que `for_lsp` écarte | [`tooling.md`](tooling.md) |
| `§878` | Coloration sémantique : `defaultLibrary` sans fait d'origine, ni opérateurs, ni `full/delta`, ni mots-clés quand l'analyse échoue | [`tooling.md`](tooling.md) |
| `§544` | `axle toolchain install` n'a jamais été joué de bout en bout | [`tooling.md`](tooling.md) |
| `§545` | Aucun artefact ne montre l'IR du chemin élagué par `reach` | [`tooling.md`](tooling.md) |
| `§280` | Un handle de tâche abandonné fuit à la recopie par affectation et dans un `Future<T>[]` drainé en partie | [`bugs.md`](bugs.md) |
| `§281` | Un mot réservé est réservé partout, sans contexte grammatical | [`bugs.md`](bugs.md) |
| `§287` | `ctor_field_init::super_required` re-dérive deux faits de `ctor_check` | [`refactor.md`](refactor.md) |
| `§288` | Un `return` passe toujours par `lower_into_slot`, et seul `bounded_reads` pèle le `NullableWrap` | [`refactor.md`](refactor.md) |
| `§289` | L'unicité d'un symbole C (E0778) se vérifie par crate, la doc dit « par programme » | [`refactor.md`](refactor.md) |
| `§292` | Aucune constante associée à un type | [`features.md`](features.md) |
| `§293` | `mut` sur un paramètre porte deux sens | [`features.md`](features.md) |
| `§297` | `drop()` nomme le destructeur par le mot de Rust pour « libérer » | [`features.md`](features.md) |
| `§298` | `@upsert` : cinq rôles publics pour une sonde d'idiome | [`features.md`](features.md) |
| `§299` | La nomenclature des modules du stdlib : bégaiement et fourre-tout | [`features.md`](features.md) |
| `§300` | `Thread` absent du prélude | [`features.md`](features.md) |
| `§301` | Les familles d'erreurs « proches du bug » exigent une déclaration | [`features.md`](features.md) |
| `§302` | Ergonomie de surface : les propositions de la seconde revue | [`features.md`](features.md) |
| `§483` | Un motif de `match` refuse un `struct` valeur alors que la classe marche | [`features.md`](features.md) |
| `§484` | Surface mémoire : ce qui reste après `share` / `unshare` / `new T[n]` | [`features.md`](features.md) |
| `§486` | Un cycle de références fortes `Shared<T>` n'est pas détecté | [`features.md`](features.md) |
| `§487` | Une classe atteignable par deux threads seulement via une globale garde un refcount non atomique | [`features.md`](features.md) |
| `§488` | Une tâche qui se parque en tenant un verrou n'est vue par personne | [`features.md`](features.md) |
| `§485` | Range types, analyse numérique et itération multidimensionnelle | [`features.md`](features.md) |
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
| `§330` | Pas de multiversion des boucles auto-vectorisées (base v2 contre CPU moderne) | [`perf.md`](perf.md) |
| `§332` | Ordre des phases : écoulement des perfs, perfs, nettoyage, puis fonctions CLI | [`tooling.md`](tooling.md) |
| `§333` | Pas de débogueur : ni DWARF (`-g`), ni adaptateur DAP | [`tooling.md`](tooling.md) |
| `§334` | Pas de playground web, et pas de cible WebAssembly | [`tooling.md`](tooling.md) |
| `§335` | La doc n'est ni embarquée dans le compilateur, ni versionnée, ni servie en `.md` aux agents | [`tooling.md`](tooling.md) |
| `§336` | Un hôte Windows doit installer à la main l'éditeur de liens système (CRT, SDK) | [`tooling.md`](tooling.md) |
| `§337` | Les changelogs ne sont pas publiés sur le site | [`tooling.md`](tooling.md) |
| `§338` | Surface de langage annoncée (macros, annotations, IR inline, JSON, intervalles) sans entrée de ledger | [`tooling.md`](tooling.md) |
| `§340` | Deux classes génériques qui se nomment sur leur paramètre sont refusées | [`bugs.md`](bugs.md) |
| `§344` | Le récepteur fuit quand le résultat est une projection de lui-même | [`bugs.md`](bugs.md) |
| `§345` | Les arêtes de supertrait génériques n'ont pas d'arguments de type, et un slot de contrat nommant une classe générique n'est pas lié | [`bugs.md`](bugs.md) |
| `§351` | Une occurrence imbriquée d'une instance générique est réécrite en nom puis relue dans la table de noms de la crate : l'aller-retour par une chaîne est la fragilité | [`bugs.md`](bugs.md) |
| `§354` | Un défaut de trait d'une dépendance dont le corps nomme autre chose que `self`, ses paramètres et leurs membres est refusé | [`bugs.md`](bugs.md) |
| `§356` | `huge_calloc` peuple de force une mapping que `calloc` laisserait paresseuse | [`perf.md`](perf.md) |
| `§358` | Un tampon de cadre pèse sur la pile d'une fonction récursive | [`perf.md`](perf.md) |
| `§359` | La croissance de `ArrayList` clone le garde de sa copie dans chaque appel inliné | [`perf.md`](perf.md) |
| `§360` | Les bornes de `main` dans `dijkstra_heap` survivent à `-O3` | [`perf.md`](perf.md) |
| `§368` | Un trait appliqué ou générique garde son `switch` par site | [`perf.md`](perf.md) |
| `§372` | Les méthodes de classe se choisissent sur la classe réelle, `@override` exigé (comportement Java/JS) | [`features.md`](features.md) |
| `§466` | Un pool de cellules réutilisées fuit ses cellules déplacées : la remise en place d'une grille grandit sans fin | [`bugs.md`](bugs.md) |
| `§467` | netaudit s'arrête au bout de 10–30 s : index hors bornes sur une longueur 0, ou SIGSEGV | [`bugs.md`](bugs.md) |
| `§524` | `mut` est accepté sur un paramètre scalaire ou énum, où il ne change rien | [`bugs.md`](bugs.md) |
| `§526` | Réassigner un paramètre `mut` n'a pas le même effet pour une classe et pour un struct | [`bugs.md`](bugs.md) |
| `§527` | Une variable de `for … of` ou de ressource de `try` ne peut pas être écrite | [`bugs.md`](bugs.md) |
| `§528` | Les invariants de classe se vérifient en re-résolvant chaque méthode à chaque tour | [`perf.md`](perf.md) |
| `§530` | Les faits de propriété sont reconstruits par chaque passe qui les lit | [`perf.md`](perf.md) |
| `§640` | Un stencil d'image garde une trappe par charge quand l'indice n'est pas le compteur | [`perf.md`](perf.md) |
| `§546` | `x as i32` sur un flottant borné reste un `fptosi.sat` | [`perf.md`](perf.md) |
| `§547` | Un helper à struct par valeur n'est pas inliné dans la boucle par pixel | [`perf.md`](perf.md) |
| `§548` | Pas de réinterprétation scalaire flottant ↔ entier | [`features.md`](features.md) |
| `§549` | SIMD manuel : les voies flottantes n'ont ni racine carrée ni lecture indexée | [`features.md`](features.md) |
| `§550` | Aucun profil d'un programme réel sans droits d'administrateur | [`tooling.md`](tooling.md) |
| `§552` | `hash_key`, `cmp3`, `sort_key` et la coercition de `print` se dispatchent sur le type dans codegen | [`refactor.md`](refactor.md) |
| `§553` | Deux lecteurs de codegen gardent en production un repli que seules les fixtures de test atteignent | [`refactor.md`](refactor.md) |
| `§555` | Vingt-deux `mod.rs` portent de la logique, et quatre modules de tests en ligne restent à sortir | [`refactor.md`](refactor.md) |
| `§556` | La monomorphisation retrouve la classe et la méthode d'un symbole en le découpant, et les noms synthétisés sont écrits en ligne | [`refactor.md`](refactor.md) |
| `§557` | Le HIR abrège les noms de l'AST, et ses nœuds portent trente-trois drapeaux `bool` | [`refactor.md`](refactor.md) |
| `§558` | `fuse_entries` réécrit les accès par une marche à bras `_ =>` | [`refactor.md`](refactor.md) |
| `§559` | Le store d'une adresse dans un champ entier de frame async est réconcilié d'après la forme LLVM | [`refactor.md`](refactor.md) |
| `§561` | Un `Statement` de l'AST pèse 384 octets et un `ExpressionKind` 112 : chaque nœud paie sa plus grosse variante | [`perf.md`](perf.md) |
| `§562` | Chaque unité de codegen ajoute une trentaine de Mo au pic d'un build | [`perf.md`](perf.md) |
| `§563` | Les conditionnels que des passes sema fabriquent ont des bras de largeurs différentes, réconciliés à l'émission | [`refactor.md`](refactor.md) |
| `§564` | Les diagnostics affichent encore `Point*`, `&T` et `arena<T>`, et la complétion `[T; n]` | [`refactor.md`](refactor.md) |
| `§565` | Un alias local d'un champ `Shared<T>` garde sa paire inc/dec atomique à chaque tour, alors que `self` tient l'objet | [`perf.md`](perf.md) |
| `§566` | La charge de longueur d'un tableau reste dans la boucle derrière la première garde | [`perf.md`](perf.md) |
| `§567` | Le journal `--emit decisions` ne nomme ni la fonction ni la ligne d'un verdict | [`tooling.md`](tooling.md) |
| `§568` | À `-O0`, les gardes de bornes que sema a prouvées sont émises quand même | [`perf.md`](perf.md) |
| `§569` | Un indice masqué ou affine en deux compteurs garde sa garde jusqu'à `-O3` | [`perf.md`](perf.md) |
| `§570` | `x.sqrt()` sur un `f32` passe par une fonction de la stdlib, sur un `f64` par l'intrinsèque | [`perf.md`](perf.md) |
| `§571` | Un flottant prouvé positif ne donne pas un indice positif une fois converti | [`perf.md`](perf.md) |
| `§574` | Une transcendante « vectorisée » retombe en appels libm scalaires : aucune bibliothèque mathématique vectorielle | [`perf.md`](perf.md) |
| `§575` | Des opérations à une instruction n'ont pas de nom dans le langage : `fma`, `copysign`, `clamp`, rotations, comptage de bits | [`perf.md`](perf.md) |
| `§577` | `@float(fast)` n'active pas les estimations de réciproque : `x / sqrt(y)` reste une racine et une division | [`perf.md`](perf.md) |
| `§578` | `cbrt` est un appel libm scalaire qui bloque la vectorisation de sa boucle | [`perf.md`](perf.md) |
| `§643` | Un indice `base + i` dont `base` ne bouge pas est pris pour un accès dispersé | [`perf.md`](perf.md) |
| `§644` | Presque toutes les fonctions portent `inlinehint` : l'IR double à `-O2` par repli | [`perf.md`](perf.md) |
| `§646` | Une dizaine de vérifications font chacune leur marche de tout le programme | [`perf.md`](perf.md) |
| `§647` | Trois marches écrites à la main à côté d'une porte partagée | [`perf.md`](perf.md) |
| `§580` | Une fonction native qui remplit un tampon n'est tenue à `mut` que par sa déclaration | [`bugs.md`](bugs.md) |
| `§581` | `tests/programs/taskman` ne compile plus depuis le retrait de `malloc` | [`bugs.md`](bugs.md) |
| `§641` | Le même mauvais usage est signalé deux fois : un E0501 sur l'appel et un sur son argument | [`bugs.md`](bugs.md) |
| `§582` | `==` compare le contenu : nombres mixtes exacts, tuples et `T[N]` restent à faire | [`features.md`](features.md) |
| `§583` | `Path` ne sait pas lister un dossier | [`features.md`](features.md) |
| `§585` | Le runtime refuse tout pointeur de 32 bits : choisir `wasm64` ou `wasm32` | [`wasm.md`](wasm.md) |
| `§586` | Aucun back-end wasm : ni axe de cible, ni LLVM, ni éditeur de liens | [`wasm.md`](wasm.md) |
| `§587` | Le runtime suppose un OS : allocateur, console, horloge, sortie | [`wasm.md`](wasm.md) |
| `§588` | Rien ne refuse `spawn`, le réseau ou le TLS en mode limité, avec un diagnostic nommé | [`wasm.md`](wasm.md) |
| `§589` | Les `async fn` n'ont pas de boucle d'événements monothread | [`wasm.md`](wasm.md) |
| `§590` | La stdlib embarquée et les feuilles natives inlinées sont construites pour l'hôte seulement | [`wasm.md`](wasm.md) |
| `§591` | La logique pure du runtime pourrait s'écrire en Axle, pour réduire la couture OS | [`wasm.md`](wasm.md) |
| `§592` | Axle n'a pas d'état global modifiable | [`runtime-conversion.md`](runtime-conversion.md) |
| `§593` | Axle n'a pas de variable thread-local | [`runtime-conversion.md`](runtime-conversion.md) |
| `§594` | Les atomiques d'Axle ne couvrent que les cellules de la stdlib | [`runtime-conversion.md`](runtime-conversion.md) |
| `§595` | Pas de mode « sans allocation » pour du code d'Axle qui fonde l'allocateur | [`runtime-conversion.md`](runtime-conversion.md) |
| `§596` | Pas d'import d'une fonction hôte hors libc (`memory.grow`, `fd_write`) | [`runtime-conversion.md`](runtime-conversion.md) |
| `§597` | Une mise en page partagée entre Axle et le runtime n'a pas de source unique pour ses structs | [`runtime-conversion.md`](runtime-conversion.md) |
| `§598` | Le harnais de preuve d'une conversion n'est pas écrit | [`runtime-conversion.md`](runtime-conversion.md) |
| `§599` | Les feuilles de chaînes et de division : six fichiers, remplacer le contournement `rustc → .ll` | [`runtime-conversion.md`](runtime-conversion.md) |
| `§600` | Fonctions pures : `hash`, `stackfmt`, formatage de diagnostic | [`runtime-conversion.md`](runtime-conversion.md) |
| `§601` | Le système de fichiers (`fs_shims`) en FFI Axle, un port par OS | [`runtime-conversion.md`](runtime-conversion.md) |
| `§602` | Arguments, environnement, temps, sommeil, sortie console en FFI Axle | [`runtime-conversion.md`](runtime-conversion.md) |
| `§603` | Les noyaux SIMD (`fma`, `reduce`, `vmath`) sur les `vec<T,N>` d'Axle | [`runtime-conversion.md`](runtime-conversion.md) |
| `§604` | Les exceptions : registre, libération, stash | [`runtime-conversion.md`](runtime-conversion.md) |
| `§605` | L'allocation à niveaux : arena, recycleurs, refcount `Shared` | [`runtime-conversion.md`](runtime-conversion.md) |
| `§606` | Le tas : niveau « énorme » et allocateur global | [`runtime-conversion.md`](runtime-conversion.md) |
| `§607` | L'ordonnanceur de tâches (attente, canaux, table, porteurs) | [`runtime-conversion.md`](runtime-conversion.md) |
| `§608` | Ce qui doit rester en Rust : assembleur, signaux, `futex`, threads | [`runtime-conversion.md`](runtime-conversion.md) |
| `§609` | Ce qui se coupe plutôt que de se convertir | [`runtime-conversion.md`](runtime-conversion.md) |
| `§610` | Le réacteur d'E/S en Axle : un port par OS, symboles inchangés | [`runtime-conversion.md`](runtime-conversion.md) |
| `§757` | Les archives livrées sans `std` : `no_std` sur la toolchain stable, parité Windows | [`runtime-conversion.md`](runtime-conversion.md) |
| `§611` | `copy` ne duplique ni une valeur de fonction, ni un `Weak<T>`, ni un struct nullable | [`features.md`](features.md) |
| `§470` | Un accès `get(i) ?? d` sur une collection garde sa borne depuis que `size()` est `i64` | [`perf.md`](perf.md) |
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
| `§414` | TLS : tous les échecs indistinguables, timeout négatif non spécifié | [`bugs.md`](bugs.md) |
| `§417` | `#[axle_native]` : aucun filet panic → exception devant l'ABI C | [`bugs.md`](bugs.md) |
| `§418` | Le scan natif de `build.rs` ne vérifie que le nom et l'arité : ni les types de paramètres, ni l'ordre, ni le type de retour | [`tooling.md`](tooling.md) |
| `§420` | Les cinq classes io tiennent un `FILE*` sans destructeur : fuite de fd quand l'objet vit dans un champ | [`bugs.md`](bugs.md) |
| `§426` | `program.lambdas` est une table morte en prod, et dix-sept consommateurs plus quatre pages docs y rattachent des faits | [`refactor.md`](refactor.md) |
| `§433` | L'instanciation générique perd les snapshots d'unwind : les locaux possédés du frame fuient sur le chemin levant des génériques stdlib | [`bugs.md`](bugs.md) |
| `§435` | Un thread préparé par `Thread::create` et jamais lancé laisse fuir son bloc d'arguments | [`bugs.md`](bugs.md) |
| `§449` | `loop_bounds_hoist` est déclaré `StampPass` « n'ajoute jamais » mais réécrit `check` et retargete `call.target` | [`refactor.md`](refactor.md) |
| `§450` | Trois arêtes `requires` manquantes dans le schedule : l'ordre dépend de la déclaration, pas du contrat | [`refactor.md`](refactor.md) |
| `§452` | `set_declared_array_uninit_ok` : deux écrivains du même fait dans deux phases sans arête entre elles | [`refactor.md`](refactor.md) |
| `§453` | `returns_fresh_alloc` : trois écrivains dans trois phases, dont un effaceur, sans arête déclarée | [`refactor.md`](refactor.md) |
| `§454` | Le handover lit la preuve `returns_owned_string` avant qu'elle ne soit complète | [`refactor.md`](refactor.md) |
| `§455` | `EnumeratedCalls` déclare les constructeurs complets que ne liste aucune marche | [`refactor.md`](refactor.md) |
| `§456` | `sole_class_bodies` : une rangée de dispatch absente vaut accord sur le corps unique | [`refactor.md`](refactor.md) |
| `§617` | Le teardown d'un payload d'enum classe ses éléments de tableau dans le codegen | [`refactor.md`](refactor.md) |
| `§619` | L'identité de l'entrée et la promotion du retour de `main` sont recalculées par le codegen | [`refactor.md`](refactor.md) |
| `§620` | Le choix `udiv`/`sdiv` et la clause `INT_MIN / -1` sont dérivés des plages par le codegen | [`refactor.md`](refactor.md) |
| `§621` | L'atomicité d'un compte de références sans nœud `Refcount*` est recalculée par le codegen | [`refactor.md`](refactor.md) |
| `§622` | Des largeurs, des extensions et des revendications `nsw`/`nuw` sont composées à l'émission | [`refactor.md`](refactor.md) |
| `§623` | Le codegen décide à nouveau de la stratégie d'allocation, du constructeur, de la libération et de la disposition d'un environnement | [`refactor.md`](refactor.md) |
| `§624` | Le codegen dérive la forme d'un GEP, d'une clause `catch`, d'un tag d'enum et d'une longueur d'après la forme d'un type ou d'une valeur | [`refactor.md`](refactor.md) |
| `§625` | Le partage en unités de codegen dérive de la forme du programme ce que le sema sait | [`refactor.md`](refactor.md) |
| `§626` | Le noyau du codegen décide des politiques que son appelant devrait décider, et nomme la langue | [`refactor.md`](refactor.md) |
| `§627` | `validate_references` ne regarde aucune cible d'appel ni aucun `LocalId` d'expression | [`refactor.md`](refactor.md) |
| `§628` | L'empreinte du programme ne lit pas le contenu des chaînes et alloue une `String` par entrée de table | [`refactor.md`](refactor.md) |
| `§629` | La preuve `inbounds` est liée à l'index, pas à l'allocation | [`refactor.md`](refactor.md) |
| `§630` | Les portes de constantes `splat`, `const_lanes` et `const_fields` ne refusent ni largeur ni arité | [`refactor.md`](refactor.md) |
| `§631` | `store_word` ne connaît pas la largeur du mot, et `ByteSwap` ne porte pas la sienne | [`refactor.md`](refactor.md) |
| `§632` | La stratégie d'une comparaison est choisie par le codegen d'après la forme des types et de la valeur abaissée | [`refactor.md`](refactor.md) |
| `§633` | La hiérarchie des classes et la recherche des archives sont chacune dérivées deux fois | [`refactor.md`](refactor.md) |
| `§634` | Les fichiers de `axle_codegen` et de son noyau que la vague de tests n'a pas couverts | [`tooling.md`](tooling.md) |
| `§771` | Le test réseau du port fermé échoue quand un autre test reprend le port | [`tooling.md`](tooling.md) |
| `§825` | Cent soixante-dix-huit liens rustdoc internes ne résolvent pas, et aucune porte ne le voit | [`tooling.md`](tooling.md) |
| `§635` | Le démontage d'un `T[N]` de structs émet une instruction par case, sans plafond | [`refactor.md`](refactor.md) |
| `§780` | Les deux marches d'apparitions d'`elements/` portent chacune leur table de lignes | [`refactor.md`](refactor.md) |
| `§781` | `clean_move_in_locals` est re-dérivé par trois lecteurs de `drop_insertion` | [`refactor.md`](refactor.md) |
| `§818` | Le point fixe de `purity` est écrit à la main, et sa sortie au plafond est muette | [`refactor.md`](refactor.md) |
| `§819` | La règle « un décalage se prend modulo la largeur » est dérivée deux fois | [`refactor.md`](refactor.md) |
| `§820` | `ExitFrames` tient trois piles parallèles que rien ne lie | [`refactor.md`](refactor.md) |
| `§821` | `ScopeStack::iter` trie chaque cadre à chaque appel | [`refactor.md`](refactor.md) |
| `§822` | `Graph::of` abandonne en silence une arête dont une extrémité n'est pas numérotée | [`refactor.md`](refactor.md) |
| `§823` | Deux solveurs avant dans le noyau : `solve_forward` et `forward_dataflow_widened` | [`refactor.md`](refactor.md) |
| `§844` | L'échappement lit l'intérieur de `drop_insertion`, une passe qui tourne après lui | [`refactor.md`](refactor.md) |
| `§845` | L'échappement et `drop_insertion` rayent le cadre de coroutine sur deux conditions | [`refactor.md`](refactor.md) |
| `§846` | Des faits de `drop_insertion` calculés à deux fenêtres du pipeline | [`refactor.md`](refactor.md) |
| `§857` | Le plancher d'IR des benchmarks en O2 n'est tenu que sous Windows | [`tooling.md`](tooling.md) |
| `§638` | Les noyaux vectoriels `sinf` / `cosf` sont proposés sans regarder l'architecture de la cible | [`refactor.md`](refactor.md) |
| `§639` | `copy` d'une chaîne partage la source en silence quand le builtin de clonage manque | [`refactor.md`](refactor.md) |
| `§648` | Le choix d'abaissement d'un appel vit dans l'ordre d'une chaîne `if let` du codegen | [`refactor.md`](refactor.md) |
| `§649` | Des décisions de forme restent prises par le codegen d'après un type ou une valeur | [`refactor.md`](refactor.md) |
| `§650` | La libération gardée contre le nul est écrite quatre fois dans le codegen | [`refactor.md`](refactor.md) |
| `§651` | Petites redites relevées à la relecture de la branche | [`refactor.md`](refactor.md) |
| `§652` | Le `Walker` de `drop_insertion` recopie les tables du programme et refait des lectures par fonction | [`refactor.md`](refactor.md) |
| `§653` | Redites et noms relevés dans `drop_insertion`, `relational` et le codegen des appels au runtime | [`refactor.md`](refactor.md) |
| `§654` | Reconnaisseurs recopiés et portes à ouvrir dans `axle_hir`, relevés dans les passes et les analyses | [`refactor.md`](refactor.md) |
| `§655` | Constats de la relecture du noyau sema, de `axle_hir_facts` et des vérifications | [`refactor.md`](refactor.md) |
| `§656` | Constats de la relecture des commentaires dans `drop_insertion`, le constructeur HIR et `peephole` | [`refactor.md`](refactor.md) |
| `§657` | Commentaires signalés douteux par la passe d'unification, non vérifiés | [`docs.md`](docs.md) |
| `§666` | Un objet prêté à une `async fn` n'est jamais libéré | [`bugs.md`](bugs.md) |
| `§668` | L'arène : base de sûreté, trou des fermetures, dérives de doc | [`perf.md`](perf.md) |
| `§669` | Un argument prêté à un appel disqualifie la boucle d'arène et le tableau de trame | [`perf.md`](perf.md) |
| `§671` | Un tableau d'arène dont les éléments se libèrent n'a pas de finaliseur | [`perf.md`](perf.md) |
| `§672` | L'enfant possédé d'un conteneur d'arène construit par un appel (non inliné) est forcé sur le tas | [`perf.md`](perf.md) |
| `§674` | Un petit objet rendu puis libéré par l'appelant passe par le tas | [`perf.md`](perf.md) |
| `§457` | La table des faits sema→codegen (passe 4 GLM, 2026-11-01) | [`reference.md`](reference.md) |
| `§472` | Les constats de la revue RFC-AXLE-2026-11 (surface du langage) | [`features.md`](features.md) |
| `§847` | Une chaîne garde tel quel un échappement inconnu, et `${` ne s'écrit pas littéralement | [`features.md`](features.md) |
| `§848` | Une clause `catch` qu'une clause précédente couvre déjà est acceptée et ne s'exécute jamais | [`bugs.md`](bugs.md) |
| `§849` | `use … as Alias` est ignoré quand le nom importé est un type | [`bugs.md`](bugs.md) |
| `§850` | Une fonction qui porte le nom d'un symbole importé produit un message « compiler bug » | [`bugs.md`](bugs.md) |
| `§852` | Affecter une valeur non nulle ne rend pas la variable non nulle | [`features.md`](features.md) |
| `§853` | Un paramètre de type `void` est accepté | [`bugs.md`](bugs.md) |
| `§854` | Un champ statique ou une variante d'enum atteint par `.` donne « Undefined variable » au lieu de E0027 | [`bugs.md`](bugs.md) |
| `§855` | E0004 porte deux sens : écrire un immuable, atteindre un membre non visible | [`bugs.md`](bugs.md) |
| `§860` | Un diagnostic ne dit pas de quel crate vient un trait homonyme | [`bugs.md`](bugs.md) |
| `§861` | Deux modules d'un même crate ne peuvent pas déclarer le même nom de type | [`features.md`](features.md) |
| `§863` | Un `store` vectoriel dans un paramètre ne compte pas comme une écriture : E0281 fait retirer un `mut` exact | [`bugs.md`](bugs.md) |
| `§864` | Un struct ou une méthode `pub(file)` déclarés plus bas dans le fichier sont introuvables | [`bugs.md`](bugs.md) |
| `§865` | Pas d'`axle fix` : une rupture de syntaxe se migre à la main | [`tooling.md`](tooling.md) |
| `§866` | D2 « A+ » : ce qui reste après `extends`, `impl Trait for X` et `E::from` | [`features.md`](features.md) |
| `§867` | Aucune copie ni croissance de `T[]` générique : chaque conteneur la refait à la main, élément par élément | [`features.md`](features.md) |
| `§868` | Un générique valide pour une valeur est refusé (E0513) quand on l'instancie avec une classe | [`features.md`](features.md) |
| `§869` | `if` n'est pas une expression (D11, décidé) | [`features.md`](features.md) |
| `§870` | `Trait::m(s)` consomme un struct | [`features.md`](features.md) |
| `§872` | Numériques sûrs : finir le lot, `+ - *` reste bouclant | [`features.md`](features.md) |
| `§873` | LICM : `contains_refused_trap` garde un `_ => {}` sur `HirExprKind` | [`features.md`](features.md) |
| `§874` | Deux portes construisent un `CheckedIntNarrowing` | [`features.md`](features.md) |
| `§875` | Méthodes sur la valeur lue dans `hir_analyses/bounds/range` | [`features.md`](features.md) |
| `§876` | Les bras `HirType::Bounded { .. }` ajoutés à la main | [`features.md`](features.md) |
| `§877` | `test_find_axle_lib_exhausted_search_reports_every_step` dépend de l'état de `target/` | [`tooling.md`](tooling.md) |
| `§880` | Informational wording-conformance report for the sema diagnostic factories | [`tooling.md`](tooling.md) |
| `§881` | Several folders of `hir_builder` and `hir_codegen` are named for a mix of subjects, and `hir_builder/expr` holds 110 files | [`refactor.md`](refactor.md) |
| `§882` | `HirStmt` has no identity, and desugared statements keep no origin mark | [`refactor.md`](refactor.md) |
| `§883` | Final Linux executables bind external calls lazily: no opt-in `-z now`, `-fno-plt`, or explicit RELRO | [`optimisations.md`](optimisations.md) |
| `§884` | The ICF section partitioning is gated on Linux, while the `--icf` flag is passed on every non-macOS ELF | [`perf.md`](perf.md) |
| `§885` | Read-only constants are not partitioned, so dead stdlib constants survive `--gc-sections` | [`perf.md`](perf.md) |
| `§886` | `main` keeps default visibility, so it is exported in `.dynsym` | [`perf.md`](perf.md) |
| `§887` | The Rust staticlibs rely on rustc's default function and data sections | [`perf.md`](perf.md) |
| `§888` | No observability for what `--gc-sections` removes | [`perf.md`](perf.md) |
| `§889` | The internalisation knob is off by default: a binary path that forgets it emits external user functions | [`refactor.md`](refactor.md) |
| `§890` | A `match` over dense integers or enum tags lowers to a compare cascade, not to an LLVM `switch` | [`optimisations.md`](optimisations.md) |
| `§891` | A `match` arm carries no branch weight, so its cold arms are laid out as likely | [`perf.md`](perf.md) |
| `§892` | The refcount null-skip branch is not weighted | [`perf.md`](perf.md) |
| `§893` | The `switch` of the enum drop and of the trait dispatch carries no weight (deferred) | [`perf.md`](perf.md) |
| `§894` | A `tail` call is not a guarantee: mutual tail recursion grows the stack on every backend level | [`perf.md`](perf.md) |
| `§895` | Indirect calls in tail position are never marked `tail` | [`perf.md`](perf.md) |
| `§896` | The `Stack` closure tier is safe only if the escape analysis is complete; two escape routes have no sample | [`refactor.md`](refactor.md) |
| `§897` | The enum discriminant is not cross-checked against the payload variant in codegen, and the union alignment coupling is implicit | [`refactor.md`](refactor.md) |
| `§898` | A user downcast (`as`) is trusted at run time: no compile_fail sample holds the reassignment between the `is` proof and the cast | [`refactor.md`](refactor.md) |
| `§899` | The tier of a stack-promoted value is pinned only by a comment; no single `tier_of(alloc_expr)` door guards it against `type_tier()` | [`refactor.md`](refactor.md) |
| `§900` | "Can this operand be duplicated, reordered or dropped?" is answered by six local deciders that accept different shapes | [`refactor.md`](refactor.md) |
| `§901` | `ctor_inline` decides on a pre-splice escape verdict that the post-splice run may reverse | [`refactor.md`](refactor.md) |
| `§902` | A float→integer refusal has the dedicated text only at call arguments and `return` | [`bugs.md`](bugs.md) |
| `§903` | The `DefScan` write scan classifies writes by hand instead of `ExprWrite` | [`refactor.md`](refactor.md) |
| `§904` | The `synchronized` monitor exclusion keys its sets on bare `u32` ids | [`refactor.md`](refactor.md) |
| `§907` | Primary constructor in the class header (`class Point(pub x : i32)`) | [`features.md`](features.md) |
| `§908` | Record the `===` decision in the decisions register (review D8 is superseded by §582) | [`docs.md`](docs.md) |
| `§909` | Read-only handle: `Shared<readonly T>` (write through a shared handle is unchecked) | [`features.md`](features.md) |
| `§910` | `--emit=ownership` flow view and the `strict-ownership` lint (move and tier visibility) | [`tooling.md`](tooling.md) |
| `§911` | One copy verb `copy x` for every copyable type (class, array, `Shared`, `string`) | [`features.md`](features.md) |
| `§912` | Rounding family: one name per op (`round`, `floor`, `ceil`, `trunc`) instead of `floorToInt` / `ceilToInt` / `truncToInt` | [`features.md`](features.md) |
| `§913` | `const` as a local binding (`const x : T = v;` inside a body is refused) | [`features.md`](features.md) |
| `§914` | Parser scoria: nested type declarations (E0705), or-pattern bindings (E0001), `>>>=` lexed | [`features.md`](features.md) |
| `§915` | A `share` under a condition, or a `drop` nested in a `defer` of a reassigned name, leaks on the path that skips it | [`bugs.md`](bugs.md) |
| `§916` | An element passed to an `async fn` is judged by the sync argument rule, which ends at the call and not at the `await` | [`bugs.md`](bugs.md) |
| `§917` | A whole-field copy held in a local stays disqualified only if the holder's release is counted as a store of the field | [`bugs.md`](bugs.md) |
| `§918` | A copy inside a carried generic body may not be counted as a holder by the field plan | [`bugs.md`](bugs.md) |
| `§919` | The ownership decision centre's planned guards are not written, and the Counted balance has no pinned relation to the decision table | [`refactor.md`](refactor.md) |
| `§920` | A `match` on an enum is a chain of tests, not a jump table | [`optimisations.md`](optimisations.md) |
| `§921` | No devirtualisation on sealed classes | [`optimisations.md`](optimisations.md) |
| `§922` | No profile-guided optimisation (PGO) input is consumed | [`optimisations.md`](optimisations.md) |
| `§923` | The perf/debug guide does not describe the introspection surface | [`docs.md`](docs.md) |
| `§930` | Inline: a purity gate on the arguments of a substituted call | [`perf.md`](perf.md) |
| `§931` | Auto-vectorisation: strided and gather accesses need a gather vector op | [`perf.md`](perf.md) |
| `§932` | Auto-vectorisation: widening lane-wise conversions need a conversion vector op | [`perf.md`](perf.md) |
| `§933` | Array fill: the `ArrayFill` statement has no `lower_mode`, so every fill lowers the same way | [`perf.md`](perf.md) |
| `§934` | Array copy: a parameter-to-parameter copy is never `memcpy`, because the alias map does not read the `noalias` fact | [`perf.md`](perf.md) |
| `§935` | Allocation tiers: an arena allocation whose container is stack-promotable never reaches the stack | [`perf.md`](perf.md) |
| `§936` | Allocation tiers: `ArrayRepeat` with a non-byte-replicable fill cannot take the stack path | [`perf.md`](perf.md) |
| `§937` | Allocation tiers: the arena pass skips lambda bodies because their capture set is opaque | [`perf.md`](perf.md) |
| `§938` | Trait dispatch: a `switch` over the receiver's type tag where a per-trait vtable array would do | [`perf.md`](perf.md) |
| `§939` | For-of over a nullable range is rejected by a shape test that peels nothing | [`perf.md`](perf.md) |
| `§940` | Array element storage: a debug-only guard that the storage type agrees with the HIR mapping | [`perf.md`](perf.md) |
| `§941` | Loop exits re-emit the unwind steps by hand instead of reading the function-exit list | [`refactor.md`](refactor.md) |
| `§942` | `PipelineConfig::diagnostics` (`DiagnosticToggle`) is written and never read in production | [`refactor.md`](refactor.md) |
| `§943` | String-free calls are repeated in five codegen sites instead of one helper | [`refactor.md`](refactor.md) |
| `§944` | A parameter array aliased by a non-`own` local: no evidence yet whether it is rejected | [`bugs.md`](bugs.md) |
| `§945` | Two codegen watchdogs guard the single unwind chain and the single refcount release | [`tooling.md`](tooling.md) |
| `§946` | `LoopShape` stamped by sema: affine, strided, random-access or generic loops | [`refactor.md`](refactor.md) |
| `§947` | Files over the 450-line guideline in codegen are split for readability, not for a gate | [`refactor.md`](refactor.md) |
| `§948` | Field and class annotations are parsed and dropped: no ORM, no reflection by annotation | [`features.md`](features.md) |
| `§949` | `analyses_run` is an untyped bit: "not yet analysed" reads as "analysed and negative" | [`refactor.md`](refactor.md) |
| `§950` | `@vectorize` / `@unroll` still travel as a type copied through 23 files, outside the annotation engine | [`refactor.md`](refactor.md) |
| `§951` | Annotation names of the statement parser are literals outside the annotation table | [`refactor.md`](refactor.md) |
| `§952` | Compiler facts are read through dedicated fields, not through one uniform attribute access | [`refactor.md`](refactor.md) |
| `§953` | Arena chunks have a fixed 64 KiB size: a scope above it makes a cascade of chunk allocations | [`perf.md`](perf.md) |
| `§954` | The arena freelist keeps at most 8 chunks: a loop over a larger scope re-allocates the excess every iteration | [`perf.md`](perf.md) |
| `§955` | The arena aligns every object to 16 bytes: a per-type alignment needs a sema fact, which does not exist | [`perf.md`](perf.md) |
| `§956` | `synchronized` re-entrance pays the registry round trip; the lock word should live in the object | [`perf.md`](perf.md) |
| `§957` | `StringBuilder`: a float and a boolean go through throw-away strings, and there is no capacity constructor | [`perf.md`](perf.md) |
| `§958` | The map's growth check runs before the key probe, so an overwrite at the load threshold grows the table for nothing | [`perf.md`](perf.md) |
| `§959` | A new `HashMap` allocates three arrays at construction, even when it stays empty | [`perf.md`](perf.md) |
| `§960` | The SIMD probe loop is copied in seven methods of the map; a shared helper is blocked by a memory-ownership rule | [`perf.md`](perf.md) |
| `§961` | The MCP envelope publishes no deterministic fingerprint, so the anti-loop guard and the content-addressed cache cannot exist | [`tooling.md`](tooling.md) |
| `§962` | The MCP read parameters `format`, `select`, `cursor`, `depth` are not implemented | [`tooling.md`](tooling.md) |
| `§963` | `axle check` has no `--format json`; only `axle bench` does | [`tooling.md`](tooling.md) |
| `§964` | `fuzz_sema` reproducer for a duplicate `HirNodeId` (I-SEMA-5) is not minted | [`bugs.md`](bugs.md) |
| `§965` | The three `fuzz_runtime_*` targets are not wired into a CI job | [`tooling.md`](tooling.md) |
| `§966` | The LSP lists the loop hints `vectorize` / `unroll` a second time, beside the parser's literals | [`refactor.md`](refactor.md) |
| `§967` | `AnalysesRun` still declares one hand-written bit per analysis beside the schedule table | [`refactor.md`](refactor.md) |
| `§970` | The concurrency join and channel surface is not built: `TaskGroup`, `Task` combinators, generic `Chan<T>` with sender counting | [`features.md`](features.md) |
| `§971` | No supervisor for a blocking FFI call, no FFI stack switch, no user-level cancellation | [`features.md`](features.md) |
| `§972` | `synchronized (a, b)` is refused; the shipped `Thread` lacks the spec's surface (priority, pin, name) | [`features.md`](features.md) |
| `§973` | Design targets without a measurement: per-task memory ceiling, carrier local queues | [`perf.md`](perf.md) |
| `§974` | The agent-tooling programme is unbuilt: doc generation, scaffolding, the project graph and the Architecture Guard exist only in draft specs | [`tooling.md`](tooling.md) |
| `§975` | Function ids and string ids are not stable across edits | [`refactor.md`](refactor.md) |
| `§976` | `LowerCtx` is passed whole to every lowering function | [`refactor.md`](refactor.md) |
| `§977` | Codegen is split per unit, not per function, and `mcg.functions` is keyed by index | [`tooling.md`](tooling.md) |
| `§978` | Inputs of the query system are not fingerprintable: options, handle classes, no `StableHash` | [`refactor.md`](refactor.md) |
| `§979` | The driver owns process-wide and per-call state the cache would have to share | [`refactor.md`](refactor.md) |
| `§980` | Inline LLVM IR block `llvm<T>(…) { … }` inside `unsafe` | [`features.md`](features.md) |
| `§981` | A `class` override is silently bypassed when the receiver is statically typed as the base | [`bugs.md`](bugs.md) |
| `§982` | A class store into a nullable field leaves the source readable, a store into a non-null field moves it | [`bugs.md`](bugs.md) |
| `§983` | The E0501 raised by a store says "consumed by an `own` argument" | [`bugs.md`](bugs.md) |
| `§984` | `T[]` aliases on assignment while `T[N]` copies: one rule, or a documented split | [`features.md`](features.md) |
| `§985` | A read-only struct parameter is passed by value, with no inferred address-passing | [`perf.md`](perf.md) |
| `§986` | A mutable global imported from a dependency is not refused as a constant | [`bugs.md`](bugs.md) |
| `§987` | A user function that wraps `panicMsg` is not known never to return | [`bugs.md`](bugs.md) |
| `§988` | `AXLE_SAMPLE_FILTER` filters nothing in the integration suite | [`tooling.md`](tooling.md) |
| `§989` | Six `control_flow/` samples have no `EXPECTED_EXIT`, so their exit code is not held | [`tooling.md`](tooling.md) |
| `§990` | `axle_fmt::bin_sym` duplicates `BinaryOp::symbol` | [`refactor.md`](refactor.md) |
| `§991` | `use` gives a module and a symbol the same syntax; the reader needs the module list to tell them apart | [`features.md`](features.md) |
| `§992` | `Console::println` duplicates the prelude `println` | [`features.md`](features.md) |
| `§993` | Annotation pages do not say what happens when the annotation is left out | [`features.md`](features.md) |
| `§994` | `s.length` counts code points and `s.byteLength` counts bytes: the short word is the surprising one | [`features.md`](features.md) |
| `§995` | File-level `const` is a synonym of `let` at the same level: remove `const` | [`features.md`](features.md) |
| `§996` | `Random`, `Async`, `Float`, `Char`, `Console` are namespaces dressed as classes | [`features.md`](features.md) |
| `§997` | `i64` has no octal rendering, while `i32` has `toHex`, `toBin` and `toOct` | [`features.md`](features.md) |
| `§998` | Collections name the same act differently: `length` property against `size()` method, and `dispose()` meaning a logical clear | [`features.md`](features.md) |
| `§999` | `ArrayList`, `HashMap`, `HashSet` and `Path` need an import in every file, while `Future` is in the prelude | [`features.md`](features.md) |
| `§1000` | Declarative refinement contracts (`@requires`, `@ensures`, `@non_null_when`) checked by the flow engine | [`features.md`](features.md) |
| `§1001` | An array literal does not coerce into a `T[]` parameter, so `takes([1, 2, 3])` fails while `let t : i32[] = [1, 2, 3]; takes(t);` works | [`features.md`](features.md) |
| `§1002` | Type aliases are not transparent: `type UserId = i64;` builds a one-field struct | [`features.md`](features.md) |
| `§1003` | `@derive` is refused on a `struct`, so value types such as `Vec3`, `Mat4` and `Rect` get no derived `equals` | [`features.md`](features.md) |
| `§1004` | Failure channels and mutation return conventions are not one rule: an index fails four ways, and containers return four kinds of result | [`features.md`](features.md) |
| `§1005` | Several grammars say the same thing differently | [`features.md`](features.md) |
| `§1006` | A `use` is valid only while the last segment of its path is unique in the whole library | [`features.md`](features.md) |
| `§1007` | `mut` on several parameters does not promise exclusive writes, while the name reads as Rust's `&mut` | [`features.md`](features.md) |
| `§1008` | `join()` on a valid thread handle raises a checked exception on the happy path | [`features.md`](features.md) |
| `§1009` | `E0001` is used for eight unrelated diagnostics, so no editor or team can cite one | [`features.md`](features.md) |
| `§1010` | Writing to the console has four entry points for one verb, with no rule for choosing | [`features.md`](features.md) |
| `§1011` | `preserves_caller_locals` keeps the codegen caches across a scalar-argument call without proving that no global reaches a caller local | [`bugs.md`](bugs.md) |
| `§1012` | Four cleanup mechanisms with four scopes: `defer` per block, `finally` per construction, scope destructor, arena rewind | [`refactor.md`](refactor.md) |
| `§1013` | The out-of-memory policy differs by tier | [`bugs.md`](bugs.md) |
| `§1014` | `synchronized` on a `Shared<T>` locks the object's identity, not the type | [`features.md`](features.md) |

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
