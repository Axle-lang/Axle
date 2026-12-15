# Vision — la syntaxe d'Axle sous l'angle erreurs, effets et concurrence

Expert 7 sur 10. Lentille imposée: erreurs (`!`, `try`, `catch`, `finally`, `defer`, `throws` retiré), effets (ce qui peut échouer, suspendre, parker, traverser un thread), concurrence (`spawn`, `async fn`, `await`, `await all`, `Thread`, canaux, `synchronized`, `@wait(parks)`, closures capturantes). Ma vision est tirée par cette lentille, sans ignorer le reste (types, mémoire, modules, annotations, manifeste).

Périmètre réellement lu, pour que ce qui suit soit vérifiable:

- **Lu en entier**: `docs/public/language/tour.md`, `docs/public/errors/error-handling.md`, `docs/public/concurrency/tasks-and-async.md`, `docs/internal/errors/failure-transport.md`, `docs/internal/language.md`, `docs/internal/north-star.md`, `docs/internal/frontend/README.md`, `docs/internal/errors/README.md`, `docs/public/vectorisation/annotations.md`.
- **Lu en partie**: `docs/public/concurrency/async.md` (l. 100–230), `docs/public/language/generics-and-traits.md` (l. 120–440), `docs/public/memory/memory.md` (l. 587–650), `docs/public/memory/shared.md` (l. 455–500), `docs/public/errors/errors.md` (l. 85–145), `docs/public/stdlib/overview.md` (prélude), `docs/internal/memory/README.md` (début).
- **Titres seulement**: `enums.md`, `pattern-matching.md`, `conventions.md`, `concept-index.md`, `ffi.md`, `projects.md`, `tasks.md`, `concurrency-primitives.md`, `async-io.md`, `shared.md`, `escape-and-promotion.md`, `simd*.md`, `exporting.md`. Les pages de référence stdlib auto-générées ne sont pas lues.
- **Échantillons**: 17 `compile_pass` (concurrency, exceptions, ownership, classes, structs, match_expr, enums, ffi, generics, loops, control_flow, simd, unsafe, net, operators, dont `local_object_lent_to_a_thread_and_joined_before_the_scope_ends.axle`, `async_fn_reaches_a_channel_receive_through_spawn.axle`, `catch_expr_default.axle`, `error_set_bang.axle`, `call_site_grants_mirror_the_parameter.axle`, `synchronized_shared_counter_threads.axle`, `finally_runs_on_both_paths.axle`, `int_intent_checked.axle`); 6 `pending_features` (`spawn_throw_from_synchronized_body.axle`, `try_catch_ctor_throw.axle`, `match_nullable_enum_with_null.axle`, `nested_class.axle`, `nested.axle`, `type_operations.axle`); 5 `compile_fail` (`a_program_cannot_declare_a_wait.axle`, `inline_on_a_struct.axle`, `break_outside_loop.axle`, `ambiguous_constructor_call.axle`, `readonly_write_outside_ctor.axle`).
- **Exemples et stdlib**: `examples/snake/src/model/game.axle`, `examples/mario/src/main.axle`; `crates/5-stdlib/axle_stdlib/axle/` — `collections/arraylist.axle`, `concurrent/concurrent.axle`, `io/io.axle` (par recherche), `ffi/libc/fs.axle`, `text/json.axle`, `net/http.axle`.

Je n'ai ni compilé ni exécuté quoi que ce soit: les affirmations sur le comportement viennent de la lecture. Les points marqués *à vérifier* en sont.

---

## (a) Audit de l'existant

### a.1 Ce qui tient, et qu'il ne faut pas casser

- **Le `!` dans la signature est la bonne idée.** `fn divide(a : i32, b : i32) : i32 ! ArithmeticException` se lit comme une somme (« un `i32`, ou une `ArithmeticException` ») (`docs/public/language/tour.md`, l. 1388–1392). La signature est le contrat, et la règle de non-silence totale (`error-handling.md`, l. 133–137) tient: tout échec listé est propagé ou capturé, y compris la famille `RuntimeException`.
- **Un handle `Future<T>` consommé par un seul verbe, `await`**, avec un backing qui est une propriété du handle et non du site (`tasks-and-async.md`, l. 9–13). C'est le bon réflexe, mais il est appliqué à moitié (voir a.3).
- **Les marqueurs d'appel miroitent les marqueurs de paramètre**: `reset(mut p)`, `keep(own b)`, `keep(new Box(2))` sans marqueur pour un temporaire (`tour.md`, l. 1243–1247; `compile_pass/ownership/call_site_grants_mirror_the_parameter.axle`). Le compilateur reçoit l'intention au site: c'est excellent et je le garde.
- **`match` avec `=>` seul**, `match type T`, `T | null` avec `?.` et `??`: cohérents.
- **`let` / `var`** répond à une question unique, « le nom peut-il recevoir une autre valeur ? ».

### a.2 La défaillance est dans la signature, mais le parking ne l'est pas

Le `!` dit qu'un appel peut échouer. Il ne dit rien du fait qu'il peut **parker** la tâche qui l'exécute. Or cette propriété existe, et elle a des conséquences fortes:

- `fn consume(ch : UnboundedChannel) : i32 ! InterruptedException { return ch.receive(); }` (`tests/samples/compile_pass/concurrency/async_fn_reaches_a_channel_receive_through_spawn.axle`, l. 12–14). La signature montre `InterruptedException`, mais rien n'indique que la fonction parke. Un lecteur ne le sait qu'en essayant de l'appeler depuis un `async fn` et en recevant **E0767** (`docs/public/errors/errors.md`, l. 423; `tasks-and-async.md`, l. 372).
- Le parking est **inféré transitivement**. E0767 couvre « une fonction qui parke, directement ou par les fonctions qu'elle appelle », et interdit tout appel **à travers une valeur de fonction**, « capturante ou non » (`tasks-and-async.md`, l. 372). Donc la contrainte la plus gênante est précisément celle qui n'est pas visible.
- Le compilateur sait déjà ce qu'est un parking: les natives du stdlib le portent par `@wait(parks)` (`crates/5-stdlib/axle_stdlib/axle/concurrent/concurrent.axle`, l. 77, 94, 196, 242, 248). Mais `@wait` est réservé au stdlib (`docs/public/vectorisation/annotations.md`, l. 124–126): le savoir existe, il n'est pas écrivable par l'utilisateur, et il n'apparaît pas dans la signature qu'il lit.

### a.3 Trois façons de consommer, trois lancements, deux résultats

