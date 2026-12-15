# Axle : cohérence et orthogonalité de la syntaxe

Expert 05 (lentille : cohérence et orthogonalité). Périmètre : toute la surface
utilisateur d'Axle telle que documentée dans `docs/public/` et exercée par
`tests/samples/`, `examples/` et `crates/*/axle_stdlib/axle/`. Le programme cible
qui accompagne ce texte est `scratch.axle`, dans le même dossier.

Méthode. J'ai lu en entier `language/tour.md`, `language/generics-and-traits.md`,
`language/conventions.md`, `language/enums.md`, `language/pattern-matching.md`,
`language/concept-index.md`, `memory/memory.md`, les sections ownership de
`memory/shared.md`, `internal/language.md`, `internal/north-star.md`,
`internal/frontend/README.md`, `internal/errors/README.md`, `internal/memory/README.md`,
et une trentaine d'échantillons `compile_pass`, cinq `pending_features`, huit
`compile_fail`, quatre fichiers de `examples/` et sept fichiers stdlib en Axle.
Le reste des pages publiques (structs, erreurs détaillées, concurrence, FFI,
annotations, manifeste, CLI, recettes, stdlib, introduction) a été lu par quatre
lecteurs délégués, dont les rapports ont été recoupés à mes propres lectures.
Les citations de ces pages sont donc à vérifier à la ligne près si on les cite
hors de ce document.

Les comptages ci-dessous viennent de `git grep` sur `tests/samples/compile_pass`
et sur `docs/public`. Ils sont exacts à la date du dépôt.

---

## Partie A. Audit de l'existant

### A.1 Inventaire des formes

| Famille | Formes présentes aujourd'hui |
|---|---|
| Déclarations de niveau fichier | `fn`, `class`, `struct`, `enum`, `trait`, `impl Trait for T`, `exception`, `use`, `const`, `extern "C" fn`, `async fn` |
| Mots de membre | `constructor(...)`, `drop()` (sans `fn`), `fn m(self)`, `pub fn`, `static fn`, `pub static X : T = v`, `readonly`, `pub(file|crate|derived)`, `when T : B { ... }`, `fn Trait::m(self)` |
| Récepteur | `self`, `mut self`, `own self` |
| Paramètres | `x : T`, `mut x : T`, `own x : T`, `x : Shared<T>`, `_ : T` |
| Site d'appel | `f(x)`, `f(mut x)`, `f(own x)`, `f(copy x)`, `f(name: v)` |
| Verbes d'ownership (préfixe) | `own a`, `copy a`, `share x`, `share new C()`, `unshare s`, `downgrade s`, `upgrade w`, `drop x;` |
| Erreurs | `: R ! E1, E2`, `throw E(args)`, `try / catch e : T / finally`, `expr catch e { ... };`, `try (r : T = init) { }` |
| Concurrence | `spawn f(a)`, `await h`, `await all hs`, `Async::all(hs)`, `Async::sleep(ms)`, `sleep(ms)`, `h.timeout(ms)`, `h.isAlive()`, `h.join()`, `Thread::run(f, a)`, `Thread::create(f, a)` puis `t.run()`, `synchronized (x) { }` |
| Choix de valeur | `match x { p => e, }`, `c ? a : b`, `let x = match ...` |
| Types | `T[]`, `T[N]`, `T | null`, `i32<0..28>`, `(A, B)`, `(w: A, h: B)`, `(A) => R`, `extern "C" (A, B) => R`, `ptr<T>`, `ptr`, `Shared<T>`, `Weak<T>`, `Future<T>`, `Thread`, `Range<T>`, `Trait` nu, `f32x8` |
| Littéraux | `Point { x: 1 }`, `Point { x }`, `Point { x: 1, ..base }`, `S { }`, `[a, b]`, `T[N](v)`, `i32[4]` seul, `new T[n]`, `new unzeroed T[n]`, `"..."`, `` `...` ``, `'c'`, `0xFF`, `1_000` |
| Opérateurs | `+ - * / %`, comparaisons, `== != === !==`, `&& || !`, `& | ^ ~ << >> >>>`, compound `+= ... ??=`, `?.`, `??`, `as`, `is`, `!is`, `::`, `.`, `..`, `..=`, `=>` |
| Annotations | `@derive(...)`, `@vectorize`, `@vectorize(width: N)`, `@vectorize(disable)`, `@unroll(N)`, `@link(symbol = "x")`, `@float(fast)`, `@heat(cold)`, `@inline(always)`, `@layout(packed)`, `@upsert("probe")`, `@target(os = windows)` |
| FFI | `extern "C" fn f(...) : T;`, `extern "C" fn f(...) { ... }` (export), `extern "C" struct`, `extern "C" class`, `extern "C" from "lib" { }`, `unsafe { }`, `*p`, `&x[i]`, `x as ptr<T>`, `sizeof<T>()`, `offsetof(T, f)` |
| Contrôle | `if (c) { }`, `while (c) { }`, `do { } while (c);`, `for (i of 0..n) { }`, `for (x of xs) { }`, `break`, `continue`, `return`, `defer e;`, `defer { }` |

Ce tableau compte environ soixante-dix formes distinctes. Chacune est justifiée
isolément. Le problème est leur combinaison.

### A.2 Constats qui pèsent sur la lecture et l'écriture

Je classe les constats par gravité pour la DX et la cohérence.

**1. Une même règle change avec le contenu d'un type (le plus grave).**
`language/tour.md` (section « Structs — value semantics ») : `let b = a;` copie
un `struct` de scalaires, mais la même ligne est refusée (**E0794**) dès qu'un
champ est un tableau, un objet ou un `Shared<T>`, à n'importe quelle profondeur.
Ajouter un champ `i32[]` à un struct change donc le sens de toutes les lignes
`let b = a;` existantes, sans toucher à ces lignes. Le sens d'une ligne n'est
pas lisible sans ouvrir la déclaration. La mémoire du projet classe déjà ce cas
comme un défaut (« une règle qui change avec le contenu du type est un défaut »).

**2. `own` a trois sens, `mut` s'écrit des deux côtés.**
- `own` est un modificateur de paramètre (`fn keep(own b : Buf)`).
- `own` est un marqueur au site d'appel (`keep(own a)`).
- `own` est une expression de déplacement (`let c = own a;`, `tour.md`).

`mut` se déclare sur le paramètre (`fn fill(mut b : Buf)`) et s'écrit au site
(`fill(mut a)`, **E0798** sinon). Le principe (la fonction déclare, l'appelant
accorde) est cohérent. Mais `copy` n'existe que pour les structs : un tableau ou
un objet ne se duplique pas par `copy`, et `own` vaut pour tous. Le même mot a
donc deux portées.

