# Bugs & correction 🐛

> Un des sept fichiers thématiques du ledger. Les numéros `§N.M` sont des
> **identifiants stables** : ils ne suivent pas l'ordre du document et ne changent
> pas quand une entrée bouge de fichier. La table qui dit dans quel fichier vit
> chaque id est dans [`README.md`](README.md).

*Tout ce qui crashe, corrompt la mémoire ou miscompile — par sévérité décroissante.*

Les entrées sont rangées par famille de défaut ; dans chaque famille, les 🟡
précèdent les 🟢. Les numéros `§N` sont stables et ne se renumérotent jamais.
Une entrée reste ouverte tant que son blocage décrit ci-dessous n'est pas levé
; celle qui est fixée en code se supprime.

| id | Titre | Sévérité | Zone |
|---|---|---|---|
| `§280` | Un handle de tâche abandonné fuit à la recopie par affectation et dans un `Future<T>[]` drainé en partie | 🟡 | sema · handle_flow |
| `§474` | `mut` sur un struct est copié par un constructeur, une cible de `spawn`, un `async fn`, un `extern "C"` ou un argument sans place | 🟡 | sema · paramètres / ABI |
| `§525` | Un paramètre non `mut` prêté à un paramètre `mut` n'est pas lu comme une écriture, et une classe ou un tableau en lecture seule s'écrivent | 🟡 | sema · hir_checks/ownership |
| `§482` | Une libération manuelle conditionnelle fuit sur le chemin qui ne l'exécute pas | 🟡 | sema · drop_insertion |
| `§524` | `mut` est accepté sur un paramètre scalaire ou énum, où il ne change rien | 🟢 | sema · hir_checks/ownership |
| `§526` | Réassigner un paramètre `mut` n'a pas le même effet pour une classe et pour un struct | 🟢 | sema · paramètres |
| `§527` | Une variable de `for … of` ou de ressource de `try` ne peut pas être écrite | 🟢 | sema · loops / try |
| `§108` | Handle dont l'index sort en `i64` garde sa place de registre | 🟢 | sema · drop_insertion / stdlib net |
| `§0.0` | `AsyncDropKind::of_value` rend `None` pour un tableau : résultat écarté sans libération | 🟢 | sema · launch_result / async_drop |
| `§174` | Quatre résultats de `Thread` restent en fuite par choix (tuple, alias, slot de trait, `async fn`) | 🟡 | sema · launch_result |
| `§340` | Deux classes génériques qui se nomment sur leur paramètre sont refusées | 🟢 | sema · instanciation |
| `§281` | Un mot réservé est réservé partout, sans contexte grammatical | 🟢 | front-end · lexer |
| `§344` | Le récepteur fuit quand le résultat en est une projection | 🟢 | sema · drop_insertion |
| `§345` | Supertraits génériques sans arguments de type ; slot de contrat sur une classe générique non lié | 🟢 | sema · traits |
| `§351` | Un nom d'instance est une chaîne que le résolveur doit relire | 🟢 | sema · generics |
| `§354` | Un défaut de trait d'une dépendance dont le corps nomme autre chose que `self`, ses paramètres et leurs membres est refusé | 🟡 | sema · traits |
| `§414` | TLS : tous les échecs indistinguables, timeout négatif non spécifié | 🟢 | tls |
| `§417` | `#[axle_native]` : aucun filet panic → exception devant l'ABI C | 🟢 | stdlib · macros |
| `§433` | L'instanciation générique perd les snapshots d'unwind : les locaux possédés du frame fuient sur le chemin levant des génériques stdlib | 🟡 | sema + codegen · generics × unwind |
| `§435` | Un thread préparé par `Thread::create` et jamais lancé laisse fuir son bloc d'arguments | 🟢 | codegen + runtime · spawn |
| `§468` | Un callee qui rend le binder d'une variante garde les payloads des autres variantes sans les libérer | 🟡 | sema · drop_insertion |
| `§535` | Une valeur tenue derrière un trait n'est jamais libérée | 🟡 | sema · drop_insertion × traits |
| `§536` | Le chemin d'exception laisse une allocation sans libération | 🟡 | sema · drop_insertion × exceptions ; runtime · exception |
| `§537` | Le client HTTP laisse des tampons sans libération | 🟡 | stdlib · net ; sema · drop_insertion |
| `§538` | Une tâche, un lancement ou sa valeur de résultat n'est pas libéré | 🟡 | sema + codegen + runtime · concurrency |
| `§539` | Une chaîne ou un élément partagé avec un conteneur n'est pas libéré | 🟡 | sema · drop_insertion × collections |
| `§540` | Douze échantillons déséquilibrés dont la cause n'est pas classée | 🟡 | à déterminer |
| `§541` | Le codegen recompare la taille d'un tableau à `STACK_ALLOC_BYTES_MAX` au lieu de lire la décision de sema | 🟡 | codegen · alloc |

## Fuites et libérations de mémoire

### §535 — Une valeur tenue derrière un trait n'est jamais libérée 🟡