- `Future<T>` se consomme par `await` (`tour.md`, l. 1594, 1638–1643).
- `Thread` se consomme par `.join()`, qui **ne rend pas la valeur**: « The body's own return value stays on the thread » (`tasks-and-async.md`, l. 322–325). Un `thread` qui calcule un résultat le perd, ou le laisse à un lecteur qui n'a pas de handle pour le prendre.
- `Future<T>` a une méthode de délai, `t.timeout(ms)`, qui n'est pas un `await` et qui doit être écrit ainsi: « Writing `await t.timeout(ms)` is a type error » (`tour.md`, l. 1650–1652). La méthode a donc un statut à part, qui ne se voit pas à la lecture.
- **Le même nom `run` désigne deux opérations**: `Thread::run(f, args…)` statique, et `t.run()` d'instance (`tasks-and-async.md`, l. 286–288; `concurrent.axle`, l. 69 `pub extern "C" fn run(self) : void`). Seule la paire `::` / `.` les distingue.
- `Thread` exige `use std::concurrent::Thread;` (`tour.md`, l. 1659–1661), mais la règle d'import est floue (a.12).

### a.4 Deux `sleep`, une attente qui parke et une qui suspend

- Le prélude donne `sleep` comme fonction libre (`docs/public/stdlib/overview.md`, l. 112) et « the prelude `sleep(ms)` parks its task » (`tasks-and-async.md`, l. 497–498).
- `Async::sleep(ms) : Future<void>` est une méthode statique native (`concurrent.axle`, l. 41), attendue par `await Async::sleep(5)` (`async_fn_reaches_a_channel_receive_through_spawn.axle`, l. 23).
- Même idée, deux noms, un qui parke et un qui suspend, distingués seulement par le contexte. Le lecteur qui écrit `sleep(5)` dans un `async fn` obtient une erreur de restriction, pas une réponse à sa question.

### a.5 La suspension est bridée dans une boucle, et la sortie est une récursion

- **`await` est refusé dans une boucle d'un `async fn`** (E0721, `tasks-and-async.md`, l. 367). La solution documentée est « make the loop body a recursive `async fn` » (même tableau). Une boucle d'accept est donc une récursion sans cas de base, qui « holds one live frame per connection it has served, for the lifetime of the process » (`tasks-and-async.md`, l. 374–377). Les pages lues ne donnent pas la raison de la restriction: *à vérifier* avant de la lever.
- **L'échappatoire vers du bloquant est un `spawn` plus un `await`** (E0767: « spawn the call and await the handle », `tasks-and-async.md`, l. 372). C'est correct mais pesant: l'intention « appel bloquant depuis une coroutine » demande trois lignes et un détour par un handle.
- **`await` est refusé dans `defer`, `try` avec `finally`, et `synchronized`** (E0722, même tableau). Deux de ces trois raisons sont naturelles; la troisième (`try` avec `finally`) est une conséquence d'un choix de sémantique du `finally` (a.8), pas d'un fait de concurrence.

### a.6 Le timeout n'a pas la même sémantique selon le backing, et le dit mal

- « On expiry a coroutine is cancelled, while a `spawn`ed task runs on to its end with nobody waiting for its value » (`tour.md`, l. 1652–1654). La différence est dans une phrase, pas dans la forme de l'appel: `await h` et `h.timeout(ms)` ont le même air.
- Une tâche lancée puis abandonnée est **permise**: `spawn` sans attente ni `detach` compile. La famille de samples `abandoned_task_result_is_released_once.axle` le prouve. Un `Thread` lâché sans `join()` est « detached » (`tasks-and-async.md`, l. 339–341). Le même geste, deux conséquences, aucune marque au site.

### a.7 Les erreurs: une syntaxe en trois coups pour une même chose

- **`expr catch e { … }`** exige un handler qui se termine par `value;` avec un point-virgule, ou une sortie (`tour.md`, l. 1432–1433; `error-handling.md`, l. 358–365). Le sample `compile_pass/exceptions/catch_expr_default.axle` l. 21–23 l'écrit `99; // handler supplies fallback`. La valeur d'un bloc est donc une instruction qui se termine par `;`, ce qu'aucun autre bloc du langage ne fait.
- **`throw` construit sans `new`**: `throw ArithmeticException("division by zero");`. `throw new X()` est refusé en E0001 (`error-handling.md`, l. 310–311). Partout ailleurs, `new` construit une valeur à objet. Une exception est un objet, et elle est la seule qu'on construit sans `new`.
- **Trois formes de nettoyage, trois ordres**:
  - `defer` s'exécute à la sortie du bloc qui l'a enregistré;
  - `finally` s'exécute après le `catch`, et après les `defer` du bloc (`error-handling.md`, l. 496–501: « runs the deferred bodies first, then the finally »);
  - `try (r : T = init) { }` ferme la ressource avant le `catch` et avant le `finally` (`tour.md`, l. 1552–1553).
  Un lecteur doit retenir trois règles d'ordre pour écrire un nettoyage.
- **Le `!` n'est pas un handle**: `?` est refusé (`error-handling.md`, l. 347–350) avec une raison bien énoncée. La propagation est implicite à chaque site, ce qui est léger, mais la ligne `let raw : string = readFile(p);` ne dit pas qu'elle peut échouer. Le site ne montre rien; la signature de la fonction englobante dit tout. C'est un choix défendable, à assumer explicitement (vision, principe P2).
- **`panicMsg` est `: void`, sans type `Never`**: `let x : i32 = panicMsg("m");` est une erreur de type (`error-handling.md`, l. 629–631). Le narrowing après `exit` ou `panicMsg` est donc une règle spéciale du compilateur, pas un fait du type.

### a.8 Les effets s'arrêtent à la porte des valeurs de fonction

- Le type d'une fonction valeur, `(i32) => i32`, n'écrit **aucun** effet (`tour.md`, l. 1346–1348). Une fonction qui lève, ou qui parke, ne peut pas se dire dans le type qu'on lui passe.
- Une lambda `async (params) => body` est une erreur de parse (`tour.md`, l. 1377; `north-star.md`, l. 80). Il n'existe donc pas de type de coroutine en valeur.
- `failure-transport.md` (l. 105–107) l'explique: une valeur de fonction (dispatch row, cible de `spawn`, lambda levée) est atteinte par l'ABI à pointeur gras, « which has no slot for one ». Donner un effet à un type de fonction suppose donc de toucher l'ABI, pas seulement la syntaxe. C'est un vrai coût, et il rend l'absence actuelle compréhensible.
- La lambda capture implicitement: « A lambda that reads an enclosing binding captures it by value » (`tour.md`, l. 1357–1358). Ce qui est capturé n'est pas écrit: un lecteur ne voit la capture qu'en lisant le corps, et la restriction E0731/E0733/E0734 ne se lit pas à la déclaration.

### a.9 Les codes d'erreur ne désignent pas une cause

- **E0001 est un fourre-tout**. Au moins sept règles sans lien le portent:
  - classe qui étend `Exception` (`errors.md`, l. 263);
  - `throw new X()` (`error-handling.md`, l. 311);
  - `@inline(always)` avec `@heat(cold)` (`annotations.md`, l. 245–247);
  - champ `@link` écrit deux fois (`annotations.md`, l. 155);
  - entrée de `Thread::run` qui est une fermeture (`tasks-and-async.md`, l. 334);
  - membre d'un `catch` union qui n'est pas une `Exception` (`error-handling.md`, l. 452);
  - premier champ d'une exception qui n'est pas `message` (`error-handling.md`, l. 266).
  Corriger une erreur E0001 demande de relire le message, pas de consulter le code.
