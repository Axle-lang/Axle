# Axle — vision syntaxique : l'IA comme auteur et relectrice

Auteur : expert 03 (lentille « IA comme auteur et relectrice »).
Périmètre lu : `docs/public/language/tour.md` ; `docs/internal/language.md` et ses
pages `docs/internal/language/*.md` (declarations, types, classes-and-structs,
traits-and-generics, enums-and-matching, resources-and-annotations,
modules-and-imports, unimplemented) ; `docs/internal/frontend/README.md` ;
`docs/internal/memory/README.md` et `memory/ownership/keywords.md` ;
`tests/samples/` (compile_pass, compile_fail, pending_features) ; `examples/`
(snake, tetris, mario, donut-shell) ; `crates/5-stdlib/axle_stdlib/axle/collections/hashmap.axle`.

Note de méthode. `docs/internal/overview/north-star.md` n'existe pas à ce chemin
(le fichier est absent de `docs/internal/overview/`). Les lectures ont été faites
avec l'outil Read ; les listes de fichiers ont été obtenues par un agent
d'exploration qui a utilisé `find`. Une commande `git ls-files` sur `docs/` a été
refusée par le classifieur de permissions et n'a pas été relancée ; le même
résultat a été obtenu par un autre moyen, à signaler au demandeur.

---

## (a) Audit de l'existant

### a.1 Ce qui est bon, et qu'il ne faut pas casser

Je commence par les acquis, parce que la vision ne doit pas démolir ce qui est
juste.

- **Un symbole statique, un seul opérateur.** `::` est réservé à l'accès statique
  et à l'espace de noms, `.` à l'instance. La règle est écrite et tenue par une
  erreur (E0027, `docs/public/language/tour.md`, section « Operators », et
  `docs/internal/language/declarations.md`). C'est le modèle à généraliser.
- **Le receveur est explicite.** `self`, `mut self`, `own self` dans le corps
  (`docs/internal/memory/ownership/keywords.md`, tableau « receiver »). Pour un
  LLM c'est excellent : `self.n` ne peut pas être confondu avec une variable libre.
- **Le contrat de paramètre est lisible en tête de signature.** `x : T`, `mut x : T`,
  `own x : T` (`keywords.md`). Trois formes, trois contrats, aucune annotation de
  durée de vie.
- **Pas de `_ =>` sur le dispatch HIR et des matches exhaustifs** : l'omission d'un
  variant devient une erreur de compilation (`enums-and-matching.md`). Très bon
  pour une relecture automatique.
- **Les bornes sont prouvées, jamais vérifiées à l'exécution** : `i32<0..28>` et
  E0820 (`docs/internal/language/types.md`, « Bounded integers »). C'est un contrat
  que l'IA peut lire pour savoir ce qu'elle a le droit de casser.
- **`unsupported "msg"` comme corps.** `tests/samples/compile_pass/impl_block_unsupported_method.axle`
  (ligne 12) : une méthode qui répond au contrat sans être appelable, déclarée
  dans le code. Un LLM comprend cela d'un coup d'œil.
- **Le `match` comme forme de choix** et la flèche `=>` unique pour les bras.
  `tests/samples/compile_pass/arrow_arm_syntax.axle` le dit en commentaire : un
  seul sens pour `=>`, à l'exception des fonctions de type et des lambdas (voir a.3).

### a.2 Incohérences et redondances (avec preuves)

**A1. Trois façons de dire « fonction sans receveur ».**
- Classes : `static fn` (`docs/internal/language/classes-and-structs.md`, exemple
  `static fn factory()`).
- Structures : `fn new(x, y) : Point` sans `static` (même page, exemple `struct Point`).
- Enums : `fn unit() : Shape` sans `static` (`enums-and-matching.md`, exemple `enum Shape`).
Même concept, deux graphies. Un LLM écrira l'une et relira l'autre.

**A2. `:` a au moins cinq sens.**
- annotation de type : `x : i32` ;
- implémentation de trait : `class Game : World` (`examples/tetris/src/model/game.axle`, ligne 25) ;
- héritage de classe : `class MyClass : Parent, Iface1` (`classes-and-structs.md`, premier bloc),
  alors que `docs/public/language/tour.md` dit `class Sprite extends Node : Renderable` et
  que `:` vers une classe est refusé (E0033). **Contradiction de documentation** : la page
  des classes et le tour décrivent deux syntaxes d'héritage différentes ;
- base de l'enum : `enum Level as i8 : Area` (`tour.md`) ;
- ternaire : `cond ? a : b` (`types.md`, opérateurs) ;
- étiquette d'argument : `size: 128` (`tour.md`, « Naming arguments ») ;
- annotation d'attribut : `@vectorize(width: 4)` (`tour.md`), mais `@link(symbol = "write")`
  et `@target(os = windows)` (`tests/samples/compile_pass/target_declaration_selected_by_os.axle`,
  ligne 17) utilisent `=`.

Le même caractère porte cinq relations différentes ; l'espacement `x : T` ne dit rien.

**A3. Quatre usages du symbole `=>` et de la flèche.**
- bras de `match` : `1 => 1` ;
- lambda : `(x : i32, y : i32) => x + y` (`tour.md`, « Lambdas ») ;
- type de fonction : `(i32) => i32` (`tour.md`, « Lambdas » : « the type is written the same way ») ;
- type de fonction à retour : `fn makeAdder(n : i32) : (i32) => i32`.
Un lecteur voit `(i32) => i32` et `(x : i32) => x + n` côte à côte : la seule
différence est la présence d'un corps. Pour une IA qui complète du code, c'est un piège.

**A4. Deux notations pour « lever une erreur attendue dans la signature » et « nié »,
qui partagent le même caractère.** `: i32 ! IOException` (signature) contre `!`
(négation), `!=`, `!is`, `!isIdle(d)` (`examples/snake/src/model/snake.axle`, ligne 49).
Le `!` de la signature est un sommaire d'erreurs, celui de l'expression une négation.
Il est défendable pour la lecture humaine (« un i32 **ou** une erreur »), mais il
n'est pas greppable : chercher les fonctions faillibles revient à chercher `!` dans
une ligne qui contient aussi `!=`. Le mot `throws` a été retiré délibérément
(`memory/` et la mémoire de projet « Error model » le confirment) ; je l'ai pris en
compte, et j'y reviens en (f).

**A5. Trois chemins de module, deux résolutions, une vérification à moitié.**
- `use std::...` vérifié et résolu par la bibliothèque (E0756) ;
- `use crate::...` **non vérifié** à la ligne `use` : « A `crate::`-rooted or bare path is checked at **neither** end »
  (`docs/internal/language/modules-and-imports.md`) ;
- `use super::helpers::{min, max, clamp};` dans `tests/samples/pending_features/local_imports/nested.axle`,
  ligne 2 — une troisième racine, en attente ;
- noms courts : `use std::math;` vaut `std::numeric::math` parce que « math » est un
  stem unique (même page, tableau « Short stdlib spellings »). L'utilisateur doit
  connaître la liste pour savoir qu'un stem existe. Un LLM n'a aucun moyen de le
  deviner depuis le code.

**A6. Deux graphies pour une chaîne littérale.** `"..."` et `` `...` ``, « lex to the same
token » (`types.md`, « String literals »). Deux formes pour une même chose : la seule
différence est le passage à la ligne, ce qui se résout par une forme multi-lignes unique.

**A7. Deux graphies pour un appel de fonction libre d'affichage.** `println(...)`,
`Console::println(...)`, `Console::flush()`, `print(...)` (`modules-and-imports.md`,
« prelude », et `examples/snake/src/gfx/render.axle`, ligne 89-90 : `print(sb.toString()); Console::flush();`).
Le préfixe `Console::` ne change rien au comportement.

**A8. Trois usages de `let`/`const` au niveau fichier.** `declarations.md` dit :
« The two spellings are synonyms *there* and nowhere else ». Une synonymie est une
redondance : une IA doit choisir au hasard.