Un objet, un struct, un enum ou un primitif rangé dans un emplacement typé par un trait (`let s : Shape = new Circle();`, un argument `dyn`, un élément d'un tableau de traits) est alloué — l'objet lui-même, ou la boîte qui porte son `__type_id` — et rien ne le libère à la sortie de portée. C'est la famille la plus large : un programme qui se contente d'un appel dispatché fuit une allocation par valeur.

**Repro** : les 30 échantillons de `tests/samples/compile_pass/` qui portent
`// ALLOC_UNBALANCED: a value held behind a trait is not released`, par exemple
`concurrency/thread_trait_dispatch_polymorphic_workers.axle`, `enums/enum_implements_trait.axle`, `enums/enum_trait_default_inherited.axle`, `generics/dyn_trait_array_class_only.axle`, `generics/dyn_trait_array_param.axle`, `generics/dyn_trait_dispatch.axle`.
Chacun se mesure par `axle build -O 2 --alloc-stats`, puis en lançant le binaire.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/dispatch/shared_trait_destroy.rs` (la fonction de libération par trait existe) ; `hir_passes/memory/drop_insertion/` (aucune libération n'est déposée pour une liaison typée trait qui possède sa valeur) ; la boîte d'un type valeur vient de `hir_builder/expr/dispatch/calls/traits/trait_box/`.

**Garde** : le balayage `every_run_sample_releases_what_it_allocates_or_says_why_not`
(`crates/6-tools/axle_cli/tests/integration/alloc_balanced.rs`). Un échantillon corrigé
qui garde sa marque fait échouer le balayage : la correction retire les marques et
abaisse `UNBALANCED_CEILING` d'autant.

**Sévérité** : 🟡 (fuite sur un chemin correct, jamais une libération fautive).

### §536 — Le chemin d'exception laisse une allocation sans libération 🟡

Un message d'exception lu, relayé ou reconstruit (`e.message` dans un autre `throw`, une vue du message liée à un local, lue dans une lambda), ou une exception levée par une fonction de la stdlib avec un message emprunté, laisse un tampon ou l'objet d'exception sans libération. Les échantillons qui lèvent en boucle fuient une allocation par tour.

**Repro** : les 20 échantillons de `tests/samples/compile_pass/` qui portent
`// ALLOC_UNBALANCED: an exception path leaves an allocation unreleased`, par exemple
`concurrency/async_catch_reads_exception_field.axle`, `concurrency/async_throw_with_a_borrowed_message_then_cancel.axle`, `concurrency/await_all_throws_first.axle`, `concurrency/thread_entry_throws_a_borrowed_message.axle`, `exceptions/catch_rethrows_its_message_in_another_exception.axle`, `exceptions/caught_exception_message_reads_field_zero.axle`.
Chacun se mesure par `axle build -O 2 --alloc-stats`, puis en lançant le binaire.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/memory/exception_message.rs` ; `crates/4-runtime/axle_runtime/src/exception/` (`free.rs`, `native_throw`) ; `crates/3-codegen/axle_codegen/src/hir_codegen/exceptions/caught_object.rs`.

**Garde** : le balayage `every_run_sample_releases_what_it_allocates_or_says_why_not`
(`crates/6-tools/axle_cli/tests/integration/alloc_balanced.rs`). Un échantillon corrigé
qui garde sa marque fait échouer le balayage : la correction retire les marques et
abaisse `UNBALANCED_CEILING` d'autant.

**Sévérité** : 🟡 (fuite sur un chemin correct, jamais une libération fautive).

### §537 — Le client HTTP laisse des tampons sans libération 🟡

Chaque échange du client HTTP (requête construite, réponse lue, corps découpé, redirection, délai) laisse une dizaine de tampons ou plus sans libération. La fuite est dans le code Axle de la stdlib et dans ce que le compilateur émet pour lui, pas dans l'échantillon.

**Repro** : les 16 échantillons de `tests/samples/compile_pass/` qui portent
`// ALLOC_UNBALANCED: the http client leaves buffers unreleased`, par exemple
`net/http_loopback_binary_body.axle`, `net/http_loopback_bodyless_responses.axle`, `net/http_loopback_chunked.axle`, `net/http_loopback_chunked_trailer.axle`, `net/http_loopback_conflicting_length.axle`, `net/http_loopback_content_length.axle`.
Chacun se mesure par `axle build -O 2 --alloc-stats`, puis en lançant le binaire.

**Où** : `crates/5-stdlib/axle_stdlib/axle/` (modules `net` du client HTTP) ; les familles de ce fichier qui touchent les chaînes rangées dans un conteneur et le chemin d'exception y contribuent sans doute.

**Garde** : le balayage `every_run_sample_releases_what_it_allocates_or_says_why_not`
(`crates/6-tools/axle_cli/tests/integration/alloc_balanced.rs`). Un échantillon corrigé
qui garde sa marque fait échouer le balayage : la correction retire les marques et
abaisse `UNBALANCED_CEILING` d'autant.

**Sévérité** : 🟡 (fuite sur un chemin correct, jamais une libération fautive).

### §538 — Une tâche, un lancement ou sa valeur de résultat n'est pas libéré 🟡

Un argument objet remis à un lancement, un résultat de tâche abandonné, annulé ou attendu par `await all`, un `Future` rangé puis abandonné sur un chemin : l'un d'eux reste alloué. Plusieurs échantillons portent un nom qui affirme le contraire (`…_is_released_once`) et comptent pourtant une allocation de plus que de libérations, ce qui demande de vérifier d'abord si le compteur voit la libération faite dans le runtime.

**Repro** : les 26 échantillons de `tests/samples/compile_pass/` qui portent
`// ALLOC_UNBALANCED: a task, a launch or what it resolves to is not released`, par exemple
`concurrency/abandoned_task_result_is_released_once.axle`, `concurrency/arena_across_suspend.axle`, `concurrency/async_await_in_assign_index_target.axle`, `concurrency/async_cancel_releases_owned_frame_field.axle`, `concurrency/await_all_basic.axle`, `concurrency/await_all_boxed_element_with_arena_mark.axle`.
Chacun se mesure par `axle build -O 2 --alloc-stats`, puis en lançant le binaire.

**Où** : `crates/2-sema/axle_sema/src/hir_analyses/memory/launch_result.rs`, `hir_passes/memory/escape/handover/`, `hir_passes/concurrency/async_lowering/` ; `crates/4-runtime/axle_runtime/src/concurrency/result_drop.rs` ; le compteur : `crates/3-codegen/axle_codegen/src/compiler/alloc_stats.rs` (`ALLOC_STATS_REDIRECTS`).

**Garde** : le balayage `every_run_sample_releases_what_it_allocates_or_says_why_not`
(`crates/6-tools/axle_cli/tests/integration/alloc_balanced.rs`). Un échantillon corrigé
qui garde sa marque fait échouer le balayage : la correction retire les marques et
abaisse `UNBALANCED_CEILING` d'autant.

**Sévérité** : 🟡 (fuite sur un chemin correct, jamais une libération fautive).

### §539 — Une chaîne ou un élément partagé avec un conteneur n'est pas libéré 🟡

Une chaîne clé ou élément copiée dans une `HashMap`, un `HashSet` ou une `ArrayList`, un élément lu puis conservé pendant qu'un appel le déplace, un tableau de tableaux ré-aliasé : une des copies reste sans libération.

**Repro** : les 15 échantillons de `tests/samples/compile_pass/` qui portent
`// ALLOC_UNBALANCED: a string or an element shared with a container is not released`, par exemple
`collections/hashmap_string_key_outlives_its_pool.axle`, `memory/element_read_kept_across_a_displacing_call.axle`, `memory/element_read_kept_across_a_loop_that_displaces.axle`, `memory/element_read_kept_for_a_deferred_read.axle`, `memory/owned_class_element_aliased_between_buffers.axle`, `memory/shared_array_element_balanced.axle`.
Chacun se mesure par `axle build -O 2 --alloc-stats`, puis en lançant le binaire.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/memory/string_acquire/`, `hir_passes/memory/drop_insertion/elements/` ; les corps portés des collections dans `crates/5-stdlib/axle_stdlib/axle/`.

**Garde** : le balayage `every_run_sample_releases_what_it_allocates_or_says_why_not`
(`crates/6-tools/axle_cli/tests/integration/alloc_balanced.rs`). Un échantillon corrigé
qui garde sa marque fait échouer le balayage : la correction retire les marques et
abaisse `UNBALANCED_CEILING` d'autant.

**Sévérité** : 🟡 (fuite sur un chemin correct, jamais une libération fautive).

### §540 — Douze échantillons déséquilibrés dont la cause n'est pas classée 🟡

Douze échantillons comptent moins de libérations que d'allocations sans entrer dans une des familles ci-dessus. Chacun est à réduire avant qu'on puisse dire s'il s'agit d'une fuite nouvelle ou d'un cas d'une famille connue.

**Repro** : les 12 échantillons de `tests/samples/compile_pass/` qui portent
`// ALLOC_UNBALANCED: an allocation is not released, cause not yet classified`, par exemple
`collections/upsert_fusion_answers_the_same.axle`, `imports/use_selects_the_module_it_names.axle`, `memory/match_arm_store_abandons_the_handle_on_the_other_path.axle`, `memory/realias_array_of_arrays.axle`, `oop/static_method_across_modules.axle`, `ownership/own_self_keeps_the_user_drop.axle`.
Chacun se mesure par `axle build -O 2 --alloc-stats`, puis en lançant le binaire.

**Où** : à déterminer échantillon par échantillon ; partir de `axle build -O 0 --alloc-stats` puis de `AXLE_OWNERSHIP_AUDIT=1 axle check`.

**Garde** : le balayage `every_run_sample_releases_what_it_allocates_or_says_why_not`
(`crates/6-tools/axle_cli/tests/integration/alloc_balanced.rs`). Un échantillon corrigé
qui garde sa marque fait échouer le balayage : la correction retire les marques et
abaisse `UNBALANCED_CEILING` d'autant.

**Sévérité** : 🟡 (fuite sur un chemin correct, jamais une libération fautive).

### §474 — `mut` sur un struct est copié par un constructeur, une cible de `spawn`, un `async fn`, un `extern "C"` ou un argument sans place

Un paramètre `mut` de type **struct** est l'adresse du stockage de l'appelant : une fonction,
une méthode ou un appel de trait écrit chez l'appelant, `p = S { … }` compris
(`hir_passes/dispatch/param_passing/`, `.claude/docs/memory/ownership/aggregates.md`). Ce qui
reste passe encore par copie, sans diagnostic :

| Forme | Repro | Résultat |
|---|---|---|
| `mut` struct d'un constructeur | `constructor(mut p : P) { p.x = 1; }` puis `new H(a)` | `a.x` inchangé |
| `mut` struct d'une cible de `spawn` | `let t = spawn task(a);` avec `fn task(mut p : P)` | `a.x` inchangé ; la fonction garde la copie à chaque appel, même direct |
| `mut` struct d'un `async fn`, d'un `extern "C"` | idem | copie |
| argument sans place | `bump(make())` | copie cachée, aucune erreur |

**Ce qui bloque** : les constructeurs, cibles de `spawn` et `async fn` ont pour appelants des
sites d'allocation, une tâche et un cadre de coroutine qui possèdent leur copie. Pour le dernier
cas, le refus d'un argument sans place sous un paramètre `mut` suffirait.

**Garde** : un `compile_pass` par forme qui lit l'écriture en code de sortie
(`tests/samples/compile_pass/structs/mut_param_*.axle` pour le struct) ; un `compile_fail` pour
l'argument sans place.

**Sévérité** : 🟡 (écriture perdue en silence, sur des formes plus rares que le struct libre).

**Où** : `crates/2-sema/axle_sema/src/hir_passes/dispatch/param_passing/stamp.rs`
(`passing_of`, `spawn_targets`), `crates/0-base/axle_hir/src/program/model/function_methods.rs`
(`admits_by_address_params`), `.claude/docs/memory/ownership/aggregates.md`.

### §524 — `mut` est accepté sur un paramètre scalaire ou énum, où il ne change rien

```axle
fn inc(mut v : i32) : void { v = v + 1; }
let mut k = 1;
inc(k);              // k vaut toujours 1 : la valeur est un mot, copiée
```

Le passage par valeur est voulu. Ce qui ment est la signature : `mut` promet une écriture chez
l'appelant que rien ne fait, et la doc le disait jusqu'ici d'un scalaire.

**Ce qui bloque** : rien ; refuser le préfixe `mut` sur un paramètre dont le type est un scalaire
ou un énum sans champ, dans `hir_checks/ownership/mutate.rs`, avec un code d'erreur du catalogue.
Un paramètre reste réassignable dans son corps sans `mut` (`lower_param`).

**Garde** : un `compile_fail` ; le CHANGELOG le dit en Breaking.

**Sévérité** : 🟢 (une promesse trompeuse, aucune miscompilation).

### §525 — Un paramètre non `mut` prêté à un paramètre `mut` n'est pas lu comme une écriture, et une classe ou un tableau en lecture seule s'écrivent 🟡

```axle
fn g(mut p : P) : void { p.x = 99; }
fn f(p : P) : void { g(p); }     // écrit chez l'appelant de f, sans `mut` dans la signature de f
fn w_class(c : C) : void { c.n = 99; }    // écrit chez l'appelant
```

L'écriture directe et l'appel `mut self` sur un paramètre **struct** sont refusés (E0283,
`hir_checks/ownership/receiver_mut.rs`) : c'est là que l'écriture se perdait dans une copie. Restent
deux trous du même contrat : passer ce paramètre à un callee qui le déclare `mut` (écriture
transitive), et l'écriture dans un paramètre de classe ou de tableau, qui atteint l'appelant sans
que la signature le dise.

**Ce qui bloque** : le premier demande un bras de plus sur `Call` qui lit l'ownership de chaque
paramètre du callee (`callee_receiver` ne donne que le récepteur). Le second est un choix de
contrat (la règle large a été essayée : 234 sites du corpus et de la stdlib à migrer, y compris
des tampons de sortie `i8[]` et `i32[]`), pas une difficulté technique.

**Garde** : un `compile_fail` par forme, plus le balayage du corpus.

**Sévérité** : 🟡 (un contrat annoncé et contourné).

### §526 — Réassigner un paramètre `mut` n'a pas le même effet pour une classe et pour un struct

```axle
fn rebind(mut c : C) : void { c = new C(); }     // classe : seul le nom local change
fn reset(mut p : P) : void { p = P { x : 0 }; }  // struct : écrit chez l'appelant
```

Un paramètre `mut` de classe est un pointeur passé par valeur : réassigner le nom ne touche pas
l'appelant. Pour un struct, le nom est l'adresse du stockage de l'appelant et `p = …` l'écrit.
Deux sens d'un même `mut` sur une réassignation.

**Ce qui bloque** : une décision : refuser `c = …` sur un paramètre `mut` de classe, ou le
documenter comme la différence entre un objet et une valeur.

**Garde** : un `compile_fail` si refusé, sinon une phrase dans `keywords.md` et un sample qui
fige le comportement.

**Sévérité** : 🟢.

### §527 — Une variable de `for … of` ou de ressource de `try` ne peut pas être écrite

```axle
for q of points { q.x = 5; }   // E0004, et aucun `let mut` à écrire sur q
```

La variable de boucle est immuable parce qu'une écriture dans le nœud phi serait perdue
(`hir_builder/stmt/loops.rs`) ; la raison ne vaut que pour un élément struct. Pour un élément de
classe, `q.x = 5` écrirait l'objet, et seul `q.bump()` (`mut self`) passe. Une ressource de `try`
est un `let` immuable de la même façon.

**Ce qui bloque** : une décision de syntaxe (un marqueur `mut` à la variable de boucle) ou de
règle (n'interdire que l'élément struct).

**Garde** : un `compile_pass` qui écrit un champ d'un élément de classe.

**Sévérité** : 🟢.


### §482 — Une libération manuelle qui ne couvre pas tous les chemins fuit sur ceux qu'elle manque 🟡

Un `drop` retire la libération de portée du binding sur **tous** les chemins. Le treillis de flux
refuse maintenant le `drop` conditionnel d'un local non nullable (`MaybeDropped`, E0506). Restent
les formes que le treillis ne voit pas, et qui fuient en silence :

```axle
fn go(c : bool) : i32 {
    let mut a : i32[] = new i32[20000];
    if (c) { return 1; }       // sortie anticipée avant le drop : a n'est libéré par personne
    drop a;
    return 0;
}
```
- un `return` placé avant le `drop` (la règle « tout binding droppé quelque part doit l'être à
  chaque sortie » refuse trop de programmes valides : les tests écrivent `return 13;` avant leur
  `drop` final) ;
- un `drop` dans une branche qui sort elle-même (`if (c) { drop a; return 0; }`), dont l'état ne
  rejoint pas le join ;
- `share local` et le passage à un consommateur `own` sous condition (`collect_moved_out`,
  `collect_transition_consumed` retiennent le backing quel que soit le chemin).

**Où** : `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/program/collectors.rs`,
`.../drop_insertion/ledger/withheld.rs`, `crates/2-sema/axle_sema/src/hir_checks/ownership/flow/`.

**Docs** : `.claude/docs/sema/transforms/drop-insertion.md` (« Withholdings »),
`.claude/docs/memory/runtime/destructors.md` (« An explicit `drop` »), `docs/src/memory/memory.md`.

**Garde** : un `compile_fail` par forme restante, une fois le refus décidé (le plus propre : faire
libérer à `drop_insertion` le chemin qui n'a pas droppé, ce qui rend la règle inutile).

**Sévérité** : 🟡 (fuite sur une branche, jamais un double free).


### §280 — Un handle de tâche abandonné fuit à la recopie par affectation et dans un `Future<T>[]` drainé en partie 🟡

La libération d'un handle de tâche abandonné lit `Unread::EveryPath`, le dual de
l'ensemble d'E0769, joint par **intersection** : un refus peut reposer sur un chemin
qui abandonne un emprunt, une libération non, puisqu'elle est émise à *chaque* sortie
de portée.

Un handle vit aussi dans un élément de `Future<T>[]`. Un tableau drainé en partie
(`await fs[0]`, `fs[1]` jamais lu) fuit l'élément abandonné : la libération est
enregistrée par local scalaire et la marche ne peut pas nommer un élément du tampon.

La forme copie déclarée (`let h = g;`) est corrigée : une copie transfère le même
handle à un second nom, la réservation suit le propriétaire du handle, et une lecture
par n'importe quel nom solde l'ensemble des alias — un cancel est dû exactement quand
aucun nom ne le lit sur aucun chemin. La cible d'une copie déclarée meurt au plus tard
avec sa source, donc un cancel à la sortie de la source ne trouve aucun nom survivant.
Le recouvrement par affectation (`h = g;`) reste en fuite : les durées de vie des deux
noms n'y sont pas ordonnées, et la réservation est abandonnée plutôt que d'émettre un
cancel sous un nom survivant.

**Où** : `crates/2-sema/axle_sema/src/hir_analyses/shared/handle_flow/flow.rs`
(`Flow::rebind`, `Flow::settle`, `Flow::revive_release`),
`crates/2-sema/axle_sema/src/hir_analyses/shared/handle_flow/walk/alias.rs`,
`crates/2-sema/axle_sema/src/hir_analyses/shared/handle_flow/walk.rs`,
`crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/handles/abandoned.rs`
(`abandoned_future_handles`).

**Docs** : `.claude/docs/concurrency/handle-space.md` (« An abandoned task reads as
consumed »), `.claude/docs/sema/transforms/drop-insertion.md` (« Off-ledger
releases »).

**Repro** : `let fs : Future<i32>[] = [ spawn work(), spawn work() ]; let v = await fs[0];`
puis aucune lecture de `fs[1]` : le HIR n'émet aucun `cancel_future_handle` pour
l'élément abandonné.

**Ce qui bloque** : le registre des libérations est indexé par `LocalId` et
`emit_dec` construit l'opérande depuis ce local. Nommer un élément demande une entrée
par élément (local + index constant) et une instruction par élément, donc une
modification de `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/walk/decl.rs`
et `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/walk/emit_dec.rs`.

**Garde** : `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/handles/abandoned.rs` —
`test_abandoned_handle_copy_with_neither_name_read_is_cancelled_once` (forme copie,
corrigée), `test_abandoned_handle_copy_read_through_one_name_is_not_cancelled`
(contrôle anti-double-libération),
`test_abandoned_handle_partly_drained_array_element_is_not_cancelled` (épingle la
forme restante, à faire virer en cancel par élément).

**Sévérité** : 🟡 fuite (jamais une libération fautive).

**Dépendances** : aucune entrée ouverte ; lié au refus E0769 (`.claude/docs/errors/codes/concurrency.md`).

### §108 — Un handle dont l'index sort en `i64` garde sa place de registre 🟢

```axle
fn ask(sock : Socket, path : string) : Wire ! IOException {
    let inp : SocketInputStream = sock.getInputStream();
    return new Wire(inp.rawHandle(), false);   // l'index survit à `inp`
}
```

**Où** : `crates/0-base/axle_hir/src/naming/handles.rs` (`HANDLE_RAW_INDEX_METHOD`) ;
`crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/program/collectors.rs`
(`collect_handle_index_escapes`) ;
`crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/ledger/release.rs`
(`Withheld::HandleIndexEscaped`).

**Docs** : `.claude/docs/memory/runtime/destructors.md` ; `.claude/docs/memory/tiers/overview.md`
(la place de registre d'un flux) ; `HandleIndexEscaped` est décrit dans
`.claude/docs/sema/transforms/drop-insertion.md` (« Withholdings », point 4).

**Repro** : le bloc ci-dessus. `rawHandle()` rend l'index du registre comme un `i64`,
et rien dans le HIR ne suit un nombre : le `Wire` le lit après la sortie de `ask`.
`drop_insertion` retire donc la libération de `inp` (`Withheld::HandleIndexEscaped`).
La rendre à cet endroit ferait reconstruire deux fois la même `Box` si l'index est
recyclé (SIGSEGV, mesuré sur `net/http_loopback_pipelined_two_messages.axle`).

**Ce qui bloque** : le prix est une place de registre par flux, jamais rendue. Le
`Wire` ne porte qu'un nombre, donc la passe n'a aucun nom à suivre. Le correctif est
que le `Wire` porte la propriété : soit un `Wire` qui prend le flux lui-même (`own
SocketInputStream`) et devient le nom suivi, soit un `i64` typé dont la construction
est un transfert que `moved_out` reconnaît.

La première voie coûte plus qu'il n'y paraît. `Wire` est public (TLS l'utilise aussi)
et ses appelants (`new Wire(inp.rawHandle(), false)`, quatre échantillons réseau)
devraient migrer. Aucun mécanisme ne fait non plus relâcher par le destructeur d'un
objet son champ de type handle-classe : le teardown n'est enregistré que pour un local.

**Garde** : `crates/6-tools/axle_cli/tests/integration/handle_release_hir.rs::test_a_handle_whose_index_is_read_out_is_released_by_nobody`
épingle que `ask`, qui lie deux flux, ne libère que celui de sortie : l'index du flux
d'entrée part dans le `Wire`. Le test compte une libération dans `ask` : deux serait
le défaut (la place rendue sous le lecteur), zéro la sur-correction. Il doit rester
vrai après le correctif, qui est que le teardown du `Wire` libère le flux d'entrée,
épinglé sur le `Wire` et non comme un compte dans `ask`.

**Sévérité** : 🟢 (une place de registre par flux, fuite bornée, jamais de double
libération).

**Dépendances** : aucune.

### §0.0 — `AsyncDropKind::of_value` rend `None` pour un tableau : un résultat écarté fuit 🟢

Un `T[]` rendu par une tâche dont personne ne consomme le résultat, un `Future<T[]>`
écarté et l'élément d'un `join` passent par `AsyncDropKind::of_value`, qui rend `None`
pour un tableau. Un `SpawnResult::Discarded` `T[]` est, lui, libéré par le thunk
(`result_release`) ; restent ouvertes les formes que ce chemin ne couvre pas :
l'`unclaimed_release` d'une tâche, un `Future<T[]>` écarté et un élément de `join`.

**Où** : `crates/0-base/axle_hir/src/program/model/async_drop.rs` (`AsyncDropKind`,
`of_value`, `abi_discriminant`) ; `crates/4-runtime/axle_runtime/src/concurrency/coro/types.rs`
(`ResultDrop`, qui ne porte ni `Array` ni la marche par élément) ;
`crates/4-runtime/axle_runtime/src/concurrency/task/tcb.rs` (`ResultRelease`).

**Docs** : `.claude/docs/concurrency/async-world.md` (« A frame's owned fields are
released on every teardown path, cancel included ») ; `.claude/docs/codegen/lowering/concurrency.md`
(« The teardown descriptor »).

**Repro** : un `Future<i32[]>` issu d'une `async fn` qui rend un `T[]` (`new T[n]`),
jamais attendu : `of_value` ne nomme aucune libération pour son résultat.

**Ce qui bloque** : le discriminant d'ABI `ASYNC_DROP_ARRAY` existe (un thunk par type
d'élément, utilisé par les champs de frame), mais `ResultDrop::from_abi` ne le décode
pas, et il n'y a pas de libération côté résultat : `ResultDrop` ne connaît que
`String`, `Shared` et `Owned`. Il faut y porter la libération par tableau, donc une
variante d'`AsyncDropKind` sérialisée (CONV-005), une montée de
`CURRENT_SCHEMA_VERSION` et la reconstruction des quatre staticlibs. C'est un
changement d'ABI : il attend un go.

**Garde** : `--alloc-stats` ne peut pas être l'oracle — la redirection ne réécrit que le
module utilisateur, donc après correction la libération est faite par le runtime,
non comptée, et le compteur annoncerait une fuite même réparée. Ce qui reste
observable dans le corpus est la moitié « pas de double libération, bonne valeur » ; la
fuite se mesure en RSS sur un gradient de résultats écartés, hors processus.

**Sévérité** : 🟢 (fuite, jamais une libération fautive).

**Dépendances** : aucune entrée ouverte ; le changement d'ABI est à arbitrer, et touche
`CURRENT_SCHEMA_VERSION` (voir `reference.md`, tripwires §14).

### §466 — Un pool de cellules réutilisées fuit ses cellules déplacées : la remise en place d'une grille grandit sans fin 🟡

`DataGrid` (zaffre) réutilise les cellules d'une passe à l'autre : `kept` rend
l'indice d'une cellule inchangée (et retire son slot en écrivant `ids[j] = -1`),
puis `build` recopie `spare[n] = w` et `cells[i] = spare[i]`. L'objet que
`cells[i]` écrasait n'est libéré par personne : la preuve de reclaim d'élément
refuse les deux stores, parce que `w` vient de `fetch`, qui peut rendre
`self.cells[j]` — un `returned_storage` justement `Unproven` — et parce que la
boucle de recopie lit un tableau candidat dans un autre.

Mesuré sur netaudit : RSS passe de 30 Mo à 92 Mo en 60 s (~1,2 Mo/s), inchangé
après le correctif qui libère `Rebuilt.kid` (le producteur par dispatch de trait).

**Où** : `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/elements/reclaim_proof.rs`,
`elements/element_reclaim.rs`, et l'application `vendor/zaffre/src/widgets/datagrid.axle`.

**Repro** : `cargo build` puis lancer netaudit une minute et échantillonner
`/proc/<pid>/status` (`VmRSS`) ; le HIR de `DataGrid.build` ne porte aucun
`reclaim_slot` sur `self.field#19`/`#22` (les deux tableaux de cellules), et un
interposeur `LD_PRELOAD` de `malloc`/`free` attribue les blocs perdus aux tableaux
`new dyn Widget[N]` du pool (il avorte sous préchargement — l'attribution
tient donc au HIR, pas à la mesure).

**Ce qui bloque** : le protocole de réutilisation (« `kept` retire le slot qu'il
rend ») est un fait sur `ids[j] = -1` qu'aucune analyse ne porte. Il faut soit un
fait de move à granularité d'élément (le slot retiré cesse d'être un nom), soit
une annotation de handover sur le couple `kept`/`build` — la preuve actuelle est
par place et par corps, et ne peut pas voir qu'un slot lu dans une boucle a été
rendu.

**Garde** : un sample de la forme exacte (`ALLOC_BALANCED`), plus la mesure RSS
sur netaudit hors corpus.

**Sévérité** : 🟡 (fuite sur un chemin correct ; le programme ne double-libère pas).

### §467 — netaudit s'arrête au bout de 10–30 s : index hors bornes sur une longueur 0, ou SIGSEGV 🟡

Un programme réel (netaudit, `~/Documents/personel/axle-netaudit`) meurt dans
environ une exécution sur deux, entre 10 et 30 s, soit sur
`axle: index 412 out of bounds for length 0`, soit par SIGSEGV sans message.
Le taux est **le même sur le compilateur d'avant ce lot** (4/6 sur des
exécutions de 30 s) et avec la règle des bindings différés désactivée
(3/6) — il ne vient donc d'aucun des correctifs de ce lot, mais il reste un
plantage reproductible d'un programme Axle.

**Où** : non établi. Le message est le contrôle de bornes d'Axle ; une longueur
0 sur un tableau qui devrait être rempli oriente vers une lecture `/proc` qui
rend zéro entrée (course avec le noyau), ou vers un tampon libéré dont l'en-tête
est relu.

**Repro** : `axle build` sur le projet, puis lancer `target/netaudit` une
trentaine de secondes, plusieurs fois.

**Ce qui bloque** : réduire à un sample déterministe — le programme est externe
et dépend de l'état de la machine. Une fois la cause nommée, elle a sa place ici
avec son sample et son `EXPECTED_EXIT`.

**Garde** : aucune tant que la cause n'est pas réduite ; ensuite un sample
`compile_pass` à `EXPECTED_EXIT: 0` qui reproduit la forme de la lecture.

**Sévérité** : 🟡 (arrêt du programme ; pas de corruption silencieuse constatée).

### §468 — Un callee qui rend le binder d'une variante garde les payloads des autres variantes sans les libérer 🟡

`fn pick(s : Slot, other : i64) : Guard { return match s { Slot::A(x) => x, Slot::B(y) => new Guard(other) }; }`
rend le payload de `A` : le callee en prend la possession, et le caller abandonne
l'enum (sa libération est retenue, `store_away` marque le paramètre `Sole`). Quand
le scruté porte la variante `B`, le payload de `B` n'est rendu ni libéré par
personne : le callee ne lie `y` que pour ne pas l'utiliser, et le caller a
renoncé à l'enum.

La même forme sur un enum **local** au corps est corrigée : la sortie ne garde plus
un scruté pour avoir été scruté, et libère l'enum après avoir calculé la valeur
(`exit_retention`, `bindings::borrow_alias`). Reste le scruté **paramètre**.

**Où** : `crates/2-sema/axle_hir_facts/src/ownership/param/store_away/payload_transfer.rs`
(`Keep::Sole` posé dès qu'une arme rend son binder), lu par la libération du
caller dans `drop_insertion` ;
`crates/2-sema/axle_sema/src/hir_passes/memory/payload_binder_move.rs` (le tampon
`binder_owns_payload` ne couvre qu'un local construit par `EnumCtor`).

**Repro** : `pick(Slot::B(new Guard(1)), 2)` en boucle sous `--alloc-stats` : deux
allocations par tour, une libération.

**Ce qui bloque** : le callee doit adopter l'enum que le caller lui abandonne. Trois
pièces, qui doivent lire le même prédicat que `store_away` (« une arme rend son propre
binder ») pour que les deux côtés ne puissent pas diverger :
1. `payload_binder_move` tamponne le binder rendu quand le scruté est ce paramètre ;
2. `drop_insertion` donne au paramètre une liaison d'entrée (comme pour un paramètre
   `own`) et y redirige ses lectures, ce qui dépose le `DropEnumPayload` de sortie et
   fait du scruté un local, que la correction du cas local libère alors ;
3. l'adoption n'a lieu que si le paramètre n'est lu que comme scruté d'un seul
   `match` : une seconde lecture verrait le slot vidé.

**Garde** : un sample `compile_pass` à `EXPECTED_EXIT: 0` et `// ALLOC_BALANCED` sur la
forme paramètre ; `memory/returned_match_releases_the_unmatched_payload.axle` tient la
forme locale.

**Sévérité** : 🟡 (fuite sur un chemin correct ; le sens sûr).

## Concurrence et runtime

### §174 — Quatre résultats de `Thread` restent en fuite par choix (tuple, alias, slot de trait, `async fn`) 🟡

Le résultat `string` d'une entrée de `Thread` est désormais libéré par le worker :
`returns_owned_string` reconnaît un paramètre `own : string` rendu tel quel, donc
l'entrée qui rend à l'appelant le tampon qu'il a transféré est prouvée, et le
thunk le libère par `AsyncDropKind::String`. Les autres formes nommées étaient
déjà couvertes : `T[]`, struct à destructeur, classe handle et objet possédé
rendu par un paramètre `own` (`HirSpawn::result_release`).

Quatre formes restent laissées en fuite **délibérément**, car une libération
fautive serait un double free (`handles::release` reconstruit un `Box`) :

- un tuple à champs possédés (aucune arm de `release_of`, `AsyncDropKind::of_value` rend `None`) ;
- un retour d'alias `return p;` depuis une entrée dont rien ne prouve la
propriété (provenance `Unproven`) ;
- une entrée par slot de trait ou valeur de fonction (pas de propriétaire unique résolu, E0748) ;
- une entrée `async fn` (`CoroCreate` que `launched_hands_over` refuse).

**Où** : `crates/2-sema/axle_sema/src/hir_analyses/memory/launch_result/proofs.rs`
(`CalleeVerdicts`, `call_hands_over`) ;
`crates/2-sema/axle_sema/src/hir_analyses/memory/thread_result_release.rs` ;
`crates/2-sema/axle_sema/src/hir_passes/memory/escape/handover/fate.rs`
(`thread_result_walk`).

**Docs** : `.claude/docs/concurrency/thread-world.md` (le résultat d'une entrée de
`Thread`) ; `.claude/docs/sema/analyses/lowering-stamps.md` (`HirSpawn::result_release`).

**Repro** : une entrée de `Thread` qui rend un tuple à champs possédés, un alias
`return p;`, une entrée atteinte par slot de trait, ou une `async fn` : personne
ne libère le résultat.

**Ce qui bloque** : chaque forme demande le fait de provenance qui manque —
l'arm de `release_of` pour le tuple, une preuve de propriété unique pour l'alias
et le slot de trait, et la preuve de cession pour un `CoroCreate` — et chacun va
dans le sens anti-conservateur s'il est faux : il libère un stockage que
l'appelant détient encore.

**Garde** : pas de marqueur `ALLOC_BALANCED`, car le slot du handle est minté et
rendu dans la staticlib que le compteur ne voit pas. Tests existants :
`crates/2-sema/axle_sema/src/hir_passes/memory/escape/handover/tests.rs::test_handover_thread_handle_result_is_walked_by_the_worker`
et
`crates/6-tools/axle_cli/tests/integration/launch_result_ir.rs::test_a_thread_handle_result_is_released_by_its_worker`.
Le résultat `string` est tenu par
`launch_result_ir.rs::test_a_thread_string_result_is_freed_by_its_worker`, sous
les deux échantillons `thread_result_string_is_released.axle` et
`thread_entry_forwarding_its_own_string_is_released_by_the_worker.axle`.

**Résidu assumé** : l'appel de libération est émis sans poll d'exception post-appel,
comme `dtor::emit`, car le shim `__release` est documenté comme ne levant jamais.

**Sévérité** : 🟡 (fuite, jamais une libération fautive).

**Dépendances** : `§165` (handle de tâche = `i64` nu).

## Sema, checks et diagnostics

### §340 — Deux classes génériques qui se nomment sur leur paramètre sont refusées 🟢

Quand `List<T>` nomme `ListIterator<T>` et que `ListIterator<T>` nomme `List<T>`,
celle qui est déclarée la première lit l'autre comme une réservation : sema refuse
avec E0001 (`class … is not generic`). Le refus est net, sans module invalide.

**Ce que ça empêche** : `list.iterator()` à la Java, qui rend un objet `Iterator<T>`
(`ArrayListIterator<T>` nommé depuis `ArrayList<T>`). Le protocole d'itération des
collections passe par un curseur entier (`nextSlot` / `elementAt`) à cause de cela.

**Où** : `crates/2-sema/axle_sema/src/hir_builder/stdlib_class/` (`synthesize.rs`, `instantiate/`).

**Docs** : `.claude/docs/sema/typing/traits-and-generics/generics.md` (« Limits / Uncabled »).

**Repro** :

```axle
class List<T> {
    items : T[];

    constructor(items : T[]) {
        self.items = items;
    }

    pub fn iterator(self) : ListIterator<T> {
        return new ListIterator<T>(self);
    }
}

class ListIterator<T> {
    list : List<T>;

    constructor(list : List<T>) {
        self.list = list;
    }
}

fn main() : i32 {
    return 0;
}
```

**Ce qui bloque** : l'instance abstraite de chaque classe ne peut être complétée qu'une
fois les deux classes abaissées, alors que sema la coupe à partir de membres qui ne le
sont pas encore.

**Garde** : `tests/samples/compile_fail/generics/mutual_generic_cycle.axle` (le repro
ci-dessus, attente E0001, le diagnostic que `generics.md` donne pour ce refus) ; après
correction il devient un `compile_pass` de sortie 0, suivi de `ArrayList.iterator()`
dans le stdlib.

**Sévérité** : 🟢 (surface refusée avec un diagnostic, aucune corruption).

**Dépendances** : bloque la forme `iterator()` de l'itération des collections.

### §281 — Un mot réservé est réservé partout, sans contexte grammatical 🟢

**Où** : `crates/1-frontend/axle_lexer/src/keywords.rs` (`KEYWORDS`) ;
`crates/1-frontend/axle_lexer/src/token.rs` (les variantes `#[token(…)]`) ;
`crates/1-frontend/axle_parser/src/parser/tests.rs`
(`test_expect_identifier_accepts_contextual_keywords_with_lexer_spelling`, qui montre
que quelques mots sont déjà acceptés comme identifiants à des places précises).

**Docs** : `.claude/docs/language.md` (la surface) ; `docs/src/` (les pages qui nomment
les mots).

**Repro** : `of`, `type`, `drop` sont refusés comme identifiants dès le
lexer (`KEYWORDS`, chaque mot est un jeton propre, jamais `Identifier`), alors que la
grammaire ne réclame pas chacun à toutes ces places. `let of : i32 = 1;` est refusé au
parse (« expected an identifier, found `of` »).

**Ce qui bloque** : chaque retrait de `KEYWORDS` doit être justifié production par
production dans la grammaire : aucun retrait n'est sûr sans cette relecture. C'est un
changement de syntaxe visible (CONV-035 : `docs/` et CHANGELOG s'y rattachent).

**Garde** : un mot réservé qui n'apparaît dans aucune production de la grammaire qui le
refuse, à écrire.

**Sévérité** : 🟢 (qualité de la surface, aucune faute de compilation ni de mémoire).

**Dépendances** : `§252` (mot réservé partout, diagnostic muet).

## Conventions

### §344 — Le récepteur fuit quand le résultat est une projection de lui 🟢

Une fonction qui rend le résultat d'un accesseur appelé sur un local qui meurt
(`fn grab() : i32[] { let h : Holder = make(4); return h.take(); }`, avec
`take(self) : i32[] { return self.buf; }`) laisse le tampon sans propriétaire : `grab`
garde `h` en vie parce que le résultat pointe dedans, donc le tampon n'est pas libéré avec
lui ; et l'appelant reçoit un résultat classé emprunté, qu'il ne libère pas non plus.

Les formes où l'accesseur est consommé dans la portée du récepteur sont équilibrées
(`let b = h.take(); return b[0];`, `return h.take()[0];`) : le tampon part avec `h`.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/walk/exit_retention.rs`
(ce que la sortie garde en vie), le résumé de retour de la fonction
(`hir_analyses/shared/return_summary.rs`).

**Docs** : `.claude/docs/sema/transforms/drop-insertion.md`.

**Repro** : `grab()` ci-dessus appelée cent fois sous `axle build -O 0 --alloc-stats` :
cent allocations, zéro libération ; la valeur lue est correcte.

**Ce qui bloque** : une décision de langage avant le code. Rendre une vue dans un local
qui meurt est exactement ce que **E0513** refuse pour une liaison empruntée ; la relation
d'atteinte du kernel sait maintenant que le résultat pointe dans `h`. Deux issues : refuser
la forme (E0513, changement cassant, à annoncer), ou transférer le champ (le résumé de
`grab` devient « rend un possédé », `h` est libéré sans son champ), ce qui n'est sûr que
si la classe n'a pas de destructeur qui lit ce champ.

**Garde** : un échantillon de la forme `grab`, `compile_fail` ou équilibré selon l'issue.

**Sévérité** : 🟢 (fuite, jamais une libération fautive).

**Dépendances** : aucune.

### §345 — Les supertraits génériques n'ont pas d'arguments de type 🟢

Une arête de supertrait ne porte pas d'arguments de type, et un slot de contrat qui nomme
une classe générique sur le paramètre du trait n'est pas lié.

**Où** : `crates/2-sema/axle_sema/src/hir_checks/traits/` (`edge_arity.rs`,
`trait_conformance.rs`).

**Docs** : `.claude/docs/sema/typing/traits-and-generics/traits.md` (« Limits »).

**Repro** : l'arête `extends` n'enregistre aucun argument, donc une implémentation
fausse passe `axle check` :

```axle
trait Source<T> { fn pull(self) : T; }
trait Named<T> : Source<T> { fn name(self) : i32; }
class S : Named<i32> {
    pub fn pull(self) : string { return "x"; }   // devrait être i32
    pub fn name(self) : i32 { return 2; }
}
fn main() : i32 { return 0; }
```

Le second défaut — un slot qui nomme une classe générique sur le paramètre du trait,
`trait Source<T> { fn items(self) : ArrayList<T>; }` — est refusé aujourd'hui par
E0014 (`Undefined type: T`) à la déclaration du trait.

**Ce qui bloque** : `edge_args_of` n'existe que pour les listes de traits d'une classe,
pas pour `extends`.

**Garde** : à écrire — un `compile_pass` du repro, et un `compile_fail` pour un argument
de supertrait de mauvaise arité.

**Sévérité** : 🟢 (surface refusée ou non liée, pas de corruption).

**Dépendances** : aucune.

### §351 — Un nom d'instance est une chaîne que le résolveur doit relire 🟢

Une occurrence imbriquée (`Shared<Model<i32>>`, `Model<i32>[]`) est réécrite en nom
d'instance par `instantiate_nested_generics`, puis `ResolveCtx::resolve` cherche ce nom dans la
table de noms de la crate. La fragilité est cet aller-retour par une chaîne : tout fait
mémoïsé pour le programme entier dont la projection par crate n'est inscrite que sur le
chemin de création rouvre le défaut, et il apparaît comme un E0014 sur un type bien écrit.

**Où** : `crates/2-sema/axle_sema/src/hir_builder/types/mod.rs` (`instantiate_nested_generics`,
`named_instance`), `crates/2-sema/axle_sema/src/hir_builder/ctx/generics.rs` (`cached_instance`,
`remember_instance`), `crates/2-sema/axle_sema/src/hir_builder/stdlib_class/instantiate/build.rs`,
`crates/2-sema/axle_sema/src/hir_builder/tables/names.rs` (`bind_instance_name`).

**Docs** : `.claude/docs/sema/lowering/stdlib-class-synthesis.md` (« Generic instantiation »).

**Repro** : la matrice de `crates/2-sema/axle_sema/src/tests/workspace.rs` (forme × forme d'imbrication × dépendance directe,
transitive ou stdlib).

**Ce qui bloque** : la bonne conception porte le `HirType` résolu à travers
`instantiate_nested_generics` au lieu de le réécrire en nom ; le cache et la table de noms
sont aujourd'hui tenus ensemble par une seule porte (`cached_instance` / `remember_instance`)
et un échec bruyant (E0001), pas supprimés.

**Garde** : `test_named_instance_unregistered_name_reports_internal_error` et la matrice.

**Sévérité** : 🟢 (aucun programme valide n'est refusé aujourd'hui).

### §354 — Un défaut de trait d'une dépendance est refusé tant que son corps nomme autre chose que `self`, ses paramètres et leurs membres 🟡

Le défaut d'un trait déclaré par une crate dépendante est greffé sur l'implémenteur
de la crate qui dépend, mais son corps est abaissé dans l'espace de noms de cette
dernière : seul un corps de littéraux, de `self`, de paramètres et de membres
atteints par eux est porté (`BodyShape`). Tout autre corps (appel d'une fonction libre
de la crate du trait, type écrit par nom, `let`, boucle `for`) et tout trait générique
sont refusés par E0026 `trait_default_not_carried`. Deux autres formes restent sans
greffe : une instance de classe générique qui omet un défaut (jugée par son gabarit, sa
rangée de dispatch reste courte), et une classe écrite avant le `use` qui importe le
trait (la passe 1 marche dans l'ordre source ; E0026 `trait_default_unavailable`).

**Où** : `crates/2-sema/axle_sema/src/hir_builder/type_def/trait_default_carry.rs`,
`.../type_def/trait_source.rs`,
`crates/2-sema/axle_sema/src/hir_checks/traits/trait_conformance.rs`.

**Docs** : `.claude/docs/sema/typing/traits-and-generics/traits.md` (Limits).

**Repro** : une dépendance `pub trait W { fn m(self) : i32; fn f(self) : i32 { return helper(); } }`
avec `pub fn helper() : i32 { return 3; }`, et un `class C : W { pub fn
m(self) : i32 { return 1; } }` dans
l'application : E0026 sur `C`.

**Ce qui bloque** : abaisser le corps dans l'espace de noms de la crate qui déclare le trait.
La vue locale de `IdTable` est vidée entre deux crates (`clear_crate_view`) et n'a aucune
porte pour la mettre de côté puis la rétablir le temps d'un corps ; sans elle, un nom du
corps se lit dans la mauvaise crate (capture), d'où le refus plutôt que l'abaissement.

**Garde** : `test_dependency_default_naming_a_free_function_is_refused_not_dropped` et
`test_generic_dependency_trait_default_is_refused_with_its_reason`
(`crates/2-sema/axle_sema/src/tests/workspace_traits.rs`).

**Sévérité** : 🟡 (un défaut riche d'une bibliothèque doit être réécrit dans l'implémenteur).

## Codegen — caches, IR et émission

### §541 — Le codegen recompare la taille d'un tableau à `STACK_ALLOC_BYTES_MAX` au lieu de lire la décision de sema 🟡

`try_stack_alloc_buffer` calcule `elem_size * count` et le compare lui-même à
`STACK_ALLOC_BYTES_MAX` pour décider si le tampon d'un `new T[k]` va sur la pile.
Le seuil est bien la constante partagée de `axle_common::limits`, mais le **test**
est refait dans le codegen : c'est une décision de forme dérivée deux fois
(CONV-001), et les deux côtés divergeront le jour où `alloc_routing` ajoutera une
condition que le codegen ne connaît pas (un tableau confiné mais partagé avec un
lancement, par exemple).

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/aggregates/array/alloc.rs`
(`try_stack_alloc_buffer`) ; la décision de sema est dans
`crates/2-sema/axle_sema/src/hir_analyses/memory/alloc_routing/strategy.rs`
(`decide_new_array`).

**Docs** : `.claude/docs/memory/tiers/stack.md` et
`.claude/docs/codegen/lowering/memory/allocation.md` le disent dans leur table des limites.

**Ce qui bloque** : rien. Le verdict de pile est à porter par la stratégie que
`alloc_routing` estampille déjà sur le nœud ; le codegen la lit et ne recalcule pas.

**Garde** : le lint `hir-fact-call-in-codegen` étendu à la comparaison d'une taille
dérivée à une constante de `limits`, ou un test d'IR où sema refuse la pile pour un
tableau sous le seuil.

**Sévérité** : 🟡 (aucun mauvais code aujourd'hui ; une dérive silencieuse en attente).

## Stdlib, runtime et surface

## #glm — audit GLM (2026-11-01)

*Passe d'audit menée en dehors des campagnes précédentes. Les entrées dont le
mécanisme a été **vérifié** — code relu et, quand il se reproduit, repro rejoué
sur `target/release/axle.exe` — ont été promues dans le corps du fichier, à leur
famille, en gardant leur `§`. Restent ici celles dont le mécanisme n'a pas été
rejoué.*

## #glm — audit GLM, passe 2 (2026-11-01)

*Même convention : les entrées vérifiées depuis ont rejoint le corps du fichier
et gardent leur `§` ; restent ici les findings dont le mécanisme n'a pas été
rejoué.*

### §414 — TLS : tous les échecs indistinguables, timeout négatif non spécifié 🟢

Un certificat invalide, un timeout de handshake, un reset réseau et un handle
inconnu répondent tous `TLS_ERROR = -1`, la seule distinction étant le texte
de `tlsLastError()` (256 octets, tronqué) — distinguer « certificat expiré »
(non retryable) de « timeout » (retryable) impose de parser un message en
anglais. Par ailleurs un `timeoutMillis` négatif est traité comme « 0 = attente
infinie » sans être documenté.

**Où** : `crates/5-stdlib/axle_tls/src/lib.rs` (les retours `TLS_ERROR`), `axle_tls/src/stream.rs` (`timeout_millis > 0`), surface `axle/net/tls.axle`.

**Docs** : `.claude/docs/stdlib/net.md`.

**Ce qui bloque** : la classification d'erreur demande une énumération de
retour nouvelle (un second canal : code structuré + message), donc un
changement d'ABI du shim — à arbitrer comme §0.0.

**Garde** : un test du shim qui distingue au moins « certificat » de
« timeout » sans lire le message.

**Sévérité** : 🟢 (diagnostic dégradé, timeout non documenté).

**Dépendances** : le même shim, autre code de retour.

### §417 — `#[axle_native]` : aucun filet panic → exception devant l'ABI C 🟢

Le proc-macro fait exactement `#[no_mangle] pub extern "C" #sig #block` : aucun
`catch_unwind`, aucune conversion panic → `AxleException`. Tout `unwrap`,
index hors bornes ou arithmétique checked qui paniquerait dans l'un des ~150
shims avorte le processus au lieu de lever l'exception déclarée. La doc
d'exit de `channels.rs` promet « never a panic » sans filet qui l'exige ;
aucun panic atteignable n'a été trouvé dans les shims visités, mais rien
n'empêche d'en introduire un à la prochaine PR — le macro est l'endroit où un
filet coûte zéro appelant.

**Où** : `crates/5-stdlib/axle_stdlib_macros/src/lib.rs` (l'expansion du macro).

**Docs** : `.claude/docs/stdlib/surface-convention.md`.

**Ce qui bloque** : un `catch_unwind` au macro demande de décider du code
d'exception représentant « défaut interne du shim » (une classe dédiée ou
l'exception générique) et de son coût sur les chemins chauds — c'est un choix
de surface, pas un correctif local.

**Garde** : un test du macro : un shim qui panique lève l'exception dédiée au
lieu d'avorter.

**Sévérité** : 🟢 (durcissement — classe ouverte, aucun panic vivant trouvé).

**Dépendances** : §418 (l'autre garde manquante de la même frontière).

## #glm — audit GLM, passe 3 (2026-11-01)

*Les probes ouverts par la passe 2 sont tranchés ici : le probe 1 est le poll
absent d'un natif sans `!`
(corrigé depuis), le probe 2 est clos sans finding (la promesse de couverture de
`HandleOrigins::minters` est tenue — les formes Index/TupleInit/Ternary/Match
sont parcourues à toute profondeur), les probes 3 et 4 sont le double free du
binder (corrigé depuis) et le cast `Nullable as ptr`.
Ces trois-là, rejoués, ont rejoint le corps du fichier ; restent ici les deux
findings d'overload et le reste de la passe.*

## #glm — audit GLM, passe 4 (2026-11-01)

*Quatre agents en fins-fonds : async_lowering + auto_vectorize lus intégralement,
les idioms géants, les fins-fonds codegen jamais balayées, et le contrat
sema↔codegen à l'échelle des 18 faits estampés (la table vit en §457 dans
`reference.md`). Les probes de la passe 3 sont fermés : le double-free candidat
du break-à-travers-deux-try est falsifié (cycle `caught_exception_owners`
propre), le champ vectoriel de classe est capé par `claimable_align`,
la réassociation entière des réductions est exacte (langage
wrapping).*

### §433 — L'instanciation générique perd les snapshots d'unwind : les locaux possédés du frame fuient sur le chemin levant des génériques stdlib 🟡

Le champ `unwind_cleanups` est porté sur le nœud précisément parce qu'une table
clé par id ne survit pas à la monomorphisation — le doc de `CallEffect`
l'énonce comme une fuite de tous les locaux possédés du frame. Mais le portage
sur le nœud ne survit pas à la frontière métadonnées : `CallSiteFacts` est
`#[serde(skip)]`, donc le corps exporté du build stdlib perd les snapshots.
Dans le programme utilisateur, `drop_insertion` fait `if f.carried_body
{ continue; }` et aucun autre écrivain de `set_node_unwind_cleanups` n'existe.
Le lecteur — l'arête d'unwind de codegen (`effect.unwind_replay()`) — lit donc
`NOTHING_TO_REPLAY` sur chaque appel levant d'une méthode instanciée de
`HashMap` / `ArrayList` / `HashSet` : les locaux possédés du frame de
l'instance fuient sur le chemin levant. C'est la fuite exacte que la conception
du champ était censée rendre impossible.

**Où** : `crates/0-base/axle_hir/src/expr/call_effect.rs` (le `#[serde(skip)]`), `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/driver.rs` (`carried_body` refusé), `crates/5-stdlib/axle_stdlib/build_modules/metadata.rs` (l'export).

**Docs** : `.claude/docs/sema/transforms/drop-insertion.md`,
`.claude/docs/codegen/lowering/exceptions.md`.

**Repro** : une méthode générique stdlib dont un appel intérieur est un site
levant avec un local possédé au point de l'appel (un temp string vivant à
travers un appel qui lève, ou une faute de bornes traitée comme site levant par
`axle_hir_facts::cfg::unwind`), instanciée, appelée dans un `try` — sous
`--alloc-stats` en boucle, le chemin levant fuit.

**État vérifié** : latent. Dans `ArrayList`, `HashMap` et `HashSet`, les seules levées
sont quatre `throw` écrits en tête de méthode (`elementAtChecked`, `replace`, `removeAt`),
avant tout local possédé, et un `throw` porte ses niveaux retenus sur l'instruction, qui
se sérialise. Aucune méthode générique portée n'appelle aujourd'hui une fonction levante
avec un local possédé vivant : la fuite attend la première qui le fera.

**Ce qui bloque** : soit retirer le `skip` sur `unwind_cleanups` (les
statements se sérialisent déjà — les drops du chemin normal voyagent, eux),
soit faire re-stamper `unwind_stamp` sur les `carried_body` (le snapshot est
fonction du corps, déjà final dans l'instance). La visibilité runtime dépend
d'un site levant à locaux possédés dans un corps porté — probable via les
fautes de bornes, à confirmer par exécution.

**Garde** : un test « instance d'une classe générique, appel levant dans la
méthode, local possédé au site » comparant le replay de l'original et de
l'instance.

**Sévérité** : 🟡 (fuite sur le chemin levant, jamais une libération fautive).

**Dépendances** : aucune.

### §435 — Un thread préparé par `Thread::create` et jamais lancé laisse fuir son bloc d'arguments 🟢

Un launch que sa porte refuse rend ce qu'il avait remis : chaque porte reçoit la
fonction de reprise du bloc qu'elle publie et l'appelle avant de lever
(`LaunchReclaim::refuse`), y compris au `run()` d'un thread préparé. Reste le thread
préparé par `Thread::create` dont `run()` n'est jamais appelé : son entrée est jetée avec
la table à la fin du thread qui l'a rangée, et le bloc et les arguments remis (un
compteur `Shared` relevé, une valeur transférée) fuient.

**Où** : `crates/4-runtime/axle_runtime/src/concurrency/task/table.rs`
(`UnstartedThread`), `crates/4-runtime/axle_runtime/src/concurrency/thread/os_pair.rs`
(`axle_thread_create`).

**Docs** : `.claude/docs/codegen/lowering/concurrency.md` (« A launch the door refuses »).

**Repro** : `let t = Thread::create(worker, sharedObj);` sans `t.run()`, en boucle dans un
thread de travail qui se termine : l'objet garde un compteur relevé et le bloc n'est
jamais rendu.

**Ce qui bloque** : décider où la reprise tourne. Elle exécute des destructeurs du
programme ; à la destruction de la table d'un thread, l'état que ces destructeurs lisent
(table de tâches, arène, cellules par thread) est en cours de démontage. Le bon point est
la sortie de portée du handle `Thread` non lancé, côté sema, comme pour un handle de
tâche abandonné (§280).

**Garde** : un test du runtime qui range un thread, ne le lance pas, et compte l'appel de
la reprise à l'endroit retenu.

**Sévérité** : 🟢 (fuite, jamais une libération fautive).

**Dépendances** : §280 (le handle abandonné), §174.

## Preuves et contexte

*Relevé du 2026-10-24, sur `target/debug/axle.exe` reconstruit après la refonte de
sema et de codegen. Une entrée ci-dessus n'est ouverte que si une ligne de ce tableau
la confirme ; un chemin cité plus haut a été remis à jour contre l'arbre.*

### Verdict par entrée

| id | Verdict | Preuve |
|---|---|---|
| `§280` | ouvert, copie déclarée corrigée | `let g = spawn work(); let h = g;` émet désormais un `cancel_future_handle` sur le propriétaire (`Flow::rebind`, `Flow::revive_release`, `walk/alias.rs` ; gardes `test_abandoned_handle_copy_*` dans `handles/abandoned.rs`). Restent ouverts : l'affectation `h = g;` (durées de vie non ordonnées) et `let fs : Future<i32>[] = [ spawn work(), spawn work() ]; await fs[0];`, qui n'émet aucun cancel pour `fs[1]` — la libération est indexée par `LocalId`, donc pas d'élément. |
| `§108` | ouvert | `HANDLE_RAW_INDEX_METHOD = "rawHandle"` (`naming/handles.rs:50`) ; `collect_handle_index_escapes` (`program/collectors.rs:86`) ; garde `handle_release_hir.rs::test_a_handle_whose_index_is_read_out_is_released_by_nobody` présente. |
| `§0.0` | ouvert | `ResultDrop` ne porte que `None`, `String`, `Shared`, `Owned` (`coro/types.rs:40-52`), et sa doc dit qu'un tableau ne libère rien ; `SlotDrop::from_abi` décode `ASYNC_DROP_ARRAY` pour un champ de frame seulement. |
| `§174` | ouvert | `launch_result/proofs.rs`, `handover/fate.rs::thread_result_walk` (l. 93) présents ; les trois tests cités existent (`handover/tests.rs`, `launch_result_ir.rs` ×2) ; les deux échantillons de résultat `string` existent sous `tests/samples/compile_pass/memory/`. |
| `§340` | ouvert | `axle check` sur le repro : `E0001 class ListIterator is not generic`. Garde `compile_fail/generics/mutual_generic_cycle.axle` ajoutée. |
| `§281` | ouvert | `KEYWORDS` contient `type`, `drop`, `malloc`, `free` (`keywords.rs:31,61,63,64`) et `of` (l. 87) ; `let of : i32 = 1;` : « expected an identifier, found `of` ». |
| `§344` | ouvert, non rejoué | La passe n'a pas de notion de résultat-projection (`own_arg_temps.rs` : un champ lu « nomme un stockage que son conteneur possède », test `test_owes_release_refuses_a_field_projection`). Mon essai (`take()` suivi de `drop b`) double-libère parce que `h` libère déjà le tampon : il ne reproduit pas la fuite du receveur. |
| `§345` | ouvert, repro remplacé | `trait Named<T> : Source<T>` avec `pull(self) : string` pour `Named<i32>` : `✓ Check successful`. Le slot `ArrayList<T>` dans un trait est refusé par E0014 à la déclaration. |
| `§351` | ouvert | `instantiate_nested_generics` → `named_instance(ctx, pretty: String, …)` (`types/mod.rs:163,205`) ; le test `test_named_instance_unregistered_name_reports_internal_error` existe (`types/tests.rs:92`). |
| `§354` | ouvert | `trait_default_not_carried` (`error/msg/oop.rs:111`, raisons `carry_reason::*`) ; `trait_default_carry.rs` ; les deux tests cités existent (`src/tests/workspace_traits.rs`). |

### Contexte des déplacements

La passe `drop_insertion` est rangée par responsabilité (`program/`, `ledger/`,
`bindings/`, `walk/`, `reclaim/`, `fields/`, `handles/`, `elements/`, `unwind/`). Les
chemins que cette page a cités avant le 2026-10-24 se lisent ainsi :

| Ancien chemin (`drop_insertion/…`) | Chemin actuel |
|---|---|
| `future_handle.rs` | `handles/abandoned.rs` |
| `collectors.rs`, `owned_object.rs` | `program/collectors.rs`, `program/owned_object.rs` |
| `release.rs` | `ledger/release.rs` |
| `own_params.rs` | `bindings/own_params.rs` |
| `handle_decl.rs` | `walk/decl.rs` |
| `elem_ownership.rs`, `fresh_arrays.rs` | `elements/elem_ownership.rs`, `elements/fresh_arrays.rs` |
| `field_store.rs`, `field_plan.rs` | `fields/field_store.rs`, `fields/field_plan.rs` |

Les tests de workspace de sema vivent sous `crates/2-sema/axle_sema/src/tests/`
(`workspace.rs`, `workspace_traits.rs`), pas sous un `tests/` à la racine.

### §515 — Un type valeur ne se partage pas : `share a` sur un struct est la porte voulue, et elle ne marche pas

`share a`, `share P { … }` et `Shared<P>` sur un struct, un enum, un enum à payload ou un nullable
de struct sont acceptés par `axle check`, puis `axle build` échoue : `Internal codegen error:
Shared::wrap source: expected a pointer SSA value, got %T.P = type { i32, i32 } — sema invariant
violated`. Le codegen suppose une classe (un pointeur d'objet) ; un struct est un agrégat en ligne.
Une erreur interne atteint l'utilisateur, ce que la règle « les erreurs sont des données »
interdit, et `axle check` ne la voit qu'avec `--deep`.

C'est aussi **le seul moyen prévu** de partager un struct : un struct n'a qu'un propriétaire
(`§507`), et `share a` est la porte vers plusieurs.

**Décision** :
1. **Tout de suite**, sema refuse `share` et `Shared<V>` sur un type valeur avec une erreur dédiée
   (c'est la partie fermée par les commits de synchronisation de `check` et `build`).
2. **Ensuite**, on l'implémente : `share a` déplace le struct dans un bloc partagé (en-tête de
   refcount + les octets en ligne), sans copie ; `s.x` lit et écrit à travers le handle ; à zéro,
   le destructeur synthétisé du struct tourne sur l'adresse du payload (`StackDtor` existe déjà),
   puis le bloc est libéré. Comme une classe, le payload n'est pas synchronisé : c'est
   `synchronized` qui protège.

**Ce qui reste ouvert** : `unshare` rend `S | null`, et un struct qui possède une ressource ne peut
pas être nullable (`E0001`, voir `types.md`) : sa forme de retour est à décider.

**Repro** :
```axle
struct P { x : i32; y : i32; }
fn main() : i32 {
    let s = share P { x: 1, y: 2 };
    return s.x;
}
```
`axle check` réussit, `axle build` → erreur interne de codegen (jusqu'au refus).

**Garde** : un `compile_fail` par genre de type valeur tant que le refus est la réponse ; ensuite un
`compile_pass` qui partage un struct, écrit par un handle et lit par l'autre.

**Où** : `crates/3-codegen/axle_codegen/src/hir_codegen/` (`Shared::wrap`, `ShareOwned`),
`crates/2-sema/axle_sema/src/hir_builder/expr/mem/` (le verbe `share`).
**Taille** : S pour le refus, M pour l'implémentation. **Sévérité** : 🟡.
**Dépendances** : §507.