- **E0004 désigne trois choses**: réaffecter un `let` (`tour.md`, l. 327–328), écrire un champ `readonly` hors constructeur (`tour.md`, l. 1193–1195; `compile_fail/classes/readonly_write_outside_ctor.axle`), réaffecter un paramètre (`tour.md`, l. 383–386). Les trois ont des remèdes différents.
- Le sample `compile_pass/exceptions/error_set_bang.axle` (l. 2–3) décrit `!` comme « a surface alias of `throws E` ». La décision de retirer `throws` est pourtant actée (`memory/MEMORY.md`, entrée « Error model »). Commentaire périmé, donc de la dérive de doc.

### a.10 Les noms de stdlib ne disent pas le mode d'échec

Dans `crates/5-stdlib/axle_stdlib/axle/collections/arraylist.axle`:

| Nom | Mode d'échec réel | Ligne |
|---|---|---|
| `get(i) : T \| null` | rend `null` | 222 |
| `getUnchecked(i) : T` | sans garde, gardé par E0708 (unsafe) | 256 |
| `elementAt(slot) : T` | **abort** (`panicMsg`) hors bornes | 120–125 |
| `elementAtChecked(slot) : T ! IndexOutOfBoundsException` | **lève** | 133–138 |
| `set(i, v) : bool` | rend `false` | 270 |
| `setUnchecked(i, v) : void` | sans garde, unsafe | 288 |
| `removeAt(i) : T ! IndexOutOfBoundsException` | lève | 322 |

« Checked » veut dire **lève** ici, et « Unchecked » veut dire **non gardé**. `elementAt` est un troisième mode (abort) sans suffixe. Quatre modes, trois suffixes, et un suffixe qui change de sens selon la ligne.

Le tri a trois noms: `sort(mut self)` (l. 419), `sortDescending(mut self)` (l. 435), `sort(mut self, dir : Sort)` (l. 457). Une seule opération, deux graphies, et une surcharge par arité.

### a.11 Les receveurs et les marqueurs ne suivent pas une règle unique

- `io/io.axle`: `File.close(self)` à la l. 262, mais `FileInputStream.close(mut self)` à la l. 393 et `FileOutputStream.close(mut self)` à la l. 510. La même opération, sur trois classes, reçoit deux receveurs différents. Dans un `close`, l'écriture est-elle réelle ou non ? Le receveur ne le dit pas de façon cohérente.
- `examples/snake/src/model/game.axle`, l. 18–22: le trait `World` déclare `fn applyCommand(c : Command) : void;`, `fn step() : void;`, `fn finished() : bool;`, sans `self`. Or `north-star.md` l. 29 dit que tout receveur d'un `trait` est explicite, et `tour.md` l. 54 écrit `fn greet(self, name : string) : string;`. L'exemple contredit la spec. *À vérifier*: le parseur accepte-t-il les deux ?
- `tests/samples/compile_pass/concurrency/synchronized_shared_counter_threads.axle`, l. 26 et 37: le paramètre est `mut c : Shared<Counter>`, et le lancement écrit `Thread::run(bump, mut c, 250)`. Or `tour.md` (l. 1281–1283) dit qu'un `Shared<T>` « takes none » de marqueur. Le marqueur dépend donc du **paramètre déclaré**, pas du type: la règle n'est pas celle qu'on lit.
- `tests/samples/compile_pass/enums/enum_method_mut.axle`, l. 14: `fn toggled(mut self)` sur un `enum`. Or `mut` sur un `enum` en **paramètre** est refusé en E0797 (`tour.md`, l. 1231). Le receveur et le paramètre suivent deux règles différentes pour la même valeur.

### a.12 Imports et prélude: une règle, trois exceptions

- `Thread` demande un `use` (`tour.md`, l. 1659–1661).
- `AtomicI32` n'est pas dans la liste de la prélude (`docs/public/stdlib/overview.md`, l. 108–115), et pourtant `compile_pass/concurrency/local_object_lent_to_a_thread_and_joined_before_the_scope_ends.axle` l. 22 l'utilise sans `use`, alors que `compile_pass/stdlib/concurrent/atomics.axle` l'importe. *À vérifier*: la prélude réelle et la prélude documentée divergent.
- Les exceptions sont « auto-imported » (`error-handling.md`, l. 215–216), mais les samples les importent (`use std::lang::IllegalStateException;`, `local_object…`, l. 6).

### a.13 Les annotations disent « implémente » de deux façons

- `class Point : Eq` (`:` liste les traits) et `@derive(Eq)` (synthétise les membres) disent la même chose: « Point est comparable ». Deux graphies pour une seule idée (`tour.md`, l. 57; `annotations.md`, l. 284–318).
- `@target(os = linux)` et `@target(os = [linux, macos])` coexistent (`crates/5-stdlib/axle_stdlib/axle/ffi/libc/fs.axle`, l. 97–103; `annotations.md` ne montre que la forme nue; `projects.md`, l. 321 montre la liste).
- `@wait(parks)` est réservé au stdlib (a.2). `@upsert` aussi n'est pas un choix de l'utilisateur, mais la page ne le dit pas comme une restriction.

### a.14 Les lacunes du modèle de défaillance sont celles des frontières

Les constructions qui échouent ou que l'on lance sont justement celles qui restent en attente:

- `pending_features/codegen_incomplete/try_catch_ctor_throw.axle`: un `throw` dans un constructeur n'est pas capturé par le `try` qui englobe le `new` (le sample le dit: le lowering du `new` saute le corps du constructeur).
- `pending_features/codegen_incomplete/spawn_throw_from_synchronized_body.axle`: une levée dans un `synchronized` dans une tâche n'a pas de test d'ordre (défaire le verrou, dérouler).
- `failure-transport.md` (l. 258–260): « Sites that cannot carry the failure (a foreign declaration, a constructor, an `await`, a spawn) still probe the per-thread slot ».

La règle « tout échec est dans la signature » est donc vraie pour les fonctions, mais pas encore pour les constructeurs, les `await`, les `spawn`. Pour un lecteur, c'est la même promesse, faite dans trois endroits, tenue à deux sur trois.

### a.15 Syntaxe de tête et d'en-tête: deux familles

- `if (cond) { … }`, `while (cond)`, `for (x of xs)`, `synchronized (c) { … }`, `try (r : T = init)`: des parenthèses.
- `match x { … }`: pas de parenthèses.
- `match` accepte deux graphies pour un variant, `Circle(r)` et `Shape::Circle(r)` (`tour.md`, l. 173–176).

Coût de lecture faible, mais chaque graphie en plus est une question de plus à se poser en relisant.

### a.16 Ce qui reste à faire sans que la syntaxe le sache

