# Vision Axle — la syntaxe à l'échelle du projet et de la stdlib

Lentille imposée : **échelle du projet et surface stdlib** (modules, `use`, visibilité, `axle.toml`,
tests, documentation, `axle fmt`, nommage, conventions d'API, plateforme). Le reste de la syntaxe
(ownership, `match`, erreurs, concurrence) est traité là où il touche à cette lentille.

Ce document est une proposition, pas une spécification. Chaque affirmation sur l'existant renvoie à
un fichier lu ; les propositions sont marquées comme telles.

---

## 0. Ce que j'ai lu, et ce que je n'ai pas lu

Je ne prétends pas avoir tout lu. Le périmètre réel :

**`docs/public/` (54 pages)**

- Lues en entier : `language/tour.md`, `language/enums.md`, `language/generics-and-traits.md`,
  `language/pattern-matching.md`, `language/conventions.md`, `toolchain/manifest.md`,
  `vectorisation/annotations.md`, `getting-started/projects.md`, `stdlib/overview.md`.
- Lues en partie (tête ou extraits ciblés) : `recipes/oop.md` (400 premières lignes),
  `memory/structs-copy-and-own.md` (tête), `interop/ffi.md` (tête), `recipes/collections.md`
  (tête), `recipes/numeric-time.md` (tête), `recipes/io-files.md` (tête).
- Non lues : `concurrency/*`, `errors/*` (sauf l'index), `optimisations/*`, `vectorisation/simd.md`,
  `toolchain/cli.md` (seuls les titres et la liste des sous-commandes), `reference/concept-index.md`,
  `getting-started/{install,build,editor,hello}.md`.

**`docs/internal/`** : `language.md`, `north-star.md`, `language/declarations.md`,
`frontend/README.md`, `overview/philosophy.md`, `errors/README.md` (tête). Non lus :
`memory/README.md`, `errors/catalogue.md`.

**Échantillons**

- `tests/samples/compile_pass/` : environ 26 fichiers répartis sur une vingtaine de familles
  (`arrow_arm_syntax`, `derive_methods`, `use_alias`, `param_readonly_mutate`,
  `target_os_match_selects_a_value`, `concurrency/async_four_worlds` lus en entier ; une vingtaine
  d'autres en tête : enums, generics, match_expr, structs, traits, tuples, memory, optimize,
  strings, unsafe, loops, ownership, operators, imports, numeric, bounds, control_flow, flow, oop,
  builtins).
- `tests/samples/pending_features/` : 9 fichiers (tous en tête).
- `tests/samples/compile_fail/` : `match_not_exhaustive.axle` et 7 fichiers de `annotations/`.
- `examples/` : `mario/src/main.axle`, `snake/src/model/snake.axle`, `tetris/src/model/board.axle`,
  et la liste des 34 fichiers `.axle`.
- Stdlib écrite en Axle : `collections/arraylist.axle`, `io/io.axle`, `net/http.axle`,
  `sys/cli.axle`, `core/checks.axle`, `text/json.axle` (têtes), `text/text.axle` (grep ciblé).

---

## 1. Audit de l'existant

Les constats sont regroupés par lentille. Chacun cite le fichier, et la ligne quand je l'ai.

### 1.1 Trois façons, ou plus, de dire la même chose dans la stdlib

**Conversions depuis le texte.** Quatre spellings coexistent pour « lire un entier » :

| Spelling | Où |
|---|---|
| `"42".toI32()` | `docs/public/stdlib/overview.md` (tableau du type `string`) |
| `text::parseI32("42")` | `docs/public/stdlib/overview.md` (premier bloc) ; `axle/io/io.axle` importe `parseI32` |
| `Float::parse("1.0")` | `docs/public/stdlib/overview.md` (prélude), façade sur `Float` |
| `i8.from(200)`, `i8.clamp(x)`, `i8.exact(n)` | `docs/public/language/tour.md` (section « Converting numbers ») |

Un même concept (« parser ») porte trois noms de module ou de type différents. Et l'entrée
`Float::parse` passe par `::` alors que `i8.from` passe par `.`.

**Conversions vers le texte.** Quatre façons de passer un nombre en `string` :
`x.toString()` (sur chaque numérique, `docs/public/recipes/numeric-time.md`), `text::f64ToString(2.0)`
(`docs/public/language/tour.md`, ligne ~1690), `i64ToString(n)` (`tests/samples/compile_pass/concurrency/async_four_worlds.axle`),
`sb.appendI32(i)` (`docs/public/language/conventions.md`, ligne ~406). Le suffixe de type dans le nom
(`I32`, `I64`, `F64`) est un overload que le langage sait déjà faire pour les constructeurs, mais
qu'il ne fait pas pour les méthodes.

**Bornes numériques.** `i32.MIN` et `i32.MAX` (`tour.md`, ligne ~781) contre `math::i32Min()` et
`math::i32Max()` (`stdlib/overview.md`) contre `math::u32Max()` (`recipes/numeric-time.md`). La
recette elle-même écrit : « `i32Max()` … `a.max(b)` … The two share a word and nothing else ». Le
lecteur doit deviner que le nom qui porte le mot `max` n'a rien à voir avec la méthode `max`.

**Constantes en fonctions.** `math::pi()`, `math::e()`, `math::tau()` (`recipes/numeric-time.md`).
Le langage a déjà des constantes : `const MAX_LINES : i32 = 1000;` (`tour.md`, section Variables), et
la convention SCREAMING (`conventions.md`, tableau de nommage). Une constante mathématique est donc
une fonction par accident.

**Longueur.** `xs.length` (tableaux, `tour.md` ligne ~541), `name.length` (constructeur de `Texture`,
`tour.md` ligne ~99), mais `size()` sur `ArrayList` (`axle/collections/arraylist.axle`, ligne 72 :
`pub fn size(self) : i64`). `conventions.md` ligne 26-27 dit « `size()` not `len` ». Résultat :
l'appelant écrit `return cfg.size() as i32;` (`conventions.md`, ligne 64), un cast pour une longueur.
Deux mots, un concept, et un type de retour `i64` qui force le cast.

**Réponses d'échec des collections.** `ArrayList.get` rend `T | null`, `set` rend `bool`, `removeAt`
lève `IndexOutOfBoundsException` (`recipes/collections.md`, `conventions.md`). Trois réponses pour
trois hors-bornes. `add` rend `bool` et la recette dit « always `true` » (`recipes/collections.md`,
tableau des méthodes) : un retour qui ne porte aucune information, que l'on doit tout de même traiter
ou ignorer.

**Façades de fichier.** Quatre manières d'ouvrir un fichier :
`new FileInputStream(src)` (`conventions.md`, ligne ~277), `BufferedReader::open(path)` et
`FileInputStream::fromFile(f)` (`stdlib/overview.md`, section « Handle-backed classes »),
`new File("data.txt")` (`stdlib/overview.md`), `Path::from(path).readText()` (`recipes/io-files.md`).
`File` est « a path facade (no open handle) » dans `io.axle`, et `Path` porte `readText` dans la
recette. Deux façades de chemin qui se recouvrent.

**Prélude incohérent.** `stdlib/overview.md` liste dans le prélude `Console`, `Random`, `Async`,
`ProcessBuilder`, `Process`, `Float`, `Char`, `String`. Il précise que `Math`, `System`, `I32`, `I64`,
`F64`, `Bool` n'y sont pas. Le critère de choix n'est pas écrit. `String` (classe) et `string`
(primitif, `tour.md`) désignent le même type. `println` est une fonction libre du prélude et
`Console` porte aussi l'affichage.

### 1.2 Visibilité : le privé réel est un préfixe `__`

`declarations.md` (table des modificateurs) : « On a top-level item, `pub` exports it **across the
crate boundary** and its absence keeps it crate-private. » Il n'existe donc aucune visibilité au
niveau du module : une fonction libre sans `pub` est visible de tout le crate.

La stdlib compense par convention. `axle/text/text.axle` déclare `fn __stringByteAt`,
`fn __stringConcat`, `fn __stringToI32`. `axle/sys/cli.axle` importe `use std::sys::process::__argAt;`
et `use std::text::__txtSubstr;`. Un nom « privé » est importé dans un autre module, et rien dans le
langage ne le dit. Le préfixe `__` est la seule trace de l'intention, et la convention n'est pas
vérifiée.

En revanche, les classes ont le ladder complet (`tour.md`, section « Visibility and member modifiers ») :
aucun marqueur = la classe, `pub(derived)`, `pub(file)`, `pub(crate)`, `pub`. Le même mot, deux
règles selon qu'on est en haut de fichier ou dans une classe.

### 1.3 Projets : imports verbeux, module façade absent, trois mécanismes de plateforme

**Un `use` par symbole, en lignes séparées.** `examples/snake/src/model/snake.axle` :

```axle
use crate::model::direction::Direction;
use crate::model::direction::dirDx;
use crate::model::direction::dirDy;
use crate::model::direction::isIdle;
use crate::model::direction::isReverse;
```

Cinq lignes pour un même module. `tour.md` et `conventions.md` recommandent d'importer le module
(`use std::text;`) puis de qualifier ; l'exemple réel fait l'inverse.

**Fonctions de domaine libres au lieu de méthodes.** Le même fichier appelle `dirDx(self.dir)`,
`dirDy(self.dir)`, `isIdle(d)`, `isReverse(d, self.dir)`. `enums.md` (section « Enums with
behaviour ») dit qu'une énumération peut porter des méthodes et des fonctions associées. Le modèle
Snake n'en profite pas : `self.dir.dx()` existe, la forme écrite est une fonction de module qui
prend l'enum en premier argument.

**Module façade.** Aucune page publique ne montre comment un dossier expose ses symboles. Le
`pub use` apparaît dans `docs/internal/language.md` (table des pages `modules-and-imports.md`) mais
je n'ai pas trouvé de forme publique. Un dossier `model/` n'a donc pas de point d'entrée déclaré :
chaque utilisateur remonte au fichier exact.

**Raccourcis de module ambigus.** `stdlib/overview.md` et `tour.md` (section « Modules and imports ») :
« A stdlib module answers to its last segment when that segment is unique in the library » ; un
raccourci ambigu est **E0014**. Un raccourci qui dépend de l'unicité dans la bibliothèque casse le code
utilisateur le jour où la stdlib ajoute un module de même dernier segment. Le risque est
inscrit dans le langage.

**Glob refusé, mais les chemins fantômes existent.** `tour.md` (Limits) : `use std::collections::*;`
« Does not parse ». Ce choix est bon. Mais `tests/samples/pending_features/local_imports/multi_import.axle`
écrit `use helpers::{min, max as maximum, clamp, swap as exchange};` et `nested.axle` écrit
`use super::helpers::{…}`, deux formes absentes de `projects.md`, où le seul chemin documenté est `crate::`.

**Trois mécanismes pour une même question « quelle plateforme ».**

- `@target(os = linux)` sur une déclaration (`vectorisation/annotations.md`, ligne ~323) ;
- `[port.x11] when = { os = "linux" }` et `dirs = [...]` dans `axle.toml` (`toolchain/manifest.md`) ;
- `match target::os { TargetOs::WINDOWS => … }` (`tests/samples/compile_pass/target_os_match_selects_a_value.axle`).

Les trois parlent de l'axe `os` avec des grammaires différentes (`=` dans le premier, table TOML dans
le deuxième, valeur d'énumération dans le troisième). Un lecteur doit savoir lequel répond à quoi.

**`[fmt]` à huit réglages.** `toolchain/manifest.md` liste `max_line_width`, `indent_width`,
`use_tabs`, `brace_on_same_line`, `trailing_comma`, `max_blank_lines`,
`single_line_if_max_width`, `use_sort`. Un formatificateur à réglages signifie que deux dépôts
Axle n'ont pas nécessairement le même style, et qu'un outil qui lit le code ne peut pas supposer une
forme.

**Dépendances.** `[dependencies] mathx = { path = "../mathx" }` (`manifest.md`) : la table est
obligatoire même quand c'est l'unique clé, et `[profile.dev] opt-level` répète `-O` que la ligne de
commande sait déjà passer.

### 1.4 Tests : aucune construction, des codes de sortie et des métadonnées externes

`conventions.md`, section « Test programs » : « Axle has no separate unit-test harness; the working
convention is one small program per behaviour, returning its verdict through the process exit
code ». Les échantillons l'appliquent à la lettre. `tests/samples/compile_pass/derive_methods.axle`
contient `if (!a.equals(b)) { exit(101); }`, `exit(102)`, … `exit(110)`. Chaque fichier porte un
commentaire `// EXPECTED_EXIT: n` et une liste `// exit codes: 101 add(10, 20) …` que rien ne lit dans
le langage : c'est une métadonnée qui vit hors de la syntaxe, et que seul le harnais du dépôt
comprend.

Le résultat est qu'un programme qui teste doit écrire sa propre fonction d'échec, numéroter ses
assertions à la main, et ne rapporte jamais les deux valeurs comparées.

### 1.5 Documentation : `/** */` avec `@param`, exemples non exécutés par défaut

`axle/sys/cli.axle` écrit :

```
 * @param arg   argv token under test
 * @param name  flag name, written without the leading dashes
```

Le `@` introduit ici une annotation dans une doc comment, alors que `@` est réservé aux
annotations du langage (`annotations.md`, « Unknown and misplaced annotations »). Le format
`@param` n'est défini par rien dans le langage ; il est une convention de lecture.

Les pages publiques marquent des exemples `// doc-check: skip` (`generics-and-traits.md`, ligne
~666 ; `projects.md`, bloc `src/main.axle`). Ces exemples sont donc **compilés par un mécanisme
externe**, avec une liste de exemptions. La documentation n'est pas un test ; elle est testée par un
outil qui sait lire les blocs.

### 1.6 Annotations : quatre grammaires d'arguments

| Annotation | Forme | Source |
|---|---|---|
| `@link(symbol = "write")` | `nom = valeur` | `tour.md` ligne ~1742 |
| `@target(os = linux)` | `nom = mot` | `annotations.md` ligne ~323 |
| `@vectorize(width: 8)` | `nom: valeur` | `annotations.md` ligne ~80 |
| `@unroll(4)` | positionnel | `annotations.md` ligne ~100 |
| `@upsert("probe")` | positionnel, chaîne | `annotations.md` ligne ~272 |
| `@float(fast)`, `@heat(cold)`, `@inline(always)`, `@layout(packed)` | mot seul, axe fermé | `annotations.md` |

Le même `=` ou `:` change de sens selon l'annotation. Le lecteur doit mémoriser un cas par annotation.

### 1.7 Ponctuation surchargée

- **`:`** relie : un nom à son type (`x : i32`), une fonction à son type de retour (`: i32`), une
  classe à un trait implémenté (`class Sprite extends Shape : Renderable`), une borne de généricité
  (`<T : Marker>`), une clause `catch e : T`, une étiquette d'argument (`checker(size: 128)`), un
  champ de littéral (`Point { x: 1 }`), un tuple étiqueté (`(w: i32, h: i32)`), un argument
  d'annotation (`@vectorize(width: 8)`).
- **`=`** relie : une initialisation (`let x = …`), un défaut de champ (`balance : i64 = 0`), une
  constante (`const X : i32 = 1`), un argument d'annotation (`@link(symbol = "…")`,
  `@target(os = …)`).
- **`!`** : type d'erreur (`: i32 ! ArithmeticException`), négation (`!x`), `!=`, `!is`. Le mot
  `expr!` est réservé (`north-star.md`, Limits) : le même caractère porte déjà quatre sens.
- **`=>`** : bras de `match`, lambda, et type de fonction en position de type (`fn makeAdder(n : i32)
  : (i32) => i32`, `tour.md` ligne ~1363).
- **`|`** : union nullable (`T | null`), alternative de motif (`1 | 3 | 5`), et OU bit à bit.

Ces doublons ne sont pas fautifs en soi. Ils le deviennent quand un lecteur ne peut pas savoir, sans
le contexte, si `:` nomme un type ou donne une valeur.

### 1.8 Statiques : `::` annoncé, `.` pratiqué

`tour.md` (section « Operators », paragraphe `::`) : « Static and namespace access uses **`::`**,
never `.` … spelling a static member with `.` is rejected (**E0027**). » Le même document écrit
`i8.from(200)` (ligne ~765), `i32.MIN` et `i32.MAX` (ligne ~781). Les types primitifs utilisent `.`
pour leurs membres statiques, les classes utilisent `::`. C'est la seule exception à la règle, et
elle se trouve dans le chapitre qui énonce la règle.

### 1.9 Verbes de concurrence : quatre façons de démarrer, deux façons d'attendre

- démarrer : `spawn f(x)` (tâche), `async fn` appelée (coroutine), `Thread::run(f, args…)`, et
  `Thread::create(f, args…)` suivi de `t.run()` (`tour.md`, tableau « Reading the verb »).
- attendre : `await t` pour `Future<T>`, `t.join()` pour `Thread` ; l'usage croisé est **E0719**
  (`tour.md`, ligne ~1656).
- les durées sont des entiers nus : `Async::sleep(1)` (`tour.md` ligne ~1616), `t.timeout(ms)`
  (`tour.md` ligne ~1646), `Async::sleep(ms) : Future<void>` (`north-star.md`). L'unité n'est écrite
  que dans un nom de paramètre ou une doc.

Le verbe `join` n'est pas un défaut : il est l'autre nom d'une attente. Le compilateur le sépare par
erreur de type, et l'apprenant doit mémoriser un tableau.

### 1.10 Point d'entrée

`tour.md` : `fn main() : i32`. `examples/mario/src/main.axle` : `fn main() : void`.
`tests/samples/pending_features/codegen_incomplete/nested_class.axle` : `fn main()` sans type. Trois
formes. Le code de sortie est porté par le type de retour et par `return`, sans règle unique écrite.

### 1.11 Classes : boilerplate et répétition

Le constructeur qui recopie ses paramètres dans des champs est la forme la plus répétée des
exemples : `constructor(x : i32, y : i32) { self.x = x; self.y = y; }` apparaît dans `tour.md`
(`Point`), `derive_methods.axle`, `oop.md`, `generics-and-traits.md`. Chaque champ est écrit trois
fois : déclaration, paramètre, affectation. Le langage accepte aussi `pub` sur chaque champ pour
qu'il soit lisible depuis l'extérieur, ce qui ajoute un mot de plus à chaque ligne.

Le type est écrit deux fois dans `let b : Box<i32> = new Box<i32>(42);` (`generics-and-traits.md`).
Le langage accepte `let` sans type, mais `new Box(42)` n'infère pas `T` : il faut écrire les
arguments de type.

**Les exceptions se construisent sans `new`.** `throw ArithmeticException("division by zero")`
(`tour.md` ligne ~1397) et `throw NotFound(path)` (ligne ~1477). Les classes exigent `new`. La règle
« un appel de type sans `new` construit et lance » est une exception à la règle des classes.

### 1.12 Mots-clés et modificateurs

`crates/*/axle_lexer/src/keywords.rs` : la table `KEYWORDS` compte environ soixante-cinq entrées,
dont treize noms de types primitifs. Parmi elles :

- `dyn` est réservé, alors que `north-star.md` indique que `dyn Trait` est refusé au parse : un mot
  réservé sans usage possible.
- `sizeof` et `offsetof` sont des mots-clés (`interop/ffi.md`, « `extern "C" struct` with
  `sizeof`/`offsetof` ») : des fonctions intrinsèques rangées dans la grammaire.
- `drop` est réservé, et la forme `drop x;` est une instruction (`tour.md`, ligne ~1245).
- `readonly` et `const` sont tous deux cités comme marqueurs de mutabilité de champ dans la forme
  canonique (`declarations.md`, ligne « canonical declaration order »). La page ne dit pas laquelle
  des deux est la forme retenue pour un champ.
- `own` et `mut` : `E0797` interdit `mut` sur une valeur sans effet (`tour.md` : « A number, a
  `bool`, a `char`, a `string` or an enum has nothing a callee can write through, so `mut` on one is
  refused »). Le même raisonnement n'est pas écrit pour `own` : l'exemple `snake.axle` écrit
  `setDirection(mut self, own d : Direction)` sur une énumération, sans que la règle le dise.

### 1.13 Inventaire des tests-échecs : clarté et redondance

`tests/samples/compile_fail/annotations/` contient sept fichiers qui refusent une annotation sur le
mauvais site (E0011, E0012). C'est bon. Mais la même logique est écrite par site (`@derive` sur une
fonction, `@inline` sur une struct, `@layout` sur une fonction, `@link` sur une méthode, `@target` sur
un champ) : sept fichiers pour une règle unique (« une annotation n'est lue que sur les sites
qu'elle déclare »). La table « Declaration annotations » d'`annotations.md` porte déjà cette
règle ; elle pourrait être l'unique source de la vérification.

---

## 2. Principes directeurs (hiérarchisés)

1. **Un concept, un nom, dans toute la bibliothèque.** Une notion (convertir un texte, une longueur,
   une borne, une durée, attendre un résultat) a une seule forme écrite. Un lecteur qui a appris
   une famille doit pouvoir deviner l'autre.
2. **Le nom dit le type, la place dit le rôle.** `Type::membre` pour tout ce qui vit sur un type
   (constructeur-fabrique, constante, variante, conversion) ; `module::fonction` pour les fonctions
   libres ; `valeur.methode()` pour une opération sur une valeur. Aucun suffixe de type dans un nom
   que la surcharge peut porter.
3. **Une ponctuation, un sens.** `:` relie un nom à ce qu'il désigne (un type, une valeur passée,
   un label). `=` affecte, initialise, ou donne un défaut. Aucune autre paire.