**A9. Les parenthèses des têtes de contrôle sont incohérentes.** `if (c) {`, `while (c) {`,
`for (idx of 0..n)`, mais `match x {`, `match type T {` et `match target::os {`
(`tests/samples/compile_pass/target_os_match_selects_a_value.axle`, ligne 21),
`for (v of xs)`. La règle « un `{` ouvre un bloc seulement en tête de construction »
(`classes-and-structs.md`, « Field shorthand ») existe pour compenser cette
incohérence : c'est une règle cachée à résoudre par position.

**A10. `let _ = expr;` pour écarter une valeur.** `examples/tetris/src/model/game.axle`,
ligne 166 : `Action::Left => { let _ = self.moveBy(-1, 0); }`. `let` introduit un nom
qui n'existe pas ; l'écart d'une valeur devrait être une instruction, `_ = expr;`.

**A11. `mut` de receveur invisible à l'appel, `mut` d'argument visible.** `setDirection(mut self, own d)`
(`examples/snake/src/model/snake.axle`, ligne 48) mute `self`, mais l'appel s'écrit
`self.spawnPiece()` (`examples/tetris/src/model/game.axle`, ligne 70/49) sans marque.
En revanche l'argument s'écrit `repeat(mut sb, "#", w * 2 + 2)` (`render.axle`, ligne 67).
Le contrat « un appel qui écrit le dit » s'applique aux arguments et pas aux receveurs,
et c'est la partie la plus dangereuse : `game.step()` peut modifier `game` sans
qu'on le voie dans la ligne.

**A12. `let` d'une classe et d'une structure : la même écriture, deux sémantiques.**
`let p = Point { x: 1, y: 2 }; p.x = 5;` est refusé (E0004), mais
`let b = new Box(1); b.x = 99;` est accepté (`docs/public/language/tour.md`/`types`,
« Variables » : « The object changes, the name still designates it »). La règle est
écrite, mais elle dépend du type de la valeur, pas de la ligne : le lecteur doit
connaître le type déclaré dans un autre fichier.

**A13. Trois mots-verbes en préfixe pour la propriété : `copy`, `own`, `share`, plus `new`,
`drop`, `unshare`, `spawn`, `await`, `throw`.** Chacun est réservé ou contextuel
(`docs/internal/frontend/README.md`, « Reserved and contextual words »). `new` est
obligatoire pour une classe (`new Box(1)`) et interdit pour une structure (`Point { x }`),
ce que l'IA devine mal. `new unzeroed i8[...]` apparaît dans la stdlib
(`hashmap.axle`, ligne 81) : un qualificatif de plus.

**A14. Deux manières de dire « attendre la fin d'une tâche ».** `await t` pour un
`Future<T>`, `t.join()` pour un `Thread` (`tour.md`, « Reading the verb » : « `.join()`
on a `Future<T>` and `await` on a `Thread` are both E0719 »). Il y a un verbe par
type, et l'erreur de l'un sur l'autre est une erreur de compilation rarement
décisive pour une IA qui complète du code.

**A15. Deux manières d'attendre plusieurs tâches.** `await all futures` et
`Async::all(futures)` (`docs/internal/language/declarations.md`, « `async fn` »,
liste des awaitables).

**A16. Deux manières d'attendre avec délai.** `t.timeout(ms)` est une méthode qui
renvoie la valeur et lève `TimeoutException`, et « writing `await t.timeout(ms)` is
a type error » (`tour.md`). Un mot-clé `await` existe, un appel de méthode l'imite :
le délai, pourtant, est un point d'attente.

**A17. Les bornes de génériques : `<T : Bound>` et `when T : Bound { }`.** `where`
est déclaré « Parser rejects it as a generic parse error » (`docs/internal/language.md`,
« Limits / Uncabled », et `traits-and-generics.md`). Deux formes, et la forme
`where` attendue par la plupart des codes n'existe pas.

**A18. `@derive` fait surgir des méthodes à noms fixés, et `==` appelle l'une d'elles.**
`@derive(Eq, Ord, Hashable, ToString, Clone)` synthétise `equals`, `compareTo`,
`hashCode`, `toString`, `clone` (`tests/samples/compile_pass/derive_methods.axle`,
ligne 8 et 21). « `==` converts operands ... a class is compared through their `equals` »
(`tour.md`, note sur `==`) : `a == b` dépend de l'existence d'une méthode `equals`
ailleurs, et E0761 le signale. **C'est un contrat caché** : rien dans la ligne ne dit
qu'un `==` appelle `equals`. Le nom `compareTo` (Java) et `hashCode` ne sont pas des
noms d'Axle, ce sont des noms repris.

**A19. Les méthodes utilitaires de stdlib portent des suffixes de type.** `sb.appendI32(...)`
(`examples/snake/src/gfx/render.axle`, ligne 85) ; `sb.append(...)` pour les autres. La
surcharge existe pour les constructeurs (`constructor(size: i32)` et `constructor(name: string)`,
`tour.md`, « several constructors ») mais pas pour les fonctions ni les méthodes
(`declarations.md`, « Limits » : « Default values on parameters ... not implemented »).
Le langage sait surcharger, mais seulement là où on construit.

**A20. Chiffres magiques pour les touches.** `if (k == 113 || k == 81)`
(`examples/donut-shell/src/main.axle`, ligne 44), `119 | 87 => Command::Up`
(`examples/snake/src/platform/input.axle`, ligne 51). Le langage a des littéraux de
caractère (`'a'..='z'`, `types.md` et `enums-and-matching.md`) mais la forme `'w' | 'W'`
serait plus lisible et greppable. Ici l'IA devra deviner la table ASCII.

**A21. Les noms des variantes ne suivent pas une convention.** `TargetOs::WINDOWS`,
`TargetArch::X86_64` (`target_os_match_selects_a_value.axle`, lignes 22-30) en majuscules ;
`Tile::Question`, `Command::Up`, `GameState::Playing` en CamelCase (`examples/mario/src/world/world.axle`,
ligne 147 ; `examples/snake/src/platform/input.axle`, ligne 40). Une IA qui écrit
`Target::Linux` plutôt que `TargetOs::LINUX` sera refusée.

**A22. Les annotations à argument chaîne sont stringly-typed.** `@upsert("probe")`,
`@upsert("slot_read")` (`docs/internal/language/resources-and-annotations.md`). Un rôle
mal orthographié n'est vu que par un diagnostic de la forme `malformed_upsert_role`.
Un identifiant nu (`@upsert(probe)`) serait contrôlé à l'analyse.

**A23. Le code d'erreur E0001 est fourre-tout.** Il sert à : une correspondance non
exhaustive d'enum (`enums-and-matching.md`, « match missing an enum variant » ;
E0001 `match_not_exhaustive_enum`), un bras dupliqué, un bras inatteignable, une
charge utile d'enum à payload, une conversion flottant-entier implicite
(`types.md`), une constante hors fenêtre, un `catch` sans valeur
(`tour.md`, « handler ... refused (E0001) »), un `@inline(always)` avec `@heat(cold)`
(`declarations.md`), une structure qui possède une ressource dans un `T | null`
(`types.md`). **Une IA qui relit le diagnostic ne sait pas quelle correction
appliquer à partir du seul code.** Les codes sont par ailleurs bien formés (`E0xxx`),
mais leur granularité est inégale : E0001 couvre une vingtaine de causes distinctes.

**A24. Documentation qui contredit la compilation.** `docs/internal/memory/ownership/keywords.md`
écrit `constructor() { self.n = 0 }` et `fn get(self) : i32 { return self.n }` sans `;`
alors que `declarations.md` dit qu'un `;` manquant est une erreur de syntaxe.
Le même fichier dit que `mut` sur un enum ou un scalaire est « accepted and meaningless »,
alors que `tour.md` et `declarations.md` disent E0797 (« `mut` on a number ... is
refused »). Une IA qui apprend depuis `docs/internal/` apprend deux règles opposées.