Les fichiers `pending_features/local_imports/nested.axle` (`use super::helpers`) et `codegen_incomplete/nested_class.axle` (une `struct` et une `fn` imbriquées dans une fonction, avec `a + b;` sans `return`) montrent la frontière entre la syntaxe acceptée et celle qui compile. Le cas `inner_add` est instructif: la syntaxe admet une fonction dont le corps n'a pas de valeur de sortie. Un `fn` imbriqué qui doit rendre une valeur sans `return` est un oubli, pas un style, et le parseur ne le signale pas.

---

## (b) Principes directeurs (hiérarchisés)

**P1. La signature dit tout ce qu'un appel peut faire d'autre que rendre sa valeur.** Trois sorties possibles, dans une seule clause lue de gauche à droite: un échec (`! E`), un parking (`parks`), et la nature de la fonction (`async`). Une fonction se lit sans ouvrir son corps.

**P2. Le site ne marque que ce qui change de main, de thread ou de couleur.** Suspendre (`await`), lancer (`spawn`, `thread`), transférer (`own`), abandonner explicitement (`detach`). Pas de `try` devant chaque appel fallible: la signature est le contrat, et répéter le contrat à chaque ligne est du bruit. Le site dit *quand*, la signature dit *quoi*.

**P3. Un handle, un verbe.** `Future<T>` est le seul handle de tâche, de coroutine et de thread. Il se consomme par `await`, et seulement par lui. Le lancement dit le backing (`spawn`, `thread`, un appel `async`). Le délai est une clause de `await`, pas une méthode.

**P4. Rien ne se perd en silence.** Une tâche lancée est attendue ou `detach`-ée. Un timeout dit ce qu'il annule (une coroutine) et ce qu'il laisse courir (une tâche, un thread).

**P5. Une seule manière par intention.** Une seule façon de lever (`throw new X`), de capturer (`catch`), de donner une valeur à un bloc (`=>`), de sortir d'un bloc (`return`, `throw`, `break`, `continue`, ou un appel `never`), de nettoyer (`defer` ou la ressource d'un `try`), de dire l'absence (`T | null`) ou l'échec (`! E`).

**P6. Un code d'erreur désigne une cause; un nom désigne un mode d'échec.** `E0001` et `E0004` éclatent. `get`, `…Checked`, `…Unsafe`, et une sortie qui abort ont chacun un nom, et le nom ne change pas de sens.

**P7. Inférence locale, déclaration aux frontières.** Dans un module, le compilateur infère les effets (`parks`) et les montre à l'éditeur. Aux frontières (`pub`, `extern`, entrée du programme), l'effet doit être écrit, et le compilateur refuse le mensonge (un `pub` qui parke sans le dire est refusé). Le compilateur reçoit l'information sans que l'auteur la retape partout.

**P8. `@` ne change pas le sens d'un programme.** Il donne une indication (`@vectorize`, `@unroll`, `@inline`, `@heat`, `@float`), ou une contrainte de layout ou de plateforme. Le sens (un échec, un parking, une propriété de handle) vit dans le type ou dans la signature, pas dans une annotation que personne ne lit au même endroit.

**P9. La légèreté du cas courant.** Une fonction pure n'a aucun marqueur. Un `await` sur un handle attendu n'en a aucun. Un `spawn` dont les arguments sont des scalaires n'en a aucun. La cérémonie n'apparaît qu'au franchissement d'une frontière ou d'un transfert de propriété.

---

## (c) La syntaxe proposée, construit par construit

Chaque construction suit le même gabarit: l'avant, l'après, la justification DX, ce qu'elle dit au compilateur. Les noms de stdlib proposés sont marqués dans l'exemple complet (`scratch.axle`).

### C1. La clause d'effets : `! E, parks`

Avant:

```axle
// Le parking existe, mais il n'est pas écrit: seul E0767 le révèle plus tard.
fn receive(self) : i32 ! InterruptedException;
// L'annotation n'est écrivable que dans le stdlib.
@wait(parks)
pub extern "C" fn join(self) : void ! IllegalStateException;
```

Après:

```axle
// La clause `!` liste tout ce qui peut sortir de l'appel en plus de sa valeur:
// un échec, et le fait de parker la tâche qui l'exécute.
fn receive(self) : i32 ! InterruptedException, parks;

pub extern "C" fn join(self) : void ! IllegalStateException, parks;

// Un `pub` qui parke sans l'écrire est refusé. Dans le module, `parks` est inféré
// et l'éditeur l'affiche sur la signature.
pub fn settle(batches : Batch[]) : void ! InterruptedException, parks { … }
```

Règles:

- `parks` est un mot contextuel, valable seulement dans la clause `!`.
- Il est **déclaré** aux frontières: `pub`, `extern`, entrée du programme (`main`). Il est **inféré** à l'intérieur d'un module, et affiché par l'éditeur.
- Une fonction qui écrit `parks` sans parker est refusée (c'est un contrat qui ment, dans l'autre sens).
- E0767 reste, mais son texte change: « appel d'une fonction qui parke depuis un `async fn` ».

DX: un lecteur sait, à la signature, quelles fonctions bloquent le thread qui les porte. La règle « rien à écrire dans un module privé » évite la viralité complète de l'async (chaque appelant re-annoté).

Ce que ça dit au compilateur: l'effet est un fait de l'interface. Il alimente E0767 sans parcourir le graphe d'appels, et il devient une propriété des valeurs de fonction (C9), ce qui supprime la règle « jamais à travers une valeur de fonction ».

### C2. `await` dans une boucle, et `async fn` inchangé

Avant (la récursion imposée):

```axle
async fn acceptLoop(srv : ServerSocket) : void ! IOException {
    let peer : Socket = await srv.acceptAsync();
    spawn serve(peer);
    await acceptLoop(srv);   // une frame vivante par connexion servie
}
```

Après:

```axle
async fn acceptLoop(srv : ServerSocket) : void ! IOException {
    while (true) {
        let peer : Socket = await srv.acceptAsync();
        detach spawn serve(own peer);
    }
}
```

Justification: la récursion est une solution au cas d'une boucle, pas une écriture. Une boucle awaitée est l'écriture la plus courante d'un serveur.

Ce que ça dit au compilateur: chaque `await` est un état numéroté de la machine à états (`tasks-and-async.md`, l. 465–468). Une boucle est un graphe d'états qui revient en arrière. Le compilateur doit donc savoir que la frame ne grandit pas: c'est le travail de codegen qu'il faut mesurer (risque R6).

### C3. L'échappatoire bloquante : `await blocking`

Avant:

```axle
async fn fetch(url : string) : string ! IOException {
    let h : Future<string> = spawn blockingGet(url);   // E0767 sinon
    return await h;
}
```

Après:

```axle
extern "C" from "axle_fx" {
    fn fxFetch(currency : string) : string ! IOException, parks;
}

async fn fxRate(currency : string) : string ! IOException {
    return await blocking fxFetch(currency);
}
```

