# Axle : la syntaxe comme dialogue avec le compilateur

Expert 04 (lentille : le dialogue avec le compilateur). Document de vision, rédigé le 2026-12-15 à partir du dépôt `/home/matteo/RustroverProjects/axle`, sans aucune modification du dépôt.

---

## 0. Périmètre lu et méthode

**Lu en entier** (chemins absolus sous `docs/public/`) :

- `language/tour.md`, `language/conventions.md`, `language/enums.md`, `language/pattern-matching.md`, `language/generics-and-traits.md`
- `memory/memory.md`, `memory/structs-copy-and-own.md`
- `concurrency/async.md`, `concurrency/tasks.md`
- `vectorisation/annotations.md`
- `toolchain/manifest.md`

**Lu en partie** :

- `recipes/oop.md` (420 premières lignes), `errors/errors.md` (100 premières), `stdlib/overview.md` (120 premières), `concurrency/tasks-and-async.md` (90 premières), `memory/shared.md` (lignes 455 à 565, les verbes de propriété), `interop/ffi.md` (lignes 75 à 155).

**Lu en partie, côté interne** :

- `docs/internal/language.md`, `docs/internal/north-star.md`, `docs/internal/language/declarations.md`, `docs/internal/frontend/README.md`, `docs/internal/frontend/parse-errors.md` (tableau des constructions étrangères).

**Survolé (titres seulement, non lu)** : `concurrency/concurrency-primitives.md`, `concurrency/async-io.md`, `errors/error-handling.md`, `memory/escape-and-promotion.md`, `memory/refcount-and-transitions.md`, `vectorisation/simd.md`, `vectorisation/simd-cpu-dispatch.md`, `interop/exporting.md`, `optimisations/*`, `internals/*`, `getting-started/*`, `toolchain/cli.md`, `docs/internal/memory/README.md`, `docs/internal/errors/README.md`, et les autres pages de `docs/internal/language/`.

**Samples lus** (chemins sous `tests/samples/`) :

- `compile_pass` (25) : `classes/class_string_field_rebind_releases_the_superseded_buffer.axle`, `enums/discriminants_exhaustive.axle`, `match_expr/edge_match_guard_range_or_mix.axle`, `ffi/extern_block_member_narrows_target.axle`, `traits/method_visibility_trait_impl.axle`, `exceptions/catch_expr_default.axle`, `structs/array_of_structs_lent_and_written_through.axle`, `unsafe/ptr_aligned_after_malloc.axle`, `match_expr/match_binding.axle`, `generics/match_type_free_fn_from_generic_class.axle`, `concurrency/arena_across_suspend.axle`, `simd/auto_vectorize_elementwise.axle`, `arrow_arm_syntax.axle`, `derive_methods.axle`, `ownership/call_site_grants_mirror_the_parameter.axle`, `ownership/own_param_returned_directly_moves_back_to_the_caller.axle`, `operators/strict_equals_compares_content.axle`, `generics/when_conditional_method.axle`, `strings/interpolation.axle`, `target_os_match_selects_a_value.axle`, `use_alias.axle`, `tuples/named_elements.axle`, `control_flow/for_of_break.axle`, `concurrency/async_fn_sends_on_an_unbounded_channel.axle`, `bounds/assignment_resolves_its_target_before_its_value.axle`.
- `pending_features` (8) : `codegen_incomplete/type_operations.axle`, `codegen_incomplete/nested_class.axle`, `codegen_incomplete/spawn_throw_from_synchronized_body.axle`, `codegen_incomplete/match_nullable_enum_with_null.axle`, `codegen_incomplete/inherited_generic_method.axle`, `codegen_incomplete/try_catch_ctor_throw.axle`, `local_imports/nested.axle`, `local_imports/multi_import.axle`.
- `compile_fail` (5) : `annotations/inline_on_a_struct.axle` (E0012), `syntax/synchronized_without_lock.axle` (PARSE), `exceptions/catch_handler_neither_yields_nor_exits.axle` (E0001), `ownership/drop_then_read_a_let_alias.axle` (E0506), `use_after_free.axle` (E0506).

**Exemples et stdlib lus** : `examples/snake/src/main.axle`, `examples/snake/src/model/snake.axle`, `examples/tetris/src/model/game.axle`, `crates/5-stdlib/axle_stdlib/axle/collections/arraylist.axle` (160 premières lignes), `.../ffi/libc/mem.axle` (intégral), `.../concurrent/concurrent.axle` (150 premières), `.../net/http.axle` (120 premières), `.../io/io.axle` (110 premières), `.../text/json.axle` (90 premières).

**Vérifications dans le code** : `crates/2-sema/axle_sema_core/src/error/msg/oop.rs` (E0606 existe bien comme refus de conformance structurelle par défaut), `crates/2-sema/axle_sema_core/src/error/code.rs`, et la présence du crate `crates/2-sema/axle_sema_decisions` (journal de décisions, vu dans `git status`).

**Limite honnête** : je n'ai ni compilé ni exécuté aucun programme (consigne). Quand j'affirme qu'un comportement est « ambigu », je cite le texte qui le dit. Quand je propose une règle, elle n'a pas été testée contre le compilateur.

---

## 1. Audit de l'existant

Les constats sont regroupés par thème. Chaque ligne porte une marque : **[B]** bruit ou incohérence à corriger, **[R]** risque de mauvaise lecture ou de mauvaise écriture, **[G]** acquis à garder.

### 1.1 Un même mot, deux sens

- **[R] A1 — `own` a trois gestes.** Paramètre `fn consume(own p : Point)` (`language/tour.md` l.1214), marque d'appel `keep(own a)` (`language/structs-copy-and-own` ; `memory/structs-copy-and-own.md` l.169), et expression de liaison `let c = own a;` (`memory/structs-copy-and-own.md` l.40). Le sens (« cède la valeur ») reste le même, mais la règle d'emploi change : `own` n'existe pas sur un champ (l.47-49), ni sur un élément (`own pool[0]` refusé, l.232).
- **[R] A2 — `own` sur un type qui ne se transfère pas.** `examples/snake/src/model/snake.axle` l.48 : `pub fn setDirection(mut self, own d : Direction)`. Or `language/tour.md` l.1243-1247 dit qu'un `enum` « n'a rien à donner » au site d'appel : la marque n'est pas demandée. La doc ne dit pas si `own` sur un paramètre `enum` est accepté à l'appel, refusé (E0795) ou bare (E0798). **Règle floue, à trancher.**
- **[B] A3 — `static` a quatre usages.** `static fn` (membre), `pub static MAX : i64 = 500;` (champ, `language/tour.md` l.1151), `pub static extern "C" fn sleep(ms : i64) : Future<void>;` dans `concurrent.axle` l.41, et `static` refusé sur `struct` et sur variant (`docs/internal/language/declarations.md` l.50).
- **[B] A4 — `extern "C"` à l'intérieur d'une classe.** `concurrent.axle` l.69 `pub extern "C" fn run(self)`, l.81 `pub extern "C" fn isAlive(self)`. La surface publique expose une forme FFI à l'intérieur des classes de la stdlib.
- **[R] A5 — `Thread::run` et `t.run()`.** Même nom : `Thread::run(f, args…)` statique (`concurrent.axle` l.49, `tasks-and-async.md` l.55), et `t.run()` d'instance (`concurrent.axle` l.62-69). Le tri se fait sur l'arité et sur la présence d'un receveur.
- **[B] A6 — `const` a quatre usages.** `const NAME : T = v;` au niveau fichier, qui est un synonyme de `let` au même niveau (`docs/internal/language/declarations.md` l.227-229 : « les deux graphies sont synonymes là et nulle part ailleurs »). `static const` et `readonly` sur un champ (`declarations.md` l.8). `var` au niveau fichier qui « est une variable » (E0720). Quatre façons de dire « non réaffectable ».
- **[B] A7 — Libérer, fermer, détruire : cinq formes.** `drop x;` (instruction, `memory/memory.md` l.596), `drop() { … }` (destructeur, sans `fn`, `memory/memory.md` l.295), `x = null;` pour un `T | null` (l.652-666), `defer r.close();` (`language/tour.md` l.1522) **et** `defer { fis.close(); }` (`memory/memory.md` l.682), et `try (a : T = init) { … }` (`language/tour.md` l.1540). Le document dit lui-même que `drop` et `x = null` sont deux graphies (l.666-667).
- **[B] A8 — Construire : cinq formes.** `new T(args)`, `new T[n]`, `new unzeroed T[n]` (réservé à `unsafe`, E0787, `memory.md` l.565-583), `share new T()`, et le littéral `Point { x: 1, y: 2 }` ou `Point { }`. Plus `T[N](v)`, `Level::from(raw)` et `i8.from(x)`. Le genre (classe ou valeur) se lit au site, ce qui est un acquis (voir G10), mais la gamme est large.
- **[B] A9 — Attendre : cinq verbes.** `await f`, `f.join()` (refusé sur un `Future`, E0719), `f.timeout(ms)` (pas un `await`, `tour.md` l.1650-1652), `await all futures` (sucre, `async.md` l.121-122), `Async::all(futures)` (`async.md` l.130). Et `.isAlive()` qui est un indice (`tasks.md` l.117-131).

