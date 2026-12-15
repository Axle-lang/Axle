# Axle — vision de syntaxe : modélisation des données et du comportement

Expert 08 sur 10. Lentille : **modéliser un domaine métier proprement** — types, classes,
structs, enums à charge utile, `match` et motifs, traits, `@derive`, génériques, nullable,
tuples, littéraux, constructeurs, champs, méthodes statiques, égalité, déstructuration,
inférence. Les autres volets (mémoire, concurrence, FFI, SIMD) sont traités ici seulement
quand ils déforment la modélisation.

Toutes les citations de fichiers ont été relues. Les chemins sont relatifs à la racine du dépôt
`/home/matteo/RustroverProjects/axle`. Les noms courts (`game.axle`, `hashmap.axle`,
`http.axle`, `arraylist.axle`) désignent les fichiers de l'annexe, qui donne leur chemin complet.
Quand une affirmation porte sur un comportement, elle renvoie à la page ou au fichier qui le dit.

---

## (a) Audit de l'existant

### a.1 Ce qui est bon, et à garder

Ces choix sont corrects et je ne les remets pas en cause :

- **Exhaustivité réelle.** `docs/public/language/enums.md` (section « Exhaustive `match` »)
  et `docs/public/language/pattern-matching.md` (section « Exhaustiveness — the rule ») font
  de l'enum fermé un vrai outil de modélisation : ajouter un variant casse chaque `match` qui
  l'ignore. C'est le meilleur argument du langage pour la lentille « données ».
- **Enum à charge utile inline.** `enums.md` : `Shape::Rect(4, 5)`, `match` qui déstructure.
  Pas d'allocation, valeur pure.
- **Bornes prouvées dans le type.** `docs/public/language/tour.md` L242-300 : `i32<0..28>`
  est une contrainte que le compilateur prouve (E0820), pas une vérification à l'exécution.
  C'est l'exemple même d'une information donnée au compilateur par la syntaxe.
- **`struct` = valeur, `class` = identité**, dit noir sur blanc dans `tour.md` L1087-1105
  (tableau comparatif). Le lecteur sait ce qu'il écrit.
- **Littéral de struct avec défauts et `..base`** (`tour.md` L994-1029) : `Material { shine: 1.0 }`,
  `Opts { }`. Lisible, à la place d'un constructeur à arguments positionnels.
- **Arm arrow unique `=>`** (`tour.md` L564, `north-star.md` L28) : `match`, `match type`
  et lambda partagent le même symbole.
- **`match type T`** (`generics-and-traits.md` L314-363) : un switch de type à la compilation,
  avec `unsupported "msg"` qui transforme un type refusé en erreur au site d'instanciation.
- **Le receveur explicite** (`self`, `mut self`, `own self`) : `north-star.md` L29.
  Il est verbeux, mais il dit au lecteur ce que la méthode fait de l'objet.

### a.2 Incohérences, avec citations

**I-1. `::` ou `.` pour l'accès statique : la règle annoncée n'est pas tenue.**
`tour.md` L728-733 dit : « Static and namespace access uses `::`, never `.` ... spelling a
static member with `.` is rejected (E0027) ». Or la même page écrit
`let a : i8 | null = i8.from(200);` (L765), `i8.clamp(200)` (L767), `i32.MIN` / `i32.MAX`
(L781), et `i8.exact(n)` (L769). Ce sont des fonctions statiques sur le nom d'un
type primitif, lues avec `.`. `enums.md` L114 écrit `Level::from(6 as i8)` avec `::`.
Le même concept (« fonction sur un type ») porte deux sigles.

