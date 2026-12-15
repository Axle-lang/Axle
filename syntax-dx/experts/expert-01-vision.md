# Axle — la syntaxe vue par la lisibilité

Expert 01 (lentille : lisibilité à la lecture). Document de design, pas de
patch. Rien n'est modifié dans le dépôt. Le programme d'exemple qui accompagne
ce texte est `scratch.axle`, dans le même dossier.

Une note de méthode avant tout. Chaque affirmation sur la syntaxe actuelle
renvoie à un fichier lu. Les numéros de ligne viennent de la lecture ; ils
peuvent glisser si le fichier bouge. Les noms de la bibliothèque standard que
j'emploie dans la syntaxe proposée (`Channel`, `delay`, `getOrInsert`, ...) sont
des noms hypothétiques : je les pose pour écrire, je ne les vérifie pas.

---

## 0. Ce que j'ai lu

- `docs/public/` : `language/tour.md`, `language/conventions.md`,
  `language/enums.md`, `language/generics-and-traits.md`,
  `language/pattern-matching.md`, `memory/structs-copy-and-own.md`,
  `memory/memory.md`, `concurrency/tasks-and-async.md`, `interop/ffi.md`,
  `vectorisation/annotations.md`, `toolchain/manifest.md`,
  `errors/error-handling.md`. Les cinq dernières ne sont lues que sur leurs
  premières 200 à 250 lignes.
- `docs/internal/` : `language.md`, `frontend/README.md`, `errors/README.md`,
  `memory/README.md` (partiel). `overview/north-star.md` n'est pas lu : le
  fichier est introuvable au chemin demandé.
- Échantillons : `tests/samples/compile_pass/` (une vingtaine de fichiers dans
  `classes/`, `concurrency/`, `match_expr/`, `control_flow/`, `memory/`, `generics/`,
  `oop/`, `unsafe/`, `ffi/`, `builtins/`, `target_*`) ;
  `tests/samples/pending_features/` (`codegen_incomplete/nested_class.axle`,
  `codegen_incomplete/type_operations.axle`, `local_imports/nested.axle`, plus la
  liste du dossier) ; `tests/samples/compile_fail/` (`axis_value_written_as_a_name.axle`,
  `syntax/synchronized_without_lock.axle`, `classes/ambiguous_constructor_call.axle`,
  `classes/ambiguous_constructor_null_layer.axle`, `classes/class_extends_exception_forbidden.axle`,
  `classes/constructor_arg_type.axle`, `classes/constructor_call_reaches_no_constructor.axle`).
- Exemples : `examples/snake/src/main.axle`, `examples/snake/src/model/snake.axle`,
  `examples/mario/src/entities/enemies.axle`, `examples/donut-shell/src/gfx/frame.axle`.
- Bibliothèque en Axle : `crates/5-stdlib/axle_stdlib/axle/collections/arraylist.axle`,
  `collections/hashmap.axle`, `axle/net/http.axle`, `axle/concurrent/concurrent.axle`,
  `axle/text/json.axle`, `axle/io/io.axle`, `axle/sys/process.axle`,
  `axle/numeric/math.axle`, `axle/lang/lang.axle`.

**Limites de cette lecture, à connaître avant de citer.** La consigne demandait
de lire tous les `.md` de `docs/public/`. Je n'ai pas lu : `recipes/*`,
`optimisations/*`, `vectorisation/simd.md`, `vectorisation/simd-cpu-dispatch.md`,
`concurrency/async.md`, `concurrency/tasks.md`, `concurrency/concurrency-primitives.md`,
`concurrency/async-io.md`, `errors/errors.md`, `errors/exception-dispatch.md`,
`interop/exporting.md`, `memory/shared.md`, `memory/escape-and-promotion.md`,
`memory/refcount-and-transitions.md`, `stdlib/*`, `toolchain/cli.md`,
`getting-started/*`, `internals/*`, `introduction.md`, `SUMMARY.md`. Les
conclusions ci-dessous s'appuient sur les pages lues et sur les échantillons.
Je n'ai pas compilé, ni exécuté de programme : toutes les formes « après » sont
des propositions, et leur acceptation par la grammaire réelle n'est pas
vérifiée. Les points où la grammaire actuelle reste à vérifier sont signalés.

---

## (a) Audit de l'existant

Le langage a une base saine : `=>` pour les bras, `::` pour l'accès statique,
`.` pour l'instance, les marqueurs de paramètre `mut` / `own` / `copy`, `: T`
pour tout ce qui est typé, `?.` et `??` pour le null. Ces choix tiennent et je
ne les touche pas. Le problème n'est pas l'absence de règles ; ce sont les
règles qui changent de sens selon le contexte, ou qui ont deux graphies. Le
lecteur doit ouvrir une déclaration ou un type pour savoir ce qu'une ligne
fait. C'est la défaillance que je vise.

### A1. Le même mot change de sens selon le type

**`let` n'a pas un sens fixe.** `docs/public/language/tour.md:332-347` : un
`let` sur un objet autorise `b.x = 99` et `b.bump()` ; un `let` sur une
struct refuse `p.x = 5` (E0004). Le tableau à la ligne 332-335 l'avoue : « ce
que le `let` garde dépend de ce que le nom désigne ». La même ligne
`b.x = 99;` est légale ou fautive selon le type de `b`.

**La copie d'une struct est silencieuse ou refusée selon son contenu.**
`docs/public/memory/structs-copy-and-own.md:21-23` : `let b = a;` copie si la
struct ne contient que des données simples, et ne compile pas (E0794) si elle
contient un tableau, un objet ou un `Shared<T>`, « à n'importe quelle profondeur ».
La ligne ne se lit pas seule : il faut connaître les champs, parfois ceux d'un
champ.

**`mut self` sur une énumération** est accepté mais ne sert à rien :
`docs/public/language/enums.md:309-311` (« accepted, but there is nothing to
write »). Le même mot, « écriture permise », ne dit rien sur une énumération.

**`own` sur un paramètre d'énumération.** La documentation dit qu'une
énumération ne porte aucun marqueur d'appel : `tour.md:1280-1283` (« A number, a
bool, a char, a string, an enum or a Shared<T> takes none »). L'exemple
`examples/snake/src/model/snake.axle` déclare pourtant
`pub fn setDirection(mut self, own d : Direction)`, où `Direction` est une
énumération. Le lecteur ne sait pas quelle règle suivre ; la documentation et
l'exemple se contredisent.

**`Point { x: xv }` est total ou non selon le type.** `pattern-matching.md:449-454` :
le même bras est exhaustif sur `Point` et refutable sur `Point | null`. Dans un
`match`, le texte du bras ne suffit plus à savoir s'il couvre tout.

**Un nom de motif peut être une constante, un binding ou une variante.**
`pattern-matching.md:197-225` : un nom est une égalité si c'est une `const`
au niveau fichier **et** qu'aucun local ne le masque (ligne 224), un binding
sinon. `SPACE => 1` se lit comme une liaison si un local s'appelle `SPACE`.
Une variante nue (`Circle(r)`, `pattern-matching.md:360-362`) se lit de même
comme une liaison si on oublie le contexte. La casse ne porte aucun sens.

**`extern "C"` désigne quatre choses.** `docs/public/interop/ffi.md:12-21` le
dit lui-même (« One marker, four positions »). Dans la bibliothèque,
`axle/concurrent/concurrent.axle` l'emploie aussi pour une méthode dont le
corps est natif (`pub static extern "C" fn sleep(ms : i64) : Future<void>;`,
et `pub extern "C" fn join(self)`), c'est-à-dire une cinquième lecture.

**`as` a trois sens.** Conversion (`x as i32`, `tour.md:737`), représentation
d'une énumération (`enum Level as i8`, `enums.md:62`), renommage d'import
(`use std::sys::exit as quit`, `tour.md:1733-1734`). Et `as` sert aussi aux
pointeurs : `(base + i * 8) as ptr<f64>` (`ffi.md:164`).

**`:` a sept sens.** Type d'une variable ou d'un paramètre (`let x : T`),
type de retour (`fn f() : T`), bande de trait sur un générique
(`class Tagged<K : Marker>`, `generics-and-traits.md:228`), trait implémenté
d'une classe (`class Sprite extends Node : Renderable, Serialisable`, `tour.md:125`), représentation
d'une énumération (`enum Level as i8 : Area`, `tour.md:157`), étiquette
d'argument et de champ littéral (`size: 128`, `tour.md:1329`), et l'opérateur
ternaire (`lum > 0.5 ? 7 : 3`, `tour.md:719`). Sept lectures, un seul glyphe.

### A2. Une même intention a deux ou trois graphies

**Donner un trait à un type** : par l'en-tête (`class Board : Shape, Score`,
`generics-and-traits.md:456`), par un
bloc `impl Doubler for i32` (`generics-and-traits.md:391-399`), ou par une
méthode qualifiée dans le corps (`fn Shape::v(self)`, `generics-and-traits.md:458`).
Trois mécanismes pour une seule relation, et le lecteur doit savoir lequel
s'applique au type qu'il lit.