4. **La visibilité se lit au nom.** Sans marqueur, un symbole n'est visible que dans son fichier.
   `pub(crate)` pour le crate, `pub` pour la frontière de dépendance. Les mêmes mots en haut de
   fichier et dans une classe.
5. **Un verbe par action.** Une seule façon d'attendre un résultat (`await`), une seule façon
   d'ouvrir une ressource (`Type::open`), une seule façon de convertir un texte (`Type::parse`).
6. **Le compilateur reçoit l'unité et le sens.** Une durée est un type, pas un entier. Une réponse
   qui ne dit rien (`add` → `true`) n'est pas renvoyée.
7. **Le projet se navigue sans lire.** Un `use` par module, une façade explicite par dossier, aucun
   raccourci implicite de nom de module, aucun glob.
8. **Un style canonique, sans réglage.** `axle fmt` impose une forme ; le seul réglage utile est la
   largeur de ligne.
9. **Les tests et les exemples sont du code compilé.** Un test vit dans le langage. Un exemple de
   documentation est exécuté par l'outil de test. Aucun code de sortie ne porte de sens hors du
   fichier.
10. **Réduire le vocabulaire réservé.** Chaque mot-clé fait une chose, et un mot réservé qui n'a
    aucune forme valide est retiré.

---

## 3. La syntaxe proposée, construction par construction