### 1.2 Démarrer et attendre : le site d'appel ne dit rien

- **[R] B1 — Même type, démarrage différent.** `async fn greet` puis `let f : Future<string> = greet("world");` ne lance rien (`concurrency/async.md` l.37 : « nothing runs yet »). `let t = spawn work(x);` démarre sur un carrier immédiatement. Les deux donnent `Future<T>`. Le tableau `async.md` l.22-27 le dit : si le thread n'entre jamais dans la boucle, la coroutine ne s'exécute jamais ; la tâche, si. **Un lecteur qui voit `fetch(1)` ne sait pas si quelque chose tourne.** C'est la source de bug la plus probable de la surface.
- **[R] B2 — Validité d'une ligne qui dépend des autres lignes.** `spawn read(h)` avec `h` emprunté est refusé (E0509), mais accepté si `h` est `own` et que « l'appel est sa seule apparition dans la fonction et n'est pas dans une boucle » (`tasks.md` l.231-237). La même ligne `spawn read(h);` change de verdict selon le reste de la fonction. C'est une règle non locale.
- **[B] B3 — Précédence de `await`.** `if (await ok != 42)` (`pending_features/codegen_incomplete/spawn_throw_from_synchronized_body.axle` l.53) et `sum = sum + (await futures[j]);` (`async.md` l.98) : la lecture dépend de la précédence, que l'auteur doit deviner. `total = total + await jobs[j];` (`tasks.md` l.236) est accepté sans parenthèse. Deux écritures pour une même précédence.
- **[R] B4 — La règle de `catch` dépend de l'appelé.** `Port::new(-3) catch e { Console::println("recovering"); }` est refusé (E0001) alors que `catch e { exit(101); }` est accepté : c'est un fait sur l'appelé, pas sur le gestionnaire (`compile_fail/exceptions/catch_handler_neither_yields_nor_exits.axle` l.10-15). Le lecteur ne voit pas la différence.

### 1.3 Règles qui dépendent du contenu ou de l'usage

- **[R] C1 — `let b = a;` sur un struct.** Copie si tous les champs sont « plain » ; refusé (E0794) si un champ contient un tableau, un objet ou un `Shared<T>` (`memory/structs-copy-and-own.md` l.20-23). Le refus n'apparaît qu'à l'usage. Un `struct Buf { data : i32[] }` est donc déjà illégal à `let b = a;` même si personne ne le copie, alors que `struct P { name : string }` ne l'est pas. La même ligne est licite ou non selon la liste des champs, lue ailleurs. C'est la règle que la mémoire du projet appelle « défaut » : une règle qui change avec le contenu du type.
- **[R] C2 — `let` dépend du genre de la déclaration.** `let p = Point {…}; p.x = 5;` est E0004, mais `let b = new Box(1); b.x = 99;` est accepté (`language/conventions.md` ; `language/tour.md` l.332-347). La règle se lit au type déclaré (struct contre classe), pas à la liaison. Atténuation réelle : le genre se voit au site de construction (`{ }` contre `new`).
- **[R] C3 — `mut` sur un paramètre de struct.** « Le nom est la valeur de l'appelant » : `p = Point { … }` écrit chez l'appelant (`language/tour.md` l.383-391 ; `docs/internal/language/declarations.md` l.183-189). Mais `p = …` sur un objet `mut` est refusé. C'est une exception à la règle « un paramètre ne se réaffecte jamais ».
- **[R] C4 — La visibilité omise veut deux choses.** Un membre sans marque de `class` est privé à la classe ; sans marque de `struct`, il est ouvert (`tour.md` l.1131-1136 ; `declarations.md` l.19-40). Le même blanc signifie l'inverse selon le mot-clé qui précède. Dans `examples/snake/src/model/snake.axle`, `fn headX(self)` (l.32) est donc invisible hors de `Snake`, alors que `pub fn nextHeadX(self)` (l.40) ne l'est pas.
- **[R] C5 — Un nom dans un motif peut être une comparaison ou une liaison.** Un nom est une comparaison seulement s'il est une `const` entière, booléenne, `char` ou `string` et qu'aucune locale ne le masque ; sinon c'est une liaison (`pattern-matching.md` l.217-225). **Une faute de frappe sur le nom d'une constante devient un attrape-tout silencieux.** Le compilateur ne le signale que si un bras suivant devient inatteignable.
- **[R] C6 — Trois façons de satisfaire une borne et deux de « ressembler ».** Une classe peut satisfaire `<K : Marker>` par `: Marker`, par un bloc `impl`, ou **par conformité structurelle** (`generics-and-traits.md` l.255-262), sauf si la méthode vient d'un défaut (E0606, présent dans `sema_core/src/error/msg/oop.rs`). Et `for (x of it)` accepte tout type qui a `hasNext()` et `next()`, sans déclaration (`generics-and-traits.md` l.653-682). Deux règles de « ça ressemble, donc ça marche », et elles ne sont pas les mêmes.
- **[R] C7 — Des annotations qui ne répondent pas.** `@inline(always)` : « the annotation is accepted in both cases, and the compiler reports no error » (`annotations.md` l.241-243), quand le corps ne peut pas être replié. `@vectorize` sur une boucle à dépendance portée : la boucle « stays scalar whatever it is annotated with » (`annotations.md` l.361). Ce sont des indices sans réponse : le développeur n'apprend pas qu'ils n'ont rien fait.
- **[B] C8 — Deux manières de rendre une valeur depuis un bloc.** `expr catch e { 99; }` rend `99` par une instruction nue (`samples/compile_pass/exceptions/catch_expr_default.axle` l.21-23 ; `conventions.md` l.232-236). `match` prend une expression après `=>` (`tour.md` l.564-575). Le `catch` rend une valeur par un point-virgule, le `match` par une flèche.

### 1.4 Bruit et redondance