**A25. Code d'exemple en attente, incompatible avec la syntaxe retenue.**
`tests/samples/pending_features/codegen_incomplete/type_operations.axle` : `fn main() {`
sans type de retour ; `x is i32` sur un scalaire. `nested_class.axle` : `a + b;` sans
`return` dans une fonction à retour `i32` (ligne 15). Ces fichiers sont rangés comme
« attente », mais ils montrent précisément les formes qu'une IA produit spontanément.

**A26. Le corps d'une classe mélange `pub`, `pub(crate)`, `pub(file)`, `pub(derived)`,
`readonly`, `static`.** Cinq rangs de visibilité, deux valeurs par défaut selon la forme
(« A class hides its state behind its methods, so an unmarked class member belongs to
that class. A struct *is* its state, so its unmarked members are open », `declarations.md`).
`examples/mario/src/entities/enemies.axle` marque chaque champ `pub(crate)` (lignes 13-18) :
c'est le réflexe des auteurs, et il est juste ; mais la valeur par défaut ne se déduit
pas de la forme.

**A27. `fn` pour tout, et `fn` dans `impl Trait for T`, et `fn Trait::nom`.** Trois
graphies de méthode dans une même page (`traits-and-generics.md`). Le qualifieur
`Trait::` est une notation de désambiguïsation qui ressemble à l'accès statique `::`.

**A28. Les sigils et les blocs de contexte.** `unsafe { }`, `synchronized (x) { }` (une
construction avec tête parenthésée), `try (r : T = init) { }` (une liaison avec `:`
qui n'est pas un `let`), `defer x;`, `drop x;` (mot-clé d'instruction) et `drop()`
(méthode de destructeur). `drop` a deux sens dans la même grammaire.

**A29. Les crochets : `T[]` dynamique et `T[N]` fixe, mais `let xs : i32[] = [1, 2, 3];`.**
Un littéral `[...]` produit un tableau dynamique (`tour.md`, « Variables » et
`types.md`, « Composite shapes »). La forme `T[]` désigne le tas, et la forme littérale
ne dit pas si elle alloue. Une IA qui écrit un littéral ne sait pas quel coût elle paie.

**A30. Les noms de la stdlib exposent le compilateur.** `hashmap.axle` appelle
`hash_key(key)`, `cttz_i32(matchMask)`, `i8x16.splat(h2)`, `i8x16.load(...)` (lignes 227,
249, 233, 243). Ce sont des primitives que l'utilisateur voit en lisant la stdlib, et
`axle_stdlib/axle/core/bits.axle` les expose. Elles sont réservées (E0003, `modules-and-imports.md`)
mais leur nom ne dit pas qu'elles sont réservées.

**A31. Les boucles : `for (idx of 0..n)`, `for (v of xs)`, `for (i of 0..=n)`.** Le mot
`of` est unique au langage. La forme `for x in xs` (Python, Rust, Kotlin, Swift,
JavaScript `for...of`) est celle qu'une IA produit en premier. Le fait que la forme
diverge est un coût d'apprentissage et de relecture sans bénéfice sémantique.

**A32. Le ternaire et le `match` pour choisir une valeur.** « `cond ? a : b` is the
conditional expression ... an `if` is a statement » (`tour.md`). C'est une forme de
plus pour le même choix ; le `match` est préféré dans le style de la maison (la mémoire
de projet confirme cette préférence pour les booléens).

**A33. Les chemins de la portée : `pub(crate)` est un rang, mais `pub use` ré-exporte.**
Un `pub use` ajoute un nom à l'offre de la crate ; un `use` nu ne l'ajoute pas
(`modules-and-imports.md`, « pub use — re-exporting »). Le même mot `pub` a deux
effets sur deux objets, et l'alias est exporté, pas l'original.

**A34. Les types de tuples nommés.** « A name is a reading aid over a position, not part of
the type » (`types.md`, « Naming the positions » ; `tour.md`). `(w: i32, h: i32)` et
`(i32, i32)` sont le même type. Une IA qui écrit `(w: i32, h: i32)` puis lit `.w` sur une
valeur produite par une fonction qui renvoie `(i32, i32)` reçoit une erreur E0016 ;
les noms ne sont donc pas un contrat, seulement une aide de lecture. C'est une décision
défendable, mais elle est contre-intuitive.

**A35. Les conversions : `as`, `T.from`, `T.clamp`, `T.exact`, `narrowChecked<T>`.**
Cinq façons de convertir un nombre (`types.md`, « Checked conversions » et « Numeric
conversions »). `x as T` tronque, enveloppe ou sature « and says nothing ». Le choix
doit être fait par l'auteur, et le texte de la spécification est juste ; mais la
forme `narrowChecked<T>(x)` est un appel de fonction générique pour une conversion, et
elle n'est pas exposée comme `T.exact` alors qu'elle fait la même chose.

**A36. Les littéraux sans suffixe.** « There is no literal suffix. A literal takes the type
of whatever it flows into » (`types.md`). C'est élégant jusqu'au cas `(1).max(99999999999)`
qui « reads its untyped literal receiver as an i32 and truncates the argument »
(`types.md`, « Methods on primitive values »). Le contexte de réception décide, et la
règle est écrite — mais elle est surprenante pour une relecture.

**A37. Le bloc `try` à deux usages.** `try { ... } catch e : T { ... }` (un bloc) et
`try (a : T = init) { ... }` (une ressource), plus `expr catch e { ... }` (une expression)
et `f(x);` qui propage sans marque (`tour.md`, « Handle inline / Propagate / Handle in a
block »). La propagation est **implicite à l'appel** : la ligne `divide(a, b);` ne dit
pas qu'elle peut lever. Une relecture ne peut pas localiser la faille sans lire la
signature de la fonction appelée.

**A38. Le `!` de la signature et le `catch` de l'expression ont des positions différentes**
pour la même idée. Le `!` est dans l'en-tête, le `catch` est dans l'expression : un
lecteur qui cherche « où peut-on échouer » doit lire deux endroits.

**A39. Les appels de type `TypeName.method` pour les valeurs.** `i8.from(200)`,
`i32.exact(n)`, `char.from(n)`, `i32.MIN` (`types.md`). Le nom d'un type est aussi
un receveur, ce qui est cohérent avec `Money::zero()` mais ne l'est pas : on écrit
`T.from` pour une conversion et `T::zero()` pour une fonction statique. Les deux sont
des membres statiques, un seul séparateur serait préférable.