**3. Trois mots pour « je me sers de la valeur ensuite ou non ».**
`let b = a` (copie ou refus), `copy a` (copie), `own a` (déplacement). Plus
`share x` (passage en comptage) et `drop x;` (libération). Ces verbes sont
cohérents entre eux (préfixes d'opérande), mais leur choix dépend parfois du
type plutôt que de la ligne.

**4. `:` porte au moins dix sens.** Type (`x : i32`), retour (`: R`), trait
implémenté (`class A : T`), base de classe (`class A extends B : T`, la base
étant le premier élément de la liste `:` selon `recipes/oop.md`), nom de
paramètre d'appel (`f(size: 128)`), étiquette de tuple (`(w: i32)`), champ de
littéral (`Point { x: 1 }`), liaison d'exception (`catch e : T`), bloc `match type`,
et annotation (`@vectorize(width: 4)`). Les lecteurs délégués signalent aussi
que `recipes/oop.md` écrit à la fois « la base est le premier élément de la liste
`:` » et « `:` veut dire implements seulement ».

**5. Le signe `=` n'a pas de sens stable.** `@link(symbol = "write")`,
`@target(os = windows)`, `Lo = 5` (discriminant), `r : f64 = 0.5` (défaut de
champ), `pub static X : i64 = 500` (initialiseur). Les annotations, elles,
utilisent `:` pour les arguments nommés dans `@vectorize(width: 4)`. Le même
genre de chose (un argument nommé) a deux séparateurs.

**6. Trois séparateurs de valeur en annotation, sans règle écrite.** Mot nu
(`@float(fast)`, `@vectorize(disable)`), chaîne (`@link(symbol = "write")`,
`@upsert("probe")`), entier positionnel (`@unroll(4)`). Le manifeste écrit la
même condition d'OS avec une chaîne (`when = { os = "linux" }`), le code avec un
mot nu (`@target(os = linux)`).

**7. Quatre façons de satisfaire un trait.** Déclaration dans l'en-tête (`: T`),
bloc `impl T for X` (interdit pour un type de la crate, **E0784**), conformité
structurelle (une classe qui a les bonnes méthodes satisfait le trait sans
le dire, `generics-and-traits.md`), méthode qualifiée (`fn Shape::v`). La
conformité structurelle est une satisfaction invisible à la lecture. Elle a
aussi un cas d'exception (**E0606**, défaut de trait non déclaré).

**8. Quatre façons de choisir une valeur.** `match` (expression), `c ? a : b`
(tour.md, « conditional expression »), `let x = if ...` (refusé, car `if` est une
instruction), et le calcul par `??`. Le projet préfère `match` (règle interne),
mais `?:` reste accepté.

**9. Quatre façons de convertir un nombre.** `x as T` (troncature saturante pour
float vers entier, `tour.md`), `T::from(x)` (nullable), `T::clamp(x)`,
`T::exact(x)`, et `x.truncToInt()`, `x.round()`, `x.floorToInt()`. Le tour écrit
`i8.from(200)` avec un point (type nu suivi de `.`), alors que `Level::from` des
enums s'écrit avec `::`. `as` sert aussi aux downcasts après `is`, aux pointeurs
(`x as ptr<T>`), aux enums (`Level::Hi as i32`), et aux callbacks C.

**10. Deux verbes pour consommer un handle, et plusieurs sucres pour un même
geste.**
- `await h` pour `Future<T>`, `h.join()` pour `Thread` (E0719 dans les deux sens).
- `h.timeout(ms)` est une méthode qui consomme le handle, sans `await`. Écrire
  `await h.timeout(ms)` est une erreur de type.
- `await all hs` et `Async::all(hs)` font la même chose.
- `Thread::run(f, a)`, puis `Thread::create(f, a)` suivi de `t.run()`, et
  `spawn f(a)` donnent trois façons de lancer un travail concurrent.
- `Async::sleep(ms)` (attendu) et `sleep(ms)` (prélude, bloquant pour la trame)
  coexistent, avec une interdiction croisée (**E0767**).

**11. Deux verbes pour une même annonce de fonction libre.** `println(x)`
(libre, prélude, utilisé dans 108 fichiers de `compile_pass`) et
`Console::println(x)` (2 fichiers, et l'éditeur produit cette forme). Le snippet
`println` de l'éditeur (`editor.md`) s'étend en `Console::println`.

**12. `fn main` a trois formes.** `fn main() : i32` (2108 occurrences dans
`compile_pass`), `fn main() : void` (20, dont quatre dans `examples/`), et
`fn main()` sans retour (pending `nested_class.axle`). Le retour `: void` et le
code de sortie `i32` se mélangent dans le même programme (`class_constructor.axle`
combine `: void` et `exit(1)`).

**13. Le séparateur de champs de classe n'est pas unique.** `;` (416 lignes de
`compile_pass`) et `,` (32 lignes, `class Holder { r : string, }` dans
`tour.md`). Les deux sont acceptés.

**14. Les méthodes d'une classe n'ont pas toutes `fn`.** `constructor(...)` et
`drop()` n'ont pas de `fn`. Toutes les autres méthodes en ont un. Une destruction
est donc une méthode d'une autre espèce que les autres, alors que `drop x;`
(instruction) partage le mot.

**15. Les collections n'ont pas une convention d'échec.** `get(i)` rend
`T | null`, `set(i, v)` rend `bool`, `removeAt(i)` lève une exception checked,
`add` rend `bool` mais `put` rend `void` (rapport du lecteur « recettes »).
`ArrayList.size()` s'oppose à `s.length` (propriété) pour les chaînes et `xs.length`
pour les tableaux. Une même situation (indice hors plage) a trois réponses.

**16. Deux écritures du même `??` d'absence.** `get(i) ?? d` et `getOrDefault(i, d)`
(`recipes/collections.md`, cité par le lecteur). `"42".toI32()` et
`text::parseI32("42")` sont la même opération.

**17. `for`, `if`, `while` : parenthèses facultatives, mais pas partout.**
`if (c) {`, `while (c) {`, `for (i of 0..n) {` dans les exemples. `match x {`
et `for a of xs { }` (tour.md) sans parenthèses. La règle d'ambiguïté (« `{`
n'ouvre un bloc qu'en tête de construction ») est écrite pour une forme que les
exemples n'utilisent pas.

**18. Chaînes : deux délimiteurs, deux interpolations.** `"..."` et `` `...` ``
(« TS-style ») sont décrits comme interchangeables (tour.md, sample
`backtick_template.axle`). Le `+` accepte `"ligne " + line` avec un entier
(`examples/tetris/src/main.axle` : `"score: " + game.score`), alors que les
opérateurs arithmétiques refusent le mélange signé/non signé. Un `string + i32`
est donc un cas particulier non écrit.

**19. Modules : une ligne par nom, ou des accolades.** `use crate::model::direction::dirDx;`
répété sur cinq lignes (`examples/snake/src/model/snake.axle`), alors que
`tour.md` documente `use std::io::{A, B};`. La forme la plus répandue dans le
projet n'est donc pas la forme documentée.

**20. Deux noms pour un même module de bas niveau.** `use std::numeric::math;` et
`use std::math;` (raccourci unique). Les raccourcis deviennent ambigus en cas de
collision (**E0014**).

**21. Trois façons de lire la taille d'un objet.** `s.length` (propriété),
`sb.length()` (méthode, `strings-text.md`), `list.size()` (méthode). Le même
projet écrit `xs.length` pour un tableau et `xs.size()` pour `ArrayList`.

**22. `==` sur les classes : deux pages en désaccord.** `tour.md` et
`recipes/oop.md` disent que `==` compare le contenu via `equals`, pas
l'identité, alors qu'une page de chaînes (`strings-text.md`, cité par le lecteur)
écrit l'inverse. `===` existe pour l'identité, mais `==` sur une classe sans
`equals` est refusé (**E0761**).

**23. Constructeurs de type : `new` partout, sauf une exception.** `new C(args)`,
`new T[n]`, `share new C()`, `Struct { ... }`. `Path::from(s)` (stdlib, cité par le
lecteur « recettes ») est le seul constructeur-fonction. `Json::parse` est
statique, alors que la plupart des lectures d'objets passent par un module libre.

**24. Mots réservés contextuels.** `share`, `unshare`, `downgrade`, `upgrade`,
`copy`, `unzeroed` ne sont réservés qu'en position d'opérande
(`internal/frontend/README.md`, « Reserved and contextual words »). `own` est
réservé. `drop` est réservé mais existe aussi comme nom de méthode `drop()`
(**E0788**). Les échantillons contiennent un `fn new(mut self)` (`unsafe/addr_of_field_is_the_field.axle`),
ce qui montre que `new` est pris pour une méthode dans un contexte et pour un
mot-clé dans un autre.

**25. Ponctuation de bloc.** `expr catch e { return 0; };` (point-virgule final
obligatoire, `errors/error-handling.md`), `return match x { ... };`, `let x = match
... { ... };`, et `match x { ... }` en instruction sans `;`. Chaque expression qui
finit par `}` demande un `;` seulement en position d'expression. La règle
existe, mais elle se retient mal.