**Conversions numériques** : `x as i32` (tronque, sature, `tour.md:737`),
`x.floorToInt()` (`tour.md:741`), `x.truncToInt() as i32`
(`tour.md:1008`), `T.from(x)`, `T.clamp(x)`, `T.exact(x)` (`tour.md:764-770`).
Le fichier `examples/donut-shell/src/gfx/frame.axle:90` enchaîne deux
conversions sur une seule ligne : `(…).floorToInt() as i32`. Il faut quatre
connaissances pour lire cette expression.

**Attendre une tâche** : `await t` pour un `Future` (`tour.md:1594`),
`t.join()` pour un `Thread` (`tour.md:1656-1657`, E0719 dans les deux sens),
`t.timeout(ms)` pour une attente bornée (`tour.md:1650-1652`), `t.isAlive()`
pour un coup d'œil. Quatre verbes pour une même idée : « attendre le résultat ».

**Créer une tâche** : `spawn f(x)` (`tour.md:1587`), `Thread::run(f, args)`
ou `Thread::create(f, args)` puis `t.run()` (`concurrent.axle`, `tour.md:1648`).
Le mot `spawn` ne dit pas si l'on obtient une tâche légère ou un thread.

**Dormir** : `sleep(ms)` dans un cadre, qui bloque (`tour.md:1609`), et
`await Async::sleep(ms)` dans une `async fn` (`tour.md:1616`). Le même nom, deux
effets ; une `async fn` qui appelle `sleep` est refusée. Le lecteur doit savoir
dans quel monde il est.

**Copier un tableau** : `copy a` pour une struct (`structs-copy-and-own.md:57`),
mais `copy` est refusé sur un tableau ou un objet, et il faut écrire `[...xs]`
(`structs-copy-and-own.md:267`). Deux graphies, et l'une des deux est refusée
pour la chose même qui l'autre sert.

**Chaînes** : `"…"` et `` `…` `` avec interpolation `${…}`, deux lexèmes pour un
seul effet (`tour.md:303-311`).

**Égalité de chaînes** : `==` compare le contenu, et `.equals(...)` aussi
(`conventions.md:387-390`).

**Annotations** : `@link(symbol = "write")` (`tour.md:1742`,
`ffi.md:96`) utilise `=`, alors que `@vectorize(width: 4)` (`tour.md:1784`,
`annotations.md:45`) utilise `:`. `@target(os = windows)` utilise `=` (`annotations.md:115`,
et `tests/samples/compile_pass/target_declaration_selected_by_os.axle:17`).
Le même type d'argument nommé s'écrit deux façons à l'intérieur de la même
famille de marqueurs.

**Absence de valeur : quatre idiomes.** `get(i)` rend `T | null`
(`tour.md:1456`), `set(i, v)` rend `false` (`tour.md:1457`), `removeAt(i)` lève une
exception (`tour.md:1458`), et `nextSlot(start)` de `ArrayList` rend `-1` comme
sentinelle (`crates/5-stdlib/axle_stdlib/axle/collections/arraylist.axle`,
`nextSlot`, et `generics-and-traits.md:660` « stop on a negative one »). La
documentation présente les trois premiers comme une règle de conception ; le
quatrième la contredit à l'intérieur même de la bibliothèque.

**Modules** : `use std::text;` pour les fonctions d'un module, `use std::collections::ArrayList;`
pour un type (`tour.md:1705-1720`). La règle est claire, mais deux lignes
d'import sur la même page ne se distinguent que par la casse, et la
documentation écrit à la fois « pick by what you're reaching for » et « short
module spellings » (E0014, `tour.md:1722-1727`).

**Appel de méthode ou de fonction libre** : `xs.get(0)` (méthode,
`tour.md:1448`) et `getUnchecked(a, i)` (fonction libre, `ffi.md:228`), alors
que `tour.md:1696-1703` dit que les opérations sur une valeur sont des
méthodes.

**Énumérations : casse des variantes.** `enums.md:31` et `tour.md:161` écrivent
`Red`, `Green`, `Blue`, `Circle`. `conventions.md:423-426` écrit `ADMIN`, `USER`
et `Role::ADMIN` (ligne 443). Deux casses pour le même objet.

**Séparateurs de membres.** `tour.md:88-89` dit : « Fields are separated by `;`
(or `,`, which the parser also accepts). » Le même `Account`, `tour.md:1151-1157`,
mélange les deux dans une seule classe : `pub static MAX_OVERDRAFT : i64 = 500;`
puis `pub owner : string,`, puis `balance : i64 = 0,`, puis `readonly id : i64,`.
`tour.md:1071` écrit `r : string,` et `tour.md:1079` écrit `r : Shared<Leaf>;` dans
le même paragraphe. `tests/samples/compile_fail/classes/class_extends_exception_forbidden.axle`
écrit `code: i32,` dans une classe. Les deux graphies coexistent donc dans la
même page de référence (`tour.md:1071` et `tour.md:1079`).

**Ordre des membres de classe.** `tour.md:85-88` : champs, constructeur, méthodes.
`conventions.md:428-446` : champs « immutable refs / data first, mutable state
after », puis constructeur, puis requêtes, puis mutateurs. Deux règles
d'ordre, la première par genre, la seconde par mutabilité.

**Paramètres d'un constructeur : `own` et `mut`.** Un `own` au paramètre (`own s : string`)
et un `own` à l'appel (`keep(own b)`, `tour.md:1272`). Le marqueur est
écrit deux fois, c'est volontaire et je le défends plus bas.

### A3. Ponctuation et bruit

**Un `;` après `}` ou pas, selon la forme.** `let label : string = match … { … };`
(`tour.md:520-525`) prend un `;`. `return match x { … };` (`conventions.md`,
`tour.md:569-573`) aussi. `match x { 1 => { … } … }` en instruction n'en prend
pas (`control_flow/match_statement_in_tail_position.axle:33-34`). `xs.removeAt(0) catch e { return 1; };`
(`tour.md:1447`) en prend un. Quatre formes, une seule règle implicite : « le
`;` ferme ce qui est une expression ».

**`if` est une instruction, `match` est une expression, et la ternaire vient
s'ajouter.** `tour.md:681-683` : « an `if` is a statement, so there is no
`let x = if …` form to reach for instead ». `tour.md:719` : `let level : i32 = lum > 0.5 ? 7 : 3;`.
Trois manières de choisir une valeur : `match`, `?:`, et un `if` qui ne peut pas
produire de valeur. Pour aller plus loin, le bras de `match` a deux grammaires :
`2 => "even"` en expression, `2 => { println("two"); }` en instruction
(`pattern-matching.md:76-94`), et la note `pattern-matching.md:91-94` explique
que le bloc ne rend pas de valeur.

**Parenthèses autour des conditions et des en-têtes.** Tous les exemples
écrivent `if (cond) {`, `while (i < n) {`, `for (idx of 0..n) {`
(`tour.md:504-515`), `try (f : T = init) {`, `synchronized (c) {`
(`conventions.md:323`). J'ai cherché un `if` sans parenthèse dans
`tests/samples/compile_pass` et `examples` : aucun. Les parenthèses ne servent à
rien dans la plupart de ces cas ; la seule raison de fond est l'ambiguïté avec le
littéral de struct `P { a: 1 }` (`tour.md:1031-1035`), et elle se traite
autrement (voir §c).

**Déclarations de classe lourdes.** `pub static readonly`, `pub(file)`,
`pub(crate)`, `pub(derived)`, `pub` seul (`tour.md:1107-1146`). Le lecteur
doit lire la ligne entière pour savoir qui voit le membre. Il y a aussi la
différence d'« ouverture » par défaut : un membre non marqué est privé à la
classe, mais ouvert sur une struct (`tour.md:1131-1136`, dit en toutes lettres).

**Imports dupliqués.** `examples/snake/src/main.axle:14-22` : neuf lignes
`use crate::…`, dont quatre pointent vers le même module (`platform::term`),
alors que `tour.md:1685-1686` présente la forme « several symbols from one
module in braces ». L'exemple ne suit pas la forme que la page recommande.
`axle/sys/process.axle` en tête de fichier compte huit lignes `use` pour trois
modules, et `axle/text/json.axle` importe `__boolToString` et `__txtPutUtf8`
par leur nom. `numeric/math.axle` dit que le préfixe `__` tient ces noms hors de
l'espace utilisateur, alors qu'un autre module de la bibliothèque les importe.
La documentation ne dit pas si un programme utilisateur peut les importer ; la
réponse devrait être écrite noir sur blanc.

**`@` dans les commentaires de documentation.** `crates/5-stdlib/axle_stdlib/axle/net/http.axle:102-103`
écrit `@param name field name` et `@throws IllegalArgumentException` dans un
`/** */`. Le lecteur voit des `@` partout ; ce sont des balises de doc, mais
elles ressemblent aux annotations du langage, dont la famille a ses propres
règles (E0011 et E0012, `annotations.md:13-21`).

**Mots réservés contextuels.** `frontend/README.md:52-60` : `own` est réservé,
tandis que `share`, `copy`, `unshare`, `downgrade`, `upgrade` et `unzeroed` sont
des mots contextuels. Un nom de variable `own` est impossible, `copy` non.
Aucune règle ne rend cette différence visible au lecteur.