**A40. Les champs de classe avec valeur par défaut et le corps de constructeur.**
« A field's initialiser is prepended to every constructor body ... so it runs in the
class's own scope » (`declarations.md`). Un champ peut donc être écrit deux fois :
dans la déclaration et dans le constructeur, et le constructeur gagne (`classes-and-structs.md`,
« the author's later word wins »). La règle est juste, mais elle crée deux endroits où
une valeur d'initialisation peut vivre.

**A41. Les chaînes de `self.` qui s'allongent.** `self.enemies.ex[i] = self.enemies.ex[i] + self.enemies.evx[i];`
(`examples/mario/src/world/world.axle`, ligne 204). C'est explicite et greppable, ce qui est
bon ; mais la ligne est difficile à relire et une IA qui modifie un champ oublie la
répétition. C'est une question de lisibilité, pas de sémantique.

**A42. Le modèle des tableaux parallèles.** `examples/mario/src/entities/enemies.axle` :
cinq `i32[]` parallèles (`ex`, `ey`, `evx`, `evy`, `live`). Un type `Enemy` avec un
tableau de structures serait plus sûr à lire ; le choix est motivé par la performance
(la note de l'entête l'explique). Ce n'est pas un défaut de syntaxe, mais la syntaxe
pousse à ce modèle : aucune forme ne dit « tableau de structures » sans coût.

**A43. Les annotations de boucle.** `@vectorize`, `@vectorize(width: 4)`,
`@vectorize(disable)`, `@unroll(4)` posées au-dessus de `for` (`tour.md`, « Performance
hints »). Une annotation de boucle ne s'applique qu'à la boucle qui suit ; un bloc
entier ne peut pas être annoté. C'est acceptable.

**A44. `@inline(always)` et `@inline(sometimes)`.** Le second est refusé en E0011
(`tests/samples/compile_fail/annotations/inline_unknown_word.axle`), ce qui est exactement
ce qu'il faut. Les mots de `@inline` sont une énumération nommée dans l'annotation, mais
`@heat(cold)`, `@float(fast)`, `@target(os = windows)` ont leurs propres mots : pas de
règle commune.

**A45. `docs/internal/memory/README.md` : tiers invisibles.** « The storage tier ... is
picked by the compiler through escape analysis. The programmer does not choose it. »
C'est une excellente décision pour une IA : aucune annotation de tier n'existe, et la
compilation décide. À conserver. En revanche, `share new T(...)` et `Shared<T>` sont
deux formes pour le même concept (le type est annoté, la construction est un verbe),
et `share x` / `unshare s` sont des transitions de verbe. Le tableau est court mais
la règle « Shared is a type, not a qualifier » (`keywords.md`) est sur deux lignes.

**A46. `pending_features/local_imports/nested.axle` : une racine `super::`.** Le langage
documente `crate::` et `std::`. `super::` est en attente. Trois racines pour la même
notion d'arbre de modules.

### a.3 Ce que cela coûte à une IA

Quatre conséquences concrètes :

1. **Une règle sur deux est cachée à la ligne.** E0004 dépend du type déclaré ailleurs (A12) ;
   `==` dépend de l'existence d'une méthode `equals` (A18) ; la mutation d'un receveur
   n'est pas marquée (A11) ; un `let` peut être un synonyme de `const` (A8) ; un `use`
   de `crate::` n'est pas vérifié (A5). L'IA doit charger plusieurs fichiers pour
   décider si la ligne qu'elle écrit est correcte. C'est exactement le coût que la
   lentille proscrit.
2. **Une forme a plusieurs sens.** `:` (A2), `=>` (A3), `!` (A4), `static` contre
   absence de receveur (A1), `new` (A13), `drop` (A28), `await` contre `.join()` (A14).
3. **Une forme existe en deux graphies.** `"..."` et `` `...` `` (A6), `println` et
   `Console::println` (A7), `await all` et `Async::all` (A15), `t.timeout` et `await`
   (A16), `when` et `where` (A17), `let` et `const` au niveau fichier (A8), `static fn`
   et `fn` (A1), `T.from` et `T::zero()` (A39).
4. **Les diagnostics ne désignent pas la correction.** E0001 couvre des causes trop
   différentes (A23). L'IA ne peut pas savoir si elle doit ajouter un `_`, un `as`,
   un `try`, ou une annotation.

---

## (b) Principes directeurs (hiérarchisés)

1. **Une marque au site où l'effet a lieu.** Ce qui écrit, transfère, peut lever ou
   attend se voit sur la ligne de l'appel. Aujourd'hui `mut` et `own` se voient pour
   les arguments mais pas les receveurs ; `try` ne se voit pas pour une propagation ;
   `.await` et `.join()` ne se distinguent pas. Principe le plus fort pour la relecture.
2. **Un symbole, un sens.** `:` ne désigne que « a le type » ; `=>` ne désigne que
   « bras de correspondance » ; `!` ne désigne que « non » ; `|` ne désigne que « ou
   de types, ou ou de motifs ».
3. **Un concept, une graphie.** Toute paire de formes synonymes est supprimée, même
   si l'une est plus courte. Une IA ne doit jamais choisir.
4. **Une annotation est un contrat vérifié.** `@derive(Eq)` ouvre `==` à travers le trait
   `Eq`, pas à travers un nom de méthode. Un rôle est un identifiant, pas une chaîne.
   Une annotation inconnue est une erreur nommée (E0011 le fait déjà).
5. **Les têtes de contrôle sont parenthésées, sans exception.** Une seule règle pour
   `if`, `while`, `for`, `match`, `synchronized` : le `{` suit toujours une parenthèse
   fermante. La règle positionnelle des littéraux `S { }` disparaît.
6. **Ce qui ne se déduit pas de la ligne est écrit.** Les noms de tuple sont dans le
   type (A34) ; la sémantique de `let` est écrite dans la signature ou dans le type,
   pas dans le type déclaré ailleurs ; les méthodes d'un trait sont nommées par le trait.
7. **Une erreur = une cause = un code.** Les codes d'erreur se multiplient pour séparer
   les causes ; E0001 disparaît. Chaque code porte une correction stable (un champ
   `fix` dans la sortie machine).
8. **Le langage ne surcharge pas par suffixe de nom.** `appendI32` devient une surcharge
   `append(x: i32)`, comme les constructeurs le sont déjà.
9. **Les noms de types et de variantes suivent une casse unique.** `UpperCamel` pour
   types et variantes, `snake` ou `lowerCamel` pour fonctions et champs (à trancher, voir
   c.1), `SCREAMING` pour constantes.
10. **La documentation et les exemples n'ont qu'une règle.** Tout exemple de
    `docs/internal/` est compilé et exécuté (la mémoire du projet le demande déjà pour
    `docs/public/`). Une règle qui n'est pas dans `tests/samples/` n'existe pas.

---

## (c) La syntaxe proposée, construction par construction

Chaque entrée : un avant/après, la justification DX, ce que la forme dit au compilateur.
Les exemples sont cohérents avec `scratch.axle`.

### c.1 Espacement et casse des noms

Avant (`examples/snake/src/model/snake.axle`) :
```axle
class Snake {
    xs  : i32[];
    dir : Direction;
    pub fn nextHeadX(self) : i32 { ... }
}
```
Après :
```axle
class Snake {
    xs: i32[]
    dir: Direction
    pub fn nextHeadX(self): i32 { ... }
}
```
Justification : `name: Type` sans espace avant `:` est la forme la plus répandue dans les
langages que les modèles connaissent (TypeScript, Rust, Kotlin, Swift). Une IA qui écrit
Axle sans y penser écrit ce qu'elle a vu le plus. Le compilateur n'y gagne rien ; c'est une
normalisation qu'un formateur impose. Le point important est la séparation : `:` ne
signifie plus que « a le type ».
Casse : types et variantes en `UpperCamel` (`TargetOs::Linux`, pas `TargetOs::LINUX`) ; fonctions
et champs en `lowerCamel` ; constantes en `SCREAMING`. Le compilateur refuse la casse non conforme
pour les types et variantes (un avertissement d'abord).
Objection : c'est un changement de toute la base et de tous les exemples (A21).

### c.2 Héritage et implémentation : `extends` et `implements`

Avant : `class Sprite extends Node : Renderable, Serialisable { … }`
(`tour.md`) ou `class MyClass : Parent, Iface1, Iface2` (`classes-and-structs.md`).
Après :
```axle
class Sprite extends Node implements Renderable, Serialisable {
    ...
}
```
Justification : `extends` pour la base unique, `implements` pour les traits : un mot
par relation. L'IA lit la relation sans connaître la règle de la syntaxe `:`.
Le compilateur reçoit une information qu'il possède déjà : un trait n'est jamais une
base, donc « implements » refuse une base et « extends » refuse un trait, en une ligne
de diagnostic.
Les `impl Trait for Type { … }` de module restent pour les types étrangers (un `i32`,
un `string`), avec la même forme que le trait (`traits-and-generics.md`).

### c.3 Fonctions : `: R throws E` et `try expr`

Avant (`tour.md`) : `fn divide(a : i32, b : i32) : i32 ! ArithmeticException { … }`,
et l'appel `return divide(10, 0);` sans marque.
Après :
```axle
fn divide(a: i32, b: i32): i32 throws ArithmeticException {
    if (b == 0) {
        throw ArithmeticException("division by zero");
    }
    return a / b;
}

fn safe(): i32 {
    try {
        return try divide(10, 0);     // la propagation ou la capture se voit ici
    } catch e: ArithmeticException {
        return -1;
    }
}
```
Justification DX : `throws` se cherche (`grep throws`), `!` ne se cherche pas (A4). `try expr`
marque le site de la faille : une relecture localise l'échec sans lire la signature de
la fonction appelée (A37). Le compilateur reçoit l'information exacte : à chaque
`try` correspond une propagation ou une capture ; un appel faillible sans `try`
est une erreur (E0005 renommé en « appel faillible non marqué »). Coût : un mot de plus
sur chaque appel faillible. C'est le prix de la lisibilité, et il est payé par la
relecture plutôt que par l'écriture.

Note d'honnêteté : la mémoire de projet « Error model » enregistre que `throws` a été
retiré et que `!` est la forme retenue, par décision de l'utilisateur. Je propose de la
rouvrir pour une raison précise (greppabilité et ambiguïté avec `!=`). Si la décision est
maintenue, `!` peut rester, mais le `try expr` sur le site d'appel reste recommandé.

### c.4 Têtes de contrôle parenthésées

Avant :
```axle
if (x > 0) { ... }
while (i < n) { ... }
for (idx of 0..n) { ... }
match x { 0 => ..., _ => ... }
```
Après :
```axle
if (x > 0) { ... }
while (i < n) { ... }
for (idx in 0..n) { ... }
match (x) { 0 => ..., _ => ... }
```
Justification : une seule règle pour toutes les têtes. Le `{` suit toujours une `)`,
ce qui rend le littéral `S { … }` et le bloc distincts sans règle de position.
`in` remplace `of` (A31) : la forme est celle que l'IA produit déjà.
Le compilateur n'a plus besoin de la règle de position (`classes-and-structs.md`,
« Those braces are a literal because of where they are ») : l'analyse est plus simple.

### c.5 Receveur marqué à l'appel

Avant (`examples/tetris/src/model/game.axle`, ligne 70/49) : `self.spawnPiece();`,
`game.step();`, `board.setCell(...)` — aucune marque, et `spawnPiece` mute `self`.
Après :
```axle
mut self.spawnPiece();      // dans le corps d'une méthode mutante
mut game.step();            // l'appelant écrit la mutation
own game.finish();          // consomme le receveur
game.describe();            // lecture seule : pas de marque
```
Justification : l'argument `mut sb` est déjà marqué (`render.axle`, ligne 67). Étendre la
même règle au receveur supprime A11 : une ligne qui modifie un objet le dit. Le
compilateur reçoit le contrat au site, et refuse un `mut` sur un receveur qui ne mute
rien (E0281 étendu).
Coût : un mot par appel mutant. Une IA qui ne marque pas reçoit une erreur nommée
(« écriture par `game.step()` : écrire `mut game.step()` »), ce qui se corrige sans
contexte supplémentaire.

### c.6 Fonction sans receveur : `static fn` partout

Avant : `static fn` dans une classe, `fn new` dans une structure, `fn unit` dans un enum (A1).
Après :
```axle
class Account {
    static fn open(owner: string): Account { ... }
}
struct Money {
    static fn of(units: i64): Money { ... }
}
enum Shape {
    Circle(r: f64),
    static fn unit(): Shape { return Shape::Circle(1.0); }
}
```
Justification : un seul mot pour « pas de receveur », dans les trois formes. Un LLM qui
écrit une structure et une classe écrit la même chose.
Le compilateur : un `static fn` est une fonction appelée par `Type::nom`, aucun `self`.
Un `static` absent sur une fonction sans receveur est une erreur (cohérence).

### c.7 Constructeurs : `new` pour les classes seulement, littéral pour les structures

Avant : `new Box(1)` (classe) et `Point { x: 1 }` (structure) — déjà différents, mais le
verbe `new` apparaît aussi dans `new T[n]`, `new unzeroed`, `share new`.
Après :
```axle
let b = new Box(1);            // classe : identité, allocation
let p = Point { x: 1, y: 2 };  // structure : valeur
let xs = new i32[n];           // tableau de taille n
let s = Shared::new(Cell(42)); // partagé : verbe remplacé par une fonction de type
```
Justification : `new` signale « une allocation avec identité ou tas », un mot à retenir.
`share new` devient `Shared::new`, qui suit la convention `Type::fonction`, la même
que `Money::of`. Le mot `unzeroed` devient un argument nommé de `new` si l'on en a besoin
(`new i8[n](uninit)`), pas un mot-clé de position.
Le compilateur : `new` marque une allocation dont le tier est décidé par l'analyse ; le
littéral marque une valeur. Un `new` sur une structure est refusé.

### c.8 Tableaux : `T[]` seulement pour le tas, `[…]` littéral explicite

Avant : `let xs : i32[] = [1, 2, 3];` (A29).
Après :
```axle
let fixed: i32[3] = [1, 2, 3];        // taille connue, pile ou dans la structure
let grown: i32[] = new i32[]{1, 2, 3}; // tas, allocation visible
```
Justification : la forme `T[]` ne désigne que le tas ; le littéral qui alloue est écrit
avec `new`. Une IA voit le coût dans la ligne. La forme `[…]` seule désigne un tableau
de taille fixe.
Le compilateur reçoit l'information de tier sans analyser le littéral.

### c.9 Visibilité : une règle par défaut, deux marques

Avant : cinq rangs (`pub`, `pub(crate)`, `pub(file)`, `pub(derived)`, rien), deux défauts
(A26).
Après :
```axle
class Account {
    owner: string            // privé à la classe
    pub balance: i64         // visible partout où Account est visible
    pub(crate) tag: string   // visible dans la crate
}
struct Vec2 {
    pub x: f64               // une structure : chaque champ se déclare
    pub y: f64
}
```
Justification : un seul défaut (« privé au type ») pour classes et structures ; `pub` pour
la visibilité, `pub(crate)` pour la crate. Les rangs `pub(file)` et `pub(derived)` sont
retirés : un fichier est un module, et le dérivé se déclare avec `extends`. Coût : écrire
`pub` sur les champs des structures, ce qui est une dépense assumée (on écrit une fois,
on lit plus souvent).

### c.10 Valeur par défaut et surcharge au lieu des suffixes

Avant : `sb.appendI32(x)`, `sb.append(s)` (A19) ; pas de valeur par défaut de paramètre.
Après :
```axle
fn append(mut self, text: string): void { ... }
fn append(mut self, value: i32): void { ... }
fn append(mut self, value: i64, width: i32 = 0): void { ... }   // défaut constant
```
Justification : la surcharge existe déjà pour les constructeurs ; l'étendre aux méthodes
supprime les suffixes. Les défauts constants reprennent la règle E0760 des structures
(`docs/internal/language/declarations.md`, « Default values on parameters ... not implemented » :
la règle est déjà écrite).
Le compilateur résout la surcharge par arité puis par type (règle des constructeurs,
E0774 en cas d'ambiguïté).

### c.11 Égalité, ordre, hachage : des traits, pas des noms

Avant : `@derive(Eq, Ord, Hashable, ToString, Clone)` → `equals`, `compareTo`, `hashCode`,
`toString`, `clone` ; `==` appelle `equals` (A18).
Après :
```axle
@derive(Eq, Ord, Hash, Show, Clone)
struct Money {
    cents: i64
}
// synthétise : impl Eq { fn eq(self, other: Money): bool }
//              impl Ord { fn cmp(self, other: Money): i32 }
//              impl Hash { fn hash(self): i64 }
//              impl Show { fn show(self): string }
//              impl Clone { fn clone(self): Money }

let same = a == b;      // ⇒ Eq.eq ; sans Eq dans l'en-tête : erreur nommée
let less = a < b;       // ⇒ Ord.cmp < 0
```
Justification : `==` a un contrat qui se lit dans l'en-tête (`implements Eq` ou
`@derive(Eq)`) et ne dépend pas d'un nom de méthode repris. `cmp` et `eq` sont
les noms que l'IA écrit déjà quand elle implémente un tri ou une égalité.
Le compilateur reçoit le trait comme preuve : `==` sans trait est refusé par le nom du
trait absent.

### c.12 Bornes : `where`, et plus de `when`

Avant : `fn top<T : Ord>(...)` et `when T : Bound { ... }` (A17).
Après :
```axle
fn top<T>(xs: T[], n: i32): T[] where T: Ord { ... }
class Cache<K, V> where K: Hash + Eq { ... }
```
Justification : `where` se place après la signature, se lit dans l'ordre (« ceci, à
condition que »), et se trouve par grep. Le `when` restreint un groupe de méthodes ; le
même effet s'obtient par une méthode avec `where` sur sa propre signature.
Le compilateur : le `where` est la seule source de bornes ; `when` disparaît.