Chaque section : **aujourd'hui** (fichier cité), **proposé**, **DX** (écriture et lecture), **pour le
compilateur** (ce qu'il reçoit).

### 3.1 Visibilité : le défaut devient le fichier

**Aujourd'hui.** Une fonction libre sans `pub` est visible de tout le crate. Le privé de module
n'existe pas, et la stdlib écrit `__name`.

```axle
// axle/text/text.axle (aujourd'hui)
fn __stringConcat(a : string, b : string) : string { … }

// axle/sys/cli.axle (aujourd'hui)
use std::text::__txtSubstr;      // un « privé » importé ailleurs
```

**Proposé.** Trois rangs pour les symboles de premier niveau, les mêmes mots que pour les membres de
classe :

```axle
// aucun marqueur : visible dans ce fichier seulement
fn stringConcat(a : string, b : string) : string { … }

// le crate entier
pub(crate) fn txtSubstr(s : string, from : i64, to : i64) : string { … }

// les dépendants (frontière de crate)
pub fn parseI32(s : string) : i32 ! ParseException { … }
```

Le rang `pub(derived)` reste réservé aux membres de classe (il nomme un ensemble de types, pas un
lieu, ce qui n'a pas de sens pour une fonction libre).

**DX.** Le préfixe `__` disparaît, et un relecteur voit en un coup d'œil ce qui est public. Une
fonction non marquée ne peut pas être importée ailleurs : l'erreur est un refus du compilateur, pas
une convention que personne ne vérifie.

**Pour le compilateur.** Une clé de visibilité par symbole, stampée par la passe de résolution des
noms. La frontière de crate reste celle de `pub`.

**Coût.** Rupture : tout symbole sans `pub` utilisé d'un autre fichier doit passer à `pub(crate)`.
La stdlib est touchée (les `__` deviennent `pub(crate)` ou restent privés au fichier). Un outil
`axle fix` peut produire la migration : c'est un changement mécanique.

### 3.2 Modules : façade de dossier, un `use` par module

**Aujourd'hui.** Cinq `use` pour un module (`snake.axle`). Aucun point d'entrée déclaré pour un
dossier. Raccourcis ambigus (E0014).

**Proposé.**

```axle
// src/model/mod.axle  — la façade du dossier, seul fichier qu'importent les autres
pub use direction::{Direction, dirDx, dirDy, isIdle, isReverse};
pub use snake::Snake;
pub use food::Food;
```

```axle
// src/main.axle
use crate::model::{Direction, Snake, Food};
```

Trois règles :

- un `use` par module, symboles regroupés entre accolades (la forme existe déjà pour `std::io`) ;
- un dossier n'est importable que par son `mod.axle` ; un fichier qui n'est pas réexporté reste
  privé au dossier (cohérent avec 3.1) ;
- un raccourci de module ne se devine plus : `use std::numeric::math;` est écrit en entier. Un alias
  reste possible par `use std::numeric::math as math;` (c'est déjà la syntaxe de `as` pour les
  fonctions).

**DX.** La liste des imports d'un fichier tient en quelques lignes, et chaque module a une porte
unique. Un lecteur sait où regarder pour l'API d'un dossier : `mod.axle`.

**Pour le compilateur.** La façade est une table de réexports, résolue une fois. Le raccourci
ambigu (E0014) disparaît du chemin de résolution.

### 3.3 Manifeste `axle.toml`

**Aujourd'hui.** `mathx = { path = "../mathx" }` ; `[fmt]` à huit clés ; `[profile.dev] opt-level` qui
répète `-O`.

**Proposé.**

```toml
[package]
name = "logwatch"
version = "0.3.0"
axle = ">=0.25"

[dependencies]
mathx = "../mathx"            # chemin ; la table complète reste admise pour les features

[features]
json = false

[port.posix]
when = { os = "linux" }       # même axe que @target(os: linux)
dirs = ["posix"]

[fmt]
max_line_width = 100          # seul réglage ; le reste est imposé

[profile]
release-cpu = "x86-64-v3"     # un seul réglage de build, -O reste la surcharge de ligne de commande
```

**DX.** Une dépendance locale tient en une ligne. `[fmt]` ne propose plus d'alternative de style.

**Pour le compilateur.** Un seul parseur de dépendance (la forme chaîne est une abréviation de la
forme table). Le compilateur ne voit plus d'option de style : la sortie du formateur ne dépend pas
du dépôt.

### 3.4 Constructeur primaire de classe

**Aujourd'hui.** `class Point` demande un `constructor` dont le corps recopie les paramètres
(`tour.md` ligne ~43-65, `derive_methods.axle`).

```axle
class Point {
    pub x : f64;
    pub y : f64;
    constructor(x : f64, y : f64) {
        self.x = x;
        self.y = y;
    }
}
```

**Proposé.** Les paramètres du constructeur primaire déclarent les champs. Le corps est optionnel et
ne sert qu'aux méthodes.

```axle
class Point(pub x : f64, pub y : f64) {
    pub fn distanceTo(self, other : Point) : f64 {
        let dx : f64 = self.x - other.x;
        let dy : f64 = self.y - other.y;
        return (dx * dx + dy * dy).sqrt();
    }
}

class Cache(pub name : string, pub capacity : i64 = 64) {
    hits : i64 = 0;                         // champ interne, défaut par initialiseur
}
```

Les constructeurs supplémentaires gardent leur forme `constructor(...)` pour les classes qui les
exigent (surcharge par arité et par type, règle E0774). Pour une fabrication nommée, la forme
recommandée devient une fabrication statique : `pub static fn fromName(name : string) : Point`.

**DX.** Un champ s'écrit une fois au lieu de trois. Le lecteur voit la forme d'un objet dans sa
première ligne. Les paramètres par défaut (`= 64`) sont écrits au même endroit que le champ.

**Pour le compilateur.** Le constructeur primaire est un constructeur ordinaire, produit par le
parseur (même expansion que `@derive`, qui est déjà faite à la lecture). L'ordre d'initialisation est
celui des paramètres puis des champs à initialiseur, ce que `tour.md` décrit déjà pour les champs.

**Coût.** Une classe avec un constructeur primaire et un `constructor` supplémentaire doit définir
le rapport entre les deux. Règle proposée : un `constructor` supplémentaire **délègue** au
primaire par `self(...)`, ou la classe n'a pas de primaire. C'est une seule règle à apprendre.

### 3.5 Types génériques : inférence sur les arguments du constructeur

**Aujourd'hui.** `let b : Box<i32> = new Box<i32>(42);` (`generics-and-traits.md`). Le type est
écrit deux fois.

**Proposé.**

```axle
let b = new Box(42);                     // T = i32, inféré de l'argument
let names : ArrayList<string> = new ArrayList();   // T donné par l'annotation
let empty = new ArrayList<string>();     // T donné sur le site, quand rien ne l'indique
```

**DX.** Une seule écriture du type quand l'argument le dit. L'annotation reste la porte de sortie
quand le constructeur ne fixe pas `T`.

**Pour le compilateur.** L'inférence de `T` depuis les arguments de constructeur est un problème déjà
résolu pour les fonctions génériques (`fn id<T>(v : T) : T`, `tour.md`), étendu au constructeur. Un
échec d'inférence reste **E0603**, comme pour une fonction.

### 3.6 Statiques : `::` pour tout ce qui vit sur un type

**Aujourd'hui.** `i8.from(200)` et `i32.MIN` (`tour.md`) contre `Float::parse(…)`, `Account::open(…)`,
`Thread::run(…)`, `Random::seed(42)`.

**Proposé.** `::` est la seule façon d'atteindre un membre statique, primitif ou classe :

```axle
let b : i8 | null = i8::from(200);
let lim : i32 = i32::MAX;
let r : f64 = f64::NAN;
let n : i32 = i32::parse("42");          // lève ParseException
let t : f64 = f64::parse("1.0");
```

**DX.** Une règle, sans exception à apprendre. `Type::` dit « fabrique, constante ou conversion sur ce
type » ; `value.` dit « opération sur cette valeur ».

**Pour le compilateur.** Le même chemin de résolution pour un primitif et pour une classe : la passe
de résolution des noms voit un type, puis un membre. La règle E0027 devient valable pour tous les
types, sans liste d'exceptions.

### 3.7 Conversions et constantes numériques : une famille par cible

**Aujourd'hui.** Quatre façons de lire un entier depuis un texte, trois façons de convertir un
nombre (`from` nullable, `clamp`, `exact`), quatre façons d'écrire un nombre en texte, et
`math::pi()` pour une constante.

**Proposé.** Quatre verbes sur le type cible, et rien d'autre :

| Verbe | Résultat | Hors domaine |
|---|---|---|
| `T::parse(s)` | `T`, lève `ParseException` | lève |
| `T::from(x)` | `T \| null` | `null` |
| `T::clamp(x)` | `T` | borne la plus proche |
| `T::exact(x)` | `T` | lève, en nommant la valeur |

et une seule écriture vers le texte, `x.toString()`, sur chaque valeur (y compris les `f64`). Les
fonctions `text::parseI32`, `text::f64ToString`, `i64ToString`, `"42".toI32()`, `Float::parse`
disparaissent au profit de ces verbes.

Les constantes deviennent des membres de type, en majuscules, comme dans la convention de nommage :

```axle
let pi : f64 = math::PI;                 // constante de module, comme const
let big : i64 = i64::MAX;
let nan : f64 = f64::NAN;
let inf : f64 = f64::INFINITY;
```

`math::pi()` devient `math::PI`. `math::i32Max()` devient `i32::MAX`. `math::hypot(x, y)` et
`math::atan2(y, x)` restent des fonctions : elles n'ont pas de receveur naturel.

**DX.** Une question (« comment convertir un texte en `T` ») a une réponse dans le nom du type.
Le lecteur ne cherche pas dans un module qui n'est pas celui du type.

**Pour le compilateur.** `T::parse` et `T::from` ont des signatures différentes par le type de retour
(`T` contre `T | null`), ce qui est une information utile : le compilateur sait qu'un `parse` doit
être sous un `catch` ou un `!`, et qu'un `from` doit passer par `??` ou un `if`.

### 3.8 Longueur : une propriété `.length`

**Aujourd'hui.** `xs.length` sur les tableaux, `s.length` sur `string`, `size()` sur les collections.

**Proposé.** `.length` partout, de type `i64`, et `isEmpty()` gardé comme méthode de lecture :

```axle
for (i of 0..xs.length) { … }           // tableau
let n : i64 = list.length;              // ArrayList, sans cast
if (list.isEmpty()) { … }
```

`size()` disparaît. Les indices et les longueurs restent en `i64` : un seul type pour compter, et
pas de cast.

**DX.** Un seul mot pour une longueur, partout. Le cast `cfg.size() as i32` (`conventions.md`, ligne
64) devient inutile quand la longueur est déjà `i64` et que la cible l'est aussi.

**Pour le compilateur.** `length` est une propriété stockée ou dérivée, lue sans appel : la passe de
bornes (`bounds`, `length` dans `docs/internal/`) la voit comme un fait déjà stampé, sans appel de
méthode à analyser.

### 3.9 Méthodes plutôt que fonctions de domaine ; surcharge par type

**Aujourd'hui.** `dirDx(self.dir)` (`snake.axle`) alors que les énumérations portent des méthodes
(`enums.md`). `sb.appendI32(i)` (`conventions.md`) alors que `append` ne prend qu'un `string`.

**Proposé.**

```axle
enum Direction {
    Up, Down, Left, Right,

    pub fn dx(self) : i32 {
        return match self {
            Direction::Left => -1,
            Direction::Right => 1,
            _ => 0,
        };
    }

    pub fn isOpposite(self, other : Direction) : bool { … }
}

// dans Snake
pub fn nextHeadX(self) : i32 {
    return self.headX() + self.dir.dx();
}
```

Surcharge par type pour une méthode, même règle que pour les constructeurs :

```axle
class StringBuilder {
    pub fn append(mut self, value : string) : void { … }
    pub fn append(mut self, value : i32) : void { … }      // au lieu de appendI32
    pub fn append(mut self, value : i64) : void { … }
}

sb.append(i);            // i : i32, choisi par type
```

**DX.** Le receveur porte la fonction : `self.dir.dx()` se lit de gauche à droite, et le lecteur
trouve la fonction en cherchant sur le type de la valeur, pas en devinant le nom du module. Un nom
sans suffixe de type est plus court et plus stable quand on ajoute un type.

**Pour le compilateur.** Une surcharge de méthode se résout comme une surcharge de constructeur
(arité, puis type ; deux candidats qui s'élargissent l'un vers l'autre sont refusés, E0774). Le
nom mangle la forme du type. Le **dimension FFI** de `generics-and-traits.md` (une étiquette par
catégorie de type) sert déjà à nommer les symboles de stdlib : c'est le même mécanisme.

### 3.10 Ponctuation : `:` pour nommer une chose, `=` pour affecter

**Aujourd'hui.** `@link(symbol = "write")`, `@target(os = linux)`, `@vectorize(width: 8)`,
`checker(size: 128)`, `Point { x: 1 }`.

**Proposé.** Une seule règle :

- `=` : initialiseur (`let x = …`), défaut (`balance : i64 = 0`), affectation, constante (`const X : i32 = 1`).
- `:` : tout ce qui nomme une chose qu'on transmet ou qu'on déclare : un type (`x : i32`), un
  argument étiqueté (`checker(size: 128)`), un champ de littéral (`Point { x: 1 }`), un argument
  d'annotation (`@link(symbol: "write")`).

```axle
@link(symbol: "getpid")
@target(os: linux)
@vectorize(width: 8)
extern "C" fn getpid() : i32;
```

Les annotations qui prennent un mot de l'ensemble fermé gardent la parenthèse nue : `@float(fast)`,
`@heat(cold)`, `@inline(always)`, `@layout(packed)`.

**DX.** Une annotation s'écrit comme un appel : `nom: valeur`. Le lecteur n'a plus à retenir quelle
annotation prend `=`.

**Pour le compilateur.** Une seule grammaire d'argument nommé, partagée par les annotations, les
appels, les littéraux de struct et les tuples étiquetés. Le parseur ne reconnaît qu'une forme.

### 3.11 Durées : un type

**Aujourd'hui.** `Async::sleep(1)`, `t.timeout(ms)`, `Async::sleep(ms) : Future<void>` : entier nu,
unité dans la doc.

**Proposé.**

```axle
use std::time::{Duration, Instant, Timer};

let wait : Duration = Duration::ms(250);
let longer = Duration::seconds(2);

sleep(wait);                                  // bloquant
await Timer::after(wait);                     // suspend la tâche
let r : i32 = job.timeout(Duration::ms(500));   // rend la valeur ; lève TimeoutException
let start : Instant = Instant::now();
let took : i64 = start.elapsed().toMillis();
```

**DX.** `Duration::ms(250)` se lit sans consulter la doc. Une durée passée au mauvais endroit
(des secondes à la place de millisecondes) est une erreur de type.

**Pour le compilateur.** `Duration` est une valeur (`struct`), sans coût de tas. L'unité est
dans le type, donc dans le stamp que lit le codegen : pas de conversion cachée.

**Note.** `100ms` (suffixe littéral) ne serait pas cohérent avec la règle d'absence de suffixe de
`tour.md` (« There is no literal suffix »). `Duration::ms(100)` suit la règle.

### 3.12 Concurrence : un verbe d'attente

**Aujourd'hui.** `await` pour `Future<T>`, `.join()` pour `Thread`, et l'usage croisé est E0719.

**Proposé.** `await` attend n'importe quel handle :

```axle
let f : Future<i32> = spawn square(4);       // tâche sur un carrier
let t : Thread = Thread::start(crunch, 7);   // thread système
let a : i32 = await f;
let b : i32 = await t;                        // bloque le thread, comme join
```

`Thread::start(f, args…)` remplace `Thread::run` et `Thread::create(...).run()`. Une seule fabrique.

**DX.** Un apprenant qui sait `await` sait attendre n'importe quoi. Le blocage se lit dans le type :
`Thread` attend un thread système, `Future` une tâche ou une coroutine.

**Pour le compilateur.** Le verbe est le même ; le *backing* reste une propriété du handle, comme
aujourd'hui (`tour.md` : « the backing that answers it is a property of the handle »). Ce qui change
est que le site d'attente ne se trompe jamais de verbe. Le refus de `await` dans une `async fn` sur un
`Thread` garde son diagnostic (le *park* de E0767).

### 3.13 Point d'entrée

**Proposé.** Deux formes, et une règle :

```axle
fn main() ! IOException {         // sans type de retour : code de sortie 0
    …
}

fn main() : i32 {                 // avec type : le code de sortie est la valeur renvoyée
    return 0;
}
```

Un `main` sans type est `void` et donne 0. Un `main` à `i32` donne sa valeur. `: void` disparaît
(`mario/src/main.axle`) : on n'écrit pas un type qui ne dit rien.

`async fn main` reste refusé (E0723, `docs/internal/language/declarations.md`). Un programme dont
la logique est asynchrone appelle donc un pont au point d'entrée, `Async::blockOn(run(path, sink))`,
qui rend la valeur et attend la fin. Le pont est une fonction de la stdlib, pas une annotation : il
se voit dans le code, et le lecteur sait où le fil principal se bloque (`scratch.axle`, fonction
`main`).

**DX.** La forme la plus courante (un programme qui réussit) n'a pas de bruit.

### 3.14 Tests intégrés

**Aujourd'hui.** Un fichier par comportement, code de sortie, commentaire `EXPECTED_EXIT`
(`conventions.md`, `derive_methods.axle`).

**Proposé.** Un bloc `test` dans le fichier, qui n'entre pas dans le binaire :

```axle
class Counter(pub value : i64 = 0) {
    pub fn bump(mut self) : void { self.value = self.value + 1; }
}

test "bump adds one" {
    var c = new Counter();
    c.bump();
    assertEq(c.value, 1);            // affiche les deux valeurs en cas d'échec
}

test "a fresh counter starts at zero" {
    assert(new Counter().value == 0);
}
```

`axle test` lance les blocs du projet, un par un, et rapporte le nom du bloc. `axle build` les retire.
Les tests de comportement qui exigent un fichier à part vont dans `tests/`, avec la même syntaxe.

**DX.** Un nom de test se lit comme une phrase. Un échec donne les deux valeurs, pas un numéro. Le
code de sortie ne porte plus de sens.

**Pour le compilateur.** Un bloc `test` est une fonction marquée, retirée à la phase de collecte
avant la sema. Les assertions produisent une valeur qui porte les deux opérandes et leur span.

### 3.15 Documentation et exemples exécutés

**Aujourd'hui.** `/** */` avec `@param` (`axle/sys/cli.axle`), exemples marqués `doc-check: skip`
(`generics-and-traits.md`, `projects.md`).

**Proposé.**

```axle
//! Analyse des lignes de journal : un `Event` par ligne valide.

/// Lit une ligne `niveau service message` et rend l'événement.
///
/// Les niveaux sont `debug`, `info`, `warn` et `error`, sans tenir compte de la casse.
///
/// ```
/// assertEq(Event::parse("warn api slow").level, Level::Warn);
/// ```
///
/// ```ignore
/// Event::parse("pas une ligne");   // illustration seulement
/// ```
pub static fn parse(line : string) : Event ! ParseFailure { … }
```

Le texte est du Markdown. `//!` ouvre le fichier, `///` précède un élément. Un bloc de code de la
doc est un test, sauf s'il porte `ignore`. Plus de `@param` : les arguments se lisent dans la
signature.

**DX.** La doc ne peut plus mentir sur un exemple : l'exemple est compilé à chaque `axle test`.
Un lecteur voit l'exemple dans la doc et dans l'éditeur.

**Pour le compilateur.** Un bloc de doc est extrait par le lexeur (le lexeur sait déjà reconnaître
`/** … */`, `docs/internal/frontend/README.md`, `doc_scan`). L'extraction devient le chemin de
`axle test` ; le `doc-check` externe disparaît.

### 3.16 Plateforme : un seul prédicat

**Aujourd'hui.** `@target(os = …)`, `[port]` avec `when = { os = … }`, `target::os`.

**Proposé.** Un prédicat, écrit de la même façon partout :

```axle
@target(os: windows)
fn clockNow() : i64 { … }

@target(os: linux)
fn clockNow() : i64 { … }

fn width() : i32 {
    return match target::os {                  // valeur, pas déclaration
        TargetOs::Windows => 3,
        TargetOs::Linux => 3,
        TargetOs::MacOs => 3,
    };
}
```

Le manifeste garde `[port.<nom>]` pour choisir des dossiers entiers, avec le même vocabulaire
(`os`, `arch`, `feature`). `TargetOs::WINDOWS` (en capitales) devient `TargetOs::Windows` : les
variantes d'énumération suivent la forme des autres variantes (`Color::Red`).

**DX.** Un seul mot pour « selon la plateforme ». Un lecteur qui a lu `@target` lit `when` sans
apprendre une deuxième grammaire.

**Pour le compilateur.** Un seul évaluateur de prédicat, appelé par la collecte des déclarations
(`@target`), par la résolution de port (`[port]`), et par la passe qui réduit `target::os`.

### 3.17 Formatage canonique

**Aujourd'hui.** Huit réglages dans `[fmt]` (`toolchain/manifest.md`).

**Proposé.** Une forme, et un seul réglage : `max_line_width`. Les autres choix (accolade sur la
même ligne, tabulation, virgule finale, tri des `use`) sont imposés. Le tri des `use` suit l'ordre
suivant : stdlib, dépendances, crate, dossier courant, alphabétique dans chaque groupe.

**DX.** Un dépôt Axle se lit de la même façon partout. Le diff ne contient pas de bruit de style.

**Coût.** Une équipe qui tient à son style perd la liberté. C'est le compromis assumé : la lisibilité
d'un dépôt de 50 000 lignes par une IA et un humain passe avant le confort individuel.

### 3.18 Ce qui reste, et pourquoi

Je ne propose pas de changer ces formes :

- `own`, `mut`, `copy`, `share` au site d'appel : `f(mut x)`, `f(own x)`, `f(copy x)`. Quatre
  gestes, un par intention, écrits au site (`structs-copy-and-own.md`, `tour.md`). Le tableau du
  site d'appel est la meilleure table de la langue.
- `share new T(…)` pour `Shared<T>` : le geste est un verbe comme `copy`, et le type reste écrit
  dans les signatures.
- `: R ! E` pour les erreurs : la forme dit que la fonction a deux sorties.
- `match` avec `=>`, `?.`, `??`, `??=`, `&&=`, `cond ? a : b`, `0..n`, `0..=n` : chaque forme a un
  rôle unique et se lit.
- `for (x of xs)` : `of` est un mot réservé, mais la boucle reste lisible. Le remplacement par `in`
  serait une dépense sans gain net.
- `self` explicite comme premier paramètre (`fn m(self)`, `mut self`, `own self`). Le receveur se
  voit dans la signature.

---

## 4. Table de cohérence

Ce qui est écrit pareil partout, après les changements.

| Notion | Forme unique | Exemple |
|---|---|---|
| Fabriquer une valeur d'un type à identité | `new T(…)` | `new Counter()` |
| Fabriquer une valeur de structure | littéral `T { … }` | `Point { x: 1, y: 2 }` |
| Fabriquer une variante | `E::V(…)` | `Shape::Rect(4, 5)` |
| Fabriquer une exception | `throw new E(…)` | `throw new ParseFailure("…")` |
| Membre statique, tout type | `T::nom` | `i32::MAX`, `Account::open(…)` |
| Fonction libre d'un module | `module::nom` | `math::hypot(x, y)` |
| Opération sur une valeur | `v.nom()` | `self.dir.dx()` |
| Convertir depuis un texte | `T::parse(s)` | `i32::parse("42")` |
| Convertir sans échec possible | `T::from(x)` ou `x as T` | `i8::from(200)` |
| Borne d'un type | `T::MIN`, `T::MAX` | `u8::MAX` |
| Constante de module | `module::NOM` | `math::PI` |
| Longueur | `.length` (`i64`) | `xs.length` |
| Texte d'un nombre | `.toString()` | `n.toString()` |
| Attendre un résultat | `await h` | `await t` (Thread ou Future) |
| Durée | `Duration::ms(n)` | `sleep(Duration::ms(250))` |
| Argument nommé, annotation | `nom: valeur` | `checker(size: 128)`, `@link(symbol: "x")` |
| Affectation, défaut | `=` | `balance : i64 = 0` |
| Visibilité | `(rien)` / `pub(crate)` / `pub` | fichier / crate / dépendants |
| Plateforme | `@target(os: linux)`, `target::os` | un seul prédicat |
| Test | `test "phrase" { … }` | `assertEq(a, b)` |
| Doc | `///`, `//!` ; exemple = test | ```` ``` ```` |
| Entrée | `fn main()` ou `fn main() : i32` | deux formes, une règle |

---

## 5. Ce que je supprime, ce que j'ajoute

**Supprimé**

- Les fonctions de conversion par suffixe de type : `text::parseI32`, `text::f64ToString`,
  `i64ToString`, `"…".toI32()`, `Float::parse` (remplacées par `T::parse` et `x.toString()`).
- `math::pi()`, `math::e()`, `math::tau()` (remplacées par `math::PI`, `math::E`, `math::TAU`),
  `math::i32Max()` et ses semblables (remplacés par `i32::MAX`).
- `size()` sur les collections (remplacé par `.length`).
- `appendI32` et les variantes par type (remplacées par la surcharge de `append`).
- La convention `__nom` pour le privé (remplacée par la visibilité par fichier).
- Le `pub` sur chaque champ dans une classe à constructeur primaire, quand le champ est lu seulement
  par la classe.
- `: void` sur `main`.
- `@param` dans les doc comments.
- `[fmt]` sauf `max_line_width`.
- `dyn` comme mot réservé (il est refusé au parse, `north-star.md`).
- `Console` (remplacé par `println`, une seule fonction libre du prélude).
- `String` comme nom de classe (le type reste `string`).
- Le `join()` sur `Thread` (remplacé par `await`).
- Les `EXPECTED_EXIT` et les tables « exit codes » en commentaire des échantillons.
- Les deux chemins de fabrique de `Thread` (`Thread::run`, `Thread::create(...).run()`), remplacés par
  `Thread::start`.

**Ajouté**

- La visibilité `pub(crate)` pour les symboles de premier niveau, et le défaut « fichier ».
- Le fichier `mod.axle` comme façade de dossier, avec `pub use`.
- Le constructeur primaire de classe.
- L'inférence de `T` au constructeur (`new Box(42)`).
- Le bloc `test` et `assert` / `assertEq`, avec `axle test`.
- Les blocs de code dans `///` compilés comme tests, avec `ignore`.
- `Duration`, `Instant`, `Timer::after`.
- La surcharge de méthode par type (même règle que les constructeurs).
- `T::parse`, `T::from`, `T::clamp`, `T::exact`, `T::MIN`, `T::MAX` pour tous les types numériques.
- La forme `Thread::start`.

---

## 6. Risques, objections, coût d'implémentation

**Visibilité par défaut.** C'est la rupture la plus coûteuse. Tout symbole sans `pub` utilisé d'un
autre fichier casse. Mitigation : `axle fix` (ajoute `pub(crate)` là où une importation le demande,
mécaniquement), une version de transition où l'ancien comportement émet un avertissement, puis
suppression. Coût sémantique : la passe de résolution doit stamper une visibilité de fichier, ce
qu'elle sait déjà faire pour les membres de classe.

**Constructeur primaire et surcharges.** Une classe qui a les deux formes doit rester lisible. La
règle « un `constructor` supplémentaire délègue au primaire » est simple, mais elle interdit
certaines formes qui existent (`ctor_overload_*` dans `tests/samples/compile_pass/classes/`). Ces
échantillons doivent être réécrits, pas supprimés.

**Surcharge de méthode.** Le mangling doit inclure le type. La dimension FFI (`i32`, `u32`, `u64`,
`i64`, `f64`, `string`) existe déjà pour les génériques de stdlib : le même mécanisme s'applique.
Risque : une surcharge ambiguë par élargissement (`i32` et `i64` tous deux acceptés) doit être
refusée comme E0774, pas résolue au hasard.

**`T::parse` et `x as T`.** Deux façons de convertir un nombre, l'une qui lève et l'autre qui
tronque. C'est voulu (`tour.md` le dit), mais le lecteur doit savoir laquelle il écrit. La table de
la section 3.7 est là pour cela.

**`await` sur `Thread`.** Le verbe devient unique, et c'est un risque : un `await` sur un `Thread`
dans une `async fn` bloquerait le carrier. Le refus E0767 doit couvrir ce cas, avec un diagnostic
qui dit « utilisez `Timer` ou une tâche ». C'est un travail de diagnostic, pas de grammaire.

**Blocs `test` dans le même fichier.** Un fichier de 2 000 lignes porte ses tests. Le fichier grossit
sans que le binaire grossisse. Mitigation : retrait à la collecte, et une règle de fichier (au-delà
de 450 lignes de production, les tests vont dans `tests/`). Cette règle est déjà celle du dépôt
(CONV-017), elle devient une règle utilisateur.

**Doc exécutée.** Chaque exemple de doc est un test : la documentation devient plus coûteuse à
maintenir, et un exemple qui dépend d'un fichier externe doit être marqué `ignore`. C'est le prix
de la vérité.

**Formatage canonique.** Une équipe qui tient à `brace_on_same_line = false` perd ce choix. C'est un
coût humain, pas technique.

**`length` en `i64`.** Une boucle qui indexe un tableau de `i32` avec un `i64` doit caster l'indice,
ce qui n'existe pas aujourd'hui (les indices sont déjà des `i64` dans `ArrayList.get`). Le coût est
le même qu'aujourd'hui. Je n'ai pas trouvé de gain à passer en `usize`, qu'Axle n'a pas.

**`Duration` comme struct.** Une fonction qui prend `Duration` est plus lourde à appeler qu'un
entier. C'est volontaire : la friction est exactement celle qui évite les secondes passées comme
millisecondes.

---

## 7. Top 10 des changements, par ordre d'impact

1. **Visibilité au fichier par défaut, `pub(crate)` et `pub` au-dessus.** Supprime la convention
   `__`, rend le privé vérifié, aligne le haut de fichier sur les membres de classe.
2. **`::` pour tout membre statique, primitif ou classe.** Supprime l'unique exception de
   `tour.md` (`i8.from`, `i32.MIN`), donne une règle sans liste d'exceptions.
3. **Un verbe de conversion par cible : `T::parse`, `T::from`, `T::clamp`, `T::exact`, `x.toString()`.**
   Supprime quatre familles de conversion et les suffixes de type.
4. **Constructeur primaire de classe, et inférence de `T` au constructeur.** Supprime la forme la plus
   répétée des exemples et l'écriture double du type.
5. **Bloc `test` et `assert` / `assertEq`, `axle test`.** Supprime les codes de sortie et les
   métadonnées `EXPECTED_EXIT` ; un échec montre les deux valeurs.
6. **Doc en `///` Markdown, exemples compilés comme tests.** Supprime `@param` et `doc-check: skip`.
7. **Façade de dossier `mod.axle` et un `use` par module.** Supprime les cinq imports par symbole et
   le raccourci ambigu E0014.
8. **Une grammaire d'argument nommé : `=` affecte, `:` nomme, partout dans les annotations.**
   `@link(symbol: "…")`, `@target(os: linux)`.
9. **`Duration` comme type, et `await` pour tout handle.** Supprime les entiers nus pour le temps et
   le verbe `join`.
10. **Un seul prédicat de plateforme et un `[fmt]` à une clé.** Supprime trois grammaires pour
    `os` et huit réglages de style.

---

## 8. Les points où je pense que les autres experts se tromperont

1. **La visibilité par défaut au fichier.** Ils défendront « on ne casse pas la stdlib ». Je pense
   que le coût de rupture est mécanique (`axle fix`) et que le gain est la fin d'une convention
   non vérifiée. Ce point doit être tranché par la lentille « projet de 50 000 lignes », pas par la
   compatibilité.
2. **`await` sur `Thread`.** Ils voudront garder la séparation `join` / `await` au nom du blocage
   visible. Je pense que le blocage se lit dans le type du handle, et que le refus E0767 couvre le
   vrai danger. Le verbe unique est moins cher à apprendre que deux verbes et une table d'erreurs.
3. **Le constructeur primaire.** Ils trouveront que deux formes (`constructor` et paramètres de classe)
   font une de trop. Je pense qu'une règle claire (le `constructor` supplémentaire délègue) vaut la
   forme la plus lue du langage. Ils défendront la forme explicite `constructor(...)` parce qu'elle
   est déjà présente dans les échantillons `compile_pass/classes/ctor_overload_*` : c'est justement le
   coût d'une migration, pas une raison de garder la forme.

---

## Annexe : méthode

Chaque constat de la section 1 a été vérifié sur le fichier cité. Les fichiers non lus sont listés
en section 0 ; les constats qui touchent une zone non lue sont absents plutôt que supposés. Les
signatures de la stdlib (`size() : i64`, `add : bool`, `get : T | null`) viennent de
`axle/collections/arraylist.axle`. Les propositions de la section 3 sont des conceptions : aucune
n'a été compilée, et le fichier `scratch.axle` qui les exerce ne l'est pas non plus.
