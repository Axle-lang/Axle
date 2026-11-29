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
| `§836` | Une `async fn` annulée fuit une valeur que libère un drapeau de libération | 🟢 | sema · async_lowering ; codegen + runtime · descripteur de frame |
| `§862` | Un champ tableau dont la valeur entre une fois dans un littéral de struct ne libère plus jamais ce qu'un stockage déplace | 🟡 | sema · drop_insertion (plan de champ) |
| `§841` | Une valeur rangée après coup dans un champ qu'un littéral de struct porte reste parfois sans libération | 🟢 | sema · drop_insertion |
| `§842` | La charge d'un champ enum d'un struct n'est jamais libérée | 🟢 | sema · drop_insertion (plan de champ) × synth_dtor |
| `§843` | L'environnement d'une fermeture passée directement en argument n'est jamais libéré en `-O 0` | 🟢 | sema · escape × drop_insertion (fermetures) |
| `§580` | Une fonction native qui remplit un tampon n'est tenue à `mut` que par sa déclaration | 🟢 | stdlib · déclarations natives |
| `§581` | `tests/programs/taskman` ne compile plus depuis le retrait de `malloc` | 🟢 | tests · programmes |
| `§641` | Le même mauvais usage est signalé deux fois : un E0501 sur l'appel et un sur son argument | 🟢 | sema · hir_checks/ownership |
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
| `§535` | Une valeur rangée derrière un trait, ou une boîte de conversion vers un trait, n'est pas libérée | 🟡 | sema · drop_insertion × traits |
| `§536` | Le chemin d'exception laisse une allocation sans libération | 🟡 | sema · drop_insertion × exceptions ; runtime · exception |
| `§537` | Le client HTTP laisse des tampons sans libération | 🟡 | stdlib · net ; sema · drop_insertion |
| `§538` | Une tâche, un lancement ou sa valeur de résultat n'est pas libéré | 🟡 | sema + codegen + runtime · concurrency |
| `§539` | Une chaîne ou un élément partagé avec un conteneur n'est pas libéré | 🟡 | sema · drop_insertion × collections |
| `§696` | Un local déplacé vers un paramètre `own` sur une seule branche n'est pas libéré sur l'autre chemin | 🟡 | sema · drop_insertion (drapeaux de libération) |
| `§666` | Un objet prêté à une `async fn` n'est jamais libéré | 🟡 | sema · escape × async |
| `§848` | Une clause `catch` qu'une clause précédente couvre déjà est acceptée et ne s'exécute jamais | 🟢 | sema · hir_checks/exceptions |
| `§849` | `use … as Alias` est ignoré quand le nom importé est un type | 🟢 | sema · imports × résolution des types |
| `§850` | Une fonction qui porte le nom d'un symbole importé produit un message « compiler bug » | 🟢 | sema · pré-passes |
| `§853` | Un paramètre de type `void` est accepté | 🟢 | sema · paramètres |
| `§854` | Un champ statique ou une variante d'enum atteint par `.` donne « Undefined variable » au lieu de E0027 | 🟢 | sema · accès aux champs |
| `§855` | E0004 porte deux sens : écrire un immuable, atteindre un membre non visible | 🟢 | sema · codes de diagnostic |
| `§860` | Un diagnostic ne dit pas de quel crate vient un trait homonyme | 🟢 | sema · rendu des types |
| `§863` | Un `store` vectoriel dans un paramètre ne compte pas comme une écriture : E0281 fait retirer un `mut` exact | 🟡 | sema · règle `mut` |
| `§864` | Un struct ou une méthode `pub(file)` déclarés plus bas dans le fichier sont introuvables | 🟢 | sema · ordre des déclarations |

## Fuites et libérations de mémoire

### §696 — Un local déplacé vers un paramètre `own` sur une seule branche n'est pas libéré sur l'autre chemin 🟡

```axle
fn eat(own n : Node) : void {}
let b : Node = bind(a);          // initialiseur : un nom, ou un appel qui peut rendre un alias
if (log.n == 7) { eat(b); }      // déplacé sur un chemin seulement
                                 // chemin sauté : b n'est libéré par personne
```

**Repro** : `-O 0 --alloc-stats` sur le chemin où `eat` n'est pas appelé → une allocation de plus
que de libérations. Le drapeau de libération (`bindings/drop_flags`) sert le `let` d'une allocation
nue (`new T(..)`, `new T[n]`) ou d'un appel dont le callee rend son résultat en propriété unique
(`CalleeReturns::hands_over`), dans une `async fn` comme ailleurs, et un `drop` dans une branche,
qu'un store le suive ou non. Un appel dont le résultat est un de ses arguments (`HirFunction::result_alias` vaut
`Input`, `return self`) joint le support de cet argument à la déclaration, comme `let b = a;`, et
le drapeau le sert ; affecté par un store (`b = a.me()`), il joint les deux ensembles comme
`b = a;` (`CalleeReturns::local_that_is`). Restent retenus par nom : un local initialisé par un appel qui peut rendre
l'un de plusieurs arguments (`AnyInput`) ou affecté depuis un tel appel (tous les arguments sont
retenus, `bindings::result_names`), ou par un autre nom, un nom assigné depuis un autre hors du cas prouvé (un store sur la colonne
vertébrale du bloc déclarant, une cible stockée une fois et jamais déplacée avant, une source
jamais stockée), un membre d'un ensemble d'alias stocké sous une branche ou dans une boucle
qu'une valeur de sortie nomme, qu'une copie postérieure au store nomme, qui part par un `drop` ou
dans une valeur rendue non primitive ou levée, ou dont les cases possèdent un stockage.
Un store, instruction du bloc du propriétaire, dans un membre d'un ensemble d'alias coupe la
valeur (`bindings::split_store`) : chaque moitié garde son drapeau, et les stores suivants du
même bloc sont des stores ordinaires sous le drapeau de la nouvelle moitié. Un membre stocké
sous une branche ou dans une boucle se sépare de la valeur
(`Walker::part_from_the_value`) : la valeur partagée est libérée par un nom caché qui ne la
quitte pas, les valeurs propres du membre par un drapeau à lui, et son départ marque le drapeau
de la valeur qu'il tient (`Walker::value_selected_mark`). Un nom déplacé
par l'instruction même qui lui assigne (`b = grow(b)`) est servi quand la valeur stockée est un
stockage que ce corps possède seul.

Le drapeau sert toute porte de sortie de la table `bindings::departure_doors` (argument gardé,
argument de constructeur, store dans un champ, une case ou par pointeur, charge d'enum, `share`),
la boucle `refill` comprise ; seuls un lancement et un corps différé, une fermeture ou un bloc
`async` restent hors drapeau.

**Cause** : un nom passé à `own` est retenu par nom avant la marche (`Withheld::MovedOut`) quand
aucun drapeau ne le sert ; rien ne dit alors à la sortie quel chemin a déplacé la valeur.

**Piste** : le modèle est « un nom, ou un ensemble de noms d'alias, possède une valeur ; chaque
chemin la déplace ou non ; la libération de sortie est gardée par un drapeau dont l'état est
exactement « encore possédée » ». Chaque forme retenue tient à une clause de
`flag_candidates` / `DropFlags::planned`, qui est ce qu'il faut lever :

| Forme retenue | Clause qui la retient | Ce que lever demande |
|---|---|---|
| résultat d'appel pouvant rendre l'un de plusieurs arguments, déclaré ou stocké par une affectation | `ResultAlias::AnyInput` | un enregistrement par chemin de l'argument que le résultat était ; reste retenu (fuite, jamais double libération) |
| membre d'un ensemble d'alias stocké sous une branche ou dans une boucle, qu'une valeur de sortie nomme, copié après le store, ou qui part dans une valeur rendue non primitive ou levée | `Scan::parts_from_the_value` (`kept_by_no_exit`, `copied_before`, `read_after_the_releases`) | une sortie qui nomme le membre ou une copie postérieure tient l'une de deux valeurs, et un store ultérieur change le sélecteur sous la copie (`s2c`) ; une marque dans une valeur que `Walker::handle_return` évalue après les libérations de la sortie courrait après la libération qu'elle décide : il faudrait poser la marque choisie par la valeur avant la chaîne de sortie (`walk/return_exit.rs`). Reste retenu (fuite, jamais double libération) |
| ensemble d'alias d'un tableau dont les cases possèdent un stockage, stocké et dont un nom part | `Scan::a_store_parts_the_names` (`slot_owning`) | l'instantané qui reçoit la libération de la valeur partagée n'est pas le propriétaire prouvé des cases : il libérerait le tampon sans elles ; la preuve d'éléments (`sole_object_owners`) est par nom sur le corps intact, il faudrait une preuve par valeur |

Le membre nommé par une valeur de sortie (`s2b`, `return a;`) se lèverait par la même marque
choisie par la valeur, posée avant les libérations de la sortie : `Walker::handle_return` émet la
chaîne avant une valeur laissée dans le terminateur, et la retenue de sortie épargne un nom par
`LocalId`, jamais l'instantané `held`. La copie postérieure au store (`parted.rs`, `s2c`) reste
retenue : la copie nomme l'une de deux valeurs et un store ultérieur change le sélecteur sous
elle. `AnyInput` demande d'abord un élément `OneOf{indices}` du treillis du noyau (entrées
entières à chaque chemin) : « une partie d'une entrée » ne se teste pas à l'exécution.