Justification: la coroutine a besoin d'un moyen **écrit sur la ligne** d'appeler un parking. `blocking` le dit, sans handle intermédiaire, et sans obliger l'auteur à créer une tâche pour un seul appel.

Ce que ça dit au compilateur: l'appel est exécuté sur le pool d'offload (`tasks-and-async.md`, l. 477–482), le résultat revient à la coroutine. C'est exactement le mécanisme qui existe déjà: on le rend nommable.

### C4. `pause` et `delay`, fin du double `sleep`

Avant:

```axle
fn waitBriefly() : void { sleep(50); }                 // parke la tâche
async fn waitAsync() : void { await Async::sleep(50); } // suspend la coroutine
```

Après:

```axle
fn waitBriefly() : void ! parks { pause(50); }
async fn waitAsync() : void { await delay(50); }
```

Justification: deux noms, deux effets, lisibles à la ligne. Le contexte ne choisit plus le sens.

Ce que ça dit au compilateur: `pause` est un parking (`! parks`), `delay` retourne un `Future<void>`: l'effet est dans le type de l'appel, pas dans le corps.

### C5. Trois lancements, un seul type de handle

Avant:

```axle
let a : Future<i32> = spawn work(1);       // tâche, pool
let b : Future<i32> = fetch(2);            // coroutine, pour l'async
let t : Thread = Thread::run(work, 3);     // thread OS, valeur perdue
t.join();
```

Après:

```axle
let a : Future<i32> = spawn work(1);       // tâche sur un carrier du pool
let b : Future<i32> = fetch(2);            // coroutine, sur la boucle
let c : Future<i32> = thread work(3);      // thread OS, valeur rendue au await
let r : i32 = await c;
```

Justification: le lancement dit le backing, et le handle est le même. `thread` remplace `Thread::run` et `Thread::create`+`run()`. `join` disparaît (C8). La valeur de retour n'est plus perdue.

Ce que ça dit au compilateur: `thread` demande un thread OS et un slot de handle comme `spawn`, mais la valeur de retour est stockée dans le handle (la même voie que pour `spawn`), donc l'ABI d'`await` ne change pas.

### C6. Les transferts se marquent au lancement

Avant:

```axle
let c : Shared<Counter> = share new Counter();
let t : Thread = Thread::run(bump, mut c, 250);  // mut sur un Shared: règle tordue
```

Une valeur empruntée passée à un lancement est refusée (E0509, `tasks-and-async.md`, l. 58–60), sans marqueur au site.

Après:

```axle
let batch : Batch = readBatch(path, policy);
let h : Future<Verdict> = spawn ingest(own batch, policy, progress);
// `batch` n'existe plus pour l'appelant: `own` a transféré la propriété.
let c : Shared<Ledger> = share new Ledger();
let h2 : Future<Verdict> = spawn ingest(own other, policy, progress);
// ledger partagé: pas de marqueur, comme pour un appel de fonction.
```

Règle: au lancement, une valeur qui change de propriétaire porte `own` (comme au site d'un appel de fonction à paramètre `own`). Un `Shared<T>` est passé sans marqueur (la règle de l'appel, `tour.md`, l. 1282–1283). Un objet ou un tableau emprunté est refusé **au site**, avec E0798, comme pour un appel ordinaire: une seule erreur, une seule grammaire.

DX: le lecteur voit quelle valeur quitte la fonction. Le même marqueur sert à l'appel et au lancement.