**26. Tableau fixe.** `var arr : i32[4] = i32[4];` (`compile_pass/functions/call_clears_array_caches.axle`)
utilise le type comme valeur. La doc parle de `T[N](v)`.

**27. Pages et samples qui se contredisent sur des points de syntaxe.** `pending_features/codegen_incomplete/nested_class.axle`
écrit `fn test_nested_struct() {` sans retour. La doc écrit toujours `: void`.
`docs/internal/language.md` cite `language/declarations.md`, qui n'existe pas
dans la liste des pages publiques lues.

**28. `fn` nu ou avec `pub`, à l'intérieur des classes.** `fn close(self)` (sans
`pub`) apparaît 111 fois, `pub fn` 217 fois. Une méthode sans `pub` est privée
à la classe, mais elle est appelable depuis un trait qu'elle implémente
(`tour.md`, « Visibility »). Le lecteur n'a pas de règle simple à retenir.

**29. Un même code d'erreur, plusieurs causes.** `E0795` regroupe six cas
(rien à copier, `own` sur un champ, temporaire, hors appel, paramètre qui ne le
réclame pas). `E0794` regroupe quatre positions. `E0001` sert à « catch sans
valeur », à « match non exhaustif », à « variant dupliqué », à « non-entier
en backing type ». Un code, plusieurs diagnostics (rapport du lecteur « erreurs »).

**30. Mots de la stdlib, deux conventions.** `Async::sleep` et `Async::all`
(façade, `Async` en majuscule) contre `getAsync`, `readAsync`, `connectAsync`
(méthodes suffixées). Le suffixe `Async` désigne deux backings différents
(`async-io.md`). `Float::parse` contredit la règle « pas de façade pour une valeur
» (`stdlib/overview.md`).

### A.3 Constats qui touchent la correction et le compilateur

- Le compilateur reçoit l'information sur l'effet au site d'appel (`mut`, `own`,
  `copy`). C'est un bon choix, à conserver. Il est ce qui rend lisible
  `reset(mut p)`.
- `E0034` rend obligatoire `share new` pour un `Shared<T>`. C'est aussi un bon
  choix : la forme dit la tier. Mais le fait que `let x : Shared<C> = new C()` soit
  refusé n'est pas écrit dans la table de la page `concept-index.md`.
- `let` ne fige pas un objet, il fige le nom. Pour un struct, il fige aussi les
  champs (E0004 sur `p.x = 5`). Le mot change de sens selon la nature de la valeur.
  Le tour documente ce cas avec un tableau, mais le mot est le même.
- Les échantillons de `compile_fail` testent presque tous des codes d'erreur
  précis. C'est un bon outil. Il ne vérifie pas la cohérence entre formes.

---

## Partie B. Principes directeurs (hiérarchisés)

1. **Une écriture par idée.** Si deux formes font la même chose, une seule reste.
   La seconde est une migration, pas une alternative.
2. **Un sens par mot et par signe.** `:` désigne un type ou une étiquette,
   jamais une relation d'héritage ou de réalisation. `=` lie une valeur, `=>`
   produit un résultat dans une branche, `::` mène à un nom statique, `.` mène à
   un membre d'instance, `as` change de représentation.
3. **La forme déclare, l'appel accorde.** Le paramètre annonce ce qu'il réclame
   (lire, écrire, prendre). L'appelant écrit le même mot devant l'argument. Le
   compilateur voit l'effet à la ligne d'appel. C'est la force de la syntaxe
   actuelle et elle se garde.
4. **La règle se décide à la déclaration, jamais à l'usage.** Une ligne a le
   même sens que son type soit plain ou non. Si un type a besoin d'un traitement
   particulier, il le porte dans son mot-clé de déclaration (`struct` contre
   `owned struct`), et l'erreur sort à cet endroit. Aucune ligne ne doit dépendre
   du contenu d'un type.
5. **Un seul verbe par geste.** Choisir une valeur (`match`), échouer (`! E` et
   `throw`), attendre (`await`), lancer un travail (`spawn` ou `thread`),
   convertir (`T::from`, `T::clamp`, `T::exact`), posséder (`own`, `copy`,
   `share`, `drop`).
6. **Tout membre avec corps est `fn`.** Les exceptions se comptent sur les
   doigts d'une main et se nomment : `constructor`, parce que `new` le nomme.
   Le destructeur devient `fn drop(self)`.
7. **Les arguments nommés ont un seul séparateur.** `name: value`, aux appels,
   dans les littéraux, dans les annotations et dans les tuples étiquetés. `=` ne
   sert qu'à lier une valeur (`let`, `var`, défaut de champ, discriminant,
   initialiseur statique).
8. **Une valeur d'annotation est un mot nu, sauf si elle nomme quelque chose
   d'extérieur au langage.** `@float(fast)` et `@inline(always)` restent nus.
   `@link(symbol: "write")` et `@target(os: "linux")` prennent une chaîne, parce
   qu'un symbole C ou un système n'est pas un nom du langage.
9. **Le compilateur reçoit l'effet où il est écrit.** Tout ce qui modifie ou
   transfère une valeur se voit sur la ligne qui la transfère.
10. **Pas de forme que l'exemple est seul à utiliser.** Une construction
    présente dans un seul échantillon, ou dans aucune page, est retirée ou
    documentée. `i32[4]` comme valeur, `new f64[][rows]`, `Path::from`.

---

## Partie C. La syntaxe proposée, construction par construction

Chaque section donne le « avant » (syntaxe actuelle, sourcée) puis le « après »,
la justification DX, et ce que la forme dit au compilateur.

### C.1 Programme et fonctions

Avant :
```axle
fn main() : void { ... }      // ou : i32, ou sans retour
fn f(x : i32) : i32 ! IOException { ... }
```
Après :
```axle
fn main() : i32 { ... }        // retour obligatoire, toujours i32
fn f(x : i32) : i32 ! IOException { ... }
```
Justification. `: i32` pour `main` (2108 contre 20) et une seule règle : tout
retour est écrit. Un `main` sans valeur de sortie se sort en `return 0;`. La
forme sans retour disparaît. Pour la compatibilité, `axle fmt --fix` réécrit
`: void` en `: i32` et ajoute `return 0;`.

Compilateur : le type de retour est toujours présent, donc le parseur n'a pas à
deviner si `{` ouvre un corps ou un type.

### C.2 Types de fonctions : `fn(...)` au lieu de `(...) => ...`

Avant :
```axle
fn apply(f : (i32) => i32, x : i32) : i32 { return f(x); }
let cb : extern "C" (ptr, ptr) => i32 = cmpI32;
```
Après :
```axle
fn apply(f : fn(i32) : i32, x : i32) : i32 { return f(x); }
let cb : extern "C" fn(ptr, ptr) : i32 = cmpI32;
```
Justification. `=>` porte aujourd'hui trois sens : bras de `match`, corps de
lambda, type de fonction. Le type de fonction devient une signature sans nom,
écrite comme une déclaration. Le lecteur connaît déjà `fn ... : R`. La lambda
garde `(x : i32) => x + n` : c'est un « donne » dans une expression, comme le bras
de `match`. Le seul `=>` restant désigne toujours « produit ce résultat ».

Compilateur : le type fonction et la signature sont la même grammaire, donc un
seul traitement côté sema.

### C.3 Paramètres et site d'appel : la grille unique

Avant : `own b : Buf` exige `keep(copy a)` ou `keep(own a)`. `mut b` exige
`fill(mut a)`. `total(copy a)` est **E0795**. `let b = a` copie ou refuse selon
le contenu (**E0794**).

Après : la grille tient en une table, valable pour tout type.

| Le paramètre déclare | Le site écrit | Effet |
|---|---|---|
| rien (lecture) | `f(x)` | l'appelant garde |
| `mut` | `f(mut x)` | l'appelant garde, la fonction écrit |
| `own` | `f(own x)` | la fonction prend |
| `own` (un struct) | `f(copy x)` | une copie part |