**I-2. `C::m(args)` atteint une méthode d'instance et fabrique un objet caché.**
`tests/samples/compile_fail/oop/static_shadowed_by_instance_method.axle` (commentaire
d'en-tête) dit que `C::get(1)` « desugars to `(new C()).get(1)` ». La stdlib réelle en
dépend : `crates/5-stdlib/axle_stdlib/axle/net/http.axle` L19-28 écrit
`HttpClient::get(url).body()`, et L137 `get` est `pub fn get(mut self, url : string)`,
donc une méthode d'instance. Un appel qui a l'air statique alloue un objet, appelle un
constructeur sans argument, puis appelle la méthode. Le lecteur ne voit pas l'allocation.
La règle « `::` pour le statique, `.` pour l'instance » est fausse dans l'implémentation.

**I-3. Trois constructions pour un objet, et une seule est lisible pour un débutant.**
- `new Point(1, 2)` pour une classe (`oop.md` L26-50).
- `Point { x: 1, y: 2 }` pour une struct (`tour.md` L893).
- `Point { x: 1, y: 2 }` pour une classe est refusé en E0741
  (`tests/samples/compile_fail/oop/brace_init_on_class.axle`, en-tête : « Brace-initialisation
  ... is struct-only syntax »).
La même écriture a deux sens selon le type. Le compilateur le refuse, mais le lecteur doit
connaître la déclaration pour savoir laquelle il lit.

**I-4. Constructeur de classe : quatre lignes de plomberie par classe.**
`examples/mario/src/entities/enemies.axle` L12-29 : cinq champs `pub(crate)` déclarés, puis
un `constructor()` qui écrit `self.ex = new i32[m];` et ainsi de suite. `examples/snake/src/model/game.axle`
L24-36 : même motif (`pub(crate) snake : Snake;`, puis `self.snake = new Snake(...)`,
`self.score = 0;`, `self.over = false;`). Le modèle est répété à chaque classe, et rien ne
garantit que la liste des champs et celle des affectations restent d'accord.

**I-5. Structs : `copy`, `own`, `mut`, `let`, `var`, et quatre codes d'erreur pour un même problème.**
`docs/public/memory/structs-copy-and-own.md` L20-23 : `let b = a;` sur une struct qui
contient un tableau est refusé (E0794). `tour.md` L349-359 : `var it = items[0]; it.tag = 7;`
est refusé (E0799), et il faut `var mine = copy items[0];`. `tour.md` L332-347 : le même
`let` gèle une struct et ne gèle pas un objet. `tour.md` L1245-1247 et
`tests/samples/compile_pass/ownership/call_site_grants_mirror_the_parameter.axle` L57-88 :
l'appelant écrit `reset(mut p)`, `keepCounter(own c)`, `read(p)`, et les refus E0795/E0798
couvrent les combinaisons. Un débutant doit apprendre quatre gestes différents pour passer
une valeur. La règle « le type dit ce qu'il est » (valeur ou identité) n'est pas au bon endroit :
elle est dans les mots de l'appel.

**I-6. Égalité : `struct` refusé sans `@derive(Eq)`, tuples et tableaux refusés sans rien.**
`tour.md` L698-704 : `==` sur une struct, une enum à charge utile ou une classe sans `equals`
est refusé (E0761). Le même tableau de refus couvre les tuples, `T[N]`, les vecteurs SIMD
et les fonctions. Une struct de deux `i32` est une valeur pure dont l'égalité est évidente ;
l'exiger en annotation est une friction sans information. Le tuple `(1, 2) == (1, 2)` n'est
pas écrivable, alors que c'est la définition même d'un tuple.

**I-7. Enums à charge utile positionnelle.**
`enums.md` L161 et L166-168 : `Shape::Rect(w, h) => w * h`. L'ordre des champs n'est porté
que par l'ordre des parenthèses. Un `Rect(h, w)` écrit à la place de `Rect(w, h)` compile
et calcule la bonne aire par hasard, ou la mauvaise sans erreur. `enums.md` L189 refuse la
struct comme charge utile (E0001) : on doit donc passer par des scalaires ou par une classe,
alors qu'une struct de données est précisément ce qu'une charge utile contient.

**I-8. Pas de déstructuration par nom sur les structs de valeur.**
`pattern-matching.md` L518 : `Name { field: … }` sur une struct de valeur est refusé (E0776).
« Read the fields directly: `if (p.x == 0)` ». Or les motifs de classe fonctionnent
(`pattern-matching.md` L298-315). La restriction est une limite d'implémentation présentée
comme une règle de langage : le lecteur doit savoir que « struct » et « class » ne se
déstructurent pas pareil.

**I-9. Exhaustivité qui ne descend pas dans les motifs imbriqués.**
`pattern-matching.md` L455-457 : « Nested patterns are refutable for the same reason:
`Outer { inner: Inner { … } }` carries an inner pattern the compiler does not descend into,
so a `_` stays required. » Et L521 : la même chose est listée comme limite. Un
`match` sur `Msg::Req(Method::Get)`, `Msg::Req(Method::Post)`, `Msg::Ack` exige donc un
`_` que l'enum fermé rendait inutile. Le « rôle de l'enum » (être le checklist du compilateur)
s'arrête au premier niveau de motif.

**I-10. Or-pattern qui ne peut pas lier.**
`tour.md` L180-183 et `pattern-matching.md` L279-282 : `Some(x) | None` est refusé
(E0001) parce que la branche `None` laisserait `x` non initialisé. Le cas utile, « deux
variantes portent le même champ de même type », est refusé pour la même raison. Il n'y a
aucune façon de dire « ces deux variantes ont un `r` de type `f64` » dans un seul bras.

**I-11. Trois façons de satisfaire une borne, dont une invisible.**
`generics-and-traits.md` L245-262 : (1) `: Trait` dans l'en-tête, (2) `impl Trait for T` au
module, (3) **conformance structurelle** : la classe possède les méthodes sans nommer le
trait, le compilateur accepte. Le lecteur ne voit nulle part que `Counter` est un
`Iterator`. Il faut un `E0606` pour rattraper le cas des défauts. Deux relations de
conformité pour une même chose, dont une seule se lit.

**I-12. `:` a quatre sens dans une seule déclaration.**
- Type d'un champ et d'un paramètre : `x : i32` (`tour.md` L44).
- Liste de traits : `class Game : World` (`game.axle` L24).
- Base de type énuméré : `enum Level as i8 : Area` (`enums.md` L411-412).
- Nommage d'argument : `Texture::checker(size: 128, ...)` (`tour.md` L1329).
- Et `catch e : IOException` (`tour.md` L1405) pour une clause de capture.
Le même symbole signifie « a pour type », « implémente », « est une base » (une base est
`extends` ailleurs, voir E0033), et « nomme un argument ». Le compilateur refuse la mauvaise
forme (`class_in_the_implemented_list.axle`, E0033), mais le lecteur doit l'apprendre.

**I-13. `|` porte quatre sens, `,` et `|` ne sont pas d'accord entre les clauses d'erreur.**
- Union de types : `Box | null` (`tour.md` L441).
- Or-pattern : `1 | 3 | 5` (`pattern-matching.md` L271).
- Union de capture : `catch e : IOException | ParseException` (`tour.md` L1498).
- Opérateur bit à bit : `a | b` (`tour.md` L674).
Et dans la même page d'erreurs, la liste de la signature est séparée par des virgules :
`fn risky() : void ! FileNotFoundException, IOException, ParseException` (`tour.md` L1489).
`tests/samples/compile_pass/concurrency/async_four_worlds.axle` L26 écrit
`! IOException, IllegalArgumentException` et L72 `catch e : IOException | IllegalArgumentException`.
Un ensemble d'erreurs s'écrit donc avec `,` dans la signature et `|` dans la capture. C'est
la même idée (« l'un de ces types »), deux symboles.

**I-14. `!` porte trois sens.** L'ensemble d'erreurs `: i32 ! ArithmeticException`
(`tour.md` L1395), la négation `!x`, et le test de type `x !is f64` (`tour.md` L725-726,
`tests/samples/pending_features/codegen_incomplete/type_operations.axle` L9). Le symbole
`!` seul ne se lit pas sans contexte.

**I-15. `<` `>` portent les génériques, les fenêtres d'entiers et les tableaux de futures.**
`Box<i32>` (`generics-and-traits.md` L140), `i32<0..28>` (`tour.md` L248), `Future<i32>[24]`
(`async_four_worlds.axle` L57). Le parseur doit même spéculer sur `>>` (cf.
`docs/internal/frontend/README.md` L64-69 : « a generic `>>` »). Ce n'est pas une
incohérence en soi, mais le lecteur ne voit pas à quelle famille un `<` appartient.

**I-16. Trois manières de nommer un argument dans une annotation.**
- `@vectorize(width: 4)` (`tour.md` L1784, `annotations.md`).
- `@link(symbol = "write")` (`tour.md` L1742, `concept-index`).
- `@upsert("insert")` (`src/hashmap.axle` L183, `concept-index` L108 `@upsert("probe" | ...)`).
- `@layout(packed)` (`concept-index` L107) : un mot nu.
Une annotation prend donc `key: value`, `key = value`, une chaîne, ou un mot nu, selon sa
famille. Il n'y a pas de grammaire d'annotation.

**I-17. Une conversion de type est un appel sur le nom du type, un enum est un appel sur `::`.**
Voir I-1. Plus fin : `i8.from(100) ?? 0` rend `i8 | null`, `Level::from(6 as i8) ?? Level::Lo`
rend `Level | null`. Même forme, nom de fonction identique, deux sigles de statique.

**I-18. Deux enums qui recopient les mêmes variants, reliés à la main.**
`examples/tetris/src/model/tetromino.axle` L10-18 déclare `enum PieceKind { I, O, T, S, Z, J, L }`,
puis L25-34 `enum Color as i32 { Empty, I, O, T, S, Z, J, L }`. Deux fonctions écrites à la main
relient les deux : `colorOf(code)` (L50-61, un `match` de 8 bras sur un `i32`) et
`pieceColor(kind)` (L118-128, un `match` de 7 bras). Le même mapping est redit à chaque nouveau
variant. Le langage n'a aucun moyen d'exprimer « cette enum a les mêmes cas que celle-là ».

**I-19. Un fichier d'exemple évite les opérateurs bit à bit que la page de langue enseigne.**
`tetromino.axle` L3-4 : « Bits are read with plain integer arithmetic — `(mask / pow2(b)) % 2`
— so no bitwise operators are needed. » `tour.md` L674 présente `& | ^ ~ << >> >>>`. Le
commentaire est un contournement dont la cause (l'exemple est antérieur, ou l'opérateur est
peu sûr) n'est pas écrite. Un débutant lit deux conseils contradictoires.

**I-20. Trois façons de dire « une valeur selon une condition ».**
- `cond ? a : b` (`tour.md` L676-681, L719 : `let level : i32 = lum > 0.5 ? 7 : 3;`).
- `match c { true => A, false => B }` (`tour.md` L710-713 et la préférence de la maison).
- `if` en instruction seulement : « an `if` is a statement, so there is no `let x = if …`
  form » (`tour.md` L681-683).
Le ternaire et le `match` sur `bool` font le même travail. La règle de style de la maison
(le `match` sur `bool` est préféré au `if`/`else`) donne un chemin ; le `?:` en est un
second.

**I-21. `static` sur un champ duplique `const`.**
`tour.md` L1149-1151 : `pub static MAX_OVERDRAFT : i64 = 500;` dans une classe, alors que le
fichier a `const MAX_LINES : i32 = 1000;` (`tour.md` L362). Les deux sont des constantes à
initialiseur constant, lues une fois par utilisation (`tour.md` L1183-1190). Une seule des
deux formes suffit ; le mot `static` n'est plus nécessaire à un champ.

**I-22. `exception` est une classe qui porte un mot de plus, et `throw` d'elle s'écrit sans `new`.**
`tour.md` L1460-1475 : `exception NotFound { path : string, ... }` ; `throw NotFound(path);`
(L1475). Ailleurs, une classe s'instancie avec `new`. Le lecteur apprend deux constructions
pour un objet, et la seule qui ne porte pas `new` est celle qui lève l'exception.

**I-23. Visibilité : le défaut dépend de la forme de la déclaration.**
`tour.md` L1132-1136 : « A class hides its state behind its methods, so an unmarked class
member belongs to that class. A struct *is* its state, so its unmarked members are open. »
Un champ sans marqueur est privé dans une classe et public dans une struct. C'est justifié,
mais c'est une règle que l'on doit savoir pour lire une déclaration qu'on n'a pas écrite.

**I-24. Déclarations de champs : `;` ou `,`, au choix.**
`tour.md` L87-89 : « Fields are separated by `;` (or `,`, which the parser also accepts). »
Les exemples ont les deux : `class Holder { r : string, }` (`tour.md` L1070-1072) et
`pub value : i32,` (`pattern-matching.md` L373). Le séparateur de champs d'un type n'est pas
le même que celui d'un littéral (`,`), et la règle est « les deux ».

**I-25. Trois formes de bras de `match`, selon la position.**
Un bras d'expression se termine par une virgule (`tour.md` L504-508). Un bras de
statement a un bloc et pas de virgule : `pattern-matching.md` L82-86, `1 => { println("one"); }`
suivi de `2 => ...` sans séparateur. Le lecteur ne sait pas s'il doit écrire la virgule.

**I-26. Un nom court pour un motif, un nom long pour la construction.**
`pattern-matching.md` L360-361 : « A variant may be named bare — `Circle(r)` or `Empty`
without the `Shape::` prefix ». Construction : `enums.md` L44-45 « reaching a variant always
goes through `::` ». Le motif accepte le nom nu, la construction l'interdit.

**I-27. Constante locale écrite comme une constante de fichier.**
`tour.md` L362 déclare `const MAX_LINES : i32 = 1000;` au niveau du fichier. Dans la stdlib,
`hashmap.axle` L220 écrit `let FAST_GROWTH_LIMIT : i64 = 65536;` à l'intérieur d'une méthode,
avec la majuscule d'une constante. Le lecteur voit une constante nommée comme telle, mais
c'est une variable locale liée par `let`. La forme du nom ne dit pas la portée.

**I-28. Un littéral n'a pas toujours le type qu'il reçoit.**
`tour.md` L221-223 : « A literal takes the type of whatever it flows into ». Or
`src/hashmap.axle` L71 écrit `let ctrlEmpty : i8 = -128 as i8;`. Le `as i8` est présent
parce que `128` seul ne tient pas dans `i8`, et le signe est appliqué après. La règle
documentée n'explique pas ce cas. Soit c'est une exception non écrite pour le signe moins,
soit c'est une habitude ancienne. Dans les deux cas le lecteur est trompé.

**I-29. Un littéral entier et un littéral flottant ne sont pas traités pareil.**
`tour.md` L221-226 : pas de suffixe, le type vient du contexte. Pour les motifs,
`pattern-matching.md` L516 : « Float literal in pattern position (`1.5 => …`) — not parsed ».
Un motif flottant est refusé, un littéral flottant dans une expression ne l'est pas.

**I-30. Le mot `drop` a deux sens.** `drop()` est le destructeur d'une classe
(`concept-index` L38), et `drop x;` est une instruction qui libère (`concept-index` L74).
Les deux relâchent une valeur, mais l'un est un membre et l'autre un mot-clé d'instruction.
`docs/internal/frontend/README.md` L55-56 le déclare réservé. Ce n'est pas faux, c'est
inattendu pour un lecteur qui connaît `drop` comme nom de méthode.

**I-31. Un défaut de `match` impose un `_` sur tout type ouvert, et un bind sur un `bool` est
exhaustif sans `_`.** Ce n'est pas une incohérence, c'est un acquis. Il vaut d'être dit :
`pattern-matching.md` L430 : « `bool` ... Both `true` and `false` appear ». Un `match` sur un
`i32` sans `_` n'est pas exhaustif. Cela se lit bien ; le point faible reste I-9.

**I-32. Trois mots pour « charger une valeur dans une fonction » : `own`, `copy`, et le
passage nu.** Voir I-5. Ajout : `own` est réservé au préfixe de paramètre
(`docs/internal/frontend/README.md` L57-58), mais `own a` est aussi une expression
(`tour.md` L917). Le même mot a une grammaire de paramètre et une grammaire d'expression,
et le parseur le distingue par le jeton, pas par le sens.

**I-33. Pas de modèle pour les tables.** Le document `tour.md` n'a aucun littéral de map.
La stdlib en a une (`HashMap<K, V>`), construite par `put`. Pour une donnée de configuration
(une table de noms vers des valeurs), le code écrit une suite d'appels à `put`. Un littéral
de table existe dans presque tous les langages que les lecteurs connaissent.

**I-34. `static` sur une méthode, `pub` sur une méthode, `pub` avant `static`.** L'ordre
`pub static fn` (`tour.md` L1169) et `pub static MAX : i64 = 500` (L1151) est cohérent entre
eux, mais il faut un `pub` pour qu'une méthode statique soit appelable depuis une autre classe
du même fichier (`tour.md` L1121-1126). C'est une règle de visibilité qui se découvre à
l'erreur.

**I-35. Le nom d'une fonction interne : `__floorLog2`, `__growTo`, `__rehashInto`.**
`arraylist.axle` L42 et `hashmap.axle` L224 : un préfixe `__` marque l'interne.
`_` est le joker de motif (`tour.md` L1294), et `__` n'est pas une convention documentée
dans `docs/public/`. Le lecteur ne sait pas si `__x` est privé, réservé ou une erreur.

**I-36. Mélange camelCase et snake_case dans les noms de builtins.** `hashmap.axle`
L227 `hash_key(key)`, L249 `cttz_i32(matchMask)`, `ctlz_i32`, à côté de `panicMsg`,
`i64ToString`, `f64ToString` (camelCase) et `i8x16.splat(...)`. Les builtins de bas niveau sont
en snake_case, la stdlib en camelCase. La stdlib en Axle ne suit pas une seule convention.

**I-37. Trois formes de liste de variants.** `enum Color { Red, Green, Blue }` (virgules),
`enum Slot { Empty, Full(Node) }` (une ligne), et `enum Level as i8 { Lo = 5, Mid, Hi = 10, }`
(virgule finale). Pas un problème. Mais `arraylist.axle` L33-36 écrit `enum Sort { Up, Down, }`
sur plusieurs lignes, et `tetromino.axle` L10-18 `enum PieceKind { I, O, ... }` aussi. Le
style est cohérent ; ce qui ne l'est pas, c'est la différence entre une enum et une struct
(voir I-24).

**I-38. Une fonction générique avec le type répété.** `tour.md` L1440 et
`generics-and-traits.md` L140 écrivent `let intBox : Box<i32> = new Box<i32>(42);` : le type
est dit deux fois. Le constructeur porte déjà les arguments. L'inférence existe pour les
fonctions libres (`id(42)`, `generics-and-traits.md` L110), elle n'existe pas pour `new`.

**I-39. `await` dans une expression arithmétique exige des parenthèses.**
`async_four_worlds.axle` L64 : `ok = ok + (await clients[j]);`. Les parenthèses sont
nécessaires pour que `await` ne soit pas lu comme un préfixe qui avale le reste.
`await` est un opérateur préfixe de faible priorité, donc son rôle est ambigu à l'écriture.

**I-40. Le même mot pour un type, une valeur de type, et un test de type.** `is`
(`tour.md` L725-726 : « `is` / `!is` tests a runtime type »), `match type T`
(`generics-and-traits.md` L314-325), `as` (conversion numérique et déclaration
de type d'enum : `enum Level as i8`, `enums.md` L62). Un test de type à l'exécution, un
switch de type à la compilation, une conversion, et un type de base déclaré : quatre
usages d'un même mot ou de deux mots proches.

---

**I-41. Une doc de stdlib décrit une boucle que le langage n'a pas.**
`crates/5-stdlib/axle_stdlib/axle/text/csv.axle` L4-9, dans le commentaire d'en-tête :
`for (let i : i32 = 0; i < n; i = i + 1) { println(csvField(line, i)); }`. Cette forme
n'existe pas dans `tour.md` (la boucle s'écrit `for (i of 0..n)` ou `while`), et elle
réassigne un `let`, ce que E0004 refuse. Le texte de doc est donc un exemple faux, lu comme
une référence par qui apprend le langage depuis la stdlib.

**I-42. Une même conversion existe comme fonction libre et comme méthode.**
- Texte vers entier : `parseI64(s)` (fonction `extern`, `axle/text/text.axle` L311) et
  `s.toI64()` (méthode, même fichier L366). Les deux lèvent `ParseException`.
- Nombre vers texte : `text::f64ToString(2.0)` (`tour.md` L1690) et `idx.toString()`
  (`tour.md` L515). Le lecteur doit savoir laquelle est la « vraie ».
- Ce cas recoupe I-17 : la règle « une fonction du type, un membre sur la valeur » devrait
  désigner une seule forme par conversion.

**I-43. Un ensemble d'erreurs se propage par chaque couche, sans réduction.**
Dans `scratch.axle`, `csvField` lève `IndexOutOfBoundsException` (vérifiée, comme le dit
`csv.axle` L26 et son usage). Chaque fonction qui l'appelle doit l'écrire dans sa signature
(E0005 sinon) : `parseLine`, `parseChunk`, `parseAll` la répètent, avec `ParseError` en plus.
La règle est juste (rien ne tombe en silence, `tour.md` L1420-1423), mais elle force à
recopier l'ensemble à chaque niveau, et rien ne permet de dire « toutes les erreurs de cette
famille ». Le coût de lecture croît avec la profondeur de l'appel.

---

## (b) Principes directeurs (hiérarchisés)

1. **Un type dit ce qu'il est, une seule fois, dans son en-tête.** Identité ou valeur,
   héritage, conformité aux traits, visibilité par défaut : tout se lit dans la ligne de
   déclaration. Aucun geste d'appel ne doit répéter ce que le type a déjà dit (corrige I-5, I-23).

2. **Trois constructions, trois sens, aucun recouvrement.**
   `Nom(args)` appelle un constructeur et rend une identité (classe) ; `Nom { champ: v }`
   est un littéral de valeur (struct, variant nommé) ; `Nom::f(args)` est une fonction du
   type. Un `::` ne peut jamais atteindre une méthode d'instance (corrige I-2, I-3, I-17).

3. **Un fait se place dans le type, pas dans une annotation à chaîne.** Les bornes, les
   fenêtres, la nullabilité, les erreurs, la forme d'un enum sont dans la signature ou dans
   le nom du type. Une annotation ne reste que pour ce qui ne change pas le type : un indice de
   boucle, une liaison FFI, un réglage de float (corrige I-16).

4. **Un enum fermé est une somme, et l'exhaustivité descend dans les données.** Les
   variants portent des champs nommés, les motifs les déstructurent par nom, et le
   compilateur vérifie les motifs imbriqués et les or-motifs liant une valeur de même type
   (corrige I-7, I-9, I-10).

5. **Un symbole, un sens.** `:` = « a le type », `|` = « l'un de », `,` = « liste de »,
   `=>` = « devient ». `::` = « dans l'espace de ce type ou de ce module ». `.` = « sur cette
   valeur ». Chaque symbole garde son sens à chaque position (corrige I-1, I-12, I-13, I-14).

6. **La conformité aux traits s'écrit à un seul endroit.** Un type déclare ses traits dans
   son en-tête, ou par un `impl` hors du type s'il n'est pas à soi. Aucune relation structurelle
   silencieuse (corrige I-11).

7. **L'égalité suit la nature du type, sans annotation de confort.** Une struct, une enum
   et un tuple sont comparés champ à champ par défaut quand chaque champ l'est. Une classe a
   une identité, sauf `@derive(Eq)` (corrige I-6).

8. **Ce qui peut être déduit ne se répète pas.** Les arguments génériques viennent du
   constructeur ; un champ de classe vient de l'en-tête primaire ; une enum miroir peut
   reprendre les variants d'une autre (corrige I-4, I-18, I-38).

9. **Une seule grammaire par famille de syntaxe.** Une annotation a un argument
   `clé: valeur` ou un mot nu, jamais un `=`. Un séparateur de déclaration est le même partout.
   Un bras de `match` suit la même règle de virgule en expression et en instruction
   (corrige I-16, I-24, I-25).

10. **Le compilateur ne dit jamais « non » sans dire comment dire « oui ».** Chaque refus
    (E0741, E0761, E0776) doit nommer la forme écrivable. Une limite d'implémentation est
    écrite comme telle, pas comme une règle de langage (corrige I-8, I-29).

---

## (c) La syntaxe proposée, construction par construction

Chaque section : **avant** (la syntaxe actuelle, citée), **après** (la proposition),
**justification DX**, **ce que cela dit au compilateur**.

Le fichier `scratch.axle` (même dossier) exerce l'ensemble de ces formes dans un programme réel.

### c.1 Classe à constructeur primaire

**Avant** (`docs/public/recipes/oop.md` L28-50 et `tour.md` L96-100) :
```axle
class Point {
    x : f64;
    y : f64;
    constructor(x : f64, y : f64) {
        self.x = x;
        self.y = y;
    }
}
```

**Après** :
```axle
class Point(x : f64, y : f64) {
    pub fn distanceTo(self, other : Point) : f64 {
        let dx = self.x - other.x;
        let dy = self.y - other.y;
        return (dx * dx + dy * dy).sqrt();
    }
}

class Texture(pub px : i32) {
    constructor(name : string) : Texture(name.length) { }   // constructeur secondaire
}
```

Un champ déclaré dans la parenthèse de l'en-tête est un champ, un paramètre et une
affectation à la fois. Le modèle de I-4 disparaît : on ne peut plus oublier une affectation,
puisque le champ n'existe que par son paramètre.

- **DX écriture** : trois lignes au lieu de neuf, aucune liste à synchroniser.
- **DX lecture** : la forme du type est visible en une ligne.
- **Compilateur** : chaque champ primaire est assigné par construction. La règle E0740
  (« champ de type référence non assigné ») n'a plus lieu d'être pour ces champs. Le
  constructeur secondaire garde la liberté de la forme actuelle et doit appeler le primaire
  (`: Texture(...)`), ce qui rend le chemin unique.
- **Modifieurs** : `pub`, `readonly`, `pub(file)` s'écrivent devant le paramètre, comme
  pour un champ. Une valeur par défaut est `balance : i64 = 0` dans l'en-tête.

### c.2 Séparateur unique dans les déclarations de type

**Avant** : `;` dans une classe (`tour.md` L87-89), `,` qui marche aussi (I-24), `,` dans
les variants et les littéraux.

**Après** : dans toute déclaration de type (classe, struct, enum, trait, champs d'un
variant), **une virgule** sépare les membres et une virgule finale est permise. Le `;` ne
sert qu'aux instructions. Une déclaration de champ s'écrit :
```axle
pub struct Ledger {
    name : string,
    entries : Entry[],
}
```

- **DX** : un seul réflexe pour le lecteur. La virgule est déjà celle des littéraux.
- **Compilateur** : le parseur n'a plus à accepter deux séparateurs.

### c.3 Struct : visibilité dans l'en-tête, égalité structurelle

**Avant** (`tour.md` L1132-1136 et L1087-1105) : une struct n'a pas de `pub` par défaut,
une classe a un défaut privé. `==` sur une struct demande `@derive(Eq)` (E0761).

**Après** :
```axle
pub struct Money {          // champs publics : hérités de l'en-tête
    cents : i64,
    currency : Currency,
}

struct Span {               // champs privés au module de la struct
    start : i64,
    end : i64,
}

fn main() : i32 {
    let a = Money { cents: 250, currency: Currency::Eur };
    let b = Money { cents: 250, currency: Currency::Eur };
    return match a == b {         // vrai : égalité structurelle, pas d'annotation
        true  => 0,
        false => 1,
    };
}
```

- **Règle** : `pub struct` rend tous les champs publics ; `pub(crate) struct` pareil à
  l'échelle du crate. Une struct sans marqueur d'en-tête a ses champs à la portée du module.
  Le défaut suit le type, pas chaque champ.
- **Égalité** : `==` est champ à champ quand chaque champ est comparable. `@derive(Eq)` ne
  reste utile que pour une classe, et pour nommer une égalité personnalisée.
- **Compilateur** : l'égalité est une propriété calculée sur les champs, donc aucune
  annotation n'est à vérifier. E0761 ne se déclenche plus que sur une classe sans `equals`
  ou sur un champ non comparable, avec le nom du champ dans le message.

### c.4 Constructions : `new`, `{}`, `::`, et rien d'autre

**Avant** : `new C(args)` pour une classe, `S { }` pour une struct, `C::m(args)` qui
peut atteindre une méthode d'instance (I-2), `i8.from` et `Level::from` (I-1).

**Après** :
```axle
let order = new Order(id, lines);         // identité : une classe
let money = Money { cents: 0, currency: Currency::Eur };   // valeur
let level = Level::from(6 as i8) ?? Level::Lo;    // fonction du type
let lo = i32::MIN;                        // constante du type primitif
let b = i8::from(200);                    // conversion sur le type primitif
let r = HttpClient::request(url).get();   // fonction statique, puis instance
```

Règle : `Type::nom` n'atteint que les membres **statiques**. Un appel `Type::instance(...)`
est refusé avec un message qui écrit la forme à `.` (`(new C()).m()` devient une écriture
explicite). Ce que la stdlib écrit aujourd'hui (`HttpClient::get(url)`) devient
`static fn get(url : string)` déclaré, ou la forme chaînée.

- **DX écriture** : une seule question à se poser, « est-ce du type ou de la valeur ? ».
- **DX lecture** : un `::` ne cache plus d'allocation.
- **Compilateur** : la résolution de `::` est un seul chemin (membre statique), la
  désugaration silencieuse de I-2 disparaît.

### c.5 Construction générique avec inférence

**Avant** (`generics-and-traits.md` L140-141) : `let intBox : Box<i32> = new Box<i32>(42);`.

**Après** :
```axle
let intBox = new Box(42);                  // T = i32, inféré de l'argument
let names : Box<string> = new Box("hi");   // le type annoté confirme
let empty = new Ring<Entry>(8);            // non déductible : turbofish de type
```

Règle : les arguments de type d'un `new` se déduisent des arguments du constructeur, comme
pour une fonction libre (`id(42)`, déjà en place). L'argument de type s'écrit quand il ne
peut pas se déduire (`new Ring<Entry>(8)`).

- **DX** : le type n'est plus dit deux fois. Le turbofish reste pour le cas où il est
  nécessaire, et ce cas-là se reconnaît à l'erreur.
- **Compilateur** : déduction sur les arguments du constructeur, avec le même message E0603
  qu'aujourd'hui quand rien ne contraint `T`.

### c.6 Enum à variants nommés, charge utile struct permise

**Avant** (`enums.md` L135-164) :
```axle
enum Shape {
    Circle(i32),
    Rect(i32, i32),
    Empty,
}
let s : Shape = Shape::Rect(4, 5);
match s { Shape::Rect(w, h) => w * h, ... }
```

**Après** :
```axle
enum Shape {
    Circle { radius : i32 },
    Rect { w : i32, h : i32 },
    Empty,
}

let s = Shape::Rect { w: 4, h: 5 };
let area = match s {
    Shape::Circle { radius } => radius * radius * 3,
    Shape::Rect { w, h }     => w * h,
    Shape::Empty             => 0,
};
```

La charge utile est toujours nommée. Le champ d'un variant a le même littéral et le même
motif qu'un champ de struct. Une charge utile peut être une struct de valeur (une struct
sans objet ni tableau, copiée champ à champ), sinon E0001 avec le nom de ce qui gêne.

- **DX** : `Rect(h, w)` n'est plus écrivable en silence (I-7). Le motif a les noms du
  constructeur, donc on peut réordonner sans risque.
- **Compilateur** : la taille inline est le maximum des charges utiles, comme aujourd'hui.
  Une struct en charge utile hérite de la règle de copie de struct : pas de tableau, pas
  d'objet dans la charge sauf à passer par `Shared<T>`.
- **Coût** : plus de caractères à écrire. C'est le prix de la lisibilité, et le motif
  `Shape::Rect { w, .. }` (reste d'un motif) absorbe l'essentiel de la répétition.

### c.7 Correspondance de motifs : struct, imbrication, or-motifs

**Avant** : `Name { field: … }` refusé sur une struct de valeur (E0776, I-8) ; motifs
imbriqués non descendus (I-9) ; or-motif qui ne lie rien (I-10).

**Après** :
```axle
let (dx, dy) = (p.x - q.x, p.y - q.y);

let verdict = match (order.state, order.retries) {
    (OrderState::Open, 0)            => "fresh",
    (OrderState::Open, _)            => "retrying",
    (OrderState::Closed(code), _)    => "closed:" + code.toString(),
};

match frame {
    Frame::Data { seq, .. } | Frame::Ping { seq } => record(seq),   // même nom, même type
    Frame::Close                                  => finish(),
}

match msg {
    Msg::Req(Method::Get)  => serveGet(),
    Msg::Req(Method::Post) => servePost(),
    Msg::Ack               => acknowledge(),
}   // exhaustif : aucun `_` requis
```

- **Motif de struct** : `Point { x: 0, y }` est permis sur une struct de valeur, avec la
  même grammaire que sur une classe. L'erreur E0776 devient un refus de l'implémentation,
  non un principe.
- **Tuple en motif** : un `match` sur `(a, b)` est permis. Les tuples se comparent
  champ à champ, et un motif de tuple le dit.
- **Or-motif liant** : permis quand chaque branche lie les mêmes noms, au même type.
  Sinon E0001 qui nomme la branche sans le nom.
- **Exhaustivité descendante** : le compilateur descend dans les variants imbriqués, les
  booléens et les nullables. Le `_` n'est exigé que si une branche reste ouverte.
- **Compilateur** : c'est une vérification de couverture par matrice de motifs (algorithme
  d'utilité). Le coût se paie à la compilation, pas à l'exécution.

### c.8 Conformité aux traits : un seul lieu

**Avant** (`generics-and-traits.md` L245-262) : trois façons, dont la structurelle.

**Après** :
```axle
trait Sink<T> {
    fn write(self, item : T) ! IOError;
    fn flush(self) : void { }            // défaut
}

class FileSink(path : string) : Sink<Entry> {
    pub fn write(self, item : Entry) ! IOError { /* ... */ }
}

impl Sink<Entry> for Buffer {            // type d'un autre crate
    fn write(self, item : Entry) ! IOError { /* ... */ }
}
```

Une relation de conformité s'écrit dans l'en-tête du type (type à soi) ou dans un `impl`
au module (type étranger). La conformité structurelle disparaît.

- **DX** : on lit `FileSink : Sink<Entry>` sans chercher. La liste des implémentations
  d'un trait est dans le code, pas dans le comportement.
- **Coût** : les programmes qui comptent sur la conformité structurelle devront ajouter une
  ligne. Les échantillons de `tests/samples/compile_pass/generics/bound_method_through_param*.axle`
  sont à vérifier avant de trancher ; je ne les ai pas relus.
- **Compilateur** : une seule table de conformité, pas deux chemins de dispatch à maintenir.

### c.9 Erreurs : un seul séparateur, `|` pour « l'un de »

**Avant** : `! IOException, IllegalArgumentException` dans la signature (`tour.md` L1489,
`async_four_worlds.axle` L26), `catch e : IOException | IllegalArgumentException` (L72).

**Après** :
```axle
fn load(path : string) : Ledger ! IOError | ParseError {
    try {
        return parse(read(path));
    } catch e : IOError | ParseError {
        log(e.message);
        throw e;
    }
}

class ParseError(line : i64, text : string) extends Exception(text) { }

fn fail(line : i64) : void ! ParseError {
    throw new ParseError(line, "unexpected token");
}
```

Règle : `|` est « l'un de » partout dans un type, une signature, une capture ou un motif.
`,` ne sert qu'aux listes d'éléments (paramètres, littéraux, variants). L'exception est
`class ... extends Exception(text)`, qui reprend la forme de l'appel de base.

- **DX** : une seule façon de dire « l'un de ». Le lecteur voit `|` et sait qu'il s'agit
  d'un choix.
- **Compilateur** : l'ensemble d'erreurs est une union ordonnée, la même que celle du
  `catch`. Plus besoin de traduire entre les deux formes.
- **Exceptions** : `exception` disparaît comme mot-clé (I-22). Une exception est une
  classe qui étend `Exception`. `throw` prend toujours une valeur construite par `new`.

### c.10 Syntaxe des annotations : une grammaire

**Avant** : `@vectorize(width: 4)`, `@link(symbol = "write")`, `@upsert("insert")`,
`@layout(packed)`, `@float(fast)`, `@inline(always)`, `@unroll(4)`, `@derive(Eq, Hashable)`.

**Après** :
```axle
@vectorize(width: 4)
for (i of 0..n) { out[i] = a[i] + b[i]; }

@link(symbol: "write")
extern "C" fn libc_write(fd : i32, buf : ptr<i8>, n : i64) : i64;

@upsert(insert)
pub fn put(mut self, key : K, value : V) : void { ... }

extern "C" packed struct Header {        // le layout est un attribut du type
    magic : u32,
    length : u16,
}

@derive(Hashable, ToString)
class Key(name : string) { }
```

Règle : une annotation a un nom, puis soit rien, soit une valeur positionnelle, soit des
paires `clé: valeur`. Une chaîne n'est jamais un argument de clé, seulement un nom de
symbole externe. Ce qui décrit un type passe dans l'en-tête de ce type (`packed`).

- **DX** : une seule grammaire à mémoriser. `packed` se lit sur la struct qu'il concerne.
- **Compilateur** : l'analyse d'annotation n'a plus qu'un chemin.

### c.11 Un seul moyen de choisir une valeur : `match`

**Avant** : `cond ? a : b` (`tour.md` L676, L719) et `match` sur `bool` (préféré).

**Après** : `?:` disparaît.
```axle
let level = match lum > 0.5 {
    true  => 7,
    false => 3,
};
```

Ce choix suit la préférence de la maison pour `match` sur `bool` au lieu de `if`/`else`.

- **DX** : une seule forme pour une valeur conditionnelle, et elle est exhaustive.
- **Compilateur** : un seul chemin pour la sélection d'une valeur.

### c.12 Constantes de classe : `const`, pas `static`

**Avant** (`tour.md` L1149-1151) : `pub static MAX_OVERDRAFT : i64 = 500;`.

**Après** :
```axle
class Account(pub owner : string) {
    pub const MAX_OVERDRAFT : i64 = 500;
    pub fn overdraftLimit(self) : i64 { return Account::MAX_OVERDRAFT; }
}
```

`static` reste pour les méthodes statiques (`pub static fn`). Un champ constant est
`const`, comme au niveau du fichier, avec lecture par `Type::NOM`.

- **DX** : `const` a le même sens partout. Un seul mot par concept.
- **Compilateur** : constante de classe et constante de fichier partagent une règle
  d'évaluation.

### c.13 Table de valeurs : un littéral `#{ clé => valeur }`

**Avant** : une table est une suite d'appels `put` (I-33).

**Après** :
```axle
let codes = #{ "ok" => 200, "not found" => 404, "teapot" => 418 };
let fallback = codes.get("ok") ?? 0;
```

Le `=>` lie une clé à une valeur, comme il lie un motif à un bras. Le `#{` évite
l'ambiguïté avec un bloc, comme le font d'autres langages. C'est une proposition, à valider
contre la grammaire des blocs (`tour.md` L1031-1035 : l'accolade de littéral n'est reconnue
qu'après une tête de construction).

### c.14 Structs de données : la même forme pour les littéraux et les motifs

Déjà couverts en c.3, c.6, c.7. La règle : un littéral `Nom { ... }` et un motif
`Nom { ... }` ont la même grammaire pour les champs, qu'il s'agisse d'une struct, d'une
classe (motif seulement) ou d'un variant nommé. `..` marque le reste, dans un motif comme
dans un littéral (`..dull` pour le littéral, `..` pour le motif).

### c.15 Un enum miroir qui réutilise les variants

**Avant** (`tetromino.axle` L10-18 et L25-34) : deux listes et deux `match` à la main.

**Après** :
```axle
enum PieceKind { I, O, T, S, Z, J, L }

enum Color as i32 from PieceKind {
    Empty = 0,
}
```

Le mot `from` (réservé aujourd'hui pour `E::from(raw)`) prend ici un autre sens dans
l'en-tête : « reprend les variants de ». Pour le mapping, un variant nommé identiquement est
reconnu ; les variants propres à l'enum cible sont listés. La conversion
`pieceColor(kind)` devient `Color::from(kind)`. Le `from` d'un enum à partir d'un nombre
(`Level::from(6 as i8)`, `enums.md` L114) reste, mais il est sous un nom distinct
(`Level::fromRaw`), pour que le même mot ne désigne pas deux conversions.

- **DX** : une seule source des variants. Une addition dans `PieceKind` est vue par
  `Color`.
- **Compilateur** : le mapping est une table dérivée de l'en-tête, pas une fonction à
  maintenir. L'exhaustivité est vérifiée sur les variants de la source.

### c.16 Mots-clés et contextes : ce qui reste, ce qui disparaît

- `let` / `var` : gardés. La règle « `let` gèle le nom, pas l'objet » (`tour.md` L332-347)
  est juste, mais le message d'erreur doit écrire la forme de recours (`var`, ou `copy`).
- `copy` / `own` / `mut` : gardés, mais leur règle d'appel est décrite dans c.17.
- `exception` : supprimé (c.9).
- `static` sur un champ : supprimé (c.12).
- `?:` : supprimé (c.11).
- `extends` / `:` : gardés, avec `extends` pour la base unique et `:` pour les traits,
  comme dans `north-star.md` L27. Le `:` des énums (`enum Level as i8 : Area`) reste,
  dans l'en-tête après le type de base.
- `constructor` : gardé. `drop()` (destructeur) gardé ; `drop x;` renommé `release x;`
  pour que le même mot ne soit pas méthode et instruction (I-30).

### c.17 Passage d'un struct à une fonction : une seule grammaire d'appel

**Avant** : `reset(mut p)`, `keepCounter(own c)`, `read(p)`, `drop x;` après un appel
(`tour.md` L1245-1247).

**Après** : on garde la grammaire, mais on supprime la moitié des cas refusés. Un
paramètre qui lit prend la valeur nue ; un paramètre `mut` ou `own` exige le mot à l'appel.
Le refus E0795 (« marqueur non réclamé ») et E0798 (« marqueur manquant ») se fondent en un
seul refus : « ce paramètre écrit / prend : écris `mut x` / `own x` ». Le numéro d'erreur
reste ; le message est le même.

- **DX** : le geste est dans l'appel, comme aujourd'hui, mais le refus n'a qu'une cause.
- **Compilateur** : une seule vérification au site d'appel, déjà faite aujourd'hui en
  deux branches.

---

## (d) Table de cohérence : ce qui s'écrit pareil partout

| Concept | Écriture | Partout où il apparaît |
|---|---|---|
| « est de type » | `nom : Type` | champ, paramètre, retour (`: T`), variable (`let x : T`), type de champ de variant |
| « implémente un trait / a une base » | `Nom : Trait` (dans l'en-tête), `extends Base` pour la base | classe, struct, enum, trait (super-traits), exception |
| « l'un de ces types » | `A \| B` | type union (`Box \| null`), or-motif, capture `catch`, ensemble d'erreurs `! A \| B` |
| « une liste de valeurs » | `,` | paramètres, arguments, littéraux, variants, membres de type, listes de motifs |
| « fonction du type » | `Type::nom(...)` | statique, constructeur de variant, conversion, constante `Type::NOM` |
| « sur cette valeur » | `valeur.nom` | méthode d'instance, champ, propriété (`s.length`) |
| « devient » | `=>` | bras de `match`, lambda, type de fonction `(A) => R` |
| « construit une identité » | `new Nom(args)` | classe, `Shared<T>` (`share new`) |
| « construit une valeur » | `Nom { champ: v }` | struct, variant nommé, `..base`, champ omis par défaut |
| « nomme un argument » | `nom: valeur` | appel, annotation (`@vectorize(width: 4)`, `@link(symbol: ...)`) |
| « déclare une constante » | `const NOM : T = v` | fichier, classe (`pub const`), jamais de `static` pour un champ |
| « choisit une valeur » | `match x { ... }` | tout, y compris sur `bool` ; `?:` supprimé |
| « variable qui peut changer » | `var` | local ; `let` par défaut |
| « valeur sans identité, copie » | `copy a` | struct avec tableau ou objet |
| « passe la responsabilité » | `own a` | variable, paramètre `own` ; même mot en expression et en paramètre |
| « écrit dans l'appelant » | `mut a` | paramètre `mut`, receveur `mut self` |
| « portée de visibilité » | `pub`, `pub(crate)`, `pub(file)`, `pub(derived)` | membre de classe, struct (héritée de l'en-tête), fonction, type |
| « attribut du type » | dans l'en-tête (`packed`) | struct extern, classe |
| « option d'une annotation » | `@nom(clé: valeur)` ou `@nom(mot)` ou `@nom` | toutes les annotations |
| « interroge un type à l'exécution » | `x is T` | objets et traits ; jamais sur un primitif (cf. `type_operations.axle`) |
| « switch de type à la compilation » | `match type T` | dans un générique seulement |
| « fenêtre prouvée » | `i32<0..28>` | slot ; jamais un type générique (`Box<T>`) |

Trois lignes de cette table demandent une précision :

- **`is` et les primitifs** : `x is i32` apparaît dans un échantillon en attente
  (`pending_features/codegen_incomplete/type_operations.axle`), et la page de langage ne le
  décrit que pour un objet. Tant que ce n'est pas tranché, la règle est : `is` pour les
  objets et les traits, `match type` pour les types génériques, rien pour les primitifs.
- **`as`** reste pour la conversion numérique avec troncature, et pour les enums vers leur
  nombre. Il ne sert plus à déclarer le type de base d'un enum : c'est `enum Level : i8`.
- **`[N]` et `[]`** : `T[N]` est un tableau de taille connue, `T[]` un tableau dynamique,
  `new T[n]` en alloue un. La forme est cohérente ; elle est seulement à documenter avec la
  même phrase partout.

---

## (e) Ce que je SUPPRIME, ce que j'AJOUTE

### e.1 Suppressions

| Supprimé | Remplacé par | Raison (lentille données) |
|---|---|---|
| Conformité structurelle aux bornes | `: Trait` ou `impl Trait for T` | une relation se lit à un seul endroit (I-11) |
| `C::m()` vers une méthode d'instance | fonction statique explicite | un appel de type n'alloue plus en silence (I-2) |
| Construction `Classe { ... }` (E0741) | `new Classe(...)` | déjà refusé, la règle est unique (I-3) |
| Constructeur écrit à la main pour les champs simples | constructeur primaire `class C(x : T)` | moins de plomberie, pas d'affectation oubliée (I-4) |
| `exception Nom { ... }` | `class Nom extends Exception(...)` | une seule forme de classe (I-22) |
| `static` sur un champ | `const` dans la classe | même mot que pour un fichier (I-21) |
| `cond ? a : b` | `match cond { true => a, false => b }` | une seule forme de valeur conditionnelle (I-20) |
| Charge utile positionnelle `Rect(i32, i32)` | charge utile nommée `Rect { w, h }` | l'ordre n'est plus porté par la parenthèse (I-7) |
| `enum Level as i8` pour le type de base | `enum Level : i8` (ou `as` réservé au cast) | un mot par usage (I-40) |
| `@link(symbol = "x")` | `@link(symbol: "x")` | une seule grammaire d'annotation (I-16) |
| `let x : i8 = -128 as i8` (cas de la stdlib) | `let x : i8 = -128;` si la règle des littéraux est étendue au signe | la règle documentée doit suffire (I-28) |
| `drop x;` (instruction) | `release x;` | un seul sens à `drop` (I-30) |

### e.2 Ajouts

| Ajouté | Forme | Justification |
|---|---|---|
| Constructeur primaire | `class C(x : T, pub y : U)` | I-4 |
| Variants nommés | `Rect { w : i32, h : i32 }` | I-7 |
| Motif de struct de valeur | `Point { x: 0, y }` | I-8 |
| Tuple en motif | `match (a, b) { (0, _) => ... }` | les tuples se comparent déjà par position ; le motif est sa suite naturelle |
| Or-motif qui lie | `Data { seq, .. } \| Ping { seq } => ...` | I-10 |
| Exhaustivité descendante | (pas de syntaxe, une vérification) | I-9 |
| Égalité structurelle par défaut | (pas de syntaxe, une règle) | I-6 |
| Inférence d'arguments de `new` | `new Box(42)` | I-38 |
| `pub struct` (visibilité d'en-tête) | `pub struct Money { ... }` | I-23 |
| Littéral de table | `#{ "ok" => 200 }` | I-33 |
| Enum miroir | `enum Color as i32 from PieceKind { Empty = 0 }` | I-18 |
| Séparateur unique | `,` dans toute déclaration de type | I-24 |
| Liste de bras en instruction avec virgule | `1 => { ... },` | I-25 (une seule règle) |
| Fonction de base | `extends Exception("...")` | I-22 |

### e.3 Ce qui ne change pas, et pourquoi je ne le touche pas

- `let` / `var` / `const` (fichier) — la distinction est juste.
- `struct` / `class` — la distinction valeur / identité est le meilleur choix du langage.
- `match` avec `=>` — décision ferme.
- `self` explicite — il dit le contrat (`self`, `mut self`, `own self`).
- `T | null` avec `?.`, `??`, `??=` — lisible, et le `?` est une fonction de l'union.
- `match type T` — singulier, précis, bien placé.
- `i32<0..28>` — un type qui porte une preuve : garder, même si `<>` est déjà pris.
- `Future<T>` / `spawn` / `async fn` / `await` — décision de concurrence, hors de ma lentille.

---

## (f) Risques, objections, ce qui coûte cher à implémenter

**R-1. Constructeur primaire et surcharge.** Une classe a plusieurs constructeurs
(`tour.md` L96-115 : `new Texture(128)` et `new Texture("hero")`). Le primaire doit rester
l'un des candidats, et E0774 (deux candidats acceptant le même argument) doit continuer à
s'appliquer. Coût : une règle de résolution en plus. Ce n'est pas une difficulté de fond,
mais c'est une règle de plus à documenter.

**R-2. Variants nommés et taille inline.** Le format `{ tag, storage }` est dimensionné sur
la plus grande charge utile (`enums.md` L166-168). Une struct en charge utile change la
taille et l'alignement : le calcul existe pour les scalaires, il faut l'étendre à une
struct. Coût : modéré, côté sema comme côté codegen (le layout est un fait stampé, à ne pas
recalculer en codegen).

**R-3. Exhaustivité descendante.** L'algorithme d'utilité (matrice de motifs) est standard
mais non trivial, et il doit rester total : une matrice trop grosse doit donner une réponse
(« trop complexe, ajoute `_` ») et non un dépassement. Coût : élevé à implémenter
correctement ; faible à l'exécution. Le plafond de profondeur de `MAX_PARSE_DEPTH`
(`docs/internal/frontend/README.md` L76-91) montre que le projet traite déjà les bornes de
récursion ; la même discipline s'applique.

**R-4. Or-motif qui lie.** Le typage des liaisons doit être identique sur chaque branche.
Une branche qui lie `r : f64` et une autre `r : i32` doit être refusée avec le nom des deux
types. Coût : faible si le message est précis.

**R-5. Suppression de la conformité structurelle.** C'est le plus gros changement de
compatibilité. Des programmes existants reposent dessus. Il faut mesurer le nombre
d'échantillons concernés avant de décider (je n'ai pas relu les échantillons
`bound_method_through_param*.axle` et ne peux pas l'affirmer). Le coût côté compilateur est
en réalité une économie : une seule table de conformité.

**R-6. `C::instance()` refusé.** `HttpClient::get(url)` est écrit dans la doc publique
(`http.axle` L23-24) et ses appelants sont à corriger. Coût : la doc et la stdlib, pas le
compilateur.

**R-7. Égalité structurelle implicite.** Une struct qui contient un `f64` a une égalité
qui échoue sur `NaN` : `NaN == NaN` est faux, donc l'égalité structurelle aussi. C'est
cohérent avec `==` sur `f64`, mais le lecteur doit le savoir. À écrire dans la page de
struct et dans le message de refus.

**R-8. `#{ ... }` et la grammaire des blocs.** L'accolade après `#` n'est pas ambiguë, mais
elle ajoute un jeton. Coût : parseur plus une ligne de grammaire, et un formateur à mettre à
jour.

**R-9. Séparateur unique `,`.** Les `;` de classe deviennent `,`. Les échantillons et la
stdlib écrivent les deux. Coût : une migration mécanique (formateur `axle_fmt` capable de la
faire). Risque : aucun changement de sémantique.

**R-10. `release` au lieu de `drop x;`.** Renommage d'un mot-clé utilisé dans les
échantillons de mémoire. Coût : une migration, et le lien avec la page
`docs/public/memory/memory.md` (section « Releasing by hand ») à réécrire.

**R-11. Une migration partielle est pire qu'aucune.** Si les constructeurs primaires
coexistent avec les anciens sans règle claire, on obtient trois formes pour une classe.
La proposition doit être livrée en une fois, avec la suppression des anciennes formes
dans le même changement.

**R-12. Les autres experts se tromperont sur `::`.** La tentation est de garder
`i8.from(200)` parce que « c'est une conversion, pas un membre statique ». Ce n'est pas
un argument : la règle écrite dit `::`, et E0027 refuse le `.` pour un membre statique.
Soit la règle est changée, soit la forme l'est.

---

**R-13. Ensembles d'erreurs qui se recopient (I-43).** La proposition la plus économe :
un ensemble peut nommer une classe de base, qui couvre toutes ses sous-classes, comme le fait
déjà la capture (`tour.md` L1483-1484 : « A `catch e : Base` clause matches `Base` and every
subclass »). `! IOError | ParseError` devient alors `! IOException | ParseError` quand les
erreurs de la famille ont une base commune. Coût : la vérification d'ensemble doit savoir
qu'un sous-type est couvert par sa base, ce qui est déjà le cas à la capture ; il n'y a pas
de nouveau mécanisme, seulement une règle de plus à appliquer au site de déclaration.

---

## (g) Top 10 des changements, par ordre d'impact

1. **Trois constructions, trois sens** : `new C(...)` pour une identité, `Nom { ... }` pour une
   valeur, `Type::f(...)` pour une fonction statique, et `::` n'atteint jamais une méthode
   d'instance (I-1, I-2, I-3, I-17).
2. **Constructeur primaire de classe** : `class Point(x : f64, y : f64)`, sans plomberie
   d'affectations (I-4, c.1).
3. **Variants nommés et charge utile struct** : `Rect { w, h }`, le même littéral et le même
   motif qu'une struct (I-7, c.6).
4. **Exhaustivité qui descend** dans les motifs imbriqués et les or-motifs qui lient une valeur
   de même type (I-9, I-10, c.7).
5. **Une seule façon de satisfaire un trait** : en-tête ou `impl`, la conformité structurelle
   disparaît (I-11, c.8).
6. **Égalité structurelle par défaut** pour struct, enum et tuple ; tableaux `T[N]` comparés
   champ à champ ; `@derive(Eq)` réservé aux classes (I-6, R-7).
7. **Un seul `|` pour « l'un de »**, dans les types, les signatures, les captures et les
   motifs ; `,` ne sert qu'aux listes (I-13, c.9).
8. **Une grammaire d'annotation** : `@nom(clé: valeur)`, un attribut de type dans son en-tête
   (`packed`) ; plus de `=` (I-16, c.10).
9. **Inférence des arguments de `new`** : `new Box(42)` (I-38, c.5).
10. **Retirer cinq doublons** : `exception` (classe), `static` sur un champ (`const`), `?:`
    (`match`), `drop x;` (`release x;`), et `Level::from` renommé quand il ne désigne pas une
    conversion depuis un nombre (I-21, I-22, I-20, I-30, c.11-c.16).

---

## Annexe : ce que j'ai lu

- `docs/public/language/tour.md` (intégralité), `enums.md`, `pattern-matching.md`,
  `generics-and-traits.md`, `concept-index.md`, `recipes/oop.md` (début),
  `vectorisation/annotations.md` (début), `memory/structs-copy-and-own.md` (début).
- `docs/internal/language.md`, `docs/internal/north-star.md`,
  `docs/internal/language/declarations.md` (début), `unimplemented.md`,
  `docs/internal/frontend/README.md`, `docs/internal/memory/README.md` (début),
  `docs/internal/errors/README.md` (début).
- Exemples : `examples/snake/src/model/game.axle`,
  `examples/tetris/src/model/tetromino.axle`, `examples/mario/src/entities/enemies.axle`.
- Stdlib Axle : `crates/5-stdlib/axle_stdlib/axle/collections/hashmap.axle` (début),
  `collections/arraylist.axle` (début), `net/http.axle` (début).
- Échantillons : `tests/samples/compile_pass/concurrency/async_four_worlds.axle`,
  `compile_pass/ownership/call_site_grants_mirror_the_parameter.axle`,
  `compile_fail/oop/brace_init_on_class.axle`,
  `compile_fail/oop/static_shadowed_by_instance_method.axle`,
  `compile_fail/oop/class_in_the_implemented_list.axle`,
  `pending_features/codegen_incomplete/type_operations.axle`.
- Listes : `tests/samples/compile_pass/*` (sous-dossiers `arrays`, `classes`, `generics`,
  `ownership`, `match_expr`, `ffi`, `concurrency`), `tests/samples/compile_fail/*` (30 dossiers),
  `tests/samples/pending_features/*` (`codegen_incomplete`, `local_imports`).

Le fichier `scratch.axle` n'a pas été compilé (interdit par la mission). Les noms de la
bibliothèque qu'il utilise (`csvField`, `csvFieldCount`, `toI64`, `ParseException`,
`IndexOutOfBoundsException`, `IOException`, `FileOutputStream`, `HashMap`, `ArrayList`) sont
ceux du dépôt ; `csvField` et `csvFieldCount` sont vérifiés dans `csv.axle`, les autres sont
lus dans la stdlib ou dans la doc. Toute la syntaxe du programme (constructeur primaire,
variants nommés, `pub struct`, `class X(...) extends Exception(...)`, `#{ }`, `Bucket::from`,
`release`, `when V : Describable`, `match type T`) est proposée et n'existe pas aujourd'hui.

Je n'ai pas relu : les échantillons `compile_pass/generics/bound_method_through_param*.axle`,
la plupart des pages stdlib, `docs/public/getting-started/*`, `docs/public/interop/ffi.md`.
Toute affirmation sur ces fichiers est donc une supposition à vérifier avant décision.