**Garde** : `tests/samples/compile_pass/memory/conditional_own_move_releases_on_the_other_path.axle`,
`.../conditional_own_move_of_a_call_result_releases_on_the_other_path.axle`,
`.../call_result_stored_into_a_name_releases_on_the_other_path.axle`,
`.../drop_in_a_branch_releases_on_the_other_path.axle`,
`.../async_binding_moved_on_one_path_releases_on_the_other.axle`,
`.../alias_set_with_a_store_releases_both_values.axle`,
`.../drop_in_alias_set_releases_on_the_other_path.axle`,
`.../dropped_value_then_stored_releases_each_value.axle`,
`.../alias_set_stored_on_some_paths_releases_each_value.axle`,
`.../async_alias_set_stores_release_each_value.axle`,
`.../call_result_naming_its_receiver_releases_once.axle`,
`.../local_parked_in_an_object_on_some_paths_releases_on_the_others.axle`,
`.../shared_on_some_paths_releases_on_the_others.axle`,
`.../own_parameter_moved_on_one_path_releases_on_the_other.axle`,
`.../alias_set_member_stored_on_some_paths_then_moved_releases_each_value.axle`, les cas
`test_call_result_*` de `drop_aliases_and_deferred.rs`, et les cas
`test_own_move_in_a_*` / `test_own_move_of_a_call_result_*` / `test_own_move_of_*alias*` /
`test_own_move_through_a_constructor_*` / `test_share_on_one_path_*` de
`drop_releases.rs` et `test_drop_flag_*` de `drop_flags.rs` tiennent les formes servies ; un cas
par forme retenue s'ajoute à l'extension.

**Sévérité** : 🟡 (fuite, jamais une libération fautive).

### §535 — Une valeur rangée derrière un trait, ou une boîte de conversion vers un trait, n'est pas libérée 🟡

Un objet prêté à un paramètre typé trait est rendu à son propriétaire, et un appel par
trait suit ses implémenteurs. Restent les valeurs **rangées** derrière un trait : un
élément d'un tableau de traits, un champ typé trait, un objet lancé dans une tâche sous
son type de trait, et la boîte qui porte le `__type_id` d'un primitif, d'un struct ou
d'un enum converti quand elle survit à l'appel qui l'a créée. Rien ne les libère à la
sortie de portée.

**Repro** : les 7 échantillons de `tests/samples/compile_pass/` qui portent
`// ALLOC_UNBALANCED: a value held behind a trait is not released` :
`concurrency/thread_trait_dispatch_polymorphic_workers.axle`,
`generics/dyn_trait_array_param.axle`,
`memory/param_parked_through_a_trait_slot.axle`,
`oop/primitive_to_trait_value_escaping.axle`,
`oop/trait_application_in_array_and_extends.axle`, `oop/trait_is_narrowing.axle`,
`stdlib/io/stdlib_object_dispatches_in_user_code.axle`.
Chacun se mesure par `axle build -O 2 --alloc-stats`, puis en lançant le binaire.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/` (les éléments
d'un tableau de traits et un champ typé trait n'ont pas de libération déposée) ; la boîte
d'un type valeur vient de `hir_builder/expr/dispatch/calls/traits/trait_box/` ; le champ
typé trait est aussi §83.

**Garde** : le balayage `every_run_sample_releases_what_it_allocates_or_says_why_not`
(`crates/6-tools/axle_cli/tests/integration/alloc_balanced.rs`). Un échantillon corrigé
qui garde sa marque fait échouer le balayage : la correction retire les marques et
abaisse `UNBALANCED_CEILING` d'autant.

**Sévérité** : 🟡 (fuite sur un chemin correct, jamais une libération fautive).

### §536 — Le chemin d'exception laisse une allocation sans libération 🟡

Un message d'exception lu, relayé ou reconstruit (`e.message` dans un autre `throw`, une vue du message liée à un local, lue dans une lambda), ou une exception levée par une fonction de la stdlib avec un message emprunté, laisse un tampon ou l'objet d'exception sans libération. Les échantillons qui lèvent en boucle fuient une allocation par tour.

**Repro** : les 7 échantillons de `tests/samples/compile_pass/` qui portent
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

**Repro** : les 7 échantillons de `tests/samples/compile_pass/` qui portent
`// ALLOC_UNBALANCED: a task, a launch or what it resolves to is not released`, par exemple
`concurrency/abandoned_task_result_is_released_once.axle`, `concurrency/async_await_in_assign_index_target.axle`, `concurrency/async_cancel_releases_owned_frame_field.axle`, `concurrency/await_all_basic.axle`, `concurrency/await_all_boxed_element_with_arena_mark.axle`, `concurrency/spawn_ctor_parks_self_then_raises_keeps_the_object.axle` (un `spawn new` dont le constructeur parque `self` puis lève : son jumeau sans `spawn`, `exceptions/heap_object_whose_constructor_parks_self_then_raises.axle`, libère tout).
Chacun se mesure par `axle build -O 2 --alloc-stats`, puis en lançant le binaire.

**Où** : `crates/2-sema/axle_sema/src/hir_analyses/memory/launch_result.rs`, `hir_passes/memory/escape/handover/`, `hir_passes/concurrency/async_lowering/` ; `crates/4-runtime/axle_runtime/src/concurrency/result_drop.rs` ; le compteur : `crates/3-codegen/axle_codegen/src/compiler/alloc_stats.rs` (`ALLOC_STATS_REDIRECTS`).

**Garde** : le balayage `every_run_sample_releases_what_it_allocates_or_says_why_not`
(`crates/6-tools/axle_cli/tests/integration/alloc_balanced.rs`). Un échantillon corrigé
qui garde sa marque fait échouer le balayage : la correction retire les marques et
abaisse `UNBALANCED_CEILING` d'autant.

**Sévérité** : 🟡 (fuite sur un chemin correct, jamais une libération fautive).

### §539 — Une chaîne ou un élément partagé avec un conteneur n'est pas libéré 🟡

Une chaîne clé ou élément copiée dans une `HashMap`, un `HashSet` ou une `ArrayList`, un élément lu puis conservé pendant qu'un appel le déplace, un tableau de tableaux ré-aliasé : une des copies reste sans libération.

**Repro** : les 11 échantillons de `tests/samples/compile_pass/` qui portent
`// ALLOC_UNBALANCED: a string or an element shared with a container is not released`, par exemple
`memory/element_read_kept_across_a_displacing_call.axle`, `memory/element_read_kept_across_a_loop_that_displaces.axle`, `memory/element_read_kept_for_a_deferred_read.axle`, `memory/owned_class_element_aliased_between_buffers.axle`, `memory/shared_array_element_balanced.axle`.
Chacun se mesure par `axle build -O 2 --alloc-stats`, puis en lançant le binaire.

**Où** : `crates/2-sema/axle_sema/src/hir_passes/memory/string_acquire/`, `hir_passes/memory/drop_insertion/elements/` ; les corps portés des collections dans `crates/5-stdlib/axle_stdlib/axle/`.

**Garde** : le balayage `every_run_sample_releases_what_it_allocates_or_says_why_not`
(`crates/6-tools/axle_cli/tests/integration/alloc_balanced.rs`). Un échantillon corrigé
qui garde sa marque fait échouer le balayage : la correction retire les marques et
abaisse `UNBALANCED_CEILING` d'autant.

**Sévérité** : 🟡 (fuite sur un chemin correct, jamais une libération fautive).

### §666 — Un objet prêté à une `async fn` n'est jamais libéré 🟡

```axle
async fn readIt(n : Node) : i32 { await Async::sleep(0); return n.v; }
fn scenario(log : Shared<Log>) : void { let a : Node = new Node(5, log); let f = readIt(a); let v = await f; }
```

**Repro** : `allocs=1 frees=0` ; le `drop()` de `a` tourne pourtant (le compteur du journal est
juste), donc la mémoire seule est perdue. Le même objet passé à un `spawn` est équilibré.

**Garde** : `async_fn_taking_an_object`, à ajouter à `drop_releases.rs`. Voisin de §538.

**Sévérité** : 🟡.

### §524 — `mut` est accepté sur un paramètre scalaire ou énum, où il ne change rien

```axle
fn inc(mut v : i32) : void { v = v + 1; }
var k = 1;
inc(k);              // k vaut toujours 1 : la valeur est un mot, copiée
```

Le passage par valeur est voulu. Ce qui ment est la signature : `mut` promet une écriture chez
l'appelant que rien ne fait, et la doc le disait jusqu'ici d'un scalaire.

**Ce qui bloque** : rien ; refuser le préfixe `mut` sur un paramètre dont le type est un scalaire
ou un énum sans champ, dans `hir_checks/ownership/mutate.rs`, avec un code d'erreur du catalogue.
Un paramètre reste réassignable dans son corps sans `mut` (`lower_param`).

**Garde** : un `compile_fail` ; le CHANGELOG le dit en Breaking.

**Sévérité** : 🟢 (une promesse trompeuse, aucune miscompilation).

### §580 — Une fonction native qui remplit un tampon n'est tenue à `mut` que par sa déclaration 🟢

Une déclaration `extern "C"` n'a pas de corps : rien ne vérifie qu'un tampon qu'elle remplit
est déclaré `mut`. Même angle mort pour une écriture à travers l'adresse brute d'un tampon
(`addrAsPtr(bufferAddr(buf) + offset)` passé à un natif) : les deux `readBytes` de
`crates/5-stdlib/axle_stdlib/axle/net/net.axle` remplissent `buf` ainsi et le déclarent sans
`mut`, parce que E0281 n'y voit aucune écriture.