**Modificateurs placés au milieu d'un constructeur.** `new unzeroed T[INITIAL_CAPACITY]`
(`arraylist.axle`, dans `constructor`) : le modificateur se glisse entre `new`
et le type. Il est lu dans cet ordre-là et nulle part ailleurs.

### A4. Trompeur : la documentation dit autre chose que le code ou l'autre page

- `docs/internal/language.md:85-88` contient un tableau « Uncabled / Unwired »
  qui relève lui-même des écarts entre pages et code. Il dit « wrong » ou
  « contradiction » sur quatre lignes. Un lecteur qui ouvre cette page ne sait
  pas quelle version tenir : elle signale l'écart mais ne le résout pas. Les
  pages publiques (`tour.md:1829`, « Parse error ») sont à jour sur l'async-lambda ;
  la page interne le sait et le dit.
- `docs/internal/language.md:86` : le refus `ERR_WHERE_CLAUSES_UNIMPLEMENTED`
  est inatteignable (son seul appelant passe `false`). Une clause `where` échoue
  en erreur générique, sans le message annoncé.
- `docs/internal/language.md:88` : la page `unimplemented.md` range E0700 à E0709
  parmi les « formes réservées », alors que E0707, E0708 et E0709 sont des
  règles actives. Le mot « réservé » ne doit pas couvrir des diagnostics qui
  arrêtent réellement un programme.
- `docs/public/language/tour.md:1456` décrit `get(i)`, `set(i, v)` et `removeAt(i)`
  comme trois réponses à l'absence, et `arraylist.axle` ajoute `nextSlot` avec
  une sentinelle `-1`. La bibliothèque contredit la règle qu'elle documente.

### A5. Des signatures qui mentent sur l'appel

**Une `async fn` déclare le type de son corps.** `tour.md:1615` : `async fn partA(x : i32) : i32`.
L'appel `partA(…)` renvoie un `Future<i32>` (`tour.md:1626` le montre, mais seulement à la liaison).
La signature ne dit pas ce que l'appel rend. Le même problème vaut pour `spawn heavyWork(42)`
(`tour.md:1582-1587`) : la fonction est `: i32`, la valeur est `Future<i32>`.

**Un paramètre de trait ressemble à une classe.** `examples/snake/src/main.axle:33-35` :
`fn drive(world : World, c : Command)` puis `world.applyCommand(c)`. Le lecteur
ne sait pas que l'appel est dynamique, sauf à savoir que `World` est un trait.

**Un appel ne laisse pas voir qu'il est asynchrone.** `let r = fetch(1);` n'a
aucune marque ; seul `await` ou le type `Future` le dit (`concurrency/async_awaits_future.axle`).

### A6. Ce qui est juste et à garder

- `mut` et `own` au site d'appel : `reset(mut p);`, `keep(own b);`
  (`tour.md:1268-1273`). C'est la meilleure information de la langue pour un
  relecteur. Une ligne de diff dit ce qui est modifié sans ouvrir la fonction.
  Je le garde et je le rends strict (§c.6).
- Les labels d'arguments (`Texture::checker(size: 128, cells: 8, a: orange, b: brown)`,
  `tour.md:1329`) : la ligne se lit comme un compte rendu. Gardés, unifiés sur `:`.
- `match` exhaustif sans `_` sur une énumération (`enums.md:425-444`) : gardé.
- `T.from(x)` nullable, `T.clamp(x)`, `T.exact(x)` (`tour.md:764-771`) : la
  conversion s'écrit sur la cible, avec son intention. C'est le bon modèle,
  que j'étends à tous les cas.
- `wrappingAdd` / `saturatingAdd` / `checkedAdd` (`tour.md:649-656`) : une
  intention par nom, pas un opérateur qui change de sens selon le contexte. Gardé.
- `case = sens` dans `conventions.md:153-159` : une majuscule devant `::` est un
  type, une minuscule un module. Cette règle est excellente ; je la généralise.
- Le `?.` et le `??`, avec `T | null` (`tour.md:430-492`) : un seul mécanisme
  pour l'absence.
- `(…) => corps` pour lambda et `(i32) => i32` pour son type : la même flèche
  `=>` lit « entrée vers sortie » dans les deux cas.

---

## (b) Principes directeurs, hiérarchisés

Chaque principe est dit du point de vue du lecteur, parce que c'est ma lentille.

**P1. Ce que la ligne fait à la valeur se lit sur la ligne.** Copie, cession,
écriture, emprunt : une ligne doit dire laquelle, sans ouvrir la déclaration
du type. Une règle qui dépend du contenu d'une struct, du type d'un nom ou du
fait qu'un champ contient un objet est une règle que le lecteur doit reconstruire
à chaque fois. Ce principe prime sur le confort d'écriture.

**P2. Un signe, un sens.** Un glyphe garde la même fonction dans tout le
langage. `:` introduit une forme typée (type, trait, étiquette) ; `=` transmet
une valeur ; `|` construit une union ; `!` ouvre l'ensemble d'erreurs ; `=>`
relie un motif ou une entrée à son résultat ; `::` nomme dans un espace ;
`.` agit sur une instance.

**P3. La signature et l'appel se lisent sans l'implémentation.** Les marqueurs
au site d'appel, les étiquettes, `self` explicite, `fn` sur tout membre
appelable, le type de retour complet, l'ensemble d'erreurs après `!`. Le
lecteur qui relit un diff ne doit jamais ouvrir une autre fichier pour savoir si
un appel modifie ou consomme.

**P4. Une intention, une graphie.** Une conversion, une attente, une copie, un
bloc, une création de tâche : un seul spelling par intention. Les doublons sont
refusés, y compris ceux qui sont corrects, quand un second chemin ne sert qu'à
une autre lecture.

**P5. La casse et le préfixe portent la catégorie.** `CamelCase` = type,
variante, trait. `camelCase` = valeur, fonction, module. `UPPER_SNAKE` = constante.
Un motif se lit par la casse seule : une majuscule est une constante ou une
variante qualifiée, une minuscule est une liaison.

**P6. Ponctuation régulière.** Un `;` termine ce qui n'est pas un bloc
(`let`, `return`, appel, affectation). Un bloc n'en prend jamais. Les membres
de classe et de struct sont séparés par `;`, les listes par `,`. Aucune
parenthèse n'entoure une condition ou un en-tête de boucle.

**P7. Ordre canonique et fixe.** Dans une déclaration, l'ordre des éléments est
le même partout : annotations, visibilité, modificateurs dans un ordre fixe,
mot-clé, nom, génériques, paramètres, type de retour, ensemble d'erreurs, corps.
`axle fmt` l'impose. Le lecteur sait où regarder avant de lire.

**P8. Peu de sucre, zéro doublon.** On retire ce qui n'ajoute pas d'information :
ternaire, chaînes à backtick, variantes nues dans les motifs, `truncToInt`,
`floorToInt`, `Thread::run`, `.join()`. Un sucre qui ajoute un sens est gardé
(ex. `await` avec `within`, §c.5).

**P9. Le refus du compilateur doit être lisible dans la ligne.** Une erreur de
type ou de possession doit pouvoir être prédite en lisant la ligne et la
signature. Une règle qui se calcule sur le contenu d'un type reporte le coût
de la lecture sur le lecteur ; je la préfère explicite.

---

## (c) La syntaxe proposée, construction par construction

Chaque section donne le **avant** (tel que la documentation le montre), le
**après**, la **justification de lecture et d'écriture**, et **ce que ça dit
au compilateur**. Quand un choix a un coût, je l'écris à la fin de la section.

### c.1. Déclarations : `fn` partout, ordre fixe

**Avant** (`tour.md:1149-1157`, `tour.md:1165`) :

```axle
class Account {
    pub static MAX_OVERDRAFT : i64 = 500;
    pub owner       : string,
    pub(crate) tag  : i64,
    pub(file) cache : i64,
    balance         : i64 = 0,
    readonly id     : i64,
    constructor(owner : string, id : i64) { … }
    pub fn deposit(mut self, amount : i64) : void { … }
    pub static fn open(owner : string) : Account { … }
}
```

**Après** :

```axle
class Account {
    pub static readonly MAX_OVERDRAFT : i64 = 500;
    pub owner        : string;
    pub(crate) tag   : i64;
    pub(file) cache  : i64;
    balance          : i64 = 0;
    readonly id      : i64;

    constructor(owner : string, id : i64) { … }
    fn drop(self) { … }
    pub fn deposit(mut self, amount : i64) : void { … }
    pub static fn open(owner : string) : Account { … }
}
```

Règles :

1. Dans un corps, un membre qui s'appelle est introduit par `fn`. Seul
   `constructor` fait exception, parce que `new C(…)` le désigne déjà ; il est
   le seul mot de tête sans `fn`.
2. `drop()` devient `fn drop(self)`. Aujourd'hui `drop() { … }` sans `fn`
   (`tests/samples/compile_pass/arrays/concat_fresh_plain_shared_element_freed.axle:36`)
   est un membre appelable sans `fn`, comme `constructor`, alors que les méthodes
   ordinaires en portent un. Le mot `drop` reste aussi un
   verbe de statement (`drop x;`), comme aujourd'hui.