### c.13 Lambdas et types de fonction : `|x| …` et `fn(T): R`

Avant : `(x : i32, y : i32) => x + y` ; type `(i32) => i32` (A3).
Après :
```axle
let add = |x: i32, y: i32| x + y;
let makeAdder = fn(n: i32): fn(i32): i32 {
    return |x: i32| x + n;
};
```
Justification : les barres verticales ouvrent une lambda, comme en Rust, Ruby, Swift ;
`=>` redevient unique (bras de `match`). Les types de fonction se lisent `fn(T): R`
comme une signature, la même forme que la déclaration.
Le compilateur : la lambda est une valeur ; sa capture est le même contrat qu'aujourd'hui
(E0731, E0733, E0734).
Objection : `|` est déjà l'opérateur de bits et l'union de motifs. Une lambda ne se
trouve jamais dans une position d'opérande binaire sans parenthèses ; la règle est
simple à écrire (le `|` d'ouverture est en position de valeur).

### c.14 Attentes : `await`, `await … timeout`, `await all(…)`, pas de `.join()`

Avant : `t.join()` (Thread), `await t` (Future), `t.timeout(ms)`, `await all futures`,
`Async::all(futures)` (A14-A16).
Après :
```axle
let x: i32 = await t;                  // Future<T>, aussi Thread<T> (renvoie la valeur)
let y: i32 = await t timeout 50;       // throws TimeoutException, marqué dans la signature
let all: i32[] = await all(pending);   // un seul spelling
```
Justification : un seul verbe, `await`, pour toute poignée. La poignée dit ce qu'elle
porte ; le verbe ne change pas. `timeout` est une clause du verbe : le lecteur voit
que l'attente est bornée et que `TimeoutException` est levée (la signature la déclare).
Le compilateur : la clause `timeout` ajoute `TimeoutException` à l'ensemble levé de la
fonction ; sans `throws`, c'est une erreur nommée.
Objection : un `Thread` qui renvoie une valeur doit exister (aujourd'hui `t.join()` ne
renvoie rien, et `Thread` ne porte pas de résultat). Il faut un `Thread<T>` ou une
forme `await t` qui rend `void`.

### c.15 Affichage : `print`, `println`, `eprint`, pas de `Console::`

Avant : `println`, `Console::println`, `Console::flush()`, `print` (A7).
Après :
```axle
println("total ${total}");
print(text);
eprintln("erreur");
stdout.flush();        // le flux est une valeur de la bibliothèque
```
Justification : une seule forme pour écrire sur la sortie standard. Le flux est un objet,
la fonction libre écrit par défaut. Coût : `Console::flush()` devient `stdout.flush()`.

### c.16 Chaînes : une graphie, une forme multi-lignes

Avant : `"..."` et `` `...` `` (A6).
Après :
```axle
let a = "hello ${name}";
let b = """
    first line
    second line
    """;
```
Justification : une seule littérale simple, un seul moyen pour les lignes multiples. La
forme `"""` a un indent retiré par le formateur (règle de la marge de fermeture).
Le compilateur reçoit une chaîne par token, et son interpolation est une expression
analysée dans la portée du site (inchangé).

### c.17 Chiffres magiques : caractères, pas codes

Avant : `if (k == 113 || k == 81)` (A20) ; `119 | 87 => Command::Up`.
Après :
```axle
if (k == 'q' || k == 'Q') { running = false; }
return match (k) {
    'w' | 'W' => Command::Up,
    's' | 'S' => Command::Down,
    _ => Command::Idle,
};
```
Justification : un caractère se lit. Le compilateur a déjà les littéraux `char` et les
plages `'a'..='z'` (`enums-and-matching.md`).

### c.18 Attributs : `@nom(clé: valeur)` et identifiants nus

Avant : `@vectorize(width: 4)`, `@link(symbol = "write")`, `@target(os = windows)`,
`@upsert("probe")` (A2, A22).
Après :
```axle
@vectorize(width: 8) for (i in 0..n) { ... }
@link("write") extern "C" fn cWrite(fd: i32, buf: ptr<i8>, n: i64): i64;
@target(os: windows) fn platformTag(): string { ... }
@upsert(probe) fn find(self, key: K): i64;
```
Justification : un seul format d'argument pour tous les attributs : `clé: valeur` nommé,
ou un argument positionnel, ou un identifiant nu. `=` n'est plus utilisé dans les
attributs ; `:` a un sens (A2). `@upsert(probe)` est un identifiant contrôlé, pas une chaîne.
Le compilateur reçoit le contrat : chaque attribut connu a sa liste de clés, et un
attribut inconnu ou une clé inconnue est une erreur nommée (E0011 étendu).

### c.19 Modules : chemins canoniques, vérifiés à la ligne `use`

Avant : `use std::math;` (stem), `use crate::...` non vérifié, `super::` en attente (A5).
Après :
```axle
use std::numeric::math;             // chemin complet, pas de stem
use std::collections::{ArrayList, HashMap};
use crate::model::money::Money;     // vérifié à la ligne use, comme std
```
Justification : un chemin écrit est un chemin vérifié, quelle que soit la racine. Un LLM
ne doit pas deviner une liste de stems. `super::` est retiré : `crate::` suffit.
Le compilateur : un seul résolveur. Le `use` refuse un nom inexistant à sa ligne (E0756
étendu à `crate::`).
Coût : écrire `std::numeric::math` plutôt que `std::math`. C'est une dépense.

### c.20 Enums : payload nommé, motif positionnel ou nommé

Avant :
```axle
enum Shape { Circle(i32), Rect(i32, i32), Empty }
match s { Shape::Rect(w, h) => w * h, ... }
```
Après :
```axle
enum Shape {
    Circle(radius: i32),
    Rect(w: i32, h: i32),
    Empty,
}
match (s) {
    Shape::Circle(radius) => radius * radius,
    Shape::Rect { w, h } => w * h,
    Shape::Empty => 0,
}
```
Justification : un champ d'enum a un nom, comme dans un diagnostic ; le motif
positionnel `Shape::Rect(w, h)` reste, le motif nommé `{ w, h }` est la forme de la
structure. L'IA peut écrire l'un ou l'autre selon la lisibilité, sans changer de contrat.
Le compilateur reçoit le nom du champ dans le type de l'enum : la correspondance est
vérifiée par nom et par position.

### c.21 Erreurs qui ont une seule cause, un code, une correction

Avant : E0001 pour vingt causes (A23).
Après : un code par cause, et une sortie machine avec un champ `fix` stable :
```text
E0031  bras non exhaustif : variante Shape::Empty absente   fix: ajouter `Shape::Empty => …`
E0032  bras dupliqué : littéral 3 déjà couvert              fix: supprimer le bras
E0033  bras inatteignable après `_`                          fix: déplacer ou supprimer
E0034  conversion flottant → entier implicite                fix: `as i32` ou `.round()`
```
Justification : une IA relit le code, lit l'erreur, applique le `fix`. Le code ne se
négocie pas.
Le compilateur : chaque diagnostic est produit par une seule règle, dont le `fix` est une
forme écrite par la règle. Coût : un travail de catalogue, pas de changement sémantique.

### c.22 Propriété au site : `copy`, `own`, `mut`

Avant : `keep(copy a)`, `keep(own a)`, `keep(a)` refusé (E0794) ; `copy a` (A13).
Après : inchangé dans la forme. Le mot est conservé : il a un sens unique au site d'appel.
Justification : `copy`, `own`, `mut` sont les trois marques qui disent ce qui se passe à la
valeur ; leur nombre est limité et leur sens est fixe. Je ne les renomme pas.
Le compilateur : la marque est la preuve du transfert (la règle E0794/E0795/E0798 s'appuie
dessus).

### c.23 Destructeurs : `drop` une seule fois

Avant : `drop()` (méthode) et `drop x;` (instruction) (A28).
Après :
```axle
class Lock {
    fn deinit(own self) { ... }     // destructeur : nom unique
}
let l = new Lock();
drop l;                              // instruction : relâche tôt
```
Justification : le destructeur est nommé `deinit` (le nom n'est pas réservé à l'instruction).
L'instruction `drop x;` reste : c'est un mot d'instruction, pas un nom de méthode.
Le compilateur : `deinit` est le seul nom de destructeur ; `drop` est la seule instruction de
relâche anticipée.

### c.24 Affectation sans nom : `_ = expr;`

Avant : `let _ = self.moveBy(-1, 0);` (A10).
Après : `_ = self.moveBy(-1, 0);`
Justification : une instruction qui écarte une valeur n'introduit pas de nom.

### c.25 Tuples nommés : le nom fait partie du type

Avant : `(w: i32, h: i32)` et `(i32, i32)` sont le même type (A34).
Après :
```axle
fn clientSize(): (w: i32, h: i32) { return (1280, 720); }
let s = clientSize();
let area = s.w * s.h;             // nom nommé
let bare: (i32, i32) = s;          // erreur : les noms sont dans le type
```
Justification : un nom dans le type est un contrat qui se relit. Un tuple sans nom
reste assignable à un tuple nommé ? Non : c'est une décision explicite ; l'écriture
`let b: (i32, i32) = s;` est refusée, et `(s.0, s.1)` est la forme positionnelle.
Objection : cette décision casse la souplesse que l'auteur a voulue (A34). Je la
retiens parce qu'elle supprime un piège : un nom qui ne contraint rien ressemble à un
contrat.

### c.26 Conversions : `as` lossless, `T.from`, `T.exact`, sans `narrowChecked`

Avant : cinq formes (A35).
Après :
```axle
let n: i64 = small;              // élargissement sans perte : implicite
let t: i8 = big as i8;           // troncature explicite : le mot le dit
let c: i8 | null = i8.from(big); // échec représenté
let e: i8 = i8.exact(big);       // échec = arrêt nommé
```
`narrowChecked<T>(x)` est retiré : `T.exact` fait la même chose et se lit sur le type cible.
Justification : une conversion se lit sur la cible, et la forme `T.method` est la seule.
Le compilateur reçoit la politique de conversion à chaque site.

### c.27 Types génériques de tableau et d'entier borné : pas de confusion avec `<`

Avant : `i32<0..28>` ; `a < b` avec `i32` à gauche (la règle est écrite dans `types.md`).
Après : `i32 in 0..=27` pour une fenêtre, dans un type alias : `type Day = i32 in 0..=27;`
Justification : la fenêtre a son propre mot, `in`, comme dans la boucle. Le chevron ne
désigne plus à la fois la généricité et la fenêtre.
Coût : mot à retenir ; réutilise `in`, donc pas de nouveau concept.
Objection : la forme `i32<0..28>` est acceptée depuis longtemps dans la base ; le
changement est à peser.

### c.28 Boucles : `for (x in xs)`, pas `of`

Avant : `for (idx of 0..n)`, `for (v of xs)`, `for (i of 0..=n)` (A31).
Après :
```axle
for (i in 0..n) { ... }
for (v in xs) { ... }
for (i in 0..=n) { ... }
```
Justification : `in` est la forme que l'IA écrit déjà. Un seul mot pour la boucle.

### c.29 Une seule forme de choix pour une valeur : `match`, plus `if` d'expression

Avant : `cond ? a : b` et `match` (A32).
Après : `match (cond) { true => a, false => b }` ; le ternaire est retiré.
Justification : la maison préfère `match` pour les booléens (mémoire de projet, préférence
confirmée) ; garder deux formes pour le même choix ne sert pas la lecture.
Objection : le ternaire est court, et les IA le produisent souvent. Je le retire parce que
le `match` booléen est la forme de référence du projet, et que le choix est une question
de style global.

---

## (d) Table de cohérence (ce qui est écrit pareil partout)

| Concept | Forme unique proposée | Aujourd'hui |
|---|---|---|
| annotation de type | `nom: Type` | `nom : Type` (partout) — inchangé en sens, normalisé |
| héritage / implémentation | `extends` / `implements` | `:` (classe, enum, trait, exception) |
| fonction sans receveur | `static fn` | `static fn` (classe), `fn` (struct, enum) |
| appel qui écrit un argument | `f(mut x)` | `f(mut x)` (inchangé) |
| appel qui écrit le receveur | `mut x.m()` | rien (A11) |
| appel qui consomme | `own x` / `own x.m()` | `f(own x)` ; `x.m()` sans marque |
| propagation d'erreur | `try f()` | `f();` implicite |
| attendre une tâche | `await h` | `await h` (Future), `h.join()` (Thread) |
| attendre avec délai | `await h timeout ms` | `h.timeout(ms)` |
| attendre plusieurs | `await all(xs)` | `await all xs`, `Async::all(xs)` |
| bras de correspondance | `=>` | `=>` (inchangé) |
| lambda | `\|x\| e` | `(x : T) => e` |
| type de fonction | `fn(T): R` | `(T) => R` |
| tête de contrôle | `if (c) {`, `match (x) {`, `for (x in xs)` | `if (c)`, `match x`, `for (x of xs)` |
| boucle | `in` | `of` |
| chaîne | `"..."` et `"""..."""` | `"..."` et `` `...` `` |
| affichage | `print`, `println`, `eprint` | + `Console::println` |
| borne générique | `where T: B` | `<T : B>` et `when T : B {}` |
| dérivation | `@derive(Eq, Ord, Hash, Show, Clone)` ⇒ `eq`, `cmp`, `hash`, `show`, `clone` | `equals`, `compareTo`, `hashCode`, `toString`, `clone` |
| attribut | `@nom(clé: valeur)` ou `@nom(identifiant)` | `(k: v)` et `(k = v)` et `("chaîne")` |
| rôle `@upsert` | identifiant | chaîne |
| visibilité | `pub`, `pub(crate)`, défaut privé au type | 5 rangs, 2 défauts |
| littéral de structure | `Point { x: 1 }` | inchangé |
| construction de classe | `new Box(1)` | inchangé |
| partage | `Shared::new(v)` | `share new v` |
| destructeur | `deinit(own self)` ; `drop x;` | `drop()` ; `drop x;` |
| écart de valeur | `_ = e;` | `let _ = e;` |
| tuple nommé | le nom est dans le type | le nom est une aide de lecture |
| conversion | `as` (sans perte), `T.from`, `T.exact` | + `narrowChecked<T>(x)` |
| fenêtre entière | `i32 in 0..=27` | `i32<0..=27>` |
| module | chemin complet, vérifié au `use` | stems courts, `crate::` non vérifié, `super::` |
| code d'erreur | un par cause | E0001 pour une vingtaine |

---

## (e) Ce que je SUPPRIME, ce que j'AJOUTE

### Supprime

- `Console::println`, `Console::flush` : remplacés par `print`, `println`, `stdout`.
- Les chaînes en backtick : une seule graphie, plus la forme `"""` multi-lignes.
- `let` au niveau fichier (synonyme de `const`) : `const` seul.
- `pub(file)` et `pub(derived)` : un fichier est un module ; le dérivé se déclare par `extends`.
- Les rangs de visibilité par forme (deux défauts) : un défaut unique.
- `when T : B { }` : remplacé par `where`.
- `Async::all`, `await all xs` (une seule forme), `t.join()`, `t.timeout(ms)`.
- `narrowChecked<T>` : remplacé par `T.exact`.
- `cond ? a : b` : remplacé par `match` booléen.
- `of` dans les boucles : remplacé par `in`.
- `dyn` (déjà retiré, à garder retiré).
- `super::` : remplacé par `crate::`.
- Les suffixes de fonction (`appendI32`) : remplacés par la surcharge.
- `share new` : remplacé par `Shared::new`.
- `let _ = e;` : remplacé par `_ = e;`.
- `fn new` dans une structure : `static fn` est la forme unique.
- Les noms repris `equals`, `compareTo`, `hashCode` : remplacés par `eq`, `cmp`, `hash`.
- Les codes E0001 multiples : un code par cause.
- Les stems courts de modules (`std::math`) : chemin complet.
- Les tables `[…]` qui allouent sans `new` : `new` explicite pour le tas.

### Ajoute

- `throws` dans la signature et `try expr` au site d'appel.
- `extends` et `implements`.
- `static fn` uniforme.
- Le receveur marqué à l'appel : `mut x.m()`, `own x.m()`.
- `where` pour les bornes.
- `|x| e` pour les lambdas, `fn(T): R` pour les types.
- `await h timeout ms`.
- `deinit` comme nom unique de destructeur.
- `_ = e;`.
- Caractères dans les motifs de touches (déjà présents, à généraliser).
- Attributs `@nom(clé: valeur)`, identifiants nus pour les rôles.
- Surcharge de méthodes et défauts constants de paramètres.
- Tuples dont le nom est dans le type.
- Une sortie d'erreur machine avec un champ `fix` stable.
- `Shared::new`.
- `Type::method` pour toute fonction statique, y compris la conversion (`i8::from`) et les constantes.

---

## (f) Risques, objections, ce qui coûte cher

1. **Migration.** Tous les exemples (`examples/snake`, `tetris`, `mario`, `donut-shell`),
   les 2318 `tests/samples/compile_pass` et les 797 `tests/samples/compile_fail` (chiffres
   de l'agent d'exploration) encodent la syntaxe actuelle. Changer `of` → `in`, `: ` → `:`,
   `Console::` → rien, `!` → `throws` est un passage mécanique mais coûteux à relire. Il
   faut un outil de migration, et le formateur `axle_fmt` (`docs/internal/fmt/`) doit
   produire la forme nouvelle, sinon chaque auteur refait le travail.
2. **Rouvrir `throws` contre une décision.** La mémoire de projet enregistre le retrait de
   `throws` et le choix de `!` comme décision de l'utilisateur. Je propose la réouverture
   pour une raison précise (greppabilité, séparation de `!=`). Si la décision tient, il
   faut garder `!` et ne retenir que `try expr` au site d'appel, qui reste la proposition
   la plus utile pour la relecture.
3. **Receveur marqué (c.5).** Le risque est une fatigue d'écriture : chaque appel mutant
   porte un mot. Le gain est que tout appel mutant se voit. Je pense que le gain l'emporte
   pour un LLM, mais c'est une décision de style à arbitrer.
4. **Visibilité par défaut privée pour les structures (c.9).** Les structures deviennent
   plus verbeuses (`pub x`), et l'exemple `Vec2 { x, y }` de la documentation actuelle
   (`declarations.md`) n'est plus lisible sans `pub`. Le bénéfice est un seul défaut.
5. **`==` tiré de `Eq` (c.11).** Un `==` refusé sans `Eq` est une régression pour les
   auteurs qui comptaient sur `equals` nu. Il faut un message nommé qui propose
   `@derive(Eq)`.
6. **Tuples nommés contraints (c.25).** L'auteur perd la souplesse de passer un tuple
   nommé à un type positionnel. Je pense qu'il faut le trancher ; je ne suis pas sûr.
7. **Coût d'implémentation.** Les changements sémantiques (E0004 selon le type, `==`
   tiré d'un trait, `where` à la place de `when`, surcharge des méthodes, `try` au site
   d'appel) touchent le parseur, l'analyse et le formateur. La règle « sema décide,
   codegen transcrit » tient : aucun de ces changements ne demande de décider en
   codegen, mais la vérification de `try` au site (E0005 renommé) demande un passage
   d'analyse dédié, et le verbe `await` unique suppose que `Thread` porte un résultat.
8. **`extends` / `implements` (c.2).** Le mot `implements` est nouveau et s'ajoute à
   `impl`. Il faut décider si `impl Trait for Type` reste la seule forme pour les types
   étrangers et `implements` pour les types de la crate : c'est deux formes pour deux
   cas, à défendre.
9. **`fn(T): R` et `|x| e` (c.13).** La barre `|` est déjà une opération binaire. La
   règle d'ouverture par position est simple, mais elle demande un test de parseur
   dédié.
10. **`_ = e;` et `drop`.** Peu coûteux, mais il faut un test de refus de `let _` qui
    ne soit pas un simple grep.
11. **La règle « un symbole, un sens » contre le sucre.** Le ternaire, la surcharge
    de `[…]` et les littéraux sans suffixe sont des sucres qui ont été choisis pour
    l'écriture. Les retirer alourdit l'écriture humaine. Je les retire parce que la
    lecture par une IA compte davantage ; c'est un arbitrage.
12. **Ce que je ne sais pas.** Je n'ai pas vérifié l'implémentation de chaque règle
    proposée (par exemple la faisabilité d'un `try expr` qui s'intègre à `drop_insertion`).
    Les coûts sont estimés à partir de la documentation lue, pas du code.

---

## (g) Top 10 des changements par ordre d'impact

1. **Marquer le site de faille : `try expr` et `throws` (c.3).** La relecture localise
   l'échec sans lire la signature appelée. Impact : très élevé pour la relecture.
2. **Marquer le receveur mutant à l'appel : `mut x.m()` (c.5).** Supprime A11, le
   risque le plus dangereux.
3. **Un symbole, un sens pour `:` : `extends` et `implements` (c.2).** Supprime A2.
4. **`==` tiré du trait `Eq`, noms de méthodes fixés par le trait (c.11).** Supprime A18,
   le contrat caché.
5. **Têtes de contrôle parenthésées et `in` (c.4, c.28).** Une règle pour les
   parenthèses et une forme de boucle familière.
6. **Un code d'erreur par cause, avec un `fix` machine (c.21).** Supprime A23 ; permet
   à une IA de corriger sans contexte.
7. **`static fn` uniforme (c.6) et surcharge plutôt que suffixes (c.10).** Supprime A1 et A19.
8. **Un seul verbe pour les poignées : `await` (c.14).** Supprime A14-A16.
9. **Chemins de module complets et vérifiés au `use` (c.19).** Supprime A5 et A46.
10. **Une graphie par concept (c.1, c.15, c.16, c.18, c.26).** Chaînes, affichage,
    attributs, conversions, casse des noms. Ces changements sont petits et massifs.

---

## Les trois points sur lesquels les autres experts se tromperont

1. **Ils garderont `!` pour les erreurs parce que la décision est écrite.** La
   décision est enregistrée et elle a un coût réel pour la relecture : `!` et `!=`
   partagent un caractère, et `throws` se cherche. Je propose de la rouvrir, mais le
   minimum à défendre reste `try expr` au site d'appel, qui ne dépend pas du mot.
2. **Ils traiteront `mut` au receveur comme une question de style.** C'est une question
   de sûreté de lecture : un appel qui modifie un objet doit le montrer, sinon la
   relecture manque la mutation. L'argument a déjà été admis pour les arguments ; le
   receveur est la même chose.
3. **Ils prendront le ternaire, la surcharge des littéraux et les stems de modules pour
   des commodités à garder.** Ce sont des commodités pour l'auteur, et elles coûtent à
   la relecture : une IA ne peut pas deviner un stem ou une règle de littéral sans
   charger un autre fichier. La règle de la lentille est que ce qui ne se lit pas sur la
   ligne n'est pas une commodité.