Le mot `copy` n'est accepté au site que si le paramètre est `own` (pour un
struct). Il est refusé partout ailleurs. Le mot `copy` garde un seul sens : « une
copie indépendante ». Ce sens vaut pour un struct, un objet, un tableau et
une chaîne. La fonction `Object.clone()` reste la voie pour un objet dont la
copie a une sémantique propre, et `copy` appelle `clone()` seulement si la classe
la déclare.

Justification. Une seule grille, pour tous les types. Le lecteur n'a pas à
savoir si un struct contient un tableau.

Compilateur : un seul calcul d'effet par paramètre, sans branche sur le type
interne de l'argument.

### C.4 Structs : la règle se décide à la déclaration

Avant :
```axle
struct Point { x : i32; y : i32; }        // let b = a copie
struct Buf   { data : i32[]; len : i32; } // let b = a est E0794
```
Après :
```axle
struct Point { x : i32; y : i32; }          // copie implicite, toujours
owned struct Buf { data : i32[]; len : i32; } // transfert écrit, toujours
```
Règles.
- `struct` ne peut contenir qu'un type plain (scalaires, `string`, enums sans
  charge, `struct` plain). Une déclaration qui contient un tableau, un objet ou un
  `Shared<T>` est refusée à la déclaration, avec la suggestion `owned struct`.
- `owned struct` ne se copie jamais par `let b = a`. Il faut `let b = copy a;`
  ou `let b = own a;`. Ces deux formes sont les seules.
- Le sens d'une ligne `let b = a;` ne dépend plus jamais du contenu du type
  courant : il dépend du mot `struct` ou `owned struct`, lu à la déclaration.

Justification. Ce changement supprime le défaut principal de l'audit (A.2 point
1), sans perdre la copie implicite pour les petits types (vecteurs, couleurs). Le
prix : un mot-clé de plus, et un refus au lieu d'une copie silencieuse pour les
types qui changent de nature. C'est le bon endroit pour l'erreur.

Compilateur : le champ `kind` du `HirStruct` est une décision de déclaration,
lue par sema. Aucune analyse de contenu n'est nécessaire à chaque site.

### C.5 Classes : en-tête, membres, destructeur

Avant :
```axle
class Sprite extends Node : Renderable, Serialisable { ... }
class Holder { r : string, constructor() { ... } }
class Node { drop() { println("libéré"); } }
```
Après :
```axle
class Sprite extends Node implements Renderable, Serialisable { ... }
class Holder {
    r : string;                 // séparateur unique : `;`
    constructor() { ... }
}
class Node {
    fn drop(self) : void { println("libéré"); }
}
```
Justification.
- `extends` pour la base (une seule). `implements` pour les traits (plusieurs).
  Le `:` disparaît des en-têtes. Il ne reste que son sens de type.
- `implements` devient un mot-clé. Il est déjà un identifiant ordinaire
  (`north-star.md`), la réservation ne casse que des noms de variables.
- `;` comme seul séparateur de champ (416 contre 32 lignes).
- Le destructeur est une méthode comme les autres, avec `fn`. Le mot `drop` dans
  `drop x;` reste l'instruction de libération.

Compilateur : l'en-tête se lit en une passe sans consulter la liste des traits.
Un `extends` présent une seule fois est déjà un fait de sema.

### C.6 Conformité aux traits : déclarée, jamais structurelle

Avant : une classe qui a les méthodes d'un trait le satisfait sans le dire.
Un défaut de trait non déclaré est refusé (**E0606**).

Après : la satisfaction s'écrit toujours, dans l'en-tête (`implements`) ou dans
un bloc `impl Trait for T` pour un type d'un autre module. La conformité
structurelle disparaît.

Justification. Un lecteur doit pouvoir lire qu'une classe satisfait un trait
sans chercher ses méthodes. Le coût est réel : les classes stdlib qui satisfont
un trait sans le déclarer devront l'écrire (liste à établir sur `axle_stdlib`).

Compilateur : la table de dispatch se construit depuis l'en-tête. La recherche
structurelle n'a plus à être faite au site d'instanciation.

### C.7 Traits : `extends`, méthodes par défaut, qualification

Avant :
```axle
trait InputStream : Closeable { ... }
impl Doubler for i32 { fn double(self) : i32 { ... } }
fn Score::v(self) : i32 { ... }
Shape::v(b) * 10 + Score::v(b)
```
Après :
```axle
trait InputStream extends Closeable { ... }
impl Doubler for i32 { fn double(self) : i32 { ... } }
fn Score::v(self) : i32 { ... }             // seulement en cas de conflit
Shape::v(b) * 10 + Score::v(b)              // inchangé
```
Justification. Les supertraits suivent la même règle que les bases de classe.
La qualification `Trait::m(x)` reste, parce qu'un conflit de noms doit pouvoir
s'écrire. Elle n'est plus la forme ordinaire : `b.v()` reste valable quand un seul
trait déclare `v`.

Compilateur : résolution de nom, une seule règle, appliquée au site.

### C.8 Enums

Avant :
```axle
enum Level as i8 : Area { Lo = 5, Mid, Hi = 10, fn area(self) : i32 { ... } }
let v : Level | null = Level::from(7 as i8);
```
Après :
```axle
enum Level as i8 implements Area {
    Lo = 5,
    Mid,
    Hi = 10,
    fn area(self) : i32 { ... }
}
let v : Level | null = Level::from(7 as i8);
```
Justification. Même règle que les classes. `Level::from` garde `::` : c'est un
nom statique, et `.` est réservé aux membres d'instance.

Compilateur : aucun changement de sens, seul le mot change.

### C.9 Visibilité et modificateurs : un ordre, une grammaire

Grammaire de membre :
```
membre := visibilité? 'static'? 'readonly'? (champ | 'fn' nom ... | 'constructor' ... | 'drop' ...)
visibilité := 'pub' | 'pub(file)' | 'pub(crate)' | 'pub(derived)'
```

Avant : `pub static fn`, `static fn`, `pub(file) x`, `readonly id`, `pub static X : T = v`,
`pub extern "C" fn run(self)`, `pub static extern "C" fn sleep`. L'ordre est
implicite.

Après : l'ordre ci-dessus, sans exception. Les méthodes sans `pub` restent privées
à la classe. Pour un struct, la règle par défaut devient la même que pour une
classe : privé au type, sauf `pub`.

Justification. Une même règle de visibilité pour les deux types. Le coût : un
struct construit hors de son module doit déclarer ses champs `pub` (un mot de
plus par champ, ou `pub struct`). C'est explicite.

Compilateur : la visibilité est une étiquette sur le membre. La règle de
défaut ne dépend plus du genre de déclaration.

### C.10 Choix de valeur : `match`, et seulement `match`