3. L'ordre des modificateurs est fixe : visibilité, `static`, `readonly`,
   `extern "C"`, `async`, `fn`. `pub static readonly`, jamais `readonly pub static`.
4. Les séparateurs : `;` pour chaque champ, `,` entre les variantes et les
   arguments. Plus de mélange dans une même classe.
5. L'ordre des membres de la classe est imposé par `axle fmt` : champs,
   constructeur, destructeur, méthodes d'instance, méthodes statiques. Une seule
   règle, dans `tour.md:85-88`, qui devient l'ordre de la formatteuse et non
   plus une recommandation de `conventions.md:428`.

**Justification.** Le lecteur sait où commence chaque sorte de membre. Le
modificateur est toujours au même endroit. `fn` dit « ceci est appelable »
sans regarder le corps. Côté écriture, le coût est un mot par méthode ; côté
lecture, il devient un repère.

**Ce que ça dit au compilateur.** Une seule forme de membre appelable : le
parseur n'a plus à deviner entre `drop() { }` et `fn drop() { }`. Le compilateur
reçoit une liste de membres à ordre connu, ce qui simplifie les passes qui
parcourent une classe (`constructor` et `drop` ont un rôle à part, sans
ambiguïté).

### c.2. Visibilité : un seul défaut

**Avant** (`tour.md:1131-1136`) : « un membre non marqué est privé à la classe
mais ouvert sur une struct ». Le même mot a deux sens selon la forme.

**Après** :

```axle
struct Vec2 {
    pub x : f64;
    pub y : f64;
}

class Wallet {
    balance : i64 = 0;          // privé à la classe, et à son fichier
    pub owner : string;         // visible partout
}
```

Le défaut est le même pour `struct`, `class`, `enum`, `exception` : un membre
non marqué est visible du type qui le déclare et de son fichier. `pub`
élargit ; `pub(crate)`, `pub(derived)` restent. Le coût, c'est qu'il faut écrire
`pub` sur les champs d'une struct qu'on construit ailleurs. Je l'accepte : la
ligne `x : f64;` ne doit pas dépendre de la forme de déclaration.

**Ce que ça dit au compilateur.** Une seule règle de visibilité par défaut, un
seul calcul dans les passes de résolution de noms.

### c.3. Traits, héritage, représentation : `with`, et `:` pour un type seulement

**Avant** (`tour.md:124-129`, `enums.md:389`, `tour.md:157`, `generics-and-traits.md:391-399`) :

```axle
class Sprite extends Node : Renderable, Serialisable { … }
enum Shape : Area { … }
enum Level as i8 : Area { … }
impl Doubler for i32 { … }
fn Shape::v(self) : i32 { … }     // dans une classe
```

**Après** :

```axle
class Sprite extends Node with Renderable, Serialisable { … }
enum Shape with Area { … }
enum Level : i8 with Area { Lo = 5, Mid, Hi = 10 }
impl Doubler for i32 { … }        // un type qui ne nous appartient pas
```

- `extends` pour la classe de base, unique.
- `with` pour les traits, quel que soit le type (classe, struct, enum,
  exception, trait).
- `: T` après un nom d'enum pour le type de représentation, comme pour un
  paramètre. `as` ne désigne plus jamais une représentation.
- `impl Trait for Type` reste pour un type qu'on ne peut pas modifier.
- `fn Trait::m(self)` dans le corps d'une classe reste pour le cas de deux
  traits qui déclarent le même nom ; l'appel passe par `Trait::m(v)`.

**Justification.** `with` se lit « porte aussi ». Le lecteur ne le confond plus
avec un type, et `:` n'introduit que des types ou des étiquettes. Les trois
manières de donner un trait restent, mais on lit la première (dans l'en-tête)
et on sait que les deux autres existent parce qu'il y a un type à compléter.

**Ce que ça dit au compilateur.** Une seule position d'implémentation par
déclaration, dans l'en-tête. `impl` reste la forme d'extension externe, et
la règle d'orphelin (E0800) s'applique à lui seul.

**Coût.** `with` est un mot-clé nouveau. `implements` a été écarté (language.md:75),
ce qui me semble juste : `with` est plus court et ne collisionne avec aucun nom de la
bibliothèque.

### c.4. Étiquettes et annotations : un seul marqueur, `:`

**Avant** : `Texture::checker(size: 128, …)` (`tour.md:1329`) avec `:`,
`@link(symbol = "write")` (`ffi.md:96`) avec `=`, `@vectorize(width: 8)`
(`annotations.md:45`) avec `:`, `@target(os = windows)` (`annotations.md:115`) avec `=`.

**Après** :

```axle
@link(symbol: "write")
extern "C" fn libcWrite(fd: i32, buf: ptr<i8>, n: i64) : i64;

@target(os: windows)
fn lineEnding() : string { return "\r\n"; }

@vectorize(width: 8)
for i of 0..n { out[i] = a[i] + b[i]; }

@float(fast)            // axe à mot nu, inchangé
@heat(cold)
@layout(packed)
```

Règle : **une étiquette nommée s'écrit `nom: valeur` partout** (appel, littéral
de struct, annotation, tuple étiqueté). `=` ne sert qu'à lier une valeur
(`let x = …`, valeur par défaut, affectation). Les axes à mot nu
(`@float(fast)`, `@heat(cold)`) gardent leur forme, qui fonctionne bien
(`annotations.md:158-164`).

**Justification.** La même idée (« nommer un argument ») s'écrit de la même
manière partout. Un relecteur ne se demande plus si `=` ici veut dire
« étiquette » ou « affectation ».

**Ce que ça dit au compilateur.** Une seule forme d'argument nommé à parser.
En principe, l'analyseur n'aurait plus qu'une forme d'argument nommé à lire,
et la sema une seule table de noms d'arguments à vérifier.

**Coût.** Modifier `@link`, `@target`, `@vectorize`, et les 2 ou 3 notes de la
documentation qui citent `os = …` ou `feature = …`. C'est mécanique.

### c.5. Bindings : `let` et `var`, un seul sens

**Avant** : `let` autorise les écritures de champ sur un objet et les refuse
sur une struct (`tour.md:332-347`).

**Après** :

```axle
let b = new Box(1);     // le nom ne change pas
b.x = 99;               // ERREUR : écriture par un let
var c = new Box(1);
c.x = 99;               // ok
c.bump();               // ok si bump est `mut self`, sinon ERREUR
b.bump();               // ERREUR : bump écrit, donc var requis

let p = Point { x: 1, y: 2 };
var q = Point { x: 1, y: 2 };
q.x = 5;                // ok
```

`let` = aucune écriture par ce nom : ni rebind, ni champ, ni appel `mut self`,
ni `mut` au site d'appel. `var` = toutes permises. Le type ne change pas la règle.

Le coût est réel : un code qui modifie un objet par `let` doit passer à `var`.
Le cas est celui de `tour.md:338-340` (`let b = new Box(1); b.bump(); b.x = 99;`),
qui deviendrait refusé. Il faudrait recenser les échantillons de `compile_pass`
qui écrivent ainsi : je ne l'ai pas fait.

**Ce que ça dit au compilateur.** Une seule question pour l'analyse d'écriture :
« ce nom est-il `var` ? ». Le calcul de « ce type est-il un handle ou une valeur »
disparaît de la vérification de mutabilité. Il reste pour la possession (§c.6).

**Pourquoi c'est le plus gros changement.** La documentation le dit elle-même
(`tour.md:332`). Un `let` qui n'empêche pas `b.x = 99` n'a pas le sens que son
nom annonce. Dans une revue de diff, `let` doit vouloir dire quelque chose.

### c.6. Copie et cession : `copy` toujours, jamais implicite

**Avant** : `let b = a;` copie une struct sans mot si elle ne contient que des
données simples, et est refusé sinon (`structs-copy-and-own.md:22-23`).

**Après** :

```axle
struct Point { pub x : i32; pub y : i32; }
struct Buf   { pub data : i32[]; pub len : i32; }

let a = Point { x: 1, y: 2 };
let b = copy a;         // toute copie de struct dit copy
let c = own a;          // a est morte
// let d = a;           // ERREUR : toute struct, quel que soit son contenu

let xs : i32[] = [1, 2, 3];
let ys = copy xs;       // tableau : copy aussi, plus [...xs]
let row = copy grid[0]; // élément : copy, jamais own (own refusé sur un élément)
```

- `copy` est le seul verbe de duplication, pour une struct, un tableau, un
  élément, un champ.
- `own` est le seul verbe de cession, et il ne prend qu'un nom.
- `let b = a;` sur une struct est refusé dans tous les cas, avec un message
  qui propose `copy a` ou `own a`.
- `[...xs]` reste la syntaxe d'un littéral étendu, sans sens de copie.

**Justification.** Une ligne de copie se lit sans ouvrir le type. Le coût
d'écriture est un mot ; c'est le prix d'avoir la même règle pour un `Point` de
deux entiers et un `Buf` qui contient un tableau. Un `Point` ne rend pas la
copie moins chère ; il rend la lecture plus lente.