**Ce qui bloque** : une relecture des déclarations natives de la stdlib qui écrivent un
argument, et une décision sur l'adresse brute : la compter comme une écriture pour E0281.

**Garde** : un test qui liste les natifs de la stdlib prenant un tableau sans `mut` et les
confronte à une liste tenue à la main.

**Sévérité** : 🟢.

### §581 — `tests/programs/taskman` ne compile plus depuis le retrait de `malloc` 🟢

`axle check tests/programs/taskman` rend 148 `Undefined function: malloc`, 12 `free` et les
erreurs de type qui en découlent : le programme n'a pas été migré vers `new T[n]` et
`drop p;` quand la 0.20.0 a retiré `malloc<T>(n)` et `free(p)`. Il n'est donc couvert par
aucune vérification, y compris les règles ajoutées depuis.

**Ce qui bloque** : rien ; migrer le programme (il dépend d'une copie voisine de `smalt`).

**Garde** : `axle check` du projet dans la CI des programmes.

**Sévérité** : 🟢.

### §641 — Le même mauvais usage est signalé deux fois : un E0501 sur l'appel et un sur son argument 🟢

```axle
fn take(own w : Widget) : void { drop w; }
fn drop_twice(own w : Widget) : void {
    take(w);
    take(w);        // un seul second transfert, deux E0501 : colonne 5 (l'appel), colonne 10 (l'argument)
}
```

`axle check tests/samples/compile_fail/ownership/edge_double_consume.axle` affiche deux
diagnostics identiques pour un seul usage après consommation. Même doublon pour un
`drop` dans une boucle (E0506) et pour le `throw` coché d'un constructeur à un `new` non
rattrapé (E0005). L'utilisateur lit deux erreurs pour une faute.

Même doublon E0005 pour `let t : Boom = mkBoom(); throw t;` non couvert : l'appel est accusé,
puis le `throw` de `t`, que `callee_already_charges` ne reconnaît plus comme le même appel. Un
`throw mkBoom();` qui relâche un local avant lui prend cette forme, la sortie liant la valeur
levée dans un temporaire (`walk/exit_value.rs`).

**Ce qui bloque** : décider quel site porte le diagnostic (l'argument, qui est ce qu'on lit) et
dédoublonner à l'émission plutôt que par un cas par code.

**Garde** : les trois tests `#[ignore]` de `hir_checks/ownership/flow/mod.rs` et
`hir_checks/exceptions/exception_check.rs` (`…second_transfer…_is_e0501`,
`…drop_inside_a_loop_is_e0506`, `…constructor_checked_throw_at_new_is_e0005`), à réactiver.

**Sévérité** : 🟢 (message dupliqué, aucun programme mal compilé).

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
for q of points { q.x = 5; }   // E0004, et aucun `var` à écrire sur q
```

La variable de boucle est immuable parce qu'une écriture dans le nœud phi serait perdue
(`hir_builder/stmt/loops.rs`) ; la raison ne vaut que pour un élément struct. Pour un élément de
classe, `q.x = 5` écrirait l'objet, et seul `q.bump()` (`mut self`) passe. Une ressource de `try`
est un `let` immuable de la même façon.

**Ce qui bloque** : une décision de syntaxe (un marqueur `mut` à la variable de boucle) ou de
règle (n'interdire que l'élément struct).

**Garde** : un `compile_pass` qui écrit un champ d'un élément de classe.

**Sévérité** : 🟢.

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
(`ReleasedElsewhere::index_escaped`) ;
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

### §848 — Une clause `catch` qu'une clause précédente couvre déjà est acceptée et ne s'exécute jamais 🟢

```axle
exception IoErr {}
exception NotFound : IoErr {}
fn open(n : i32) : i32 ! IoErr { if (n == 1) { throw NotFound(); } return 0; }
fn main() : i32 {
    try { open(1); }
    catch e : IoErr { println("base caught"); }
    catch e : NotFound { println("sub caught"); }   // jamais atteinte, aucun diagnostic
    return 0;
}
```

**Repro** : le programme ci-dessus compile et affiche `base caught`. La seconde clause est du code
mort que rien ne signale, alors que `docs/src/language/conventions.md` demande d'attraper « the
most specific subtype first ».

**Cause** : aucune vérification ne compare une clause aux clauses qui la précèdent.
`exception_check` vérifie que ce qui est levé est couvert ; `CallEffectPass::frame_ranks`
(`crates/2-sema/axle_sema/src/hir_analyses/effects/call_effects.rs`) fait l'union des rangs de
toutes les clauses. Aucun des deux ne demande si les rangs d'une clause sont déjà dans ceux des
clauses précédentes. Un `match` a cette règle (« arm is unreachable »), un `catch` non.

**Ce qui bloque** : rien de structurel. Les rangs existent déjà (`catch_ranks` : une classe vers
les rangs qu'elle couvre, descendants compris). Une clause dont tous les rangs sont dans l'union
des clauses précédentes est morte ; un multi-catch `X | Y` se juge membre par membre (la clause
n'est morte que si tous ses membres le sont ; un seul membre couvert reste à signaler). Reste à
choisir le code : un message dédié plutôt que l'E0001 générique.

**Où** : `crates/2-sema/axle_sema/src/hir_checks/exceptions/`,
`crates/2-sema/axle_sema/src/hir_analyses/effects/call_effects.rs` (`frame_ranks`, `catch_ranks`).

**Docs** : `.claude/docs/language/exceptions.md`, `docs/src/language/conventions.md`.

**Garde** : un `compile_fail` (la clause fille après la mère) et un `compile_pass` (la fille
d'abord, puis la mère) ; un multi-catch dont un seul membre est couvert.

**Sévérité** : 🟢 (code mort silencieux ; le programme fait ce que son ordre dit).

### §849 — `use … as Alias` est ignoré quand le nom importé est un type 🟢

```axle
use std::collections::HashMap as Map;
fn main() : i32 {
    let m = new Map<string, i32>();   // E0014 « Undefined type: Map »
    return 0;
}
```

**Repro** : le programme ci-dessus est refusé. La page
`.claude/docs/language/modules-and-imports.md` dit pourtant que `as` « renames whatever the leaf
bound — a symbol or a module alike ».

**Cause** : `on_use` (`crates/2-sema/axle_sema/src/hir_builder/passes/preregister_ids.rs`) range
la paire alias → nom d'origine par `register_import_binding` (`passes/mod.rs`) dans
`imports_by_name`. Le seul lecteur de cette table est la résolution des appels
(`IdTable::lookup_import`, lu par `hir_builder/ctx/callable.rs`) : la résolution d'un nom de type ne
la consulte jamais, donc l'alias n'existe pas comme type.

**Ce qui bloque** : la résolution d'un nom de type (`lookup_type`, `hir_builder/tables/names.rs`
et `hir_builder/ctx/lower_ctx.rs`) doit lire la table d'imports avant de rendre E0014. Une classe
de la stdlib est synthétisée sous son nom d'origine (`synthesize_imports`) : l'alias doit nommer
ce `TypeId`-là, jamais provoquer une seconde synthèse.

**Où** : `crates/2-sema/axle_sema/src/hir_builder/passes/` (`preregister_ids.rs`, `mod.rs`,
`use_tree.rs`), `crates/2-sema/axle_sema/src/hir_builder/tables/names.rs`.

**Garde** : un `compile_pass` qui nomme le type par son alias dans une annotation, un `new` et un
argument générique ; un `compile_fail` où l'alias heurte un type local (E0003).

**Sévérité** : 🟢 (refus net, la doc promet l'inverse).

### §850 — Une fonction qui porte le nom d'un symbole importé produit un message « compiler bug » 🟢

```axle
use std::io::File;
fn File() : i32 { return 1; }
fn main() : i32 { return File(); }
```

**Repro** : trois diagnostics pour une seule faute :
`E0001 internal: pre-registration pass did not register top-level fn File; this is a compiler
bug — please report it`, puis `E0003 Duplicate declaration: File`, puis `E0002 Undefined function:
File` sur l'appel.

**Cause** : `RegisterVisitor::on_function` (`hir_builder/passes/preregister_ids.rs`) réserve le
slot, puis `reg_fn` (`hir_builder/passes/mod.rs`) trouve le nom pris par l'import : il signale E0003
et sort **sans** enregistrer le nom. `LowerDeclarationsVisitor::on_function`
(`hir_builder/passes/lower_decls.rs`) ne retrouve alors pas la réservation et conclut à un bug de
la pré-passe (`SemanticError::pre_pass_missing`).

**Ce qui bloque** : la seconde passe ne sait pas distinguer « pas de réservation, car un doublon a
déjà été signalé » de « la pré-passe a sauté la déclaration ». Le refus doit voyager avec la
réservation (une réservation marquée refusée, ou le slot rangé sous le nom malgré le doublon), pour
que la seconde passe se taise. Les six autres sites de `pre_pass_label` (types, globales, …) sont
à vérifier pour la même forme.

**Où** : `crates/2-sema/axle_sema/src/hir_builder/passes/{preregister_ids,mod,lower_decls}.rs`,
`crates/2-sema/axle_sema/src/error/msg/internal.rs` (`pre_pass_missing`).

**Garde** : un `compile_fail` qui attend E0003 seul pour la forme ci-dessus, et un par genre de
déclaration (classe, struct, globale) nommée comme un import.

**Sévérité** : 🟢 (programme refusé à raison, avec un diagnostic qui accuse le compilateur).

### §853 — Un paramètre de type `void` est accepté 🟢

```axle
fn f(x : void) : i32 { return 1; }
fn main() : i32 { return 0; }
```

**Repro** : le programme compile. `docs/src/language/tour.md` (« Primitive types ») réserve `void`
au type de retour : « never a value ». Ailleurs, `void` est refusé comme valeur (`Box<void>` :
E0001 « no flat ABI representation » ; `cast_void_operand`).

**Cause** : l'abaissement d'un paramètre (`crates/2-sema/axle_sema/src/hir_builder/function/lower_param.rs`)
résout le type sans refuser `HirType::Unit`.

**Ce qui bloque** : rien ; choisir le message, sur le modèle de `cast_void_operand`. Vérifier les
autres places où un type de valeur est attendu : champ, `let x : void`, élément `void[]`, argument
de type générique.

**Garde** : un `compile_fail` par place.

**Sévérité** : 🟢 (programme absurde accepté ; l'appel ne peut rien lui passer).

### §854 — Un champ statique ou une variante d'enum atteint par `.` donne « Undefined variable » au lieu de E0027 🟢

```axle
class P { pub static K : i32 = 3; pub static fn make() : i32 { return 1; } }
enum Color { Red, Green }
fn main() : i32 {
    let a = P.make();     // E0027 « must be reached with `::` », hint `P::make(...)` : juste
    let c = Color.Red;    // E0002 « Undefined variable: Color » + E0016 « Field `Red` not found on type `(non-object type)` »
    return P.K;           // E0002 « Undefined variable: P » + E0016
}
```

**Cause** : deux portes pour le même geste. `method_call`
(`crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/method.rs`) essaie d'abord un
receveur statique et rend `static_access_via_dot` (E0027, `error/msg/oop.rs`). `field_access`
(`hir_builder/expr/access_grp/access.rs`) convertit d'abord le receveur comme une expression :
le nom de type échoue en variable (E0002), et la recherche du champ cascade en E0016, faute de
type `Error` sur le receveur.

**Ce qui bloque** : la porte des champs doit poser la même question que celle des méthodes (le nom
avant `.` désigne-t-il un type ou un enum ?), idéalement par la même fonction, pour que les deux
portes ne divergent plus.

**Où** : `hir_builder/expr/access_grp/access.rs` (`field_access`),
`hir_builder/expr/dispatch/calls/method.rs`, `error/msg/oop.rs`.

**Garde** : un `compile_fail` pour `Color.Red` et un pour `P.K`, chacun attendant E0027 seul.

**Sévérité** : 🟢 (refus juste, code et message faux).

### §855 — E0004 porte deux sens : écrire un immuable, atteindre un membre non visible 🟢

```axle
class C { x : i32; constructor() { self.x = 1; } }
fn main() : i32 {
    let n = 1;
    n = 2;                 // E0004 « Cannot assign to immutable variable 'n' »
    let c = new C();
    return c.x;            // E0004 « Cannot access field `x` of `C` - it is unmarked, … »
}
```

**Repro** : deux fautes sans rapport sous le même code. Le catalogue l'écrit tel quel
(`.claude/docs/errors/catalogue.md` : « Cannot assign to immutable / access violation ») et
`.claude/docs/sema/checks/visibility.md` (« E0004 ») le documente. Un lecteur qui voit E0004 sur
une **lecture** cherche une écriture. Le cas est fréquent : un membre de classe non marqué est
privé, et le lire du dehors est l'une des premières erreurs d'un nouveau venu.

**Cause** : `field_not_visible` et `method_not_visible` (`crates/2-sema/axle_sema/src/error/msg/access.rs`)
ont été frappés avec le code de l'immutabilité (`error/msg/name.rs`).

**Ce qui bloque** : une décision. Un code stable est un contrat (`ErrorCode::stable_id`, les
`compile_fail` qui l'attendent, la charge utile que lit le LSP). Séparer veut dire frapper un code
de visibilité, migrer les deux factories, les samples qui attendent E0004 pour une visibilité, le
catalogue et `docs/src/errors/`.

**Où** : `crates/2-sema/axle_sema/src/error/msg/access.rs`, `crates/2-sema/axle_sema/src/error/code.rs`,
`.claude/docs/errors/catalogue.md`, `docs/src/errors/`.

**Garde** : les `compile_fail` de visibilité re-fixés sur le nouveau code.

**Sévérité** : 🟢 (diagnostic correct au texte, code trompeur).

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
| `§108` | ouvert | `HANDLE_RAW_INDEX_METHOD = "rawHandle"` (`naming/handles.rs:50`) ; `ReleasedElsewhere::index_escaped` (`axle_hir_facts/src/ownership/released_elsewhere.rs`) ; garde `handle_release_hir.rs::test_a_handle_whose_index_is_read_out_is_released_by_nobody` présente. |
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

### §836 — Une `async fn` annulée fuit une valeur que libère un drapeau de libération 🟢

```axle
async fn stored_after(c : i32, naps : i64) : i32 {
    var a = new Node(c);
    let b = a;
    a = new Node(2);                  // la valeur propre de `a`, sous son propre drapeau
    await Async::sleep(naps);         // annulée ici : `Node(2)` fuit
    if (c > 5) { return a.v + eat(b); }
    return a.v;
}
```

**Repro** : la forme ci-dessus appelée 64 fois avec `timeout(1)` sur `Async::sleep(60000)`,
`-O 0 --alloc-stats` : une allocation de plus que de libérations par annulation.

**Cause** : un champ de frame dont la libération est gardée par un `LocalRole::DropFlag` reste
hors du descripteur du teardown (`async_lowering::flag_classes::foreign_guarded`), parce que le
descripteur est statique et ne sait pas lire le drapeau. Toute valeur qu'un drapeau de
libération garde dans une `async fn` (la valeur propre d'un membre séparé, la valeur partagée
dont un membre séparé est parti) fuit donc à l'annulation. Un paramètre `own` d'une `async fn`
n'est pas lié avant le plan (`bindings::own_param_binding`) pour la même raison.

**Piste** : `AsyncFrameDrop` porte une garde (`guard: Option<u32>`, le champ du drapeau), l'entrée
`ASYNC_FRAME_DROP_*` gagne un mot de décalage de garde (changement d'ABI du descripteur),
`teardown_coro_frame` saute l'entrée quand l'octet de garde est levé, comme le corps saute
`if (!flag) release`. Admission : un champ libéré sous une seule garde à tous ses sites ; les
instantanés (split et séparation) restent hors, n'étant vidés que sur le chemin qui libère.

**Garde** : `stored_after` de
`tests/samples/compile_pass/concurrency/async_cancel_releases_a_copied_or_flagged_frame_value.axle`
avec le store avant la suspension, dans la boucle d'annulation.

**Sévérité** : 🟢 (fuite à l'annulation, jamais une double libération).

### §841 — Une valeur rangée après coup dans un champ qu'un littéral de struct porte reste parfois sans libération 🟢

```axle
class Node {
    pub n : i32;
    constructor(n : i32) { self.n = n; }
}
struct Two {
    a : Node;
    b : Node;
}
fn keep(n : i32) : Node { return new Node(n); }
fn twice(n : i32) : i32 {
    let named : Node = keep(n);
    var two : Two = Two { a: new Node(n), b: named };
    two.b = new Node(3);
    two.b = new Node(4);
    return two.a.n + named.n;
}
fn main() : i32 {
    var t : i32 = 0;
    for (r of 0..100) { t = t + twice(2); }
    return t - 400;
}
```

**Repro** : `axle build repro.axle -O 0 --alloc-stats`, puis lancer le binaire → une allocation par
appel reste sans libération (le `new Node(3)` que le second stockage déplace).

**Cause** : un stockage d'un objet neuf dans un champ porté reprend le champ
(`drop_insertion/walk/carried_fields.rs`, drapeau levé tant que le champ porte la valeur d'un autre
nom), mais ne libère jamais ce qu'il déplace : le champ est écarté du plan de champ pour tout le
programme dès qu'un littéral le porte (`fields/disqualifier.rs`, `disqualify_carried_fields`), si
bien qu'aucune preuve ne dit que la valeur reprise n'a pas été donnée ailleurs depuis. Deux formes
voisines fuient pour une raison proche : un tampon ou une `string` rangés dans un champ porté (le
niveau d'allocation d'un tampon est une estampille de routage que la forme du stockage ne montre
pas), et un stockage laissé en valeur d'un bloc (le drapeau est relevé avant lui).

**Piste** : séparer dans `FieldDisqualifier` la disqualification « porté par un littéral » de celle
« la valeur s'échappe », puis libérer l'instantané du champ sous `if (!drapeau)` quand seule la
première vaut.

**Garde** : la forme ci-dessus en échantillon `compile_pass/memory/`, tenue par `alloc_balanced`, et
un cas `assert_drop_count` dans `axle_cli/tests/integration/drop_releases.rs`.

**Sévérité** : 🟢 (fuite, jamais une double libération).

### §862 — Un champ tableau dont la valeur entre une fois dans un littéral de struct ne libère plus jamais ce qu'un stockage déplace 🟡

```axle
pub struct Planes {
    data : f32[];
}
pub class Frame {
    kept : f32[];
    lent : f32[];
    constructor() {
        self.kept = new f32[1];
        self.lent = new f32[1];
    }
    pub fn growKept(mut self, n : i64) : void { self.kept = new f32[n]; }
    pub fn growLent(mut self, n : i64) : void { self.lent = new f32[n]; }
    pub fn planes(self) : Planes { return Planes { data: self.lent }; }
}
fn main() : i32 {
    let frame : Frame = new Frame();
    for (k of 0..30) {
        frame.growLent(10000000 + (k as i64));    // growKept : chaque ancien tableau est libéré
    }
    let p : Planes = frame.planes();
    return (p.data.length as i32) - 10000029;
}
```

**Repro** : `ludax/tools/axle_repro/shared_field_leak` (le même programme, chaque élément écrit pour que les
pages soient engagées). `axle build -O 3`, puis le binaire sans argument : pic à 1 109 Mo (les 30 tableaux de
40 Mo de `lent` restent tous) ; avec un argument (`kept`, même déclaration, mêmes stockages) : 77 Mo.
`AXLE_OWNERSHIP_AUDIT=1 axle build` liste chaque stockage de `lent` en
`Leaked { reason: DisplacedValueShared }`. Constaté avec `axle 0.23.0`.

**Ce qu'on voit dans un vrai programme** : `ludax/examples/rendering/dusk`. Son régulateur de résolution
agrandit l'image calculée par paliers (`LumenFrame.fit`, `LumenPost.fit`, `LuxUpscale.fit` remplacent leurs
tampons en grandissant) ; les tampons sont aussi rangés dans des littéraux (`FilterPlane { pos: self.pos, … }`)
ou rendus par un accesseur gardé (`return self.hdr`). Chaque palier fuit tout ce qu'il remplace : +150 Mo à
chaque coin du monde où la charge baisse, 900 Mo atteints en jouant. Dans l'IR de `LumenFrame.fit`, seul
`drawn` (jamais sorti de l'objet) a son `__axle_runtime_huge_free` ; `hdr`, `cur`, `alb`, `pos`, `sid` et les
deux `FrameSet` sont stockés sans rien libérer.

**Cause** : le plan de champ (`drop_insertion/fields/field_plan.rs`, condition 3) écarte pour **tout le
programme** un champ dont la valeur est « aliasée dehors » quelque part : dans un littéral
(`fields/disqualifier.rs`, `disqualify_carried_fields`, `disqualify_escaping`), par un `return` d'accesseur
dont le résultat est gardé (`accessor_views.rs`), dans une liaison ou un argument déplacé. Un champ écarté
voit chaque stockage classé `DisplacedValueShared`, une fuite déclarée : c'est voulu (libérer une valeur
qu'un autre nom lit encore serait un use-after-free), mais rien ne le dit à l'auteur, et le coût n'est pas
borné. Le littéral est la raison de fond : un struct se copie, chaque copie tient le tableau, et le plan ne
suit pas où vont les copies ; une lecture qui ne vit que le temps d'une boucle (le littéral que l'appelant
consomme avant le prochain stockage) suffit donc à tout écarter.

**Piste** : (a) un diagnostic, au moins un avertissement sur le stockage, quand un champ d'un type tableau,
objet ou `string` est classé `DisplacedValueShared`, qui nomme la sortie qui l'a écarté (le littéral, la
ligne de l'accesseur) : l'auteur saurait quoi réécrire ; (b) restreindre la condition 3 aux sorties qui
peuvent survivre à un stockage, comme `AccessorViews` le fait déjà pour un accesseur dont le résultat ne vit
que dans une expression ou un local qu'aucun écrivain du champ ne peut dépasser : un littéral rendu par une
méthode `self` en lecture seule, que l'appelant ne garde pas au-delà d'un stockage, ne devrait pas écarter
le champ.

**Contournement côté programme** : tenir les tampons dans une classe propriétaire dédiée et remplacer
l'objet entier (`self.bufs = new Bufs(n)`, les littéraux lisant `self.bufs.data`) : le champ `bufs` ne sort
jamais, l'ancien objet est rendu et son destructeur libère ses tableaux (mesuré : 154 Mo au pic pour deux
tableaux de 40 Mo vivants, un thread tenant l'objet par un trait). Ou n'allouer qu'une fois, à la taille
maximale.

**Garde** : la forme ci-dessus en échantillon `compile_pass/memory/`, tenue par `alloc_balanced` une fois la
piste (b) codée ; pour (a), un test de diagnostic sur la même forme.

**Sévérité** : 🟡 (fuite non bornée dans un programme réel, jamais une double libération).

### §842 — La charge d'un champ enum d'un struct n'est jamais libérée 🟢

```axle
class Log { pub n : i32 = 0; }
class Node {
    pub v : i32;
    log : Shared<Log>;
    constructor(v : i32, log : Shared<Log>) { self.v = v; self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}
enum Slot { Empty, Full(Node) }
struct Pair { s : Slot, k : i32 }
fn local_only(log : Shared<Log>) : i32 {
    let p : Pair = Pair { s: Slot::Full(new Node(1, log)), k: 2 };
    return p.k;
}
fn main() : i32 {
    let log : Shared<Log> = share new Log();
    let a : i32 = local_only(log);
    return log.n + a - 3;
}
```

**Repro** : `axle build repro.axle -O 0 --alloc-stats`, puis lancer le binaire → le `drop()` du
`Node` ne s'exécute pas (sortie non nulle), une allocation sans libération. Même chose quand le
littéral est passé à un paramètre `own` de constructeur (`self.p = own p`).

**Cause** : `synth_dtor` écrit le démontage du champ enum `Pair.s` en candidat, et
`enum_teardown::prune` le retire parce que le plan de champ ne le prouve pas : un champ n'y devient
candidat que par un stockage (`self.f = …`), et un champ de struct n'est écrit que par des
littéraux (`fields/disqualifier.rs`, qui ne compte pas un littéral comme un stockage). Un champ
objet du même struct est libéré, lui, par un autre chemin (`owned_field_cleanup`).

**Piste** : faire d'un champ enum de struct que seuls des littéraux écrivent un candidat quand
chaque littéral le prend (`LiteralTakeover::taken`), et le disqualifier dès qu'un littéral le porte.

**Garde** : la forme ci-dessus en échantillon `compile_pass/memory/` avec `EXPECTED_EXIT: 0`, tenue
par `alloc_balanced`.

**Sévérité** : 🟢 (fuite, jamais une double libération).

### §863 — Un `store` vectoriel dans un paramètre ne compte pas comme une écriture : E0281 fait retirer un `mut` exact 🟡

```axle
fn fill(mut o : f32[]) : void { f32x8.splat(1.0 as f32).store(o, 0); }
```

**Repro** : `axle check` → E0281 « `mut` parameter 'o' is never mutated ». La forme sans `mut` compile, et
le paramètre déclaré en lecture écrit alors son tableau. Avec le miroir d'appel, l'appelant écrit
`fill(o)` sans `mut` : la signature et l'appel disent « lit » pour une fonction qui écrit, et E0283 ne
garde rien puisqu'il ne voit pas l'écriture non plus. Signalé par ludax (`AXLE_COMPILER_FINDINGS.md`,
F12).

**Cause** : l'écriture d'un builtin vectoriel (`store`, et les autres builtins qui écrivent leur tableau)
n'est pas un lvalue ni un argument prêté à un paramètre `mut` : `hir_checks/ownership/mutate.rs`
(`MutationTracker`) et `receiver_mut.rs` ne la comptent pas.
**Piste** : le builtin déclare son tableau écrit ; E0281 et E0283 le lisent par la même porte que
`lent_arguments`. À trancher avec le miroir : l'appel s'écrit-il `v.store(mut o, 0)` ? Traité sur une
branche à part.
**Garde** : `fill(mut o)` compile sans E0281 ; un `store` dans un paramètre sans `mut` est E0283.
**Sévérité** : 🟡 (une signature qui ment, pas un mauvais binaire).

### §864 — Un struct ou une méthode `pub(file)` déclarés plus bas dans le fichier sont introuvables 🟢

```axle
class Walker {
    pub fn ray(self) : Ray { return Ray { ox: 1, oy: 2 }; }
}
struct Ray { ox : i32; oy : i32; }
```

**Repro** : `axle check` → E0016 « Field `ox` not found on type `Ray` », pour chaque champ. Déplacer le
struct au-dessus de la classe corrige. Même dépendance à l'ordre pour `pub(file)` : une classe
déclarée plus haut ne peut ni appeler une méthode `pub(file)` d'une autre ni lire son champ
`pub(file)`. Signalé par ludax (F13, `examples/rendering/dusk`).

**Cause** : les champs et la visibilité d'un type sont lus pendant que les corps se lowerent, avant que
la déclaration plus basse soit enregistrée.
**Piste** : enregistrer la forme de chaque type (champs, visibilités) avant de lower un corps, comme
les signatures de fonctions le sont déjà.
**Garde** : le repro compile ; une classe déclarée plus haut appelle une méthode `pub(file)` d'une
classe déclarée plus bas.
**Sévérité** : 🟢 (refus à tort, contournable par l'ordre).

### §860 — Un diagnostic ne dit pas de quel crate vient un trait homonyme 🟢

Avec deux traits `Shape` (un dans la dépendance `geo`, un dans `app`), les messages nomment `Shape` sans
le crate :

| Écriture | Message aujourd'hui |
|---|---|
| un objet du `Shape` d'`app` passé à `fn useGeo(s : Shape)` de `geo` | `Argument type mismatch: expected Shape, found Ci*` |
| les deux traits fournissent `v` à `i32` | ``i32::v` is supplied by both `Shape` and `Shape`` |

**Repro** : deux projets, `geo` (lib) et `app` qui en dépend, chacun déclarant `trait Shape` ; l'un des
deux appels ci-dessus.

**Cause** : le rendu d'un type (`pretty_type`, `pretty_type_id`) écrit le nom nu. Quand deux types visibles
portent le même nom, le lecteur ne peut pas savoir lequel est attendu.
**Piste** : qualifier par le crate (`geo::Shape`) quand le nom est ambigu dans le programme, et seulement
alors, pour ne pas alourdir tous les messages.
**Où** : `crates/2-sema/axle_sema/src/pretty/mod.rs`, `crates/2-sema/axle_sema/src/error/msg/types.rs`
(`Argument type mismatch`), `crates/2-sema/axle_sema/src/error/msg/oop.rs` (`impl_method_ambiguous`).
**Garde** : un test de diagnostic à deux crates qui exige `geo::Shape` dans le texte.
**Sévérité** : 🟢 (message trompeur, jamais un mauvais binaire).

### §843 — L'environnement d'une fermeture passée directement en argument n'est jamais libéré en `-O 0` 🟢

```axle
fn apply(f : () => i32) : i32 {
    return f();
}
fn once(n : i32) : i32 {
    let m : i32 = n;
    let seen : i32 = apply(() => m);
    return seen;
}
fn main() : i32 {
    return once(3) - 3;
}
```

**Repro** : `axle build repro.axle -O 0 --alloc-stats`, puis lancer le binaire → une allocation
de 4 octets sans libération par appel de `once`. Le HIR montre `apply(closure#N[Heap](..))` :
l'environnement est estampillé sur le tas, et aucune libération n'est déposée pour une fermeture
qui n'est liée à aucun nom. `tests/samples/compile_pass/functions/closure_capture_escaping_heap.axle`
a la même forme (`apply((x : i32) => x + bias, 2)`) et fuit de même en `-O 0` et `-O 1`.

**Pourquoi rien ne l'a vu** : le balayage `alloc_balanced` construit chaque échantillon en `-O 2`
(`alloc_stats.rs`, `build_sample_and_run`), où LLVM supprime l'allocation que rien ne lit ; la
fuite n'existe qu'aux niveaux où l'allocation survit.

**Piste** : soit l'échappement garde sur la pile un environnement qu'un appel ne retient pas (le
paramètre de `apply` est emprunté), soit `drop_insertion` dépose la libération d'une fermeture
temporaire après l'instruction qui la porte. Et faire compter le balayage en `-O 0`, où le plan de
libération est celui que sema a écrit.

**Garde** : la forme ci-dessus en échantillon `compile_pass/functions/` avec `EXPECTED_EXIT: 0`, et
un balayage `alloc_balanced` qui compte en `-O 0`.

**Sévérité** : 🟢 (fuite, jamais une double libération).

### §772 — Un accesseur qui rend un champ de son receveur fait fuir le receveur en `-O 0` 🟢

Depuis le verdict d'alias du résultat (`HirFunction::result_alias`), un appel qui rend un champ
pointeur de son receveur vaut `AnyInput` : l'escape suit le résultat jusqu'au receveur, le met
sur le tas, et personne ne le libère. Trois échantillons fuient un objet de plus en `-O 0`
seulement (`-O 2` inchangé) : `ownership/returned_field_of_a_borrowed_arg_outlives_the_call`
(2/0 → 4/0), `getter_result_relayed_through_a_local` (800/400 → 1200/400),
`buffer_parked_in_receiver_then_returned_outlives_the_call` (3/1 → 4/1).

**Piste écartée telle quelle** : un verdict noyau `ResultAlias::PartOf { index }` que les
lecteurs d'escape (`escape/origin.rs`, `escape/collector/mod.rs`) ignorent. Dangereux : le
porteur peut alors aller sur la pile, la promotion de graphe possédé y met aussi ses enfants, et
le champ rendu pointe dans un cadre mort. Il faut décider d'abord (`@arch` / `@memory`) si
`PartOf` garde le porteur sur le tas, ou si l'enfant rendu doit être exclu de la promotion.

**Garde** : les trois échantillons équilibrés en `-O 0` comme en `-O 2`, plus un échantillon où le
porteur serait candidat à la pile et le champ rendu lu après le retour (ASan ou compteur).

### §775 — Quatre refus silencieux ou non prouvés dans `drop_insertion` : fuite ou lecture non démontrée 🟢

1. `reclaim/store_generation.rs` `pass_release_to` : `withdraw(src)` puis `claim(target, plan)` refusé
   retourne sans verdict ; le stockage perd son libérateur (fuite) et l'appelant classe `HandedOn`
   ou `Abandoned` sans le savoir.
2. `decision/sites.rs` `AllocationSite::residual` : un site écrit dans un nom de paramètre
   (`InPlace::WrittenIntoParameter`) est décidé `Confined` quelle que soit l'escape estampillée ;
   à prouver contre `bindings/caller_owned_params`.
3. `reclaim/store_generation.rs` appelle `reclaim_reassigned_local` avec `StoreSite::Statement`
   aussi pour la queue d'un bloc-valeur (`walk/rewrite.rs`) ; la garde de `rearm_site` ne regarde
   que les numéros de portée, et `alias_handoff` suppose un statement du bloc du nom.
4. `walk/site_decision.rs` : un tampon de tableau déplacé par un chemin que `moved_out` ne voit pas
   est classé `Confined` (à comparer à `walk/exit_value.rs`).

**Garde** : un échantillon par point sous `AXLE_OWNERSHIP_AUDIT=1` et `--alloc-stats`.

**Sévérité** : 🟢 pour 1, 🟡 à établir pour 2 à 4 (le premier cas fuit, les autres ne sont pas
démontrés).

### §824 — Fuites que la relecture de `main..fix/ledger-sweep` a sondées 🟡

Les quinze soupçons de la relecture ont été sondés (`axle build -O 0/-O 2 --alloc-stats`) : aucun ne
libère deux fois ni ne lit une valeur libérée. Ceux qui restent fuient ; les programmes sont dans
les sondes, à reprendre en échantillons marqués. Les chemins sont sous `crates/2-sema/`.

| Fuite | Programme | Mesure | Cause et correction |
|---|---|---|---|
| une charge d'enum lue d'un champ puis passée à un constructeur `own` que `ctor_inline` épissure, ou rangée à la main dans un champ | `let c : Slot = h.s; let o = new Other(c);` ; `o.t = h.s;` | 1 allocation, 0 libération ; `let c = h.s;` seul équilibre | le local nommant un champ est chargé à toute remise que le contrôle de flux voit (`transfers.rs`, `charge_field_named_by`) : paramètre `own`, constructeur non épissuré, stockage qui déplace. Mais `ctor_inline` épissure `new Other(c)` avant les contrôles (un argument `Local` est une feuille pure) en `o.t = c`, et `Keep::of_stored_type` lit un enum à charge possédante comme `Retained` (une copie) : ni `c` ni `h.s` n'est chargé. `new Other(h.s)` n'est pas épissuré (une lecture de champ n'est pas une feuille pure) et est refusé par la porte d'allocation, qui lit le `own` déclaré. Deux portes, un verdict chacune. Correction : soit `ctor_inline` refuse d'épissurer un paramètre `own` dont le type possède une ressource (comme `factory_inline` refuse un `own`), soit la porte de stockage charge la source champ d'un enum à charge possédante. Garde : un échantillon `compile_fail/ownership/` sur `new Other(c)` attendant E0502, et le test unitaire du même cas dans `field_aliases.rs` |
| un pointeur brut sur un élément rangé dans un champ (`h.p = &xs[0] as ptr`) | sonde a8, `stored` : `fn stored(mut h : Holder) : i32 { let xs : i32[] = [3, 4, 5, 6]; unsafe { h.p = &xs[0] as ptr; } return 0; }` | local : 2 allocations, 1 libération, celle du tableau de `stored`, et `h.p` pend après le retour. Un paramètre `own` dans la même forme suit ce chemin depuis que `drop_insertion` lit `&p[i]` comme une lecture de la place (il fuyait avant) | pas une fuite : une question de contrat `unsafe`. La rétention de sortie et `borrow_alias` (`drop_insertion/walk/exit_retention.rs`, `drop_insertion/walk/decl.rs`) suivent un pointeur jusqu'à un nom ou une sortie, pas jusqu'à un stockage dans un champ ou un élément. À trancher : soit le contrat d'`unsafe` dit qu'un tel pointeur ne survit pas à la fonction propriétaire (`docs/src/interop/ffi.md` le dit), soit le stockage d'un alias de pointeur garde le propriétaire (une fuite au lieu d'un pointeur pendant). Garde : la sonde en échantillon, sous la décision prise |
| un tableau de chaînes rendu par un appel puis indexé au retour | `let words : string[] = mk(n); return words[0];` | -O0 : 1 allocation, 0 libération | `OwnedStringArrays::of` (`axle_sema/src/hir_passes/memory/string_acquire/owned_arrays.rs`) ne sème pas un local initialisé par un appel ; il faudrait le verdict qui prouve que l'appelé rend un tableau à lui (`drop_insertion/elements/owned_array_producers.rs`) |
| un élément d'un tableau possédé concaténé au retour | `let words : string[] = [...]; return "x" + words[0];` | -O0 : 1 allocation, 0 libération | une concaténation rend un tampon neuf, mais la rétention de sortie garde le tableau dont un élément est lu dans la valeur rendue |

Un lancement attendu par `await all` laisse aussi son argument : c'est la famille du §538.

**Garde** : chaque programme en `compile_pass` avec `// ALLOC_UNBALANCED:` sous sa famille ; une
correction retire la marque et abaisse `UNBALANCED_CEILING`.

**Taille** : S par ligne.
### §829 — Soupçons de la seconde relecture de la branche, à sonder 🟡

Relevés par la relecture et laissés par les correcteurs faute de preuve. La sonde de la dernière
colonne tranche ; une sonde verte devient un échantillon.

| Soupçon | Où | Sonde |
|---|---|---|
| un appel qui se gare (`@wait(parks)`) n'est pas une barrière de champ pour une garde relationnelle | `hir_analyses/bounds/relational/graph/field_barrier.rs` (`is_barrier`) | une garde sur `self.len` à travers `ch.receive()` pendant qu'une autre tâche réécrit `len` par un `Shared` |
| `Overwrite::AnyField` garde `Term::Len` | `hir_analyses/bounds/relational/` | un stockage par pointeur brut dans l'en-tête d'un tableau dynamique, puis une garde sur sa longueur |
| une clause d'héritage refusée est résolue une seconde fois | `hir_builder/type_def/class_inherit.rs` (`inheritance_of`) | une classe dont la clause est refusée : un diagnostic attendu, pas deux |
| `call_keeps_arg` et `kept_call_args` divergent pour un appelé `async` | `drop_insertion/bindings/value_positions.rs`, `call_moves.rs` | un `async fn` qui rend une vue de son argument, lancé avec un local nommé et avec `new T()` : équilibre attendu |
| `flow_extra_sites` ne filtre plus `moved_out` | `drop_insertion/reclaim/local_reclaim.rs` | `consume(a)` dans une branche, puis `a` réaffecté et lu après la jonction |
| la rétention de sortie ne tient plus un paramètre `own` adopté | `drop_insertion/walk/exit_retention.rs` (`held_with`) | `fn f(own p: T[]) { g(p); return; }` où `g` garde le tableau |
| un `drop` explicite puis `return` attend une seconde libération gardée par drapeau, reconnue au préfixe du nom | `drop_insertion/exit_paths_tests.rs` | `let a = new T(); if (c) { drop a; } return 0;` |
| la règle d'échappement de `StructInit` est dite par deux portes aux prédicats différents | `hir_passes/memory/escape/collector/` | un littéral de struct qui capture une allocation rendue |
| une fonction native qui rend son receveur reçoit `NoInput` | `hir_passes/memory/result_alias.rs` | une méthode native de la bibliothèque standard qui rend `self` |
| le refus `Borrows` n'existe que sur la porte de décrément | `hir_codegen/alloc/refcount/dec.rs`, `inc.rs` | un incrément sur un paramètre emprunté |
| la garde `if/while (i < xs.length)` posée à la construction reste valide quand `xs`, dont l'adresse est prise, est réécrit par pointeur avant l'accès | `hir_builder/bounds/**` (`invalidate_place` ne voit que `&xs` et une écriture par nom) | `var p = &xs; if (i < xs.length) { unsafe { *p = ys; } s = xs[i]; }` avec `ys` plus court : arrêt « out of bounds » attendu |

Les chemins sont sous `crates/2-sema/axle_sema/src/` sauf `hir_codegen` (`crates/3-codegen/axle_codegen/src/`).

**Taille** : S par sonde.

---

## Open items consolidated from the audits

Open findings the `.claude/audit/` and `.claude/ideas/` documents carried, verified against the
code when they were moved here. Each entry names the guard that keeps it fixed.

### §902 — A float→integer refusal has the dedicated text only at call arguments and `return` 🟢

A float passed where an integer is expected is refused with the dedicated factory `implicit_float_to_int_forbidden` (hint: `x as T`) only at a call argument (`hir_builder/ctx/diagnostics.rs:84`) and at a `return` (`hir_checks/types/return_type.rs:86`). A `let`, a plain assignment, a compound assignment and `++` / `--` reach the generic mismatch through `check_assignability`, so the same refusal reads differently by its form. Found by reading (2026-11-29): the slot door `slot_fit::fit_to_declared_slot` (`hir_builder/expr/coerce/slot_fit.rs:67`) is called at every slot site and does not carry the float→int branch.

Repro (by reading, not run):

```axle
fn main() : i32 {
    let n : i32 = 1.5;
    return n;
}
```

expected: the dedicated `implicit_float_to_int_forbidden` text with the `x as i32` hint, as the `return` form gives. Actual: the generic mismatch.

**Guard**: one `compile_fail` sample per door (`let`, assignment, call argument, `return`) that pins the dedicated text; red today for `let` and assignment.
**Where**: `crates/2-sema/axle_sema/src/hir_builder/expr/coerce/slot_fit.rs`, `crates/2-sema/axle_sema/src/hir_builder/ctx/diagnostics.rs`, `crates/2-sema/axle_sema/src/hir_checks/types/return_type.rs`, `crates/2-sema/axle_sema/src/error/msg/types.rs:168`.
**Size**: S
**Source**: `.claude/audit/decisions/2026-11-18-deciders-checks-builder.md`, Limits table (F3).

### §915 — A `share` under a condition, or a `drop` nested in a `defer` of a reassigned name, leaks on the path that skips it 🟡

REPRO (not re-probed at `HEAD`; the record reports it, and the ledger entry that named it, §482, was deleted as fixed by `6ef83fe0a` before this pass): a local that a later statement reassigns, released by a `drop` inside a `defer` or `finally`; and an object `share`d under an `if` whose other branch skips it. Build each with `axle build <file> -O 0 --alloc-stats`, run it, and compare the counts: `allocs > frees` is the leak. Which of the two still leaks is not known.

**Guard**: a `compile_pass` sample per form, with `ALLOC_UNBALANCED` marked for any form that still leaks, and the `alloc_balanced` sweep.
**Where**: `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/bindings/flagged_stores.rs`, `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/reclaim/`.
**Size**: M
**Source**: `.claude/audit/decisions/2026-11-17-ownership-decision-centre.md` §0 (remaining table), §0.B item 4; `git show 6ef83fe0a` (deleted §482).

### §916 — An element passed to an `async fn` is judged by the sync argument rule, which ends at the call and not at the `await` 🟡

REPRO: an element of an `own` array of objects (`Node[]`) passed to an `async fn`; the caller overwrites that element before the `await` runs. Today the program is correct and alloc-balanced, so no fault is shown; the open point is which rule protects the element. The element reclaim reads the sync `retains_arg` (`elem_disqualifier`, `reclaim_lends`) where an `async` callee keeps the argument until its `await` (`retains_arg_async`). Check with `axle build <file> -O 0 --alloc-stats` after reverting the overwrite to after the `await`.

**Guard**: a `compile_pass` sample with an `await` between the call and the overwrite, alloc-balanced; a unit test that forces the async answer in the element disqualifier and sees it red.
**Where**: `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/elements/elem_disqualifier.rs`, `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/elements/reclaim_lends.rs`, the `retains_arg_async` reader in `axle_hir_facts/src/ownership/retention/kept.rs`.
**Size**: S
**Source**: `.claude/audit/decisions/2026-11-17-ownership-decision-centre.md` §0.B "Open doubt", §4 row 5, §2 q1 table.

### §917 — A whole-field copy held in a local stays disqualified only if the holder's release is counted as a store of the field 🟠

REPRO (not run): a class holding an owning class-typed field; `let v = h.f;`, then the holder is released (`drop h`, or `h` passed as an `own` argument), then `v` is read. The field must stay disqualified and nothing may be freed twice. Whether `FieldWriters` counts the holder's release while a view lives is not settled by reading the code. Check with `axle build <file> -O 0 --alloc-stats` and by reading the field's disqualifier verdict.

**Guard**: a `compile_pass` sample of that shape, balanced or declared, and a unit test in `fields/field_writers` that is red when the holder's release is not counted.
**Where**: `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/fields/field_writers.rs`, `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/fields/disqualifier.rs`.
**Size**: S
**Source**: `.claude/audit/decisions/2026-11-17-ownership-decision-centre.md` §0.G.2 (b), step G2a.

### §918 — A copy inside a carried generic body may not be counted as a holder by the field plan 🟢

REPRO (not run): a generic class with an owning field, instantiated; a carried generic body stores one of the element values into a second holder. Whether the field-plan solve includes carried bodies (`iter_user_functions`) decides whether that copy counts. Not read at 2026-11-17; still unread at `HEAD` on 2026-11-29. Check with `axle build <file> -O 0 --alloc-stats` and by reading the plan's solve inputs.

**Guard**: a `compile_pass` generic-holder sample, alloc-balanced, and a corpus assertion that the carried holder is in the solve.
**Where**: `crates/0-base/axle_hir/src/program/query/function_scan.rs` (`iter_user_functions`), `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/fields/field_plan.rs`.
**Size**: S
**Source**: `.claude/audit/decisions/2026-11-17-ownership-decision-centre.md` §0.D.7.

### §944 — A parameter array aliased by a non-`own` local: no evidence yet whether it is rejected 🟡

The plan asks for a probe: `let a : T[] = param;` is either rejected by the ownership checker (E0504, a covered case) or accepted. If accepted, the alias gets a cleanup, and a free of the parameter buffer by the caller and by the alias is a double-free across the call boundary. The probe is not run yet; nothing in the tree pins the answer.

Repro: `fn f(p : i32[]) { let a : i32[] = p; }` — the expected answer is a compile_fail with E0504; the probe must confirm it.

**Guard**: `tests/samples/compile_fail/ownership/alias_param_array.axle` (`// EXPECT_ERROR: E0504`) if rejected; otherwise a `compile_pass` sample that frees exactly once.

**Where**: `crates/2-sema/axle_sema/src/hir_checks/ownership/flow/` (the E0504 check); `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/` (the alias cleanup, if accepted).

**Size**: S (probe), M (fix if accepted)

**Source**: `.claude/audit/proposals/codegen/codegen-unwind-consolidation.md` (step 3).

### §964 — `fuzz_sema` reproducer for a duplicate `HirNodeId` (I-SEMA-5) is not minted 🟠

A parse-clean source whose lowering mints two expression nodes with the same
`HirNodeId` is known to the fuzzer but is not committed: no minimised input is
under `crates/axle_fuzz/regression/fuzz_sema/`, so the stable mirror
`hir_well_formed` does not hold it. The missing fact is the reproducer itself: a
fuzz run must produce the crash, then the minimised input is dropped there and
replayed by the mirror, which must fail before the root-cause fix and pass after.

**Guard**: `crates/6-tools/axle_cli/tests/integration/hir_well_formed.rs`, replaying the input dropped under `regression/fuzz_sema/`.
**Where**: `crates/axle_fuzz/regression/fuzz_sema/` (new `.axle` file); `crates/axle_fuzz/fuzz_targets/invariants.rs` (the oracle that fires).
**Size**: S (one reproducer, then the fix it reveals).
**Source**: `crates/axle_fuzz/regression/README.md:L50-L60` ("Pending reproducers"); `.claude/audit/proposals/build-and-testing/FUZZING_18_05_2026.md`, Limits table.

### §981 — A `class` override is silently bypassed when the receiver is statically typed as the base 🟡

`class Chien : Animal` with an `override` method compiles and runs, but a receiver statically typed as `Animal` calls the base's method, with no diagnostic and no warning. The method is resolved statically in this case (no vtable), so the override is silently ignored. The review that found it did not replay the probe on the binary (its probe was badly written), so the exact behaviour must be re-measured first.

MINIMAL REPRO (to re-run on the binary, not yet verified): `class Animal { fn speak() : i32 { return 1; } }`, `class Chien : Animal { override fn speak() : i32 { return 2; } }`, then `let a : Animal = new Chien(); return a.speak();`. Expected exit 2; if the base method runs, exit 1.

MISSING FACT: whether the dispatch is meant to be static (a design decision) or dynamic. Either way, the minimum is a warning when an override is reached through a base-typed receiver; the choice of vtables is a separate decision.

**Guard**: a `compile_pass` sample that pins the exit code of the override call through a base-typed receiver, plus a `compile_fail` or warning fixture once the decision is taken.
**Where**: `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/method/` (the method call path) and the `override` check.
**Size**: M
**Source**: `.claude/audit/reviews/LANGUAGE_REVIEW_06_PLAN_ACTIONS_2026-10-14.md` (C5)

### §982 — A class store into a nullable field leaves the source readable, a store into a non-null field moves it 🟡

Two field shapes of the same store disagree on whether the value moves. `h.n = a;` into a `Node | null` field leaves `a` readable (refcount 7 in the 2026-11-09 measurement); the same store into a `Node` field makes the next read of `a` an E0501. Where the store does not move while the other side owns the value, a release can happen twice.

MINIMAL REPRO: `class Node { x : i32 }`, `class Holder { n : Node | null }`, then `let a = new Node(); h.n = a; return a.x;`. Expected: one rule. Observed: readable. With `n : Node` (non-null): E0501. Re-measure on the binary before fixing.

MISSING FACT: the store must stamp, once, whether it moves the source, for both field shapes.

**Guard**: a `compile_pass` for the nullable field and a `compile_fail` E0501 for the non-null field, each with `EXPECTED_EXIT`; the allocation-balance sweep on both.
**Where**: `crates/2-sema/axle_sema/src/hir_checks/ownership/` (the E0501 flow rules and the store move).
**Size**: M
**Source**: `.claude/audit/reviews/language-review-findings-2026-11.md` (§5, §7 item 1)

### §983 — The E0501 raised by a store says "consumed by an `own` argument" 🟢

The message names an `own` argument, but a store has none.

MINIMAL REPRO: `h.n = a; return a.x;` with a non-null field of a class: E0501 with the argument wording.

**Guard**: a `compile_fail` sample whose message is checked (or a unit test on the factory) for the store wording.
**Where**: `crates/2-sema/axle_sema/src/error/msg/` (the E0501 factories) and the store path of `hir_checks/ownership/`.
**Size**: S
**Source**: `.claude/audit/reviews/language-review-findings-2026-11.md` (§5, §7 item 2)

### §986 — A mutable global imported from a dependency is not refused as a constant 🟡

The same file refuses a mutable global read as a constant, but a `pub var` of a dependency crate is accepted. `HirGlobal` carries no mutability, so the check cannot see it. The prerequisite (reading a dependency's `pub const` in pass 1) holds by construction but has no multi-crate sample.

MINIMAL REPRO: crate A `pub var COUNT : i32 = 0;`; crate B `const X = A::COUNT;`. Expected: refused. Observed: accepted (re-measure).

MISSING FACT: the mutability of a global on `HirGlobal`.

**Guard**: a multi-crate `compile_fail` sample (crate A with the mutable global, crate B reading it as a constant).
**Where**: `crates/0-base/axle_hir` (`HirGlobal`), the constant check in `crates/2-sema/axle_sema/src/hir_checks/`.
**Size**: S
**Source**: `.claude/audit/reviews/language-review-findings-2026-11.md` (§2, §7 item 5)

### §987 — A user function that wraps `panicMsg` is not known never to return 🟡

Only symbols of `NEVER_RETURNS` (`crates/0-base/axle_common/src/abi/runtime_fn/mod.rs:100`) count, so `fn die(m : string) { panicMsg(m); }` does not end the path: a later `x.value` after `die(...)` is refused. A user function named `exit` is refused too (E0003, reserved prelude name). The fix needs an explicit mark (an annotation or a `Never` return type, see §472).

MINIMAL REPRO: `fn die(m : string) { panicMsg(m); }` then `fn f(x : Point | null) : i32 { if (x == null) { die("no"); } return x.value; }`. Observed: refused. Expected: accepted once `die` is marked never-returning.

MISSING FACT: an explicit never-return mark on a user function, read by the flow checks.

**Guard**: a `compile_pass` with the marked wrapper; a `compile_fail` for a wrapper whose body can return.
**Where**: the flow checks of `crates/2-sema/axle_sema/src/hir_checks/` (the call-never-returns test), fed by the mark.
**Size**: M
**Source**: `.claude/audit/reviews/language-review-findings-2026-11.md` (§2, §7 item 6)

### §1011 — `preserves_caller_locals` keeps the codegen caches across a scalar-argument call without proving that no global reaches a caller local 🟠

`preserves_caller_locals` answers true for a callee that does not throw and whose arguments are all scalars, so codegen keeps its load and heap-pointer caches across the call. That holds only if no frame-local handle is reachable through a global. The question was not proved, and no repro was found. A program that publishes a local's handle in a global, then calls a scalar-argument callee that writes through that global, would read a stale cache: a silent miscompile.

MINIMAL REPRO (to build, not yet written): `var g : i32[];` a global; `fn poke(n : i32) : i32 { g[0] = n; return 0; }`; `fn f() : i32 { let a : i32[] = new i32[4]; g = a; a[0] = 1; poke(2); return a[0]; }`. Expected 2 (the callee writes the caller's buffer through the global); if a stale cached load is kept, the program returns 1. Re-measure on the binary first.

MISSING FACT: a proof (or a stamp) that a local's storage is not reachable from any global once the callee is called, or the refusal of the scalar-argument rule when a global of a matching type exists.

**Guard**: a `compile_pass` with the repro above and its `EXPECTED_EXIT` (2), kept red on the current rule if the repro is confirmed; the rule narrowed or proven in the same commit.
**Where**: `crates/2-sema/axle_sema/src/hir_analyses/effects/call_effects.rs` (`preserves_caller_locals`), `crates/3-codegen/axle_codegen/src/hir_codegen/expr/calls.rs` (the cache clear).
**Size**: M
**Source**: `.claude/audit/proposals/sema-analyses/2026-11-18-callee-writes-and-schema-bundle.md` (Open questions, last item)

### §1013 — The out-of-memory policy differs by tier 🟡

The review notes that a failed allocation is handled differently per tier: the arena slow path, the heap, the huge tier and the shared allocator do not share one behaviour (abort, null, or an exception). A program therefore cannot know from its source what an allocation failure does. Not verified in depth: the review lists the sites from the code of the day.

MISSING FACT: the policy per tier, written as one rule, and the decision whether an allocation failure is a diagnostic, an abort, or a catchable error.

**Guard**: a runtime test per tier that forces the failure path (the allocator returning null) and pins the chosen behaviour.
**Where**: `crates/4-runtime/axle_runtime/src/mem/` (the arena slow path, the heap, the huge allocator, `Shared`), `crates/3-codegen/axle_codegen/src/hir_codegen/alloc/`.
**Size**: S
**Source**: `.claude/audit/reviews/axle-surface-syntax-review-2026-11.md` (X-04)