Avant :
```axle
let x : i32 = lum > 0.5 ? 7 : 3;
let label : string = match value { ... };
```
Après :
```axle
let x : i32 = match lum > 0.5 {
    true => 7,
    false => 3,
};
```
Justification. Un seul moyen de choisir une valeur. Le projet l'a déjà posé
comme préférence (`match bool` plutôt qu'`if`). Le coût est une ligne de plus
par choix. Le gain est qu'il n'y a plus de précédence entre `?:` et les
opérateurs : `a < b ? c : d` n'existe plus.

Compilateur : un seul nœud HIR de choix, déjà présent (`match`). Le nœud
conditionnel de `?:` disparaît.

### C.11 Contrôle de flux : parenthèses ni obligatoires ni interdites

Avant : `if (c) { }`, `while (c) { }`, `for (i of 0..n) { }`, `match x { }`.

Après :
```axle
if c { ... } else { ... }
while c { ... }
for i of 0..n { ... }
for x of xs { ... }
match x { ... }
```
Justification. Aucune parenthèse de tête. La règle d'ambiguïté avec les littéraux
de struct tient en une phrase : un littéral `T { }` n'est pas autorisé en tête
de construction sans parenthèses (`if (P { x: 1 }.ok) {`). Les exemples écrivent
déjà la plupart des conditions sans parenthèses dans les autres constructions. Le
coût est un `axle fmt --fix` sur les échantillons.

Compilateur : le parseur ne lit plus de parenthèse optionnelle. La tête de
construction est une expression, et le `{` ouvre un bloc.

### C.12 Opérateurs de nom et de conversion

Règle. `::` pour tout ce qui est statique (type, module, variante, constante de
classe, fonction de conversion). `.` pour tout ce qui est d'instance.

Avant : `i8.from(200)`, `i32.MAX`, `i32.clamp(x)`, `Level::from(...)`,
`Account::open(...)`, `x.truncToInt()`, `x as i32`.

Après : `i8::from(200)`, `i32::MAX`, `i32::clamp(x)`, `Level::from(...)`,
`Account::open(...)`, `x.truncToInt()`. Le cast `as` ne sert plus qu'à changer de
représentation : nombre vers nombre (refusé s'il perd la valeur sans
`::clamp` ou `::from`), enum vers entier, pointeur, upcast, downcast après `is`.
Un float vers un entier reste un cast `as` avec troncature, mais la doc et
l'éditeur recommandent `truncToInt()` (nommé).

Justification. Le point (4) de l'audit (un `.` sur un nom de type) disparaît.
Un lecteur sait qu'un point ne se met jamais devant un type.

Compilateur : résolution statique sur le nom, pas d'ambiguïté entre valeur et
type au parseur.

### C.13 Chaînes

Avant : `"..."`, `` `...` ``, `"a" + n` (entier accepté).

Après :
```axle
let name = "Ada";
println("bonjour ${name}, ${n} ans");
let block = """
    ligne une
    ligne deux
""";
let s = "ligne " + line;      // refusé si `line` n'est pas string
```
Justification. Un seul délimiteur (`"`), une seule interpolation (`${}`), une
seule forme multiligne (`"""`, avec retrait de l'indentation de fermeture).
L'entier se met dans l'interpolation, jamais dans un `+`. Le `+` entre chaîne et
non-chaîne est refusé, comme l'arithmétique refuse le mélange signé/non signé.

Compilateur : l'interpolation est une seule forme de lexème et de nœud HIR. Le
`+` n'a plus de cas particulier.

### C.14 Verbes d'ownership : une famille de préfixes

Famille (préfixes d'opérande, un seul mot par geste) :

| Forme | Geste | Consomme |
|---|---|---|
| `own e` | prendre la valeur | oui |
| `copy e` | une copie indépendante | non |
| `share e` | passer en comptage | oui |
| `share new C(...)` | allouer en comptage | non |
| `unshare s` | reprendre la propriété unique | oui |
| `downgrade s` | observer sans garder | non |
| `upgrade w` | regarder si la cible vit | non |
| `drop e;` | libérer maintenant | oui |

Justification. Tous ces mots sont des préfixes, comme `return`, `throw`, `await`,
`spawn`. Le lecteur les apprend une fois. Le mot `own` ne vaut plus à la fois
comme modificateur de paramètre et comme expression : le paramètre se déclare
`own b : Buf`, le déplacement s'écrit `own a`. C'est un seul mot, avec deux
places : une déclaration et une expression, toujours préfixe.

Compilateur : un seul nœud HIR par verbe. Les verbes ne se mélangent pas avec la
forme d'appel.

### C.15 Erreurs

Avant :
```axle
fn f(a : i32) : i32 ! ArithmeticException { ... }
let x : i32 = divide(a, b) catch e { return 1; };
let y : i32 = divide(a, b) catch _ { 0; };
try { ... } catch e : IOException { ... } finally { ... }
```
Après :
```axle
fn f(a : i32) : i32 ! ArithmeticException { ... }
let x : i32 = divide(a, b) catch e => 1;          // une valeur
let y : i32 = divide(a, b) catch e {              // un bloc qui sort
    log("échec : ${e.message}");
    return 1;
};
try { ... } catch e : IOException { ... } finally { ... }
```
Règles : `catch e => v` est la forme d'une seule expression ; le bloc `{ }` doit
sortir (`return`, `throw`, ou appel non-retournant). Le point-virgule final
suit l'un et l'autre quand l'appel est une expression de `let`.

Justification. La flèche `=>` signifie « produit ». Elle sert déjà dans `match`.
Le handler « valeur seule » ne demande plus de bloc vide ni de `0;` sans
contexte. La forme bloc ne peut plus tomber sans valeur (**E0001**).

Compilateur : `catch e => v` est un désucrage de `catch e { v }` avec valeur
implicite. Le même nœud HIR.

### C.16 Concurrence : un verbe par geste, un seul consommateur

Avant :
```axle
let f : Future<i32> = spawn work(a);
let t : Thread = Thread::run(work2, b);
await f;
t.join();
let r : i32 = await f.timeout(500);   // refusé, et f.timeout(500) sans await
await all futures;
let all2 : i32[] = Async::all(futures);
await Async::sleep(10);
```
Après :
```axle
let f : Future<i32> = spawn work(a);        // tâche sur un carrier
let t : Thread = thread work2(b);           // fil système
let r : i32 = await f;                      // consomme un Future
await t;                                    // consomme un Thread (retour void)
let r2 : i32 = await f within 500;          // bornée, en ms
let all2 : i32[] = await all futures;       // jointure d'un tableau
await sleep(10);                            // dans un async fn ; sinon sleep(10) bloque
```

Justification.
- `await` consomme tous les handles. `join()` disparaît. Le consommateur est
  toujours le même mot.
- `within` remplace `.timeout(ms)` : le délai est un mot, pas une méthode qui
  consomme le handle sans `await`.
- `thread` est le mot de l'OS thread, comme `spawn` est celui de la tâche. Le
  lecteur voit tout de suite quel carrier porte le travail. `Thread::run` et
  `Thread::create` disparaissent : une seule forme de lancement par backing.
- `Async::all` et `Async::sleep` disparaissent. `await all` et `await sleep(...)`
  sont les seules formes. Le nom `sleep` change de sens selon le contexte, et
  c'est la règle E0767 qui le garde : dans un `async fn`, la forme sans `await`
  est refusée.

Compilateur : un seul nœud d'attente, qui lit le genre du handle (déjà fait par
le runtime). Le `within` est un argument du nœud `await`.

### C.17 Annotations : mot nu, chaîne, ou argument nommé

Règle en trois lignes.
1. Un argument nommé s'écrit `name: value`, comme dans un appel.
2. Une valeur est un mot nu quand elle appartient à un ensemble fermé du langage.
3. Une valeur est une chaîne quand elle nomme quelque chose d'extérieur (symbole C, OS, architecture).

Avant / après :
```axle
@vectorize(width: 4)           // avant et après : inchangé
@vectorize(disable)            // avant et après : inchangé
@unroll(4)                     // inchangé
@link(symbol = "write")        // après : @link(symbol: "write")
@target(os = windows)          // après : @target(os: windows), mot nu fermé
@upsert("probe")               // après : @upsert(probe), mot nu fermé
@float(fast)                   // inchangé
@heat(cold)                    // inchangé
@derive(Eq, Hashable)          // inchangé
```
Justification. Un seul séparateur pour les arguments nommés (`:`). Le manifeste
garde sa syntaxe TOML (`when = { os = "linux" }`), parce que c'est un format de
fichier et non le langage. Le lecteur sait déjà que le mot `=` est une liaison
de valeur, non un argument.

Compilateur : les annotations ont un schéma par nom, comme les appels. Les
mots nus sont des variantes d'un ensemble fermé, vérifiées à la déclaration.

### C.18 Collections et stdlib : une seule convention d'échec

Règle. Une lecture hors plage rend `T | null`. Une écriture ou un retrait hors
plage lève une exception checked. Aucune méthode ne rend `bool` pour signaler un
échec.

Avant : `get` nullable, `set` rend `bool`, `removeAt` lève, `add` rend `bool`,
`put` rend `void`, `remove(k)` rend `bool`.

Après : `get` nullable ; `set` et `removeAt` lèvent `IndexOutOfBoundsException`
(checked) ; `add` et `put` rendent `void` ; `remove` lève si la clé n'existe pas,
ou rend `bool` si c'est une recherche `contains`. Le `??` remplace `getOrDefault`.

Propriétés : `.length` partout (chaînes, tableaux, listes, sets). `size()`
disparaît. `isEmpty` reste une méthode, parce qu'elle est un prédicat.

Justification. La règle se résume à une phrase : absence = null, faute d'indice =
exception. Le lecteur n'a pas à mémoriser une convention par classe.

Compilateur : une seule famille de nœuds de vérification d'indice, déjà proche de
celle des tableaux.

### C.19 Affichage et prélude

Avant : `println(x)` et `Console::println(x)` ; `text.println`, `writer.println`.

Après : `println(x)`, `print(x)`, `eprintln(x)`, `eprint(x)` sont libres et
prélude. `Console` disparaît de la surface publique (il reste une implémentation
interne). `writer.println` reste pour un flux, avec son sens.

Justification. Une seule forme pour l'affichage. Déclarer soi-même `fn println`
doit rester possible (il masque le prélude), mais le warning est explicite.

### C.20 Modules et imports

Avant : `use std::io::{A, B};` et, dans les exemples, `use crate::m::x;` répété.
`use std::numeric::math;` et `use std::math;`.

Après :
```axle
use std::io::{File, BufferedReader};        // symboles, en accolades
use std::text;                              // module, accès text::f()
use crate::model::direction::{dirDx, dirDy};
use std::sys::exit as quit;                 // alias de symbole
```
Justification. Une seule forme documentée et utilisée : accolades pour plusieurs
symboles. La forme courte `use std::math;` reste, mais sa résolution est
unique : un nom court ambigu est refusé avec la liste des chemins possibles (au
lieu du message générique E0014).

### C.21 Littéraux et allocation

Avant : `T[N](v)`, `i32[4]` seul comme valeur, `new T[n]`, `new unzeroed T[n]`,
`new f64[][rows]`, `Point { x: 1, y: 2 }`, `Point { x, y }`, `S { }`.

Après : `T[N](v)` pour un remplissage, `new T[n]` pour un tableau de tas. Le
tableau à deux dimensions s'écrit par boucle (`grid[i] = new f64[cols];`). Le
littéral de struct reste `Point { x: 1, y: 2 }` et la forme abrégée reste
`Point { x, y }`. `S { }` reste pour un struct où tous les champs ont un défaut.

Justification. Le tableau nu `i32[4]` comme valeur disparaît (un seul exemple
l'utilise). Le `new f64[][rows]` se remplace par une boucle, qui se lit mieux et
n'impose pas au lecteur de compter les crochets.

### C.22 FFI et unsafe

Règle. `unsafe { }` est le seul bloc. Les sigils `*p`, `&x`, et les casts `as
ptr<T>` sont gardés dans ce bloc, comme aujourd'hui. Les fonctions FFI sans
pointeur n'exigent pas le bloc. `extern "C" fn f(...) : T;` sans corps est un
import ; avec corps, un export. La forme `extern "C" from "lib" { ... }` reste
pour un groupe d'imports, mais `@link` n'y est pas admis (c'est déjà le cas).

Justification. Un seul critère pour la frontière `unsafe` : le lecteur voit le
bloc chaque fois qu'un pointeur ou un contrat C intervient. Le contrat sur les
tableaux passés au FFI (`(&xs[0]) as ptr` accepté, `xs as i64` refusé, la doc
dit « tableaux non supportés ») doit être tranché : un seul énoncé.

### C.23 Mots réservés

Réservés : `fn class struct owned enum trait impl exception use const let var
if else while for of match return break continue try catch finally throw defer
spawn thread await async extends implements static readonly pub own mut copy
share unshare downgrade upgrade drop unsafe extern new constructor where synchronized
as is`.

Contextuels, sans réservation : `within` (seulement après `await h`), `from` et
`clamp` (membres statiques de type), `null` (littéral), `self` (récepteur), `all`
(seulement après `await`).

Justification. Les mots qui ont un sens positionnel restent contextuels. Un nom
de variable `copy` devient une erreur claire, plutôt qu'un cas particulier à
retenir.

---

## Partie D. Table de cohérence

Ce qui s'écrit de la même façon partout, après la proposition :

| Idée | Écriture unique |
|---|---|
| Déclarer un type ou une variable | `nom : Type` (paramètre, champ, `let`, `var`, retour, catch) |
| Arguments nommés | `nom: valeur` (appel, littéral, annotation, tuple étiqueté) |
| Liaison d'une valeur | `=` (`let`, `var`, défaut de champ, discriminant, initialiseur statique) |
| Membre d'instance | `.` |
| Membre statique, module, variante, conversion de type | `::` |
| Bras de choix, lambda, « produit » | `=>` |
| Type de fonction | `fn(A) : R` |
| Corps de fonction, de méthode, de destructeur | `fn` |
| Constructeur | `constructor` (un seul mot, nommé par `new`) |
| Héritage, réalisation | `extends` (classe, trait), `implements` (classe, enum, struct) |
| Erreur possible | `! E` dans la signature ; `throw E(args)` pour la lever |
| Absence possible | `T | null` ; `??` pour le défaut ; `?.` pour l'accès |
| Attente d'un handle | `await h`, `await h within ms`, `await all hs` |
| Lancer | `spawn f(a)` (tâche), `thread f(a)` (fil système) |
| Copie explicite | `copy e` |
| Transfert | `own e` |
| Comptage | `share e`, `share new C()`, `unshare`, `downgrade`, `upgrade` |
| Libération maintenant | `drop e;` |
| Choix de valeur | `match` |
| Formes de boucle | `for x of xs`, `for i of a..b`, `while c` |
| Séparateur de champ | `;` |
| Mot nu d'annotation | `@nom(valeur)` ; chaîne si la valeur est extérieure |

---

## Partie E. Suppressions et ajouts

### E.1 Supprimé

| Supprimé | Remplacé par | Raison |
|---|---|---|
| `c ? a : b` | `match c { true => a, false => b }` | un seul moyen de choisir une valeur |
| `class C : T` (trait dans l'en-tête) | `class C implements T` | `:` ne porte plus de relation |
| `class C extends B : T` | `class C extends B implements T` | idem |
| `enum E : T` | `enum E implements T` | idem |
| `trait T : U` | `trait T extends U` | idem |
| `struct S : T` | `struct S implements T` | idem |
| Conformité structurelle implicite | `implements` ou `impl` | lecture sans recherche |
| `drop() { }` | `fn drop(self) : void { }` | `fn` pour tout corps |
| `when T : B { ... }` | `fn m(self) : R where T : B { ... }` | une seule mécanique de borne |
| `(A) => R` pour un type de fonction | `fn(A) : R` | `=>` ne porte qu'un sens |
| `fn main() : void` et `fn main()` | `fn main() : i32` | un seul retour |
| `;` ou `,` en séparateur de champ | `;` | une seule ponctuation |
| `Thread::run`, `Thread::create` | `thread f(a)` | une forme par backing |
| `t.join()` | `await t` | un verbe par consommation |
| `h.timeout(ms)` | `await h within ms` | un délai est un mot |
| `Async::all(hs)` | `await all hs` | deux formes pour une jointure |
| `Async::sleep(ms)` | `await sleep(ms)` | une forme d'attente |
| `` `...` `` | `"..."` | un délimiteur |
| `"a" + n` (entier accepté) | `"a ${n}"` | `+` entre chaînes seulement |
| `Console::println` | `println` | une forme d'affichage |
| `size()` sur les collections | `.length` | une propriété pour la taille |
| `getOrDefault` | `get(i) ?? d` | une forme d'absence |
| `set` et `add` qui rendent `bool` | `set` lève, `add` rend `void` | une convention d'échec |
| `Path::from(s)` | `new Path(s)` | un constructeur |
| `i32[4]` comme valeur | `T[N](v)` | une forme de remplissage |
| `new f64[][rows]` | boucle `grid[i] = new f64[cols]` | lisibilité |
| `@link(symbol = "x")`, `@target(os = x)` | `@link(symbol: "x")`, `@target(os: x)` | un séparateur d'argument |
| `@upsert("probe")` | `@upsert(probe)` | mot nu pour un ensemble fermé |
| `let b = a;` qui dépend du contenu | `struct` ou `owned struct` | règle à la déclaration |
| `if (c) { }` avec parenthèses obligatoires | `if c { }` | une forme de tête |
| `use a::b::{x}` sur une ligne par nom | `use a::b::{x, y}` | une forme d'import |
| `async (p) => body` (refusé) | rien | pas de lambda async |
| `dyn Trait` (refusé) | rien | pas de forme à retenir |
| `?` postfixe (refusé) | rien | déjà refusé |
| Mot `copy` sur un tableau ou un objet | `clone()` par la classe, puis `copy` | un seul sens |

### E.2 Ajouté

| Ajouté | Forme | Raison |
|---|---|---|
| `owned struct` | déclaration de struct à transfert écrit | la règle se décide à la déclaration |
| `implements` | mot-clé d'en-tête | un sens pour `:` |
| `extends` pour traits | `trait T extends U` | cohérence avec les classes |
| `fn drop(self)` | destructeur | `fn` pour tout corps |
| `fn(A) : R` | type de fonction | cohérence avec la déclaration |
| `thread f(a)` | lancement d'OS thread | un mot par backing |
| `await h within ms` | attente bornée | un délai est un mot |
| `catch e => v` | handler à valeur | forme d'une expression |
| `"""..."""` | chaîne multiligne | un seul délimiteur + multiligne |
| `${}` dans les chaînes | interpolation unique | un seul moyen |
| `where` sur une méthode | borne de méthode | une seule mécanique |
| `T::from` / `T::clamp` / `T::exact` (au lieu de `T.from`) | conversion statique | `::` pour le statique |

---

## Partie F. Risques, objections, coût d'implémentation

### F.1 Ce qui coûte cher

1. **Migration.** Les 2318 échantillons de `compile_pass` contiennent `fn main() : i32`
   (proche de la cible, donc peu de travail), mais aussi des `: void`, des `,` dans les
   champs, des `println` libres (déjà bons), des `Console::`, des `.join()` ou
   `Thread::run` dans les échantillons de concurrence. Un `axle fmt --fix` ciblé
   peut réécrire la plupart ; le reste demande une revue. Le budget est de l'ordre
   d'une semaine de travail avec des garde-fous.
2. **Conformité structurelle.** Retirer la conformité implicite touche la stdlib
   (classes `axle_stdlib` qui satisfont un trait sans le déclarer). La liste exacte
   est à établir par `git grep` avant décision. C'est le changement le plus risqué
   pour le compilateur, parce que le dispatch par trait lit le nom de classe.
3. **`owned struct` et l'analyse d'ownership.** Le passage de la règle E0794 à un
   mot de déclaration déplace l'erreur. Les échantillons `compile_fail` qui testent
   E0794 à l'usage devront tester le refus à la déclaration. Le code de sema qui
   calcule « contient un champ possédant » reste utile, mais il sort de l'usage
   pour entrer dans la déclaration.
4. **Visibilité par défaut unique.** Un struct construit hors de son module
   demande des `pub` sur ses champs. Les exemples qui utilisent `Vec2 { x, y }`
   depuis un autre fichier seront à corriger. C'est un coût de DX réel, pour un
   gain de cohérence. À trancher avec l'équipe.
5. **Suppression de `?:`.** Le `match` à deux bras est plus long. Les calculs
   simples (`a < b ? a : b`) y gagnent en clarté, mais deviennent plus verbeux. Le
   coût est assumé, conforme à la préférence du projet.
6. **Parenthèses de tête.** Retirer les parenthèses de `if`, `while`, `for` est
   un changement de frappe, sans gain de sens. Il faut le justifier par la
   cohérence avec `match`. Un désaccord est possible : on peut garder les
   parenthèses partout (`match (x) {`), qui est aussi cohérent.
7. **`thread` et `await within` comme mots.** Deux mots nouveaux. Le coût dans
   le lexeur est faible, mais un identifiant `thread` ou `within` existant dans les
   programmes utilisateurs est cassé.

### F.2 Objections à anticiper

- **« Le `own` au site d'appel est du bruit. »** Réponse : c'est l'information
  que le compilateur utilise pour prouver l'absence d'alias. Un lecteur voit
  l'effet sans lire la signature. Je le garde.
- **« `let` qui fige un objet mais pas ses champs est un mensonge. »** C'est
  une vraie limite. Je propose de la garder, mais de la documenter comme la
  seule exception au principe « un mot, un sens », avec sa raison (un handle
  n'est pas une valeur).
- **« `await` sur tout, c'est trop large. »** Le consommateur est toujours le
  même mot, et le type du handle choisit le backing. C'est la règle actuelle
  (E0719) rendue visible.
- **« Le `=>` de lambda et celui de `match` sont deux sens. »** Ils ont un seul
  sens : « donne ce résultat ». Le type de fonction, lui, ne l'utilise plus.

### F.3 Ce que je ne touche pas

- Le principe `pub`, `pub(file)`, `pub(crate)`, `pub(derived)`. Il est lisible.
- Les tier et les verbes d'ownership, sauf la règle de `copy`.
- `Shared<T>` comme type et `share new` comme construction (E0034).
- `i32<0..28>` : une forme unique et utile.
- `?.`, `??`, `??=`, `&&=`, `||=`. Les opérateurs de nullabilité sont cohérents.
- `===` pour l'identité, `==` pour le contenu via `equals`.
- Les noms en `camelCase`, les types en `PascalCase`, les constantes en
  `SCREAMING_SNAKE`. Ces règles sont déjà uniformes, sauf les variantes d'enum
  (`FileOpenMode::READ` contre `Sort::Up`, signalé par un lecteur). Il faut
  choisir un style pour les variantes : je propose `PascalCase` partout.

---

## Partie G. Top 10 des changements, par impact

1. **Règle de copie à la déclaration** (`struct` contre `owned struct`). Supprime
   le défaut « le sens d'une ligne dépend du contenu du type ».
2. **`implements` et `extends`** pour toutes les relations de type. Libère `:`
   pour son seul sens de type.
3. **Un seul `await` consomme tous les handles**, avec `within` et `await all`.
   Supprime `join`, `timeout` méthode, `Async::all`, `Thread::run`/`create`.
4. **`fn` pour tout corps de membre**, avec `fn drop(self)` et `constructor`
   comme seule exception nommée.
5. **Un seul choix de valeur** (`match`). Supprime `?:`.
6. **`::` pour le statique, `.` pour l'instance.** Supprime `i8.from`, `i32.MAX`.
7. **Type de fonction `fn(A) : R`** : `=>` ne porte plus qu'un seul sens.
8. **Un seul délimiteur et une seule interpolation de chaîne**, avec `"""`
   pour le multiligne et refus du `+` entre chaîne et non-chaîne.
9. **Convention d'échec unique pour les collections** (absence = nullable,
   faute d'indice = exception) et `.length` partout.
10. **Annotations : `name: value` pour les arguments**, mots nus pour les
    ensembles fermés, chaînes pour l'extérieur. Supprime `=` dans les annotations.

---

## Partie H. Les trois points où les autres experts se tromperont

1. **Ils garderont la conformité structurelle comme un gain d'ergonomie.** Elle
   réduit l'écriture, mais elle cache la relation de type à la lecture. Pour une
   syntaxe qui doit se lire sans ouvrir les déclarations, c'est une dette. Le
   prix de `implements` est une ligne par classe.
2. **Ils proposeront de garder `copy` et `own` comme équivalents à travers tous les
   types, en laissant le compilateur décider.** C'est exactement la règle qui
   change avec le contenu. Le bon endroit pour la décision est la déclaration,
   pas l'usage.
3. **Ils défendront le `?:` ou le `if` en expression, par souci de concision.**
   Le projet a déjà choisi `match`. Un second moyen de choisir une valeur crée
   une précédence, des parenthèses et une dérive. La concision est un faux gain
   à la lecture.

---

## Partie I. Grammaire-cible (esquisse EBNF informelle)

```ebnf
programme     = { élément } ;
élément       = { annotation } [ visibilité ] ( fn | classe | struct | enum
              | trait | impl | exception | constante | importation | externe ) ;

annotation    = "@" nom [ "(" argument { "," argument } ")" ] ;
argument      = nom ":" ( mot | chaîne | nombre ) | ( mot | chaîne | nombre ) ;

fn            = [ "async" ] "fn" nom [ "<" paramètres_type ">" ]
                "(" [ paramètre { "," paramètre } ] ")" ":" type
                [ "!" type_erreur { "," type_erreur } ]
                [ "where" nom ":" borne ]
                bloc ;
paramètre     = [ "mut" | "own" ] nom ":" type [ "=" expr ] ;
récepteur     = "self" | "mut" "self" | "own" "self" ;

type          = nom [ "<" type { "," type } ">" ]
              | type "[" [ expr ] "]"
              | type "|" "null"
              | type "<" intervalle ">"
              | "(" type { "," type } ")"
              | "fn" "(" [ type { "," type } ] ")" ":" type
              | "extern" chaîne "fn" "(" [ type { "," type } ] ")" ":" type
              | "ptr" [ "<" type ">" ] ;

classe        = [ annotation ] "class" nom [ "<" paramètres_type ">" ]
                [ "extends" nom ] [ "implements" nom { "," nom } ]
                "{" { membre } "}" ;
membre        = [ visibilité ] [ "static" ] [ "readonly" ]
                ( champ | fn | "constructor" "(" params ")" bloc
                | "fn" "drop" "(" "self" ")" ":" "void" bloc ) ;
champ         = nom ":" type [ "=" expr ] ";" ;

struct        = [ annotation ] [ "owned" ] "struct" nom [ "<" paramètres_type ">" ]
                [ "implements" nom { "," nom } ] "{" { champ } "}" ;

enum          = "enum" nom [ "as" entier_type ] [ "implements" nom { "," nom } ]
                "{" { variante | fn } "}" ;
variante      = nom [ "(" type { "," type } ")" ] [ "=" expr ] ;

trait         = "trait" nom [ "<" paramètres_type ">" ] [ "extends" nom { "," nom } ]
                "{" { fn_signature [ bloc ] } "}" ;
impl          = "impl" nom "for" type "{" { fn } "}" ;

exception     = "exception" nom [ "extends" nom ] "{" { champ | constructor | fn } "}" ;

visibilité    = "pub" [ "(" ( "file" | "crate" | "derived" ) ")" ] ;

instruction   = "let" [ nom ":" type ] "=" expr ";"
              | "var" ( nom | "(" nom { "," nom } ")" ) [ ":" type ] "=" expr ";"
              | "drop" expr ";"
              | "defer" ( instruction | bloc )
              | "throw" expr ";"
              | "return" [ expr ] ";"
              | "if" expr bloc [ "else" ( "if" expr bloc | bloc ) ]
              | "while" expr bloc
              | "for" nom "of" ( expr_intervalle | expr ) bloc
              | "match" expr "{" { motif [ "if" expr ] "=>" expr "," } "}"
              | "synchronized" "(" expr ")" bloc
              | "unsafe" bloc
              | "try" [ "(" ressource { "," ressource } ")" ] bloc
                { "catch" nom ":" type bloc } [ "finally" bloc ]
              | expr ";" ;

expr          = littéral | nom | expr "." nom [ args ] | expr "[" expr "]"
              | nom "::" nom [ args ]
              | expr [ "catch" nom ( "=>" expr | bloc ) ]
              | "own" expr | "copy" expr | "share" expr | "share" "new" nom args
              | "unshare" expr | "downgrade" expr | "upgrade" expr
              | "new" type args | "new" "unzeroed" type "[" expr "]"
              | "spawn" appel | "thread" appel | "await" expr [ "within" expr ]
              | "await" "all" expr
              | expr "as" type | expr "is" type | expr "!is" type
              | expr "??" expr | expr "?." nom
              | "(" expr ")" | "(" expr "," expr { "," expr } ")" ;

appel         = nom [ "<" type { "," type } ">" ] "(" [ arg { "," arg } ] ")" ;
arg           = [ "mut" | "own" | "copy" ] [ nom ":" ] expr ;
```

Remarques sur la grammaire. Les mots `own`, `copy`, `mut` au site d'appel sont
un préfixe d'argument, et non un opérateur. `share`, `unshare`, `downgrade`,
`upgrade` sont des préfixes d'expression. La seule forme postfixe est `catch`.
Les `as`, `is`, `!is` restent infixes. La forme `T[N](v)` reste pour le remplissage ;
`i32[4]` seul disparaît.

---

## Partie J. Ce que contient `scratch.axle`

Le programme `scratch.axle` (dans le même dossier) est un pipeline d'analyse de
journaux : lecture par fragments, canal borné, consommateurs, agrégation dans un
index partagé, rapport par trait, interop C, annotations de vectorisation. Il
exerce :

- `owned struct` et `struct` avec défauts, `@derive(Eq)` sur un struct ;
- `class` avec `extends` et `implements`, `pub(derived)`, `pub(file)`, `pub static`,
  `readonly`, `constructor`, `fn drop(self)` ;
- `enum` avec valeurs explicites, méthodes, variantes à charge, `implements` ;
- `trait` avec `extends` et méthode par défaut, `impl Trait for i32` ;
- `exception` avec `super(...)`, `throw E(args)`, `! E1, E2` ;
- `Shared<T>` avec `share new`, `synchronized`, `AtomicI64`, `ReentrantLock` ;
- `spawn`, `thread`, `await ... within`, `await all`, `async fn`, `await sleep` ;
- `try (r : T = init)`, `catch e => v`, `catch e { ... }`, `finally`, `defer` ;
- `match` exhaustif avec or-pattern, bornes `i32<0..24>`, `T | null`, `??` ;
- `for x of xs`, `while`, `break`, `continue`, `own`, `copy`, `drop x;` ;
- `where` sur une méthode générique, `fn(Record) : bool` comme type ;
- `@vectorize(width: 4)`, `@unroll(4)`, `@link(symbol: "getpid")`, `@derive(Eq)` ;
- chaînes `"..."` avec `${}`. La forme `"""` multiligne décrite en C.13 n'est
  pas exercée dans le fichier.

Le programme ne compile pas avec le compilateur actuel, par design : il sert à
juger la lisibilité de la cible. Quelques noms de stdlib (`cli::option`,
`BoundedChannel<T>`, `File::create`, `BufferedReader::open`) sont supposés
exister ou être renommés ; ils ne sont pas vérifiés.

---

## Partie K. Notes de méthode et limites

- Les citations de pages délivrées par les lecteurs délégués sont celles de leur
  rapport. Je les ai recoupées sur les points les plus structurants (`:` dans
  l'en-tête, `copy` et E0794, `await` et `join`, `.timeout`, `Console::println`,
  `size()` contre `.length`, `set` qui rend `bool`, `@link(symbol = …)`).
- Je n'ai pas lu une à une les lignes de `internals/` ni `optimisations/` : je
  n'y ai rien trouvé qui touche la syntaxe utilisateur.
- Le désaccord entre pages sur `==` des classes (point A.2, 22) n'est pas tranché
  dans ce document : il faut lire le code de `equals` et de `===` avant de l'écrire.
- Les comptages (2108, 20, 416, 32, 111, 217, 108, 2) sont des `git grep` ;
  ils comptent des lignes ou des fichiers selon le cas, comme indiqué.