**Ce que ça dit au compilateur.** Une règle au lieu de deux (`E0794` disparaît
comme décision de contenu ; il ne reste que « une copie a un mot »). La sema
n'a plus à calculer la copiabilité pour choisir entre copier et refuser.

**Coût.** Tout code qui copie une struct de données simples doit écrire
`copy`. Le nombre est à mesurer (`grep` sur les `let … = <nom>` de struct). Je
le juge acceptable : un mot par copie, lu une fois par relecteur.

### c.7. Appels : les marqueurs au site, les étiquettes

Gardé, sans changement de sens :

```axle
reset(mut p);            // le callee écrit p
keep(own b);             // le callee prend b
spawn worker(mut c);     // mut vaut aussi pour une tâche
```

Règle unifiée : **un paramètre `mut` ou `own` exige le même marqueur à l'appel,
et seulement lui**. Aucun marqueur pour une valeur lue.

Ce point est le plus important pour la relecture, parce que le site d'appel
dit ce qui est modifié. J'écris `mut` au site, pas seulement dans la signature.

### c.8. Blocs : `if` et `match` sont des expressions, `;` ferme les `let`

**Avant** :

```axle
let level : i32 = lum > 0.5 ? 7 : 3;
let label : string = match value { 0 => "zero", _ => "other" };   // avec ;
match x { 1 => { println("one"); } _ => { println("other"); } }   // sans ;
```

**Après** :

```axle
let level = if lum > 0.5 { 7 } else { 3 };
let label = match value {
    0 => "zero",
    _ => "other",
};
match x {
    1 => println("one"),
    _ => { println("other"); }
}
```

Règles :

1. `if` est une expression si ses deux branches sont des blocs de même type.
   La ternaire `?:` disparaît : `if … { … } else { … }` la remplace, avec
   la même forme partout.
2. Un bloc est une expression. Sa dernière expression, **sans `;`**, est sa
   valeur. Un bloc avec `;` final est de type `void`.
3. Un bras de `match` est une expression. Une virgule le sépare du suivant ;
   un bras de bloc `{ … }` n'a pas besoin de virgule.
4. Le `;` ferme **les instructions** : `let`, `return`, affectation, appel.
   Il ne ferme pas les constructions de bloc (`if`, `match`, `while`, `for`,
   `try`, `unsafe`, `synchronized`). `let x = match … { … };` garde son `;`
   parce que le `let` est une instruction.
5. Un appel `expr catch e { … }` suit la même règle que `let` : il est une
   expression dans une instruction. Le `;` reste.

**Justification.** Une seule grammaire pour « choisir une valeur ». Le lecteur
ne sait plus si une forme est une valeur ou une instruction. Le `match`
d'instruction et le `match` d'expression ont la même apparence.

**Ce que ça dit au compilateur.** La sema type les blocs comme des expressions,
avec la règle de divergence habituelle (`return`, `throw`, `break` ont le type
« jamais »). Le format `if` et `match` produit un nœud HIR unique. Coût : c'est
la partie la plus lourde de la proposition, parce qu'elle touche le parseur et
la sema.

### c.9. Conditions et en-têtes sans parenthèses

**Avant** : `if (x > 0) { … }`, `while (i < n) { … }`, `for (i of 0..n) { … }`,
`synchronized (c) { … }`, `try (f : File = open(p)) { … }`.

**Après** :

```axle
if x > 0 { … } else if x < 0 { … }
while i < n { … }
for i of 0..n { … }
for i, x of xs { … }          // index et valeur, une seule forme
synchronized counter { … }
try (f = File.open(path)) { … }
```

L'ambiguïté du littéral de struct dans une tête de bloc
(`tour.md:1031-1035`) se traite comme en Rust : **un littéral de struct
dans une tête doit être entre parenthèses**. Une parenthèse suffit, pas une
parenthèse autour de toute la condition.

**Justification.** Les parenthèses autour d'une condition n'ajoutent aucune
information : on ne lit pas un `if` autrement. Mon grep sur
`tests/samples/compile_pass/*/` et sur `examples/` ne trouve aucun `if`, `while`
en début de ligne sans parenthèse ; cela ne prouve pas que la grammaire les
refuse, et il faut le vérifier dans l'analyseur. Le bruit visuel disparaît, et
les lignes de boucle lisent comme une phrase (`for i of 0..n`).

**Ce que ça dit au compilateur.** La tête de bloc est un `expr` suivi de `{`.
Le littéral de struct dans une tête est refusé avec un message qui propose la
parenthèse. Plus d'ambiguïté à résoudre au parseur.

**Coût.** Tous les exemples du dépôt sont à modifier. Le formateur le fait.

### c.10. Motifs : la casse porte le sens

**Avant** : `SPACE` est une égalité si aucun local ne le masque, sinon une
liaison (`pattern-matching.md:221-225`). `Circle(r)` est une variante nue
(`pattern-matching.md:360-362`). `enum Role { ADMIN, USER }` pour une énumération
`Role::ADMIN` (`conventions.md:423-443`).

**Après** :

```axle
enum Shape { Circle(i32), Rect(i32, i32), Empty }

const SPACE : i32 = 32;

fn classify(s : Shape, c : i32) : i32 {
    let a = match s {
        Shape::Circle(r)  => r * r,      // une minuscule lie
        Shape::Rect(w, h) => w * h,
        Shape::Empty      => 0,          // une variante est toujours qualifiée
    };
    let b = match c {
        SPACE => 1,                      // une MAJUSCULE est une constante, sinon erreur
        n if n < 0 => -1,
        _ => 0,
    };
    return a + b;
}
```

- Minuscule (`n`, `r`) = liaison. Toujours.
- MAJUSCULES (`SPACE`) = constante. Le compilateur refuse une majuscule qui ne
  nomme pas une constante, et refuse qu'un local la masque (un local en
  majuscules est une faute de nommage).
- Variante = toujours qualifiée (`Shape::Empty`). Plus de nom nu, même quand
  le scrutinee le permet. C'est plus long à l'écriture, et la lecture ne dépend
  plus du contexte.
- Une classe reste `Point { x: 0, y }`, avec l'étiquette `:`.
- `null` reste un motif. Une garde (`n if …`) reste une garde, et les gardes
  ne comptent pas pour l'exhaustivité, comme aujourd'hui (`pattern-matching.md:407-411`).

**Justification.** Un lecteur sait, avant de lire le corps du bras, si le nom
est une valeur, une constante ou une variante. La casse suffit. Le compilateur
applique ce que la convention disait déjà (`conventions.md:21`, constantes en
`SCREAMING_SNAKE`).

**Ce que ça dit au compilateur.** Trois catégories de motif décidées par la
casse et la table des symboles, sans lookup de scope conditionnel. Plus de
règle qui dépend du fait qu'un local existe.

**Coût.** Renommer les variantes en `CamelCase` dans `conventions.md:423`
(`ADMIN` → `Admin`). Écrire `Shape::Empty` au lieu de `Empty`.

### c.11. Conversions : chaque conversion nomme sa cible et son intention

**Avant** : `x as i32` (tronque, `tour.md:737`), `x.floorToInt()`,
`x.truncToInt() as i32` (`tour.md:1008`), `T.from`, `T.clamp`, `T.exact`.

**Après** :

```axle
let n : i32 | null = i32.parse(text);    // T.parse : nullable, comme T.from
let a : i8 | null  = i8.from(200);       // null : hors de i8
let b : i8         = i8.clamp(200);      // 127 : la borne la plus proche
let c : i8         = i8.exact(n);        // abort si hors de i8
let d : i64        = i64.floor(2.7);     // 2
let e : i64        = i64.round(2.5);     // 3, demi loin de zéro
let f : i32        = i32.trunc(-1.9);    // -1, vers zéro, saturant
let g : f32        = f32.from(latency) ?? 0.0;
```

- `as` reste pour les conversions de **représentation** entre entiers et
  pointeurs (`(&slot) as ptr<i64>`) et pour les énumérations vers leur
  représentation (`Level::Mid as i32`). Il ne convertit plus un flottant en
  entier.
- `floorToInt`, `ceilToInt`, `truncToInt` disparaissent (`tour.md:741`,
  `tour.md:1008`, `tour.md:1825`).
- `Level::from(raw)` (`enums.md:114`) suit la même forme : la conversion est
  écrite sur le type cible.

**Justification.** Le lecteur lit le type cible d'abord, puis l'intention
(`from`, `clamp`, `exact`, `floor`, `round`, `trunc`). Une seule forme
d'appel : `Cible.intention(x)`.

**Ce que ça dit au compilateur.** Chaque conversion est une fonction statique
du type cible, avec une sémantique nommée. La sema n'a plus à reconnaître
`as` comme conversion de flottant à entier. La table des conversions est une
table de fonctions.

### c.12. Chaînes : un lexème, et une forme multi-ligne

**Avant** : `"hi ${name}"` et `` `hi ${name}` `` (`tour.md:303-311`).

**Après** :

```axle
println("hi ${name}");
let block = """
    line one: ${count}
    line two
""";
```