- **[B] D1 — Deux ponctuations pour une liste de membres.** `;` (`tour.md` l.88-89), mais `value: i32,` dans `pending_features/codegen_incomplete/inherited_generic_method.axle` l.16, `text : string,` dans `generics/when_conditional_method.axle` l.19, `r : string,` dans `conventions.md`… et `enums.md` l.1074. Une seule ponctuation suffit.
- **[B] D2 — Deux dialectes de commentaire de documentation.** `//` et `/** … */` (`examples/snake/src/model/snake.axle` l.22 ; `stdlib/arraylist.axle` l.1-28). Les métadonnées de test vivent aussi en commentaires : `// EXPECTED_EXIT: 22`, `// EXPECT_ERROR: E0012`, `// EXPECT_ERROR: PARSE`, `// doc-check: skip`. Le contrat d'un test n'a pas de grammaire.
- **[B] D3 — Deux graphies de chaîne pour une seule sémantique.** `"…"` et `` `…` `` « lex to the same token and both support ${…} » (`tour.md` l.303-305). La seule différence utile est le multi-ligne, que `"…"` pourrait porter.
- **[B] D4 — Six façons de convertir un flottant en entier.** `x as i32` (tronque et sature, `tour.md` l.737), `d.truncToInt() as i32` (`oop.md` l.49 ; `tour.md` l.1008 : une conversion suivie d'un cast), `x.round()`, `x.floorToInt()`, `x.ceilToInt()`, `i32.from(x)` (nullable), `i32.clamp(x)`, `i32.exact(x)`. Le lecteur doit savoir laquelle a quel comportement de débordement.
- **[B] D5 — Trois noms pour l'affichage.** `println` (primitive, `tour.md`), `Console::println` (`compile_fail/exceptions/catch_handler_neither_yields_nor_exits.axle` l.27), `print` et `eprintln` (`stdlib/overview.md` l.113). Deux chemins vers la même sortie.
- **[B] D6 — Deux conventions de nom de variant dans la même page.** `Color::Red`, `Level::Hi`, `Action::Left` (Pascal, `enums.md`, `tetris/model/game.axle` l.166) ; `TargetOs::WINDOWS`, `TargetArch::X86_64` (`target_os_match_selects_a_value.axle` l.22-30) ; `Role::ADMIN` (`conventions.md` l.423-443, où `enum Role { ADMIN, USER }` côtoie `Role::ADMIN` et `Role::USER`).
- **[B] D7 — Cinq syntaxes de valeur d'annotation.** `@vectorize(width: 8)` (deux-points), `@link(symbol = "write")` et `@target(os = linux)` (égal), `@float(fast)` (mot nu), `@upsert("probe")` (chaîne), `@derive(Eq, Ord)` (liste de noms). `annotations.md` l.113-137 les décrit comme des axes ; leur forme ne se devine pas.
- **[B] D8 — `@wait(parks)` est écrit à la main dans la stdlib.** `concurrent.axle` l.77 et l.94. Le compilateur calcule déjà ce fait (E0767, `language/errors` et `tasks-and-async.md`). L'annotation est inférable, et `annotations.md` l.124-126 la rend réservée à la stdlib.
- **[B] D9 — Le même `@target` répété six fois.** `ffi/extern_block_member_narrows_target.axle` l.10-26 : trois blocs `extern "C" from "…"` quasi identiques, chacun avec deux membres `fabs` marqués par architecture.
- **[R] D10 — Une grammaire de la doc contredit les exemples.** `language/enums.md` l.378-382 écrit `enum Name : <backing type>, Trait1 { … }` ; les exemples écrivent `enum Level as i8 : Area` (l.411-412) et `enum Level as i8` (l.62). La boîte de grammaire est fausse.
- **[R] D11 — Un trait sans `self` dans l'exemple tetris.** `examples/tetris/src/model/game.axle` l.19-23 : `trait World { fn applyCommand(a : Action) : void; … }`, alors que `class Game : World` implémente `pub fn applyCommand(mut self, a : Action)` (l.164). La doc dit que tout receveur est explicite (`oop.md` l.181-183, `north-star.md` l.29). Soit la règle est lâche, soit l'exemple est en retard. **À vérifier, je n'ai pas compilé.**
- **[B] D12 — Constructeur et destructeur hors de la grammaire des méthodes.** `drop() { … }` sans `fn` ni `pub` (`memory.md` l.295, `samples/compile_pass/ownership/own_param_returned…` l.17), `constructor(…)` sans `fn` (partout). Toutes les autres méthodes portent `fn`.
- **[B] D13 — `E0001` couvre plus d'une dizaine de causes.** Backing type non entier, discriminant dupliqué ou hors de son type, payload `struct`, garde non `bool`, plages de types mélangés, bind dans un or-pattern, `catch` sans valeur, `@layout` mal placé… (`enums.md` l.56-59, l.186-190 ; `pattern-matching.md` l.173-175, l.279-282, l.405 ; `conventions.md` l.233-236). Le code ne dit pas la cause, seul le message le fait.

### 1.5 Asymétries entre struct et classe

- **[R] E1 — Les motifs de déstructuration refusent les structs.** `Point { x: 0, y: 0 } => …` marche sur une classe (`pattern-matching.md` l.298-315) ; sur un `struct` c'est E0776 (`pattern-matching.md` l.339-341, `enums.md` l.1819). **Le type qui se déstructure le mieux, la valeur, est celui qu'on ne peut pas déstructurer.**
- **[B] E2 — Un `own` refusé par le site d'appel alors qu'il est accepté à la déclaration.** Voir A2 : le paramètre accepte `own` sur un enum (snake.axle l.48), la doc dit que l'appel ne prend pas de marque sur un enum (`tour.md` l.1243-1247).
- **[G] E3 — Le conflit `Copy` est déjà pensé.** `copy` refusé sur un champ sans copie (E0796), `own` refusé sur un champ ou un élément (`structs-copy-and-own.md` l.47-49). La règle est juste ; il faut seulement la déplacer à la déclaration (proposition C2).

### 1.6 Samples et docs qui ne disent pas ce qu'ils testent

- **[B] F1 — `strings/interpolation.axle` n'interpole rien.** Le commentaire dit « Full string interpolation requires runtime string functions » (l.6-7) et le programme n'écrit que `println("Hello, World!");`. Le nom du sample annonce une fonctionnalité qu'il ne teste pas.
- **[B] F2 — `use_alias.axle` n'a pas d'alias.** Le fichier contient `println("Hello from alias");`.
- **[B] F3 — `use_after_free.axle` parle de `free`.** Le commentaire (l.7) dit « `free` requires a pointer-like operand », alors que le langage n'a pas de `free` (il a `drop`).
- **[B] F4 — Des chemins de process dans un sample.** `ptr_aligned_after_malloc.axle` l.14 cite `raw_access_proven_align_ir.rs`. Ce n'est pas un problème du langage, mais il contredit la règle du projet (pas de pointeur vers un document de process dans le code, CONV-031).
- **[B] F5 — La stdlib écrit les octets comme des constantes.** `json.axle` l.36-74 définit une trentaine de `const … : i32 = 34;  // '"'`. Il n'existe pas de littéral octet `b'"'`. Le `char` existe (codepoint 32 bits), mais pas le littéral d'octet. C'est un coût de lecture et d'écriture réel.

### 1.7 Stdlib et surface

- **[R] G-stdlib-1 — `extern "C"` et `@wait` dans les classes publiques.** Voir A4 et D8.
- **[B] G-stdlib-2 — Une annotation `@upsert("probe")` avec un rôle en chaîne libre.** `annotations.md` l.267-282 : les rôles sont `probe`, `slot_read`, `slot_write`, `lookup`, `insert`. Une chaîne pour une liste fermée : la faute de frappe n'est pas refusée au point d'écriture (en revanche, `@link` refuse un champ inconnu, `annotations.md` l.152-156).
- **[R] G-stdlib-3 — Une classe-façade qui porte un `handle`.** `concurrent.axle` l.4-10 : « Handle-backed classes : every class carries a single `handle : i64` ». La représentation native fuit dans la doc de la surface.
- **[G] G-stdlib-4 — `ArrayList.get` rend `T | null`, `removeAt` lève.** La convention suit la nature de l'échec (`language/enums.md` l.1452-1458 ; `arraylist.axle` l.17-21). Bien.

### 1.8 Ce qu'il faut garder (acquis)

- **[G] G1 — Le site d'appel écrit le geste que la signature revendique.** `f(mut x)`, `f(own x)`, bare pour une lecture ; E0795 et E0798 donnent le geste à écrire (`language/tour.md` l.1243-1247 ; `call_site_grants_mirror_the_parameter.axle`). C'est le meilleur dialogue de la surface : la signature dit ce qu'elle veut, l'appel le répète.
- **[G] G2 — Les entiers bornés sont un contrat prouvé.** `i32<0..28>` : une écriture non prouvée est E0820, un cast ne contourne pas (E0821), et `x.min(27).max(0)` ou un garde `if` fournissent la preuve (`tour.md` l.242-287). C'est la seule annotation de type qui répond toujours.
- **[G] G3 — Les littéraux numériques sans suffixe.** Un littéral prend le type de ce à quoi il est mêlé (`tour.md` l.221-226). Moins de mots, pas d'ambiguïté (le compilateur refuse `let x : u8 = 300`).
- **[G] G4 — Les intentions de débordement sont nommées.** `wrappingAdd`, `saturatingAdd`, `checkedAdd` (`tour.md` l.648-656). Le lecteur voit l'intention.
- **[G] G5 — Un libellé d'argument annote, il ne réordonne pas.** `checker(cells: 1, size: 2)` est E0745 (`tour.md` l.1339-1342). Une paire échangée devient une erreur, pas un bug.
- **[G] G6 — `T | null` avec narrowing flux-sensible.** `if (b != null) { b.value }` ; `?.` ; `??` ; `??=` (`tour.md` l.430-492). Tous les produits d'un échec possible sont des `T | null`, les autres des exceptions.
- **[G] G7 — `match` exhaustif sans `_` et une seule flèche `=>`.** Ajouter un variant casse chaque `match` incomplet (`enums.md` l.425-450).
- **[G] G8 — Le bloc `unsafe` est une marque d'intention.** `new unzeroed` exige `unsafe` (E0787), `ptr<T>` et le cast `as ptr<u32>` aussi (`memory.md` l.565-583 ; `ptr_aligned_after_malloc.axle`).
- **[G] G9 — Le parseur enseigne les formes étrangères.** Tableau `docs/internal/frontend/parse-errors.md` l.44-60 : `loop {`, `switch (x)`, `foreach`, `elif`, `unless`, `function`, `for x in xs`, `-> T`, `and`/`or`/`not`, `println!`, `new shared C(…)` ont chacun leur message et leur correction. C'est le meilleur outil d'apprentissage du dépôt.
- **[G] G10 — Le genre se lit au site de construction.** `Point { x: 1, y: 2 }` (valeur) contre `new Box(1)` (poignée). Le lecteur sait sans ouvrir la déclaration quelle sémantique d'affectation s'applique (même si la règle reste de C2).
- **[G] G11 — Les messages donnent la forme à écrire.** `E0027 … Help: Write Temp::boiling(...)` (`errors/errors.md` l.36-47).
- **[G] G12 — `try (r : T = init) { … }` ferme dans l'ordre inverse.** Le même effet qu'un `let` suivi d'un `defer` (`tour.md` l.1540-1561).
- **[G] G13 — Le manifeste refuse la faute de frappe.** `toolchain/manifest.md` l.267-274 : une clé mal orthographiée dans `[package]`, `[port]` ou `[fmt]` est refusée, « an unrefused typo would show up only as a setting that has no effect ». C'est le principe qu'il faut étendre aux annotations (P7).
- **[G] G14 — Le `:` veut dire « implémente » partout.** `class Sprite extends Node : Renderable` ; `E0033` refuse une classe mise dans la liste (`tour.md` l.117-133). Une seule signification de `:` pour le contrat.
- **[G] G15 — Un libellé de nom sur un tuple est un aide de lecture.** `(w: i32, h: i32)` et `(i32, i32)` sont le même type (`tour.md` l.853-869).

---

## 2. Principes directeurs (hiérarchisés)

**P1. Toute phrase reçoit une réponse du compilateur.** Un mot ou une annotation doit produire une preuve, un refus nommé avec sa correction, ou un reçu « appliqué / refusé avec la raison ». Aucun silence. C'est la demande centrale : le développeur ou l'IA doit savoir ce que le compilateur a fait de chaque mot qu'il a écrit. (Appuyé sur C7, D7, F1.)

**P2. Un mot, une question.** Chaque mot répond à une seule question du contrat : qui possède (`own`), qui écrit (`mut`, `let`/`var`), quand part le travail (`spawn`, `async`, `thread`), qui attend (`await`), quelle garantie on exige (`@noalloc`). Un mot qui répond à deux questions (`let` sur un struct et sur une classe, `static` sur quatre usages, `drop` en quatre sens) se découpe.

**P3. La règle se lit à la déclaration, pas à l'usage.** Ce qui est vrai d'un type est dit, ou refusé, dans sa déclaration. Un site d'appel ou une liaison n'a pas à deviner la nature du type. Aucune règle ne dépend du contenu d'un champ ou de l'usage ailleurs dans la fonction (C1, B2). C'est le principe le plus lourd et le plus rentable.

**P4. Le site d'appel dit ce qui arrive.** Le geste revendiqué par la signature (`mut`, `own`) est répété à l'appel (G1, à garder). De même, le mode de démarrage d'une tâche (pile, coroutine, thread OS) se voit au site qui la crée (B1).

**P5. Trois statuts pour une annotation, jamais le silence.** (a) **Contrat** : vérifié, refus avec le témoin. (b) **Forme** : ABI, mode numérique, cible, dérivation ; déclare ce qui est, n'optimise pas. (c) **Indice** : le compilateur répond toujours « appliqué » ou « sans effet, parce que… ». Un indice n'échoue jamais, mais il n'est jamais muet.

**P6. Une syntaxe par famille.** Une seule ponctuation pour les membres (`;`), une seule syntaxe de valeur d'annotation (`clé: valeur` ou un mot), une seule graphie de chaîne, une seule casse de variant (PascalCase), une seule façon de rendre une valeur depuis un bloc (`=>`).

**P7. La faute de frappe échoue.** Généraliser le principe du manifeste (G13) : un nom d'annotation, de clé, de constante de motif, de rôle ou de variant inconnu est une erreur au point d'écriture, avec la suggestion la plus proche. Une faute ne doit jamais devenir une règle qui ne s'applique à rien.

**P8. Une évolution par édition, pas par rupture sèche.** Le dépôt compte environ 2 300 fichiers sous `tests/samples/compile_pass` plus les `compile_fail`, `pending_features`, la stdlib en `.axle` et les exemples. Chaque changement de surface passe par un champ d'édition dans `axle.toml` (le `[package] axle = …` existe déjà, `manifest.md` l.83-97) et un codemod (`axle fmt --edition`). Un changement sans codemod est une régression pour l'utilisateur.

---

## 3. La syntaxe proposée, construction par construction

Chaque section donne : l'écriture actuelle (**Avant**), l'écriture proposée (**Après**), la justification DX (écrire et lire), et ce que la forme dit au compilateur. Les messages d'erreur proposés sont **illustratifs**, avec des codes marqués « proposé » ; ils ne reflètent pas le compilateur actuel.

### C1. Liaisons : `let`, `var`, `const`, et les champs

**Avant.** Trois mots pour les locaux et les constantes, et `readonly` pour les champs.

```axle
let p = Point { x: 1, y: 2 };    // locale non réaffectable
var q = Point { x: 1, y: 2 };    // locale réaffectable
const LIMIT : i32 = 1000;        // constante repliée
class Box {
    readonly id : i64;           // champ écrit une seule fois, dans le constructeur
    value : i32;                 // champ réécrit librement
}
```

**Après.** Un seul axe, « peut-on réaffecter ce nom ? », pour les locaux **et** les champs.

```axle
class Box {
    let id : i64;                // posé une fois, dans le constructeur
    var value : i32;            // réécrit librement
    constructor(id : i64) {
        self.id = id;            // ok : dans le constructeur
        self.value = 0;
    }
}
const LIMIT : i32 = 1000;        // seule forme pour un littéral replié
```

**Justification.** `let` et `var` répondent à la même question partout : locale, champ, paramètre. Le mot `readonly` disparaît (il ne fait que dire « `let` pour un champ »). `const` ne sert qu'aux constantes repliées (il perd son rôle de synonyme de `let` au niveau fichier, A6). **Ce que le compilateur reçoit** : pour un champ `let`, l'écriture hors constructeur est E0004, comme aujourd'hui, mais le mot apparaît à la déclaration du champ et non dans une marque à part.

### C2. Structs : la copie se déclare, le déplacement aussi

**Avant.** Le refus de `let b = a;` dépend du contenu du struct et se voit à l'usage (C1).

```axle
struct Buf {
    pub data : i32[];
    pub len  : i32;
}
let a = Buf { data: [1, 2, 3], len: 3 };
let b = a;                       // E0794, à l'usage : « choose copy or own »
let c = copy a;                  // copie profonde
```

**Après.** Le genre est écrit à la déclaration. `struct` veut dire « copiable » et le compilateur le vérifie là ; `move struct` veut dire « je possède du contenu ».

```axle
struct Point {                   // Copy : vérifié à la déclaration
    x : i32;
    y : i32;
}
struct Bad {                     // refus à la déclaration (proposé) :
    data : i32[];                //   « Bad contient un tableau : écrivez `move struct Bad` »
}
move struct Buf {
    pub data : i32[];
    pub len  : i32;
}
let a = Buf { data: [1, 2, 3], len: 3 };
let b = a;                       // déplace : `a` est mort ensuite, sans refus d'usage
let c = copy b;                  // copie profonde explicite (appelle clone des champs)
let p = Point { x: 1, y: 2 };
let q = p;                       // copie, sans mot : le type est Copy
```

**Justification.** La règle devient une propriété du type (P3). Un lecteur sait, en lisant `move struct`, que `let b = a;` déplace. Le refus de copie qui était à l'usage (E0794) remonte à la déclaration, avec la correction écrite. Le mot `copy` reste le seul geste de copie profonde ; `own` reste le geste de transfert au site d'appel (C4). `string` reste Copy (c'est une poignée immuable comptée, comme aujourd'hui : `tour.md` l.881-884). **Ce que le compilateur reçoit** : le genre du struct est un fait de déclaration, lu une fois, jamais recalculé à l'usage. Coût : un mot-clé de plus, `move`.

### C3. Classes : constructeur et destructeur dans la grammaire des méthodes

**Avant.** Le destructeur est `drop() { … }` (sans `fn`, sans `pub`), le constructeur `constructor(…)`, les méthodes `pub fn …(self)`. Le mot `drop` est aussi un mot-clé d'instruction.

**Après.** Une seule forme pour tout membre de classe.

```axle
class Tracker {
    pub let id : i64;
    constructor(id : i64) { self.id = id; }
    fn release(own self) {          // destructeur : le receveur est écrit `own self`
        println("tracker ${self.id} released");
    }
}
```

**Justification.** `fn release(own self)` dit que le destructeur prend possession du receveur, ce que `drop()` cachait. `drop` reste un mot d'instruction (`drop x;`, C7). Le constructeur garde `constructor` (mot réservé, pas de `fn`) : il n'a pas de receveur à écrire. **Ce que le compilateur reçoit** : le receveur `own self` du destructeur est une revendication vérifiée (la méthode consomme l'objet). Coût : renommer `drop()` (une écriture de migration, mécanique).

### C4. Démarrer et attendre : trois gestes, un seul verbe

**Avant.** Un `async fn` appelé sans marque ne démarre rien ; un `spawn` démarre ; `Thread::run` et `t.run()` sont deux choses ; `join`, `await`, `timeout`, `await all`, `Async::all` attendent, chacun à sa façon.

```axle
async fn fetch(id : i32) : i32 { await Async::sleep(1); return id * 2; }
let f : Future<i32> = fetch(1);         // rien ne tourne encore
let g : Future<i32> = spawn parse(x);   // tourne déjà sur un carrier
let t : Thread = Thread::run(work, 3);  // un thread OS
t.join();                               // on attend par un verbe différent
let r : i32 = await f;
let rs : i32[] = await all futures;
```

**Après.** Le site d'appel dit quand et comment le travail part. Un seul verbe attend, quel que soit le mode.

```axle
let lazy   : Future<i32> = async fetch(1);      // coroutine : démarre au premier await
let eager  : Future<i32> = spawn parse(x);      // tâche de pile : démarre sur un carrier
let osThr  : Future<void> = thread writeReport(r, path);   // thread OS, même type
let direct : i32 = await fetch(2);              // appel et attente : aucune marque utile
let joined : Future<i32[]> = all(lazyList);     // joint, stockable, sans attendre
let values : i32[] = await lazyList;            // attendre un tableau de futures
if (eager.isReady()) { println("déjà fini"); } // instantané, ne synchronise rien
```

**Justification.** `async` au site de l'appel n'est exigé que pour **stocker** une coroutine : `let f = fetch(1);` serait un futur qui ne démarre jamais, c'est là que se perd l'utilisateur (B1). Le compilateur le refuse, avec la correction « écrivez `async fetch(1)` ». `await fetch(2)` n'a pas besoin de marque : l'appel et l'attente sont dans la même expression, il n'y a rien à cacher. `Thread` devient un `Future<void>` produit par `thread f(…)`. `join`, `Thread::run` et `t.run()` disparaissent. `isAlive` devient `isReady`, un nom qui dit ce qu'il mesure : un instantané, pas une garantie (`tasks.md` l.127-131). **Ce que le compilateur reçoit** : le mode de démarrage, par le mot au site de création, est un fait que sema ne recalcule pas ; `await` est un seul verbe, le choix du mécanisme reste une propriété du handle (comme le dit déjà `tour.md` l.1638-1641). Coût : le `Thread` doit devenir un handle du même type, avec relance de l'exception à l'`await` (le runtime le fait déjà au `join`, `concurrent.axle` l.71-76).

### C5. Erreurs : `catch` rend une valeur comme `match`

**Avant.** `expr catch e { 99; }` (valeur par instruction nue) et `throw NotFound(path);` (pas de `new`).

```axle
let a : i32 = readRaw(true) catch e { 99; };
throw ArithmeticException("division by zero");   // pas de `new`, contrairement aux classes
```

**Après.** Le gestionnaire est un bras, écrit comme un bras de `match`. Et `throw` prend le même `new` que tout objet.

```axle
let a : i32 = readRaw(true) catch e => 99;
let b : i32 = readRaw(false) catch e => {
    log(e.message);
    return -1;
};
throw new ArithmeticException("division by zero");
```

**Justification.** Un seul geste pour « rendre une valeur à partir d'un bloc » (C8 disparaît) : `=>`, déjà unique dans la surface (`north-star.md` l.28). Un seul constructeur : `new`. L'exception n'est pas une exception à la règle des objets, elle en est un. **Ce que le compilateur reçoit** : un bras de `catch` sans valeur et sans sortie reste E0001 (proposé : une erreur de « fin de gestionnaire » distincte, pour que la cause se lise, D13). La règle « fait sur l'appelé » (B4) reste : `exit(…)` est connu comme non-retournant ; c'est une information à donner par la signature de la fonction, pas par le site (voir C12, `@diverges`, proposé).

### C6. Traits : une seule façon de satisfaire une borne

**Avant.** Trois chemins (`: Trait`, `impl`, conformité structurelle), et un protocole reconnu sans déclaration pour `for … of` (C6, A-list).

```axle
class Counter { /* hasNext, next */ }          // satisfait un Iterator par la seule forme
for (x of new Counter(0, 4)) { … }            // accepté sans rien déclarer
```

**Après.** La satisfaction se déclare, toujours. `impl` sert pour les types d'autres crates. La forme du receveur est écrite dans la déclaration du trait, sans exception.

```axle
trait Iterator<T> {
    fn hasNext(self) : bool;
    fn next(mut self) : T;
}
class Counter : Iterator<i32> {           // déclaré, vérifié contre le contrat
    var cursor : i32;
    let stop : i32;
    constructor(lo : i32, hi : i32) { self.cursor = lo; self.stop = hi; }
    fn hasNext(self) : bool { return self.cursor < self.stop; }
    fn next(mut self) : i32 { let v = self.cursor; self.cursor = v + 1; return v; }
}
for (x of new Counter(0, 4)) { … }
```

**Justification.** Une seule règle de « ça ressemble, donc ça marche » en moins : aucune. Si une méthode manque, l'erreur dit où écrire `: Iterator<i32>` (proposé, sous E0606). Les conformités silencieuses (`C6`) coûtent plus en lecture qu'elles ne rendent en écriture. **Ce que le compilateur reçoit** : une liste fermée d'implémentations par trait, ce qui permet la dispatch dynamique sans scan du programme. **Risque** : la stdlib pourrait s'appuyer sur la conformité structurelle ; il faut le vérifier avant (voir section 6).

### C7. Libérer : `drop` est le seul mot d'instruction

**Avant.** `drop x;`, `x = null;`, `defer r.close();`, `defer { fis.close(); }`, `try (a : T = init) { … }`.

**Après.** Une seule forme de libération anticipée (`drop`), une seule forme de nettoyage par bloc (`defer` suivi d'un bloc), et la ressource attachée à sa portée.

```axle
let f = openFile(path);
defer { f.close(); }             // un seul style : toujours un bloc
drop buffer;                     // libération anticipée, seule forme
var slot : Node | null = first;
slot = null;                     // une réaffectation à null : sémantique de réaffectation, pas un second `drop`
try (r : BufferedReader = openReader(path)) { … }   // ressource fermée à chaque sortie
```

**Justification.** `drop` et `x = null` restent deux choses différentes (l'un est une libération, l'autre une réaffectation qui libère), mais le document l'explique déjà : on garde les deux et on dit lequel (`memory.md` l.652-667). Le changement porte sur `defer` : une seule forme avec bloc. **Ce que le compilateur reçoit** : le bloc `defer { … }` est une portée de nettoyage nommée ; la forme sans bloc n'apporte rien. Coût : faible (migration mécanique).

### C8. Conversions : une seule famille, nommée par la politique

**Avant.** `as` tronque, sature ou enveloppe selon le cas ; `truncToInt`, `round`, `floorToInt`, `ceilToInt`, `from`, `clamp`, `exact` (D4).

**Après.** `as` ne sert qu'aux conversions d'entiers où l'enveloppement **est** le sens (et aux enums) ; toute conversion qui perd de l'information porte le nom de sa politique, sur le type cible.

```axle
let d : f64 = 3.7;
let t : i32 = i32.trunc(d);        // vers zéro, saturé (remplace truncToInt() as i32)
let r : i32 = i32.round(d);        // au plus proche
let n : i32 | null = i32.from(d);  // null pour une fraction, NaN, infini
let c : i8 = i8.clamp(200);        // 127
let e : i8 = i8.exact(n2);         // abandonne en nommant la valeur
let w : u8 = (n2 as u8);           // int vers int : l'enveloppement est le sens
// let bad : i32 = d as i32;       // refusé (proposé) : « utilisez i32.trunc(d) »
```

**Justification.** Le lecteur sait, rien qu'au nom du type cible, quelle politique s'applique. `as` garde son sens pour les entiers (enveloppement de bits, c'est voulu). Le cast qui chaîne une conversion et un `as` (`truncToInt() as i32`) disparaît. **Ce que le compilateur reçoit** : chaque perte d'information est une politique nommée ; le refus de `as` flottant-entier est la forme de la règle « une conversion qui peut perdre quelque chose ne s'écrit pas implicitement » (`tour.md` l.745-748), étendue à l'explicite.

### C9. Chaînes et caractères : une graphie, un littéral d'octet

**Avant.** `"…"` et `` `…` `` identiques sauf le multi-ligne ; `'a'` pour un `char` ; pas de littéral d'octet (F5).

**Après.**

```axle
let s = "Bonjour ${name}";                  // interpolation dans les guillemets
let block = "ligne un
ligne deux";                                // multi-ligne : même graphie
let q : char = 'a';                         // un codepoint
let quote : u8 = b'"';                      // littéral d'octet : remplace les 30 const de json.axle
```

**Justification.** Un seul mot de chaîne ; le multi-ligne est une propriété de la graphie, pas une seconde syntaxe. Le littéral `b'"'` supprime la plus grande part du bruit de `json.axle` l.36-74 (une constante par octet). **Ce que le compilateur reçoit** : un octet est un fait littéral, plus une constante nommée à retrouver. Coût : un jeton de plus, `b'…'`, dans le lexeur.

### C10. Motifs : constantes nommées, liaisons par défaut, structs déstructurables

**Avant.** Un nom de constante devient une comparaison seulement s'il est reconnu ; sinon un attrape-tout silencieux (C5). Un `struct` ne se déstructure pas (E1).

**Après.**

```axle
const MAX_STATUS : i32 = 599;
move struct Record {                        // ou `struct` si tout est Copy
    pub level   : Level;
    pub status  : i32<100..=599>;
    pub latency : f64;
}
fn label(r : Record) : string {
    return match r {
        Record { level: Level::Error, status: 500..=MAX_STATUS } => "server",
        Record { level: Level::Error } => "error",
        Record { latency: l } if l > 1000.0 => "slow",
        _ => "ok",
    };
}
fn bucket(n : i32) : string {
    return match n {
        0 => "zero",
        MAX_STATUS => "top",              // comparaison : MAJUSCULES et constante connue
        other => "other ${other}",         // minuscule : liaison, toujours
    };
}
```

**Justification.** Deux règles lisibles : une **MAJUSCULE** déjà déclarée est comparée, une minuscule est liée, et une MAJUSCULE inconnue est une erreur (P7). Déstructurer une valeur est le cas d'usage naturel d'un `struct` : on l'autorise (E1). Les champs omis restent des jokers implicites (`pattern-matching.md` l.286-288), comme aujourd'hui. **Ce que le compilateur reçoit** : une liaison est un nom neuf, une constante est un fait de déclaration, et la distinction se fait sur la casse et l'existence, pas sur l'état des locales.

### C11. Entiers bornés : le contrat et son témoin

**Avant.** `i32<0..28>` (E0820 si non prouvé, `tour.md` l.263-287).

**Après.** Même contrat ; le refus donne le garde minimal qui le prouverait (reçu).

```axle
fn slot(raw : i32) : i32<0..=27> {
    let s : i32<0..=27> = raw;            // E0820 (proposé) : rien ne prouve raw ∈ [0, 27]
    return s;
}
// Reçu : ajoutez `if (raw < 0 || raw > 27) { return 0; }` ; la preuve est alors locale.
```

**Justification.** Le compilateur ne se contente pas de refuser : il dit quel garde suffit (P1). C'est le meilleur endroit pour un témoin de preuve, parce que la preuve est une propriété de l'état, facile à décrire. **Ce que le compilateur reçoit** : le contrat de borne est une assertion vérifiée, et le témoin est la forme exécutable de ce qu'il a vérifié.

### C12. Annotations : trois statuts, une seule syntaxe

**Avant.** Cinq syntaxes de valeur (D7), `@wait` écrit à la main (D8), `@inline(always)` silencieux (C7), `@upsert("probe")` avec une chaîne libre.

**Après.** Une seule syntaxe : `@nom`, `@nom(mot)` ou `@nom(clé: valeur, …)`. Le deux-points est la seule forme de valeur nommée. Trois statuts (P5).

```axle
// (b) Formes : déclarent ce qui est, ne demandent pas de preuve
@derive(Eq, Hashable)                          // code généré
@link(symbol: "write")                         // nom ABI
@target(os: linux, arch: x86_64)               // compilation conditionnelle
@layout(packed)                                // uniquement sur extern, sinon refus
@float(fast)                                   // mode numérique de la fonction

// (a) Contrats : vérifiés, refus avec témoin, aucun effet à l'exécution
@noalloc                                       // aucune allocation atteignable
@stack let p = new Point(3, 4);                // la tier demandée : pile ; refus si p s'échappe
@vectorize(width: 4)                           // exige la vectorisation de cette boucle
@inline(must)                                  // exige l'inlining, refus si récursif

// (c) Indices : le compilateur répond toujours (appliqué / sans effet + raison)
@unroll(4)
@inline                                        // indice, avec reçu
@cold                                          // indice ; les chemins qui lèvent le sont déjà

// Tests : le contrat du test dans la même grammaire que le reste
@expect(exit: 0)
```

Les annotations retirées ou requalifiées :

- `@wait(parks)` : retirée, le compilateur calcule le fait (E0767 le prouve déjà).
- `@heat(cold)` : `@cold`.
- `@inline(always)` : `@inline(must)` (contrat) ou `@inline` (indice) : le choix est explicite.
- `@upsert("probe")` : `@upsert(probe)`, liste fermée, mot inconnu refusé (P7).
- `@layout(packed)` : inchangée, refusée sans `extern` (E0751).

Le reçu : `axle check --receipts` affiche, pour chaque annotation d'indice et de contrat, l'un des trois états : **appliqué** (avec la preuve courte), **refusé** (avec le témoin et l'emplacement), **sans effet** (avec la raison : « dépendance portée par la boucle ligne 12 »). Le même texte alimente le LSP en survol.

**Justification.** Un lecteur sait qu'un mot est un contrat quand il lit `@…(…: …)` ou `@noalloc`, et qu'un indice ne prétend rien. **Ce que le compilateur reçoit** : chaque annotation a un verdict, mémorisé dans le journal de décisions que le dépôt tient déjà (`crates/2-sema/axle_sema_decisions`).

**Exemple de refus proposé (illustratif) :**

```text
error[proposé]: @noalloc refusé sur `parseLine`
   ╭─[access.axle:12:18]
   │
12 │     let parts = text.split(' ');
   │                 ───────┬──────
   │                        ╰── allocation : `split` rend un tableau de chaînes
   │
   │ Aide: utilisez `text.splitInto(buffer, ' ')` (sans allocation), ou retirez @noalloc.
───╯
```

### C13. Tiers mémoire : la demande est un contrat, pas une région

**Avant.** Le tier est invisible (`memory.md` l.109-111) ; `share new` demande un compteur ; `new` est le tas, ou la pile/arène choisie par le compilateur.

**Après.** Une annotation sur la liaison demande une tier ; refus si la demande n'est pas tenue.

```axle
@stack let p = new Point(3, 4);   // doit rester dans la portée ; refus si `return p;`
let q = share new Cache();        // compteur explicite, inchangé
```

**Justification.** Le développeur n'écrit pas une région (ce qui exposerait le modèle, P2), il écrit une promesse vérifiée. Le refus nomme l'échappement (`return` ou `spawn`). **Ce que le compilateur reçoit** : la tier demandée devient un contrat de sema, et la règle de l'échappement est celle qui existe déjà (`memory/escape-and-promotion.md`).

### C14. Propriété au site d'appel : `own`, et `own` inutile refusé

**Avant.** `own` accepté sur un paramètre `enum` (snake.axle l.48), refus d'un `own` au site pour un type qui ne se transfère pas (E2).

**Après.** Le geste `own` est refusé sur un type `Copy`, avec un message qui dit pourquoi.

```axle
fn setDirection(mut self, own d : Direction) { … }    // Direction est Copy : paramètre inutile
fn setDirection(mut self, d : Direction) { … }        // la forme juste
drop(self.snake);                                     // (voir C7 pour la libération)
```

Refus proposé : « `own` est inutile sur `Direction` (Copy) : la valeur est copiée, rien n'est transféré. Retirez `own`. »

Et une boucle qui passe une valeur fraîche à `spawn` devient légale, puisque la liaison est neuve à chaque tour :

```axle
for (shard of shards.drain()) {        // `drain` consomme le tableau
    jobs[i] = spawn parseShard(own shard);   // légal : `shard` est neuve à chaque tour
}
```

**Justification.** Un mot redondant est une information fausse (P1). Et la règle « pas dans une boucle » (B2) disparaît parce qu'elle n'était qu'un substitut à une vraie règle de liaison neuve. **Ce que le compilateur reçoit** : le transfert est une propriété de la liaison, pas de sa position dans la fonction.

### C15. Visibilité : la même marque partout, la même omission partout

**Avant.** Un membre sans marque est privé à la classe, ouvert dans un struct (C4).

**Après.** Les deux tombent sur une seule règle lisible : **sans marque, un membre n'est visible que par son type** ; `pub` ouvre, et les rangs `pub(file)`, `pub(crate)`, `pub(derived)` restent. Un `struct` dont les champs sont ouverts l'écrit `pub` (déjà le cas dans `concurrent.axle` ou `Point` des exemples). La forme courte `Vec2 { x, y }` reste lisible parce que le constructeur de struct vérifie l'accès au moment du littéral.

Justification : une omission a le même sens partout (P6). Coût : quelques `pub` en plus dans les structs. Migration mécanique.

### C16. FFI : déclarations au niveau du module, jamais dans une classe

**Avant.** `pub static extern "C" fn sleep(ms : i64) : Future<void>;` dans une classe de stdlib (A4).

**Après.** `extern "C"` n'existe qu'au niveau du module ; une classe appelle une fonction de module.

```axle
@link(symbol: "usleep")
extern "C" fn cUsleep(us : i64) : i32;

class Clock {
    pub static fn pause(ms : i64) : void {
        unsafe { cUsleep(ms * 1000); }
    }
}
```

**Justification.** La surface n'expose plus la forme FFI dans les classes (A4). `@link(symbol: "…")` garde sa seule fonction : le nom C différent du nom Axle (`libc_write` / `write`, `ffi.md` l.91-102). **Ce que le compilateur reçoit** : la frontière `unsafe` reste la même, plus localisée.

### C17. Modules : `use` inchangé, un seul nom par fonction

**Avant.** `use std::text;` (module), `use std::collections::ArrayList;` (type), `use std::sys::exit as quit;` (alias), `println` et `Console::println` (deux chemins, D5).

**Après.** `use` inchangé ; une seule voie vers chaque primitive (`println` ; `Console` est un nom de façade pour les flux, pas un second `println`). Les alias de fonction et de module passent par `as`, partout.

**Justification.** Le principe P6 : un seul chemin pour une seule chose. Coût : minime.

### C18. Tests : le contrat dans la même grammaire

**Avant.** `// EXPECTED_EXIT: 22`, `// EXPECT_ERROR: E0012`, `// EXPECT_ERROR: PARSE`, `// doc-check: skip` (D2).

**Après.**

```axle
@expect(exit: 22)
fn main() : i32 { return 22; }
```

```axle
@expect(error: E0012)
@inline(must)
struct Point { x : i32; }      // refus attendu : @inline n'est pas sur une struct
```

**Justification.** Le test est un contrat comme les autres : même grammaire, même vérificateur, même reçu. Un test qui dit un nom d'erreur faux est lui-même refusé (P7). **Ce que le compilateur reçoit** : le harnais lit une annotation et non un commentaire.

### C19. Boucles, expressions, structure : inchangé, sauf deux points

**Gardé** : `for (x of xs)`, `while (c)`, `do { } while (c);`, `break`/`continue`, `cond ? a : b`, `match` comme expression, `if` comme instruction, `(a, b)` et `let (a, b) = …` avec couverture exhaustive (E0755), `0..n` et `0..=n` comme valeurs (`tour.md` l.496-557, l.713-722, l.809-835).

**Changé** :

- Précédence de `await` : refus d'un `await` directement opérande d'un opérateur binaire sans parenthèses (`await f() != 42` devient `(await f()) != 42` à écrire, B3).
- Séparateurs : `;` seulement pour les membres (D1). Virgule réservée aux listes.

**Justification.** Peu de changements ici, parce que la surface y est déjà bonne. Les deux points ci-dessus enlèvent une ambiguïté de lecture, pas une possibilité.

### C20. Commentaires : deux formes seulement

`//` pour le commentaire, `///` pour la documentation d'un élément, `//!` pour le module (CONV-030 du dépôt l'exige déjà). Le `/** … */` disparaît (D2). Un exemple de code dans la documentation vit dans une chaîne ``` ``` ``` ``` ``` ``` …, comme le fait déjà `http.axle` l.21-28, avec le test attaché.

---

## 4. Table de cohérence

Ce qui est écrit de la même façon partout, dans la proposition :

| Concept | Écriture unique | Où on le trouve |
|---|---|---|
| Réaffectable ? | `let` (non) / `var` (oui) | locale, champ, paramètre (sauf `mut`) |
| Constante repliée | `const NOM : T = littéral;` | fichier, membre `static` |
| Nature d'un type | `struct` (Copy vérifié) / `move struct` / `class` | déclaration |
| Création | `new T(…)` (poignée et tas) / `T { … }` (valeur) / `share new` (compté) | site |
| Geste de propriété | `own x` (transfert), `mut x` (écriture), rien (lecture), `copy x` (copie profonde) | site d'appel et liaison |
| Démarrage | `spawn f()` / `async f()` (stocké) / `thread f()` | site |
| Attente | `await h` (un handle ou un tableau) / `all(hs)` (stockable) | site |
| Erreur | `: T ! E` ; `expr catch e => v` ; `throw new E(…)` | signature et site |
| Vérifier une absence | `x?` non, `T | null` + `??` / `?.` | type et site |
| Satisfaction d'un trait | `: Trait` ou `impl Trait for T` | déclaration |
| Chemin de nom | `module::f`, `Type::m`, `Enum::Variant` (PascalCase) | partout |
| Annotation | `@nom` / `@nom(mot)` / `@nom(clé: valeur)` | déclaration, boucle, binding |
| Séparateur de membres | `;` | classe, struct, enum, trait |
| Texte | `"…"` (avec `${}`, multi-ligne) ; `'c'` (char) ; `b'c'` (octet) | littéraux |
| Résultat de bloc | `=>` (match, catch, lambda) | partout |
| Conversion | `T.from` / `T.clamp` / `T.exact` / `T.trunc` / `T.round` ; `as` entier-entier | site |

---

## 5. Ce que je supprime, ce que j'ajoute

### Je supprime

- `readonly` (remplacé par `let` pour un champ, C1).
- `const` comme synonyme de `let` au niveau fichier (A6).
- `drop()` comme destructeur (remplacé par `fn release(own self)`, C3).
- `defer` sans bloc (C7).
- `Thread`, `Thread::run`, `t.run()`, `t.join()` (remplacés par `thread f()` et `await`, C4).
- `isAlive()` (remplacé par `isReady()`, C4).
- `await all futures` en sucre de mot-clé (remplacé par `all(…)` et `await` sur un tableau, C4).
- `Console::println` comme second chemin (C17).
- La conformité structurelle silencieuse et le protocole implicite de `for … of` (C6).
- Le `catch e { 99; }` par instruction nue (remplacé par `catch e => 99`, C5).
- `throw Exception(…)` sans `new` (C5).
- `@wait(parks)`, `@heat(cold)`, `@inline(always)` silencieux, `@upsert("…")` en chaîne libre (C12).
- `extern "C"` dans une classe (C16).
- `/** … */` (C20).
- Les séparateurs `,` dans les listes de membres (D1).
- Le `` ` `` comme graphie de chaîne distincte (C9).
- Les commentaires de métadonnée de test (`// EXPECTED_EXIT`) (C18).
- La forme `enum Name : <backing type>` de la grammaire de la doc (D10) : seule `enum Name as T : Trait` reste.
- Les variants en `MAJUSCULES` (`TargetOs::WINDOWS`, `Role::ADMIN`) : PascalCase partout (D6).

### J'ajoute

- `move struct` : le genre non-Copy est écrit, vérifié à la déclaration (C2).
- `let` pour les champs (C1).
- `async f()` au site, obligatoire seulement pour stocker une coroutine (C4).
- `thread f()` : un thread OS sous un `Future<void>` (C4).
- `all(hs)` : un `Future<T[]>` stockable (C4).
- `catch e => v` (C5).
- `i32.trunc(x)`, `i32.round(x)`, `i32.floor(x)` et `i32.ceil(x)` (C8).
- `b'c'` : littéral d'octet (C9).
- Motifs sur les structs, constantes en MAJUSCULES (C10).
- `@stack` sur une liaison, contrat (C13).
- Contrats `@noalloc`, `@vectorize(width:)` exigé, `@inline(must)` (C12).
- `@cold`, `@unroll(n)`, `@inline` comme indices répondus (C12).
- `@expect(exit:)` et `@expect(error:)` pour les tests (C18).
- `axle check --receipts` : le reçu de chaque annotation et de chaque indice (C12).
- Un `own` inutile sur un type `Copy` est refusé (C14).
- `@diverges` (proposé, pour `exit` et les fonctions qui ne retournent pas, afin que `catch` n'ait plus à le deviner, C5).
- `drain()` sur les tableaux, pour consommer un tableau en transférant ses éléments (C14).

---

## 6. Risques, objections et coût d'implémentation

### 6.1 Objections fortes

- **« Le compilateur doit simplement choisir le mode de démarrage. »** Non : le mode est précisément ce que le lecteur doit savoir. Cacher la différence entre une coroutine qui ne démarre jamais et une tâche qui démarre est la cause probable n°1 de bug (B1). Le mot est un prix faible.
- **« Il faut des sigils ou des annotations de durée de vie pour rendre la mémoire explicite. »** Non : la promesse du langage est l'absence de durée de vie annotée. Un sigil ajoute un mot sans information nouvelle. La bonne réponse est un contrat (`@stack`) et un reçu (C12, C13).
- **« Supprimer la conformité structurelle casse la stdlib. »** Possible. Le dépôt a bien `E0606` (`sema_core/src/error/msg/oop.rs`), donc la règle est connue, mais je n'ai pas vérifié l'usage réel dans la stdlib `.axle`. **À vérifier avant toute décision** : une recherche de classes qui satisfont un trait sans `: Trait`.
- **« `move struct` ajoute un mot-clé. »** Oui. L'alternative (déduire le genre du contenu) est la règle que P3 interdit. Le coût est un mot, en contrepartie d'une règle qui ne bouge plus.
- **« `async f()` alourdit l'écriture. »** Seulement pour stocker une coroutine. Le cas le plus courant (`await f()`) ne change pas.
- **« `catch e => v` et `match` se ressemblent, est-ce une confusion ? »** Non : les deux rendent une valeur à partir d'un bras, c'est l'unité voulue.

### 6.2 Coût d'implémentation (estimation qualitative)

| Changement | Coût | Où |
|---|---|---|
| Renommer `readonly` en `let` pour un champ | faible | parseur, sema (E0004 existe) |
| `move struct` et vérification de Copy à la déclaration | moyen | sema (la logique E0794 existe, à déplacer) |
| `async f()` au site, refus du stocké sans marque | moyen | parseur, sema, LSP |
| `thread f()` sous `Future<void>`, suppression de `Thread` | élevé | runtime (le `join` relance déjà l'exception), stdlib |
| `catch e => v`, `throw new` | faible | parseur, sema |
| Conversions `T.trunc/round/floor/ceil` | faible | sema, stdlib |
| Littéral `b'c'` | faible | lexeur |
| Motifs sur les structs | moyen | codegen (lecture de champs d'une valeur) |
| Constantes en MAJUSCULES dans les motifs | faible | sema (résolution de nom) |
| `@noalloc` | élevé | dépend du résumé interprocédural (appels inconnus à traiter en refus, voir 6.3) |
| `@vectorize(width:)` exigé et `@inline(must)` | moyen | sema (décision de vectorisation existante à exposer), codegen (attributs) |
| Reçus de toutes les annotations | élevé | `axle_sema_decisions` (journal existant), LSP |
| `@stack` sur une liaison | moyen | sema (escape analysis existante) |
| `@expect` pour les tests | faible | harnais, parseur |
| Migration des ~2 300 samples, de la stdlib et des exemples | élevé en volume, faible en risque si codemod | `axle fmt --edition` |

### 6.3 Le sens de « conservateur » pour `@noalloc`

Le dépôt pose une règle : « say which way conservative runs » (CLAUDE.md §7). Pour `@noalloc`, un appel dont le corps n'est pas connu (fonction externe, pointeur de fonction, trait sans implémentation connue) doit être **refusé**, pas accepté : sinon le contrat ment. La contrepartie est une friction réelle ; je propose un `unsafe` explicite `@assume(noalloc)` pour les appels externes, qui se lit dans le code et apparaît dans le reçu.

### 6.4 Migration

Trois étapes : (1) l'édition 2 active toutes les nouvelles formes et l'ancienne syntaxe produit un avertissement avec la correction ; (2) `axle fmt --edition 2` réécrit les formes mécaniques (`readonly`, `drop()`, `/** */`, `catch e { 99; }`, `Thread::run`, `@wait`, `@heat`) ; (3) les formes sémantiques (conformité structurelle, `own` inutile, `async` non marqué) produisent un rapport à corriger à la main. L'édition 1 reste acceptée pendant deux versions mineures.

---

## 7. Top 10 des changements, par impact

1. **Un seul verbe d'attente, `await`, et un seul type de handle `Future<T>`** : `Thread` disparaît comme classe avec `join`, et `thread f()` produit un `Future<void>`. Trois gestes d'attente réduits à un (C4, A9).
2. **Le site d'appel écrit le mode de démarrage** : `spawn`, `async` (obligatoire pour stocker), `thread`. Ferme la cause de bug la plus probable (B1).
3. **Chaque annotation reçoit une réponse** : contrats `@noalloc`, `@vectorize(width:)`, `@inline(must)`, `@stack` ; indices qui répondent (appliqué ou sans effet + raison) ; reçu via `axle check --receipts` (P1, P5, C12).
4. **La copie et le déplacement se déclarent** : `struct` (Copy vérifié à la déclaration) et `move struct` ; `let b = a;` ne dépend plus du contenu (C2, C1).
5. **Un seul axe pour la réaffectation** : `let` et `var` pour locaux et champs, `readonly` disparaît, `const` ne reste qu'une constante repliée (C1, A6).
6. **Une seule façon de satisfaire un trait** : déclaration (`: Trait` ou `impl`), plus de conformité structurelle ni de protocole implicite pour `for … of` (C6).
7. **Les motifs deviennent utiles aux structs, et les noms de constantes ne peuvent plus échouer en silence** : déstructuration des valeurs, constantes en MAJUSCULES, inconnu refusé (C10, E1, C5).
8. **`catch e => v` et `throw new E(…)`** : une seule façon de rendre une valeur depuis un bloc, un seul constructeur (C5, C8).
9. **Une syntaxe de valeur d'annotation et de test** : `clé: valeur` partout, `@expect(…)` remplace les commentaires de métadonnées (C12, C18, D7, D2).
10. **Une évolution par édition et codemod**, pour que le coût de migration (environ 2 300 samples et la stdlib) ne soit payé qu'une fois et de façon mécanique (P8, section 6.4).

---

## 8. Les trois points où les autres experts se tromperont

1. **Ils voudront un mot unique pour tout démarrer, « puisque c'est le même type ».** Le type est le même, le comportement ne l'est pas : une coroutine ne démarre pas, une tâche démarre, un thread a son cœur. Cacher ça derrière `Future<T>` seul reproduit le problème, en plus propre. La solution est un mot **au site**, pas un type différent.
2. **Ils voudront tout garder, ou tout supprimer.** Le tri est le travail : un contrat est vérifié, une forme déclare l'ABI, un indice répond ; `@wait` et `@inline(always)` silencieux ne rentrent dans aucune des trois. Supprimer toutes les annotations perd les contrats (`@noalloc`, `@expect`) ; les garder toutes laisse le bruit.
3. **Ils sous-estimeront le coût de migration et proposeront une rupture sèche.** Le dépôt compte environ 2 300 samples de passage, plus les `compile_fail`, `pending_features`, la stdlib `.axle` et trois jeux d'exemples. Une proposition sans édition et sans codemod est une proposition qui ne sera pas appliquée. Le manifeste a déjà `axle = "…"` ; l'édition en est la suite naturelle.

---

## 9. Points à vérifier avant décision (sans les avoir vérifiés)

- Usage de la conformité structurelle dans `crates/5-stdlib/axle_stdlib/axle/**`.
- Comportement réel de `own` sur un paramètre `enum` à l'appel (A2 : la doc se contredit).
- Le trait `World` de `examples/tetris` compile-t-il sans `self` dans sa déclaration (D11) ?
- Les neuf refus `E0001` distincts sont-ils réellement tous produits sous le même code (D13) ?