Ce que ça dit au compilateur: le franchissement de thread est une propriété du site, pas une vérification après coup (E0509 et E0734 deviennent des refus au site, avec le même code que pour l'appel).

### C7. `detach`: le seul lancement sans attente

Avant:

```axle
spawn reportProgress(n);        // rien n'attend: compile, et ne dit rien
let t : Thread = Thread::run(logAll, lines);   // lâché sans join: detached
```

Après:

```axle
detach spawn reportProgress(n);  // explicite, et son corps ne peut pas échouer
```

Règle: une `Future` qui n'est ni consommée (`await`) ni `detach`-ée est une erreur, au niveau de la fonction qui l'a lancée. Une tâche détachée est sans `!`, ou ses échecs sont écrits sur la sortie d'erreur par le runtime (*à décider*; je retiens la première option: plus simple à lire).

DX: un lecteur sait qu'aucune réponse ne reviendra.

Ce que ça dit au compilateur: la durée de vie du handle est une obligation. Le compilateur sait qu'une `Future` n'est pas perdue, et le runtime sait qu'il n'a pas besoin d'un slot de résultat.

### C8. Un verbe pour consommer, et le délai est une clause de `await`

Avant:

```axle
let v : i32 = await t;                  // Future
let w : i32 = t.timeout(500);           // méthode; `await t.timeout` est une erreur de type
let r : Thread = Thread::run(f, 1);
r.join();                               // Thread: E0719 si on écrit `await r`
```

Après:

```axle
let v : i32 = await t;
let w : i32 = await t timeout 500 catch e { return -1; };
let r : i32 = await thread f(1);
```

Règles:

- `await h` consomme un handle, quel que soit son backing; un échec de la tâche est relevé à `await`, comme aujourd'hui.
- `await h timeout ms` rend `T ! TimeoutException`: le délai est une erreur comme une autre, capturable avec `catch`.
- Sur une coroutine, le délai **annule**. Sur une tâche ou un thread, le délai rend la main et le travail continue; le handle est consommé, la valeur est jetée. Cette différence reste (elle est physique), mais elle est écrite dans la page du verbe, et elle n'est plus une différence de forme entre deux méthodes.
- `await all hs` inchangé (`Future<T>[]` → `Future<T[]>`).
- E0719 disparaît: il n'y a plus deux verbes.

DX: le verbe, la clause, et le `catch` se lisent dans le même ordre que l'écriture.

Ce que ça dit au compilateur: le `timeout` est une clause qui rend une union d'erreur, et le backing reste une propriété du handle (comme avant).

### C9. Effets dans les types de fonctions, et lambdas asynchrones

Avant:

```axle
fn apply(f : (i32) => i32, x : i32) : i32 { return f(x); }  // f ne dit pas qu'elle lève
let add = (x : i32, y : i32) => x + y;                       // capture implicite
// async (x : i32) => x + 1;                                 // erreur de parse
```

Après:

```axle
// La liste d'effets d'un type de fonction en paramètre se met entre parenthèses,
// sinon sa virgule se confond avec la virgule qui sépare les paramètres.
fn apply(f : ((i32) => i32 ! ArithmeticException, parks), x : i32) : i32 ! ArithmeticException, parks {
    return f(x);
}

let n : i32 = 3;
let addN = [n] (x : i32) => x + n;               // capture écrite
let fetchLater : async (string) => i64 ! IOException = async (url : string) => {
    return await fxRate(url);
};
```

Justification: une fonction valeur doit dire ce qu'elle peut faire, sinon `apply` ne peut pas le savoir. La liste de capture se lit à la ligne: on voit ce qui quitte l'environnement, et une capture non scalaire est refusée là où elle est écrite (E0731).

Ce que ça dit au compilateur: le type d'une valeur de fonction porte un effet. E0767 pour « appel à travers une valeur de fonction » devient une règle sur le type (`parks` dans le type), et non une interdiction absolue.

Coût: ce point traverse l'ABI (risque R3). C'est le plus cher de la proposition, et il ne doit pas être livré avant que `failure-transport.md` décrive l'emplacement de défaillance des valeurs de fonction.

### C10. `catch` donne une valeur avec `=>`, ou sort avec `{}`

Avant:

```axle
let a : i32 = readRaw(true) catch e {
    99;                                // une instruction, pas une valeur
};
let b : i32 = readRaw(false) catch _ { 99; };
```

Après:

```axle
let a : i32 = readRaw(true) catch e => 99;
let b : i32 = readRaw(false) catch _ => 99;

// Un bloc ne peut que sortir: return, throw, break, continue, ou un appel `never`.
let c : i32 = readRaw(true) catch e {
    log(e.message);
    return -1;
};
```

Règle: `=>` mène à une valeur (c'est déjà la flèche de `match`, `tour.md`, l. 565). `{ }` ne mène qu'à une sortie. Plus de `value;` avec point-virgule.

DX: la même flèche pour un choix et pour une valeur de repli.

Ce que ça dit au compilateur: le bloc `{}` doit se terminer par une sortie (le contrôle de flot le prouve, comme pour `match`), et `=>` est une expression unique.

### C11. `throw new X(…)`, et `throw` est une expression `never`

Avant:

```axle
throw ArithmeticException("division by zero");   // sans new
// throw new ArithmeticException("…");           // refusé, E0001
throw e;                                          // rethrow
```

Après:

```axle
throw new ArithmeticException("division by zero");
throw e;                                          // rethrow, inchangé
let n : i64 = parseI64(s) catch e => throw new BatchRejected(path, row, "not a number");
```

Justification: une exception est un objet. `new` construit tous les objets du langage, et `throw` ne construit plus rien en silence. La forme `throw X(…)` disparaît, pas la rethrow.

Ce que ça dit au compilateur: `throw` est une expression de type `never`. Elle peut donc fermer une valeur `catch` (C10) sans règle spéciale.

Coût: migration mécanique des samples qui écrivent `throw X(` (R9).

### C12. `never`, pour les sorties et les abort

Avant:

```axle
fn fatal(msg : string) : void { exit(2); }
// `exit` et `panicMsg` sont des void; leur narrowing est une règle à part.
// let x : i32 = panicMsg("m");                   // erreur de type
```

Après:

```axle
@heat(cold)
fn fatal(code : i32, message : string) : never {
    eprintln(message);
    exit(code);
}

let policy : Policy = loadPolicy(path) catch e => fatal(2, "policy: " + e.message);
```

Règle: `never` est le type d'une expression qui ne rend jamais. `exit`, `panic`, `throw`, et toute fonction qui ne rend pas sont `never`. Une branche `never` se réconcilie avec le type attendu. Le narrowing qui suit un appel `never` est le même que celui qui suit un `return`.

Ce que ça dit au compilateur: le flot de contrôle sait qu'une branche ne revient pas, sans liste de noms (`exit`, `panicMsg`) codée en dur. Une fonction du programme peut être `never`.

Coût: un type de bas dans sema (R10).

### C13. Un seul modèle de nettoyage

Avant: `defer` (bloc), `finally` (après catch, après les defers du bloc), `try (r : T = init)` (ferme avant catch). Trois ordres à retenir.

Après (proposition A, retenue):

```axle
try (f : BufferedReader = open(path)) {       // ressource: close à toute sortie
    defer log("read " + path);                  // defer: à la sortie du try entier
    return parse(f.readLine());
} catch e : IOException {
    return fallback();
}
// Ordre: le corps du try sort; les `defer` du try s'exécutent après ses catch;
// la ressource est fermée avant le catch (règle inchangée).
```

Règle: un `defer` écrit dans le corps d'un `try` s'exécute **après** ses clauses `catch`, c'est-à-dire à la sortie du `try` entier. `finally` est retiré.

Option B (si on garde `finally`): garder `finally`, et écrire que `defer` d'un `try` s'exécute avant `finally`. C'est la règle actuelle (`error-handling.md`, l. 496–501).

DX: une seule façon de nettoyer dans un `try`. Le `defer` est écrit à l'endroit où la ressource est acquise, et il s'exécute là où le `try` finit.

Ce que ça dit au compilateur: le `try` est un bloc unique pour ses `defer`, et les ressources sont un cas de `defer`. L'ordre est une propriété du `try`, pas d'une clause.

Coût: changement de sémantique (R5), pas seulement de syntaxe. Il faut réécrire la table d'ordre de `memory.md` (l. 705–730).

### C14. La ressource `try (r : T = init)` reste

C'est la bonne forme: la ressource se déclare comme un `let`, elle est fermée à toute sortie, et `Closeable` (E0511) impose sa fermeture. Pas de changement, sauf la cohérence avec C13.

### C15. Un code par cause

Avant: `E0001` (sept causes), `E0004` (trois causes).

Après: une cause par code. Les numéros sont à attribuer par l'équipe catalogue; je propose seulement la répartition:

| Cause actuelle sous E0001 | Nouveau code |
|---|---|
| classe qui étend `Exception` | « utiliser `exception` » |
| `throw new` sur une `exception` (qui devient permis, C11) | retiré |
| `@inline(always)` avec `@heat(cold)` | « annotations contradictoires » |
| champ `@link` en double | « champ répété » |
| entrée de lancement qui est une fermeture | « lancer une fonction nommée » |
| membre de `catch` union non `Exception` | « type de catch non exception » |
| premier champ d'une exception non `message` | « ordre des champs d'exception » |

| Cause actuelle sous E0004 | Nouveau code |
|---|---|
| réaffecter un `let` | « liaison immuable » |
| écrire un champ `readonly` hors constructeur | « champ en lecture seule » |
| réaffecter un paramètre | « paramètre immuable » |

DX: le code et la cause ne font plus qu'un. Un message reste lisible; le code se cherche dans la doc et se désigne dans un outil.

Ce que ça dit au compilateur: la catégorie d'erreur est un fait du site, pas un fourre-tout de la phase.

### C16. Les noms disent le mode d'échec

Règles:

- `get(i) : T | null` : absence rendue.
- `atChecked(i) : T ! IndexOutOfBoundsException` (anciennement `elementAtChecked`) : lève. Le suffixe `Checked` veut dire **lève**, partout.
- `at(i) : T` : abort, et la précondition est écrite dans la doc (anciennement `elementAt`).
- `getUnsafe(i)`, `setUnsafe(i, v)` (anciennement `…Unchecked`) : sans garde, exige `unsafe`. Le suffixe `Unsafe` veut dire **sans garde**.
- `set(i, v) : bool` : inchangé (booléen). Un seul mode par nom.
- Tri: `sort(order : Order)` avec `Order::Ascending` et `Order::Descending`. `sortDescending` disparaît.

DX: le nom annonce le mode d'échec. Le lecteur n'a pas besoin d'ouvrir la doc pour savoir si l'appel lève.

Ce que ça dit au compilateur: rien de nouveau. C'est une convention de stdlib, vérifiable par un lint de nom (`Checked` ⇒ la signature contient `!`).

### C17. Receveurs uniformes

Règles:

- Dans un `trait`, chaque méthode d'instance déclare son receveur (`fn label(self) : string;`), comme dans une classe. L'exemple `snake` est à corriger ou la règle à mettre à jour (*à vérifier*).
- Un receveur `mut self` est exigé pour une écriture de champ, dans une classe **et** dans un enum. La règle de `mut` sur un enum est identique en receveur et en paramètre: refusée ou acceptée, pas les deux (a.11).
- `close` a le même receveur pour toutes les classes: `File.close(mut self)` si `close` écrit, `self` si non. Le stdlib est aligné sur cette règle.

DX: un lecteur sait, au receveur, si la méthode écrit.

Ce que ça dit au compilateur: le receveur est un contrat d'écriture, appliqué de la même façon partout.

### C18. Les annotations: indications, pas sens

Règles:

- `@` reste pour les indications qui ne changent pas le sens: `@vectorize`, `@unroll`, `@inline`, `@heat`, `@float`.
- `@layout(packed)` et `@link(symbol = …)` restent: ils décrivent une frontière d'ABI, pas une propriété de l'appel.
- `@wait(parks)` disparaît: le parking s'écrit `parks` dans la clause `!` (C1).
- `@target(os = …)` garde la forme nue et la forme liste; la page d'annotations les liste toutes les deux.
- `@derive(Eq)` reste la forme qui synthétise; `class C : Eq` reste la forme qui déclare l'implémentation. La règle de choix est écrite: un trait qui a des méthodes sans corps se dérive ou s'implémente à la main, jamais les deux.

DX: une annotation n'est jamais la seule source d'un fait qui affecte un appel.

### C19. Prélude et `use`

Règle: la prélude est une liste écrite, publiée, et identique à la liste réelle. Les exceptions de `std::lang` sont dans la prélude; `Thread` n'existe plus; `AtomicI32` est importé.

---

## (d) Table de cohérence

Ce qui est écrit de la même façon partout, dans la proposition:

| Intention | Forme, partout | Lieu | Exemple |
|---|---|---|---|
| Échec possible | `! E` dans la signature | fonction, méthode, constructeur, type de fonction, `extern`, trait | `: i32 ! E` |
| Parking possible | `parks` dans la clause `!` | idem | `! E, parks` |
| Suspension | `async fn` ; `await` | fonction, lambda | `await fetch(1)` |
| Lancement | `spawn` (tâche), `thread` (OS), appel `async` → `Future<T>` | expression | `spawn f(x)` |
| Consommation | `await h` ; clause `timeout`; `await all` | expression | `await h timeout 5` |
| Transfert de propriété | `own` au site **et** au paramètre | appel, lancement | `ingest(own b)` |
| Partage | `Shared<T>` passé sans marqueur, sauf si le paramètre est `mut` | appel, lancement | `ingest(s)` |
| Valeur d'un bloc | `=>` | `match`, `catch`, lambda | `catch e => 0` |
| Sortie d'un bloc | `return`, `throw`, `break`, `continue`, `never` | partout | `throw new X()` |
| Nettoyage | `defer` ; `try (r : T = init)` | bloc, `try` | `defer f.close()` |
| Abandon explicite | `detach` | lancement | `detach spawn g()` |
| Absence | `T \| null` ; `?.` ; `??` | partout | `get(i) ?? 0` |
| Mode d'échec du nom | `get` / `…Checked` / `…Unsafe` / sans suffixe | stdlib | `atChecked(i)` |
| Receveur | `self` / `mut self` / `own self`, en trait comme en classe | méthodes | `fn label(self)` |
| Code d'erreur | un code par cause | diagnostic | — |
| Annotation | `@` seulement pour une indication | déclarations, boucles | `@vectorize` |

Ce qui est écrit de façons différentes aujourd'hui, et que la proposition unifie:

- `T`-lancement: `spawn`, `Thread::run`, appel `async`: une seule forme de handle.
- Consommation: `await` / `.join()` / `.timeout()`: un verbe et une clause.
- `catch` valeur: `value;` / sortie: `=>` / `{}`.
- `throw X(…)` / `new X(…)`: `new` partout.
- `sleep` / `Async::sleep`: `pause` / `delay`.

---

## (e) Ce que je supprime, ce que j'ajoute

### Je supprime

- `Thread::run(f, args…)`, `Thread::create(f, args…)`, `t.run()`, `t.join()`: remplacés par `thread f(args)` et `await` (C5, C8).
- `t.timeout(ms)` (méthode): remplacé par la clause `await h timeout ms` (C8).
- `@wait(parks)`: remplacé par `parks` dans `!` (C1).
- `Async::sleep(ms)` et le `sleep` du prélude: remplacés par `pause(ms)` et `await delay(ms)` (C4).
- `throw X(…)` sans `new` (C11).
- `value;` dans un `catch` expression (C10).
- `sortDescending` (C16). `getUnchecked`/`setUnchecked` renommés `getUnsafe`/`setUnsafe` (C16).
- `panicMsg` typé `void` (C12): remplacé par `never`.
- `finally` (C13), sous réserve de la décision (option B si on le garde).
- L'interdiction de `await` dans une boucle (E0721), sous réserve de vérification (C2).
- E0719 (il n'y a plus deux verbes).
- Le prélude implicite: une liste écrite (C19).

### J'ajoute

- Le mot-effet `parks` dans la clause `!`.
- Le lancement `thread`.
- Le marqueur de lancement `detach`.
- La clause `timeout` sur `await`.
- La forme `await blocking f(args)`.
- Les fonctions `pause` et `delay`.
- Le type `never`.
- `=>` pour une valeur de `catch`.
- La forme des types de fonctions `(T) => R ! E, parks` et `async (T) => R`.
- La lambda `async (params) => { … }`.
- La liste de capture `[x, y] (params) => …`.
- Une règle de receveur unique en trait et en classe.
- Un code d'erreur par cause.
- La liste écrite de la prélude.

---

## (f) Risques, objections et ce qui coûte cher

Par ordre de coût décroissant, avec ma recommandation.

### R1. Effets dans les types de fonctions (C9): le plus cher

`failure-transport.md` (l. 105–107) exclut explicitement les valeurs de fonction du transport par emplacement: elles passent par l'ABI à pointeur gras, qui n'a pas d'emplacement pour la défaillance. Donner un effet au type `(T) => R ! E` oblige à résoudre ce point, soit par un emplacement dans la valeur, soit en refusant de transporter une valeur fallible (ce que E0748 fait déjà pour les pointeurs de fonction C).

*Recommandation*: livrer C9 en deux temps. D'abord `parks` seul sur les types de fonctions (il ne touche pas le transport des échecs), ensuite les échecs. Et refuser les valeurs fallibles comme aujourd'hui, en l'écrivant dans le type au lieu de le taire.

### R2. Inférence de `parks` et métadonnées du stdlib (C1)

Un module inféré de `parks` a besoin d'un résumé exporté. Le stdlib est un blob bincode positionnel (`CLAUDE.md`, § 7, « tripwires »): un nouveau champ sérialisable exige un bump de `CURRENT_SCHEMA_VERSION` et une entrée dans `METADATA_VERSIONS.md`. Coût moyen, mais mécanique et déjà prévu.

*Recommandation*: déclarer `parks` aux frontières (c'est la règle que j'ai retenue), et ne sérialiser que la déclaration. L'inférence reste interne au module.

### R3. Retrait de `finally` (C13): sémantique, pas syntaxe

Changer où s'exécute un `defer` par rapport à un `catch` est un changement de comportement observable. Le sample `compile_pass/control_flow/finally_runs_on_both_paths.axle` et la table `memory.md` (l. 705–730) changent. Il faut aussi écrire pour les `defer` qui captent une ressource dont le `catch` a besoin.

*Recommandation*: garder `finally` et écrire clairement l'ordre, sauf si l'équipe veut vraiment une seule forme. C'est une décision de produit, pas de grammaire.

### R4. `detach` obligatoire (C7): migration des tâches abandonnées

La règle « une tâche tourne qu'on l'attende ou non » (`tasks.md`) est une promesse de modèle. La rendre explicite casse les samples qui lancent sans attendre (`compile_pass/concurrency/abandoned_task_result_is_released_once.axle`, et tout ce qui lance en rafale sans attendre). Coût: migration des samples, et clarification de la doc.

*Recommandation*: `detach` obligatoire. La promesse « elle tourne » reste vraie; ce qui change est qu'on la dit.

### R5. Lever E0721 (C2): la machine à états dans une boucle

Je ne connais pas la raison de la restriction dans les pages lues. Elle peut être liée à la frame (« each open level keeps its coroutine frame alive », pour la récursion), ou à la forme de la machine. Avant de la lever, il faut mesurer que l'état d'une boucle ne grandit pas la frame à chaque tour.

*Recommandation*: vérifier la raison (*à vérifier*), puis lever avec un sample qui boucle des milliers de fois et mesure la frame.

### R6. `await h timeout ms` (C8): sémantique de l'annulation

Le délai sur une tâche ne l'arrête pas; sur une coroutine il l'annule. C'est physique, et ça ne disparaîtra pas. Le risque est qu'une écriture élégante fasse croire au contraire.

*Recommandation*: garder la distinction, et l'écrire dans la page du verbe, pas dans une note.

### R7. `never` (C12): un type de bas

Ajouter `never` touche sema (narrowing, réconciliation des branches). Le narrowing pour `exit` et `panicMsg` existe déjà; le généraliser est un travail moyen.

### R8. `thread` et `detach` comme mots contextuels

`share`, `unshare`, `downgrade`, `upgrade` sont déjà des mots contextuels (`frontend/README.md`). `thread` et `detach` le sont de la même façon. Le coût est faible, mais un identifiant `thread` existant dans des samples devra être vérifié.

### R9. Migration de `throw X(…)` et des `catch`

C'est mécanique: `throw X(` devient `throw new X(`, `value;` devient `=> value`. Les samples, la doc et `error-handling.md` changent. Coût faible en effort, élevé en relecture: il faut un lint pour ne rien oublier.

### R10. Renommage des méthodes de la stdlib (C16)

Aucun coût ABI si les symboles FFI restent. `ArrayList` est utilisé dans beaucoup de samples. Coût de churn, pas de risque.

### R11. Ce que je ne propose pas

- Un `try` devant chaque appel fallible: ce serait lisible pour le seul cas d'une erreur, et du bruit partout ailleurs. La signature est le contrat.
- Supprimer `async`: le modèle coroutine a un coût (un frame, un loop), et le lecteur doit savoir qu'il ne peut pas bloquer. Le cacher serait une fausse simplicité.
- Fusionner `spawn` et `thread`: le coût n'est pas le même (pool contre thread OS), et la page `tasks-and-async.md` a raison de le dire.

---

## (g) Top 10, par ordre d'impact

1. **`parks` dans la clause `!`** (C1): le fait le plus caché du modèle devient visible à la signature, et E0767 devient lisible.
2. **Un handle, un verbe** (C5, C8): `thread` remplace `Thread::run`; `await` consomme tout; `join` et `t.timeout` disparaissent.
3. **`detach` et l'interdiction du lancement muet** (C7): plus aucune tâche perdue sans qu'on l'écrive.
4. **Marqueurs au lancement** (C6): le transfert de propriété au franchissement de thread se lit au site, avec le même code que pour un appel.
5. **Éclater E0001 et E0004** (C15): un code par cause; le diagnostic devient une adresse.
6. **`await blocking f()`, `pause`, `delay`** (C3, C4): l'échappatoire bloquante et le double `sleep` deviennent des mots.
7. **`catch e => valeur` et `throw new X`** (C10, C11): une flèche pour la valeur, un `new` pour la construction, plus de `value;`.
8. **`never`** (C12): la sortie du programme est un type, pas une liste de noms codée en dur.
9. **Effets dans les valeurs de fonction** (C9): déjà le plus cher; livré en deux temps, c'est un gain fort (E0767 à travers les valeurs de fonction disparaît comme interdiction absolue).
10. **Nommage des modes d'échec** (C16): `Checked` lève, `Unsafe` est sans garde, sans suffixe c'est un abort. Le nom dit ce qui se passe.

---

## (h) Les points où les autres experts se tromperont (pour le lecteur de ce rapport)

1. **Traiter `parks` comme un détail d'implémentation.** Le réflexe est de garder l'inférence totale et de dire « l'éditeur le montre ». C'est précisément ce qui rend E0767 illisible: la contrainte est réelle, elle n'est nulle part dans le texte. Il faut l'écrire aux frontières.
2. **Vouloir écrire chaque appel fallible ou chaque point de suspension** (`try f()`, `wait recv()`). Ce serait lisible une fois et du bruit ensuite. Le site ne doit marquer que ce qui change de main, de thread ou de couleur; la signature porte le reste.
3. **Sous-estimer le coût ABI et sémantique de deux changements qui semblent syntaxiques**: les effets sur les valeurs de fonction (`failure-transport.md` les exclut explicitement) et le retrait de `finally` (un `defer` change d'ordre avec un `catch`). L'un est un chantier de transport, l'autre une décision de comportement; les traiter comme une réécriture de grammaire rendrait la migration fausse.