Le backtick disparaît. Les guillemets triples remplacent le multi-ligne. La
dédentation suit la marge du délimiteur fermant, comme dans la plupart des
langages récents.

**Justification.** Une seule façon d'écrire une chaîne.

**Ce que ça dit au compilateur.** Un seul lexème à reconnaître ; la table des
échappements se réduit d'une forme.

### c.13. Génériques : l'annotation dit le type une fois

**Avant** : `let intBox : Box<i32> = new Box<i32>(42);` (`generics-and-traits.md:140`),
`let p : Pair<i32, i64> = new Pair<i32, i64>(7, 100);` (`generics-and-traits.md:165`).

**Après** :

```axle
let intBox : Box<i32> = new Box(42);        // T inféré depuis la cible et l'argument
let name = new Box("api");                  // Box<string>
let items = new ArrayList<Point>();         // l'argument de type est exigé si rien ne le fixe
let p : Pair<i32, i64> = new Pair(7, 100);
let fromFn = make::<i32>();                 // turbofish : ::<…>, pas <…>
```

- `new C(args)` infère les arguments de type à partir des arguments de
  constructeur ou du type attendu. `new C<…>` ne sert qu'à lever une
  ambiguïté.
- Le turbofish devient `f::<T>()`, comme dans une écriture de chemin. Il évite
  la confusion avec `a < b` sans spéculation d'analyseur (`tour.md`, « `<` »
  en type et en expression, aujourd'hui géré par spéculation, `frontend/README.md:64-72`).

**Justification.** Le type est écrit une fois, à l'endroit où le lecteur le
cherche. La forme `::<>` est la même que l'accès statique : `::` nomme et
instancie.

**Ce que ça dit au compilateur.** L'inférence des arguments de classe depuis
la cible, déjà proche de ce que fait la sema pour les fonctions. Coût : il faut
un cas d'inférence pour `new C(args)` avec un type attendu. Le cas est
restreint : sinon, un argument de type explicite.

### c.14. Bornes entières : `in`, pas `<…>`

**Avant** : `i32<0..28>` (`tour.md:242-263`). Le `<…>` ressemble à des génériques.

**Après** :

```axle
fn shifted(day : i32 in 0..7) : i32 { return day + 4; }
var level : i32 in 0..=10 = 4;
type Percent = i32 in 0..=100;
```

`x in 0..7` se lit « un i32 dans 0..7 ». Le `<…>` ne sert plus qu'aux
génériques, et la borne ne se confond plus avec un type paramétré.

**Ce que ça dit au compilateur.** La borne est un suffixe de type distinct du
générique ; l'analyseur n'a plus à départager `i32<` entre un type paramétré
et une fenêtre.

### c.15. Erreurs : `!` pour l'ensemble, `|` pour l'union

Je garde le modèle de `!` : c'est une décision prise (mémoire du projet, §
« Error model », et `tour.md:1388-1392`). Je corrige la ponctuation :

**Avant** : `fn risky() ! FileNotFoundException, IOException, ParseException`
(`tour.md:1489`) ; `catch e : IOException | ParseException` (`tour.md:1498`).

**Après** :

```axle
fn risky() : void ! FileNotFoundException | IOException | ParseException { … }

try {
    risky();
} catch e : FileNotFoundException {
    recover();
} catch e : IOException | ParseException {
    println(e.message);
} finally {
    cleanup();
}
```

`|` désigne partout l'union : `T | null`, `A | B` dans un ensemble d'erreurs,
`A | B` dans une clause `catch`, et `A | B` dans un motif (sans liaison, comme
aujourd'hui). `,` reste le séparateur de liste, jamais de types.

Autres corrections :

- `throw new ArithmeticException("…")` au lieu de `throw ArithmeticException("…")`
  (`tour.md:1397`, `tour.md:1462-1464`). Une seule forme de construction
  d'objet : `new`. L'exception est un objet.
- `expr catch e { … }` inchangé, avec la règle de `;` de §c.8.

**Ce que ça dit au compilateur.** Une seule forme d'union pour les types et les
ensembles d'erreurs, une seule forme de construction d'objet. L'analyse des
ensembles est la même que pour les unions.

### c.16. Concurrence : un verbe d'attente, deux verbes de création

**Avant** : `await t`, `t.join()`, `t.timeout(ms)`, `Thread::run(f, args)`,
`Async::sleep(ms)`, `sleep(ms)` (`tour.md:1594`, `tour.md:1644-1657`,
`concurrent.axle`).

**Après** :

```axle
let task : Future<i32> = spawn compute(42);     // tâche légère, carrier du pool
let worker : Thread = spawn thread crunch(n);   // thread OS dédié

let r : i32 = await task;
let r2 : i32 = await task within 5000;          // attente bornée, lit l'échéance au verbe
let done : i32 = await worker;                  // un Thread s'attend comme un Future

let parts : i32[] = await all futures;          // jointure, inchangé

async fn fetch(url: string) : Body {
    await delay(10);                            // monde async : cède la main
    return load(url);
}

fn main() : i32 {
    pause(10);                                  // monde frame : bloque ce cadre
    return 0;
}
```

- `spawn` crée une tâche légère (`Future<T>`). `spawn thread` crée un thread
  dédié (`Thread`). Le site choisit, une fois, comme le fait déjà la forme
  d'appel.
- `await` consomme n'importe quel handle, `Future` ou `Thread`. Le verbe
  de consommation n'a plus deux graphies. `.join()` disparaît. E0719 (`tour.md:1656-1657`)
  n'a plus de cas à refuser pour le verbe.
- `await h within ms` remplace `h.timeout(ms)` et sa règle « `await t.timeout(ms)`
  est une erreur de type » (`tour.md:1650-1652`). L'échéance est lue au verbe.
- `delay(ms)` dans un `async fn` se consomme par `await`. `pause(ms)` dans un
  cadre bloque. Deux noms, deux mondes : on ne confond plus `sleep`.
- `Thread::run` et `Thread::create` disparaissent : `spawn thread` les remplace.
  `Thread` reste une classe de la bibliothèque, sans `static` de lancement.

**Justification.** Un lecteur qui voit `await` sait qu'il attend. Il voit
`within` quand il y a une limite. Il voit `spawn thread` quand un thread OS est
en jeu, et `spawn` seul quand il ne l'est pas. `delay` et `pause` disent dans
quel monde on est.

**Ce que ça dit au compilateur.** Un seul nœud d'attente, quel que soit le
handle. La borne est un paramètre de l'attente, plus une méthode. Le
lancement d'un thread est un nœud distinct, ce qui sépare le choix de
backing au site (comme le décrit déjà `tasks-and-async.md:76-79`).

**Coût.** L'API `Thread` change, donc breaking. La documentation
`tasks-and-async.md:240` décrit `.join()` et `await` comme deux verbes ; elle
passe à un seul.

**Un point ouvert.** Le type de retour d'une `async fn` (§c.17).

### c.17. Signatures async : la signature dit ce que l'appel renvoie

Le problème (§A5) : `async fn partA(x : i32) : i32`, l'appel rend `Future<i32>`.
Je propose de **garder la signature telle quelle**, et d'obliger un marqueur
visible au site : `await` est requis pour consommer une `Future`, et une
valeur `Future` non consommée dans une expression numérique est une erreur de
type avec l'indication « `await` ». C'est le compromis le moins coûteux.

Une autre option (écrire `: Future<i32>` dans la signature) mélange le type
du corps et le type de l'appel. Le `return x * 10;` dans le corps devient
incohérent avec une signature qui dit `Future`. Je la rejette, mais je la
signale à l'expert qui voudra trancher autrement.

### c.18. FFI : deux positions pour `extern "C"`

**Avant** : `extern "C" fn` (déclaration), `extern "C" struct` / `class`
(disposition), `extern "C" (A, B) => R` (pointeur de fonction), `extern "C" from "lib" { … }`
(bloc). Et dans la bibliothèque, `pub extern "C" fn join(self)` pour une méthode
native.

**Après** :

```axle
extern "C" from "c" {
    fn getpid() : i32;
    @link(symbol: "write")
    fn libcWrite(fd: i32, buf: ptr<i8>, n: i64) : i64;
}

@repr(C)
struct Timespec { pub sec : i64; pub nsec : i64; }

type Callback = extern "C" (i32) => i32;   // pointeur de fonction C, une seule machine
```

- `extern "C"` ne marque plus que **un bloc de liaisons** (`extern "C" from "lib" { }`),
  ou **une fonction de liaison** isolée (`extern "C" fn`).
- La disposition C devient `@repr(C) struct`. L'annotation est une propriété,
  pas un marqueur d'appel : elle se lit au même endroit que `@derive`.
- Une méthode dont le corps est natif, dans la bibliothèque, se déclare avec
  l'annotation `@native`, pas `extern "C"`. Le lecteur d'un code de bibliothèque
  ne mélange plus deux sens.
- `libc_` reste le préfixe des liaisons de la bibliothèque standard, mais
  `libm` garde son nom C (`ffi.md:66-70`). Je propose un seul préfixe,
  `c` : `cWrite`, `cMalloc`, `cSqrt`. Il ne faut pas deux conventions dans la
  même bibliothèque de liaison.

**Justification.** Un seul mot pour une seule chose : « ceci vient du côté
C ». L'annotation dit le reste.

**Ce que ça dit au compilateur.** La disposition devient un attribut de
type ; l'ABI devient une propriété de bloc. Le marqueur d'appel `extern` ne
porte plus que la liaison.

### c.19. Accès mémoire brut : `&` seulement dans `unsafe`

**Avant** : `(&slot) as ptr<i64>` (`tests/samples/compile_pass/builtins/abs_of_negative_zero_is_positive_zero.axle:17`),
`(&arr[2]) as ptr<i8>` (`unsafe/addr_of_index_is_the_element.axle:19`), mais
la documentation publique ne mentionne pas `&` (`ffi.md`). Le lecteur d'un
exemple ne sait pas d'où vient `&`.

**Après** :

```axle
unsafe {
    let view : ptr<i64> = &slot;       // pas de cast : le type cible suffit
    let elem : ptr<i8>  = &arr[2];
    view[0] = 11;
}
fn readThrough(p : ptr<i64>) : i64 { unsafe { return p[0]; } }
```

`&` n'existe que dans `unsafe`. Le type du pointeur est écrit à la liaison,
comme pour tout le reste.

**Ce que ça dit au compilateur.** Le contrôle E0707 porte sur la forme `&` ; le
cast disparaît pour cette forme.

### c.20. Tableaux et accès non vérifiés : une méthode, pas une fonction libre

**Avant** : `getUnchecked(a, i)` et `setUnchecked(a, i, v)` (`ffi.md:215-250`),
alors que `xs.get(0)` est une méthode (`tour.md:1448`).

**Après** :

```axle
unsafe {
    acc = acc + a.getUnchecked(i) * b.getUnchecked(i);
    a.setUnchecked(i, v);
}
```

Même forme que `get`. La garde `unsafe` reste, et la règle de preuve du
compilateur reste (E0293 / E0294 pour un indice littéral hors borne).

### c.21. Documentation : les balises de doc ne sont pas des annotations

**Avant** : `@param name field name`, `@throws IllegalArgumentException`
(`http.axle:102-103`).

**Après** : balises en texte, sans `@`.

```axle
/// Set a header every request from this client carries.
///
/// Parameters: `name`, the field name; `value`, its value.
/// Throws: `IllegalArgumentException` when either half carries CR, LF or NUL.
pub fn header(mut self, name : string, value : string) : HttpClient ! IllegalArgumentException { … }
```

Le `@` redevient le seul marqueur de déclaration du compilateur.

### c.22. Modules : un seul `use` par module, avec accolades

**Avant** : neuf lignes `use crate::…` dans `examples/snake/src/main.axle:14-22`.

**Après** :

```axle
use crate::platform::term::{clearScreen, hideCursor, showCursor, sleepMillis};
use crate::model::game::{Game, World};
use std::text;                  // module : ses fonctions s'appellent text::f
use std::collections::ArrayList; // type : son nom suffit
use std::sys::exit as quit;     // renommage, le seul sens de `as` ici
```

Un `use` par module, à accolades pour plusieurs noms. La règle type / module
(`tour.md:1705-1720`) est gardée, et la casse la rend lisible.

### c.23. Structs : littéral, défauts, `..`

Gardé, avec le même `:` que pour les étiquettes :

```axle
let p = Point { x: 1, y: 2 };
let q = Point { x, y };                    // raccourci : x et y déjà liés
let m = Material { shine: 1.0 };           // défauts pour le reste
let b = Material { shine: 64.0, ..m };     // base
let quiet = Opts { };                      // tous les défauts
```

Le littéral de struct reste obligatoire pour chaque champ sans défaut (E0743).

### c.24. Contrôles et boucles : quelques formes, toutes lisibles

```axle
for i of 0..n { … }            // exclusif
for i of 0..=n { … }           // inclusif
for v of xs { … }
for i, v of xs { … }           // index et valeur, nouveau
do { … } while cond;           // inchangé, rare
```

`for i, v of xs` remplace le `for (v of xs)` plus `let i = …` manuel, et évite
le besoin d'un compteur séparé. Les boucles d'annotation (`@vectorize`,
`@unroll`) se placent au-dessus, comme aujourd'hui.

### c.25. Liaison de tuple : `var`, jamais `mut`

**Avant** : `var (lo, hi) = bounds(); // one mut covers every name` (`tour.md:822`).
La documentation emploie le mot `mut` dans un commentaire où la forme est `var`.

**Après** : `var (lo, hi) = bounds();   // une seule forme, var`. Les tuples
étiquetés gardent `(w: i32, h: i32)`, avec `:` comme étiquette.

### c.26. Ouverture et dégradation : ce que je retire

- Ternaire `?:`.
- Backtick pour les chaînes.
- Variantes nues dans les motifs.
- `floorToInt`, `ceilToInt`, `truncToInt`.
- `Thread::run`, `Thread::create`, `.join()`, `.timeout(ms)`.
- `Async::sleep` (remplacé par `delay` et `pause`).
- `as` pour convertir un flottant en entier, `as` pour une représentation d'énumération.
- `enum E as T` (remplacé par `enum E : T`).
- `class C : Trait` (remplacé par `with`).
- `= ` dans les annotations (remplacé par `:`).
- `,` comme séparateur de champs de classe.
- `[...xs]` comme copie (`copy xs`).
- `getUnchecked(a, i)` libre (méthode).
- `extern "C" struct` et `extern "C" class` (remplacés par `@repr(C)`).
- `@param`, `@throws` dans les commentaires de doc.
- Le `mut` mot-clé employé pour `var` dans les commentaires.

### c.27. Ce que j'ajoute

- `with` : implémentation de traits dans l'en-tête.
- `spawn thread` : thread OS, distinct de `spawn`.
- `await h within ms` : borne au verbe.
- `delay(ms)` et `pause(ms)` : deux mondes, deux noms.
- `copy` pour tableaux et éléments.
- `i32 in 0..=27` : bornes entières.
- `T.parse`, `T.trunc`, `T.floor`, `T.round` : conversions nommées sur la cible.
- `for i, v of xs` : index et valeur.
- `new T[n] uninit` au lieu de `new unzeroed T[n]` (le modificateur passe après la taille).
- `@repr(C)` et `@native`.
- `fn drop(self)` obligatoire pour le destructeur.
- `throw new E(…)` pour les exceptions.
- `make::<T>()` pour le turbofish.
- Un ordre de déclaration imposé par `axle fmt`.

---

## (d) Table de cohérence

Une ligne par notion ; la colonne « partout » dit la graphie unique qui s'applique.

| Notion | Graphie unique | Où elle apparaît |
|---|---|---|
| Type d'une valeur ou d'un slot | `nom : T` | `let`, `var`, `const`, paramètre, champ, retour, enum backing (`enum E : T`) |
| Étiquette nommée | `nom: valeur` | appel, littéral de struct, annotation, tuple étiqueté |
| Valeur transmise | `=` | `let`, `var`, défaut de champ, affectation |
| Trait implémenté | `with T1, T2` | classe, struct, enum, exception, trait |
| Base de classe | `extends B` | classe, exception |
| Union | `A \| B` | type, ensemble d'erreurs, clause `catch`, motif |
| Ensemble d'erreurs | `! E1 \| E2` | signature |
| Bras et lambda | `=>` | `match`, lambda, type de fonction |
| Copie | `copy x` | struct, tableau, élément, champ |
| Cession | `own x` | paramètre, appel, variable |
| Écriture par paramètre | `mut x` | paramètre, appel, receveur `mut self` |
| Conversion | `Cible.intention(x)` | numérique, énumération, chaîne |
| Attente | `await h`, `await h within ms`, `await all xs` | `Future`, `Thread` |
| Création de tâche | `spawn f(x)`, `spawn thread f(x)` | tâche, thread |
| Pause | `pause(ms)` dans un cadre, `await delay(ms)` dans un `async fn` | monde frame, monde async |
| Membre appelable | `fn` (sauf `constructor`) | classe, trait, enum, impl |
| Ordre des modificateurs | visibilité, `static`, `readonly`, `extern`, `async`, `fn` | membres et fonctions |
| Séparateur de membre | `;` | struct, classe, trait ; `,` pour les variantes et les listes |
| Condition | `if cond { }`, sans parenthèses | `if`, `while`, `for`, `match` |
| Valeur de bloc | dernière expression sans `;` | `if`, `match`, bloc, `unsafe` |
| Chaîne | `"…${x}…"` ; `"""…"""` | partout |
| Constante, variante, type | `UPPER`, `Variant` qualifiée, `Type` | motifs, énumérations, types |
| Module et type à l'import | `use m` pour un module, `use m::{T}` pour un type | `use` |
| Argument de type | `new C(args)` inféré, `f::<T>()` | génériques |
| Borne entière | `T in a..b` | types, paramètres |
| Mémoire brute | `&x` dans `unsafe` | `unsafe` |
| Annotation | `@nom`, `@nom(clé: valeur)`, `@axe(mot)` | déclarations, boucles |

---

## (e) Ce que je supprime, ce que j'ajoute

Je renvoie au §c.26 et §c.27 pour le détail. En bref.

**Supprimé** : ternaire, backtick, variante nue, conversions de flottant en
entier via `as` et via les méthodes `*ToInt`, `Thread::run`/`create`, `.join()`,
`.timeout(ms)` (remplacé par `within`), `Async::sleep`, `enum E as T`, `C : Trait`,
`=` dans les annotations, `,` entre champs de classe, `[...xs]` comme copie,
`getUnchecked(a, i)`, `extern "C" struct`, `@param` dans la doc.

**Ajouté** : `with`, `spawn thread`, `within`, `delay`, `pause`, `copy` sur
tableaux, `in` pour les bornes, `T.parse/trunc/floor/round`, `for i, v of xs`,
`new T[n] uninit`, `@repr(C)`, `@native`, `fn drop(self)`, `throw new`,
`make::<T>()`.

**Changé de sens** : `let` (plus de sens dépendant du type), `copy` (obligatoire),
`:` (types et étiquettes seulement), `as` (représentation seulement), `extern "C"`
(bloc ou fonction de liaison), `await` (un verbe pour deux handles), `if` et
`match` (expressions).

---

## (f) Risques, objections et ce qui coûte cher

**R1. Le `let` uniforme casse l'ergonomie des objets.** Un code qui modifie un
objet par `let` cesse de compiler. C'est volontaire. Le coût est un passage
mécanique à `var`. Objection probable : « les handles sont des références,
donc `let` peut écrire dedans ». Réponse : la lecture dit « ce nom ne change
pas », et un objet qui change n'est pas un nom qui ne change pas.

**R2. `copy` partout alourdit les structs de données simples.** Objection
probable : « `Point { x, y }` doit se copier sans mot ». Réponse : le même `let
b = a;` est silencieux ou refusé selon les champs (`structs-copy-and-own.md:22-23`).
Ce qui ne dépend pas du contenu se lit sans ouvrir la déclaration.

**R3. Les blocs-expressions touchent la grammaire et la sema.** C'est le plus
gros coût d'implémentation. Il faut définir le type d'un bloc, la divergence,
et le cas où les branches d'un `if` expression n'ont pas le même type. La
règle est classique (Rust, OCaml, Kotlin), mais elle se paie au parseur et à la
vérification de types, et il faudrait des échantillons `compile_pass` et `compile_fail` qui la fixent
(le type d'un `if` sans `else`, un bloc divergent).

**R4. Le `;` après `let x = match … { };` reste une exception.** Objection
probable : « une règle sans exception est plus simple ». Je la garde, parce
que le `let` est une instruction. Le piège existe, mais il est réduit à une
seule forme : le `let`. Il faudrait vérifier, par des échantillons, que la
règle ne surprend personne sur les `match` en fin de bloc.

**R5. Retirer la variante nue alourdit les `match`.** `Shape::Empty` au lieu
de `Empty`. Coût d'écriture réel, sur un petit nombre de lignes par `match`.
Je l'accepte : la lecture n'a plus besoin du contexte.

**R6. `await h within ms` ajoute un mot-clé.** Le coût est la grammaire d'une
expression de seconde position. Je le préfère à `h.timeout(ms)`, qui se lit
comme une méthode qui renvoie une valeur et non comme une attente.

**R7. `spawn thread` change l'API `Thread`.** Breaking, à annoncer. Les
samples qui utilisent `Thread::run` (`compile_pass/concurrency/local_object_lent_to_a_thread_and_joined_before_the_scope_ends.axle:23`,
et d'autres) se réécrivent. Le gain est d'avoir un seul lieu où l'on choisit le
backing.

**R8. Le turbofish `::<T>` : légère perte.** Il est plus long que `<T>`. Le gain
est la suppression de la spéculation sur `<`. Si l'analyseur gère déjà la
spéculation sans problème, l'argument tombe, et `make<i32>()` peut rester.

**R9. La signature async reste trompeuse (§c.17).** Je ne la résous pas
complètement. C'est le point à trancher par les autres experts.

**R10. Les règles de casse des motifs sont plus strictes.** Une constante
mal nommée (`spaceKey`) n'est plus une constante, et le compilateur doit
refuser une majuscule qui ne nomme pas une constante. Le message doit être
soigné.

**R11. Changer la visibilité par défaut est une rupture sur les structs.**
Toute struct dont les champs n'étaient pas marqués et étaient lus ailleurs
doit recevoir `pub`. Le coût est mécanique, mais il peut toucher beaucoup
d'exemples : je n'ai pas compté.

**R12. Plusieurs de ces changements se paient en migration de l'existant.**
`tests/samples/compile_pass` et `docs/public/` sont la vérité du langage
(CONV-034 et CONV-035). Chaque changement doit passer par le même chemin de
mise à jour qu'une modification de comportement, avec la doc en même temps.

**Ce qui coûte le plus cher à implémenter, par ordre** : (1) blocs-expressions
(R3) ; (2) `let` uniforme (R1), qui touche la sema d'écriture ; (3) `copy`
obligatoire (R2), qui simplifie la sema mais touche tous les exemples ;
(4) cas de casse pour les motifs (R10) ; (5) le reste est du parseur et de la
documentation.

---

## (g) Top 10 des changements, par ordre d'impact sur la lecture

1. **`let` ne laisse aucune écriture par son nom, quel que soit le type.** Le
   sens du mot ne dépend plus de la déclaration du type. (§c.5)
2. **`copy` est obligatoire pour toute duplication de struct, tableau ou
   élément ; `let b = a;` est refusé partout.** Une ligne de copie se lit seule.
   (§c.6)
3. **`:` ne sert plus qu'aux types et aux étiquettes ; `with` remplace
   `class C : Trait` ; `enum E : u8` remplace `as` ; la ternaire disparaît.** Un
   glyphe, un sens. (§c.3, §c.8)
4. **Un bloc est une expression ; `if` et `match` produisent une valeur ; le `;`
   ferme les instructions et jamais un bloc.** Une seule grammaire pour choisir
   une valeur. (§c.8)
5. **Un verbe d'attente pour tous les handles (`await`, avec `within`), et deux
   verbes de création (`spawn`, `spawn thread`).** Plus de `.join()`, plus
   d'E0719. (§c.16)
6. **Les conversions s'écrivent sur leur cible avec leur intention :
   `i32.trunc`, `i64.floor`, `T.parse`.** `as` ne convertit plus de flottant ;
   `floorToInt` et `truncToInt` disparaissent. (§c.11)
7. **La casse porte le sens des motifs : une minuscule lie, une MAJUSCULE nomme
   une constante, une variante est toujours qualifiée.** Un bras se lit sans
   connaître le contexte. (§c.10)
8. **Un membre appelable s'introduit par `fn` (sauf `constructor`) ; les
   modificateurs suivent un ordre fixe ; `;` sépare les membres ; `axle fmt`
   impose l'ordre des déclarations.** (§c.1)
9. **Pas de parenthèses autour des conditions et des en-têtes ; `for i, v of
   xs` ; `synchronized counter { }`.** Le bruit visuel disparaît. (§c.9, §c.24)
10. **Un seul spelling par intention : chaîne à guillemets seulement avec
    `"""` pour le multi-ligne ; étiquette `nom: valeur` partout ; `new C(args)`
    infère les arguments de type ; `i32 in 0..=27` pour les bornes ;
    `getUnchecked` en méthode ; balises de doc sans `@`.** (§c.4, §c.12–c.14, §c.20, §c.21)

---

## Annexe : les trois points où je pense que les autres experts se trompent

1. **Ils garderont `let` pour la commodité des handles.** La règle actuelle
   fait qu'une même ligne `b.x = 99;` est légale ou fausse selon le type de `b`
   (`tour.md:332-347`). Présenter cela comme « une nuance pratique » oublie que
   la lecture est le travail principal : le lecteur doit ouvrir le type pour
   savoir si la ligne est permise.

2. **Ils défendront la copie implicite des structs « simples » pour l'ergonomie.**
   La même ligne `let b = a;` est silencieuse ou refusée selon le contenu
   (`structs-copy-and-own.md:21-23`). L'ergonomie d'écriture est réelle, mais la
   règle n'est pas lisible sans regarder les champs, et une règle que le lecteur
   doit reconstruire coûte plus que le mot `copy`. Ils risquent aussi de
   proposer `->` pour le type de retour afin de « séparer » les types ; je le
   refuse, parce que `=>` est déjà la flèche du `match`, et `: T` lit déjà
   correctement pour un type de retour.

3. **Ils traiteront l'`async` comme un détail d'implémentation de l'appel.** Une
   `async fn` déclare `: i32` et l'appel rend `Future<i32>` (`tour.md:1615-1626`).
   La signature ment sur ce que le site d'appel reçoit. Les autres experts
   pourraient le trouver acceptable parce que `await` est là pour le signaler.
   Je pense que c'est insuffisant pour la lecture : je ne tranche pas
   complètement (§c.17), mais je refuse le statu quo silencieux, et je
   demande qu'un expert le traite explicitement.
