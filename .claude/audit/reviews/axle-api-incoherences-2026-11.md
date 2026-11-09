# Incohérences de l'API et de la syntaxe d'Axle — par l'exemple

**Date** : 2026-11-05
**Méthode** : chaque fiche est une paire de bouts de code Axle. Le premier montre
ce que la surface **promet** (doc, mot-clé, signature), le second ce que le
compilateur **fait**. Les résultats marqués `// →` ont été obtenus avec
`target/debug/axle` (0.19.0-dev, f46f889) ; les autres sont lus dans la doc ou la
signature stdlib.
**Version longue (analyse + remédiations)** :
[`axle-surface-syntax-review-2026-11.md`](axle-surface-syntax-review-2026-11.md).

Légende : `// ✗` = incohérence, `// ✓` = ce qui marche déjà et qu'il faut garder,
`// →` = résultat observé. **Dans un même bloc, chaque ligne `✗` est une
tentative séparée** : le programme complet ne compilerait pas, c'est le point.

> **Mise à jour du 2026-11-07.** Les fiches `API-03` à `API-08` (`own` sur `Shared`, les trois vocabulaires de `Shared`, `try_unwrap`, `downgrade` / `upgrade`, `free` mot-clé, `Shared<T[]>`) sont retirées, ainsi que `API-31` (`self` explicite : décidé, il le reste) : le code les a livrées (`share` / `unshare` / `downgrade` / `upgrade`, `new T[n]`, `drop x;`) ou le ledger les porte (`own` sur `Shared` : `§484`).

---

## 1. Mémoire et propriété — le noyau

### API-09 — `mut` n'est pas exclusif

```axle
class C { pub n : i32; constructor() { self.n = 0; } }

fn f(mut a : C, mut b : C) : void { a.n = 1; b.n = 2; }

fn main() : i32 {
    let c = new C();
    f(c, c);          // ✓ deux `mut` sur le même objet
    return c.n;       // → 2
}
```

**Verdict ✗ (par la doc, pas par le code)** : `mut` veut dire « peut écrire »,
pas « écriture unique ». Un lecteur venu de Rust croit à un `&mut` exclusif.
Le code est conservateur (pas de `noalias` sans `own` seul), donc pas de
miscompile — mais le nom ment sur son contrat.

**Cible** : soit l'écrire noir sur blanc, soit nommer l'exclusivité :

```axle
fn f(unique a : C, unique b : C)   // exclusivité prouvée
fn f(mut a : C, mut b : C)         // écriture non exclusive, documentée
```

---

### API-10 — Les lambdas capturent les scalaires et `Shared`, pas le reste

```axle
struct P { x : i32; y : i32; }

class C {
    pub n : i32;

    pub fn callback(self) : (i32) => i32 {
        return (x : i32) => self.n + x;   // ✗ E0700 — capturing `self` is not supported
    }
}

fn main() : i32 {
    let p = P { x: 1, y: 2 };
    let f = () => p.x;            // ✗ E0731 — cannot capture a non-scalar by value
    return 0;
}
```

**Verdict ✗** : un callback qui capture un `struct`, une `string`, un `self` ou
une autre closure est refusé. Les trois quarts des usages d'un callback.

**Cible** :

```axle
let f = () => p.x;              // struct copiable : capture par valeur
let cb = () => self.n;          // `self` copié (struct) ou co-possédé (Shared)
let g = move (x : i32) => buf[x];   // capture explicite d'un possédé
```

---

## 2. Égalité

### API-11 — Cinq régimes pour `==`

```axle
enum Color { Red, Green }
class Box { pub n : i32; constructor() { self.n = 0; } }
struct P { pub x : i32; }

fn main() : i32 {
    let c1 = Color::Red;
    let c2 = Color::Red;
    if (c1 == c2) { … }            // ✓ compare le tag

    let s1 = "abc";
    let s2 = "ab" + "c";
    if (s1 == s2) { … }            // ✓ compare le contenu

    let b1 = new Box();
    let b2 = new Box();
    if (b1 == b2) { … }            // ✓ compare l'adresse — faux pour deux boîtes vides

    let p1 = P { x: 1 };
    let p2 = P { x: 1 };
    if (p1 == p2) { … }            // ✗ E0761 — aggregate has no equality
    return 0;
}
```

Et la classe « égale par valeur » demande un troisième chemin :

```axle
@derive(Eq)
class Money { pub cents : i64; }
if (m1.equals(m2)) { … }          // ni `==`, ni `===`
```

**Verdict ✗** : tag, contenu, adresse, refus, plus `equals()` — cinq règles pour
un opérateur. `==` sur deux classes compare l'identité, ce que personne
n'attend en lisant « égal ».

**Cible** :

```axle
if (a == b) { … }    // structurel : struct champ à champ, enum tag+payload,
                     // class → @derive(Eq) ou erreur
if (a is b) { … }    // identité référentielle, classes/handles seulement
```

---

### API-12 — `==` convertit en silence

```axle
fn main() : i32 {
    let n : i64 = 1;
    let m : i32 = 2;

    if (n == m) { … }          // ✓ compile : widening silencieux
    if (n == (m as i64)) { … } // la même chose, mais écrite
    return 0;
}
```

```axle
fn main() : i32 {
    let a : u32 = 1;
    let b : i32 = 1;
    let c = a + b;             // ✗ E0037 — signed/unsigned ne se mélangent pas
    return 0;
}
```

**Verdict ✗** : l'arithmétique exige un cast explicite, l'égalité non. Deux
disciplines pour la même question (« ces deux valeurs sont-elles comparables ? »).

**Cible** : même type statique, littéraux adaptables.

```axle
if (n == m) { … }             // E0772
if (n == (m as i64)) { … }    // ✓
if (n == 0) { … }             // ✓ le littéral s'adapte
```

---

### API-13 — `===` ne fait rien de plus que `==`, sauf refuser le widening

```axle
fn main() : i32 {
    let a = "xy";
    let b = "x" + "y";
    if (a === b) { … }        // ✓ contenu — exactement comme `==`

    let n : i64 = 1;
    let m : i32 = 1;
    if (n === m) { … }        // ✗ E0772 — le seul effet de `===`
    return 0;
}
```

**Verdict ✗** : `===` n'est pas l'identité (sur une string c'est le contenu, sur
un objet c'est l'adresse, comme `==`). Son unique apport est un refus de
conversion — ce que `==` devrait faire.

**Cible** : supprimer `===`, déplacer la règle sur `==`, et nommer l'identité :

```axle
if (a == b) { … }    // structurel, sans conversion
if (a is b) { … }    // même objet
```

---

## 3. Échec et absence

### API-14 — Quatre protocoles pour un même index hors-bornes

```axle
use std::collections::ArrayList;

fn main() : i32 {
    let xs : ArrayList<i32> = new ArrayList<i32>();
    xs.add(10);

    let a = xs[3];            // → abort du processus, non rattrapable
    let b = xs.get(3);        // → null
    let c = xs.set(3, 7);     // → false, rien n'est écrit
    let d = xs.removeAt(3);   // → throw IndexOutOfBoundsException (checked)
    return 0;
}
```

**Verdict ✗** : la même condition traverse la bibliothèque par quatre canaux.
L'opérateur `[]` abort, `removeAt` lève : le même index a deux comportements
selon l'orthographe.

**Cible** — un canal par intention :

```axle
let x = xs.get(10);        // lecture : T | null
let ok = xs.set(10, v);    // écriture : bool
let rm = xs.removeAt(10);  // retrait : T | null
let y = xs[10];            // abort : bug de programme, documenté
let z = xs.at(10);         // checked : T ! IndexOutOfBoundsException
```

---

### API-15 — La valeur d'un `catch`-expression dépend d'un point-virgule

```axle
fn parse(t : string) : Config ! ParseException { … }

fn main() : i32 {
    let cfg = parse(text) catch e {
        defaultConfig();       // ✓ valeur du handler (point-virgule)
    };

    let v = parse(text) catch e {
        println("boom");       // ✗ E0001 — handler sans valeur ni sortie
    };
    return 0;
}
```

**Verdict ✗** : un `;` change le sens (instruction vs expression), et le
diagnostic est le fourre-tout E0001.

**Cible** — handler = bloc-expression, comme un corps de `match` :

```axle
let cfg = parse(text) catch e { defaultConfig() };
let v   = parse(text) catch e { fallback };
```

---

### API-16 — `throw NotFound(path)` oui, `throw new NotFound(path)` non

```axle
class Config { constructor(name : string) { } }

exception NotFound {
    path : string;
    constructor(path : string) { super("not found"); self.path = path; }
}

fn main() : i32 {
    let c = new Config("x");        // ✓ une classe se construit avec `new`
    throw NotFound("a.txt");        // ✓ une exception se construit sans `new`

    throw new NotFound("a.txt");    // ✗ E0001 — redundant `new` in throw position
}
```

**Verdict ✗** : deux grammaires de construction pour des corps identiques, selon
la position d'usage. Un lecteur venu de Java/C#/TS désapprend `new`.

**Cible** : `throw` prend une expression ; `new` reste admis partout.

```axle
let e = new NotFound("a.txt");
throw e;
throw new NotFound("a.txt");    // ✓ sucre accepté
```

---

### API-17 — `panicMsg` ne peut pas occuper une place de valeur

```axle
use std::ffi::runtime::panicMsg;

fn f(x : i32 | null) : i32 {
    if (x == null) {
        panicMsg("null");       // type `void` — le flux ne sait pas que la branche meurt
    }
    return x.value;             // ✓ compile, mais sans narrowing
}
```

**Verdict ✗** : il n'existe pas de type `Never` ; le seul abort du langage ne
narrow pas et ne remplit aucun slot.

**Cible** :

```axle
fn f(x : i32 | null) : i32 {
    if (x == null) { panic("null"); }   // Never : branche non retournante
    return x.value;                      // narrowing appliqué
}
```

---

### API-18 — La division flottante par zéro abort, contre IEEE

```axle
fn main() : i32 {
    let x : f64 = 0.0;
    let w : f64 = 1.0 / x;      // → "axle: float division: divisor is zero", exit 1
    return 0;
}
```

```axle
// docs/src/language/tour.md:185
// "f32 / f64 — IEEE-754 floats"
```

**Verdict ✗** : un `f64` qui se dit IEEE ne produit ni `Inf` ni `NaN`. Le
filtrage numérique (`1/x`, inversion de matrice, pondération) devient un
terrain d'aborts, et chaque division doit être gardée — ce qui casse la
vectorisation.

**Cible** : abort pour les entiers, IEEE pour les flottants.

```axle
let q : i32 = a / 0;        // E0019 / abort runtime
let w : f64 = x / 0.0;      // +Inf / -Inf / NaN
```

---

### API-19 — `Thread.join()` lève une exception checked sur le chemin heureux

```axle
use std::concurrent::Thread;

fn work() : void { }

fn main() : i32 {
    let t : Thread = Thread::run(work);
    t.join();                 // ✗ E0005 — join may raise IllegalStateException
    return 0;
}
```

**Verdict ✗** : l'usage normal d'un handle valide oblige à déclarer
`! IllegalStateException` ou à envelopper dans un `try`. Une attente qui réussit
ne devrait pas être un échec déclaré.

**Cible** : `join` infaillible sur un handle valide ; le throw réservé au
double-join, avec un type d'erreur distinct.

---

## 4. Flux de contrôle

### API-20 — `if` est une instruction, `match` et `?:` sont des expressions

```axle
fn main() : i32 {
    let lum : f64 = 0.8;

    let level = lum > 0.5 ? 7 : 3;             // ✓ expression
    let level2 = match lum > 0.5 {             // ✓ expression
        true  => 7,
        false => 3,
    };
    let level3 = if (lum > 0.5) { 7 } else { 3 };   // ✗ PARSE — unexpected `if`
    return 0;
}
```

**Verdict ✗** : trois constructions de choix voisines, deux expressions et une
instruction. Le `?:` imbriqué est le seul recours pour choisir une valeur.

**Cible** : `if` expression, branches de type commun.

```axle
let level = if (lum > 0.5) { 7 } else { 3 };
```

---

### API-21 — `for…of` refuse une string et un range nommé

```axle
fn main() : i32 {
    let s = "abc";
    let r = 0..3;

    for (c of s) { … }       // ✗ E0517 — string is not iterable
    for (i of r) { … }       // ✗ E0517 — range must be written in the header
    for (i of 0..3) { … }    // ✓
    for (c of "abc") { … }   // ✗ E0517 — même littéral string
    return 0;
}
```

**Verdict ✗** : « ranges are first-class values », mais un range nommé n'est
pas itérable ; une string n'est jamais itérable, même pour lire des caractères.

**Cible** :

```axle
for (c of s) { … }       // char, ordre des codepoints
for (i of r) { … }       // un range est une valeur, donc itérable
```

---

### API-23 — Pas de label, donc un drapeau pour sortir de deux boucles

```axle
fn main() : i32 {
    let mut found : bool = false;
    for (r of rows) {
        for (c of r.cells) {
            if (c.id == needle) { found = true; break; }
        }
        if (found) { break; }
    }

    outer: for (r of rows) {          // ✗ PARSE — labels inexistants
        for (c of r.cells) {
            if (c.id == needle) { break outer; }
        }
    }
    return 0;
}
```

**Verdict ✗** : un état mutable, deux tests et un lecteur qui reconstitue
l'intention, pour une construction standard depuis Java 1995.

**Cible** : labels optionnels.

```axle
outer: for (r of rows) {
    for (c of r.cells) {
        if (c.id == needle) { break outer; }
    }
}
```

---

### API-24 — Deux orthographes de chaque tête de contrôle, une seule documentée

```axle
fn main() : i32 {
    if (1 < 2) { … }        // ✓
    if 1 < 2 { … }          // ✓ aussi
    while (true) { break; } // ✓
    while true { break; }   // ✓ aussi
    match (1) { _ => 0 };   // ✓
    match 1 { _ => 0 };     // ✓ aussi
    return 0;
}
```

`axle fmt` normalise :

```text
if 1 < 2 { … }      →  if (1 < 2) { … }
for i of 0..3 { … } →  for (i of 0..3) { … }
```

**Verdict ✗ (cohérence, pas bug)** : le parseur accepte deux grammaires, le
formateur en choisit une, la doc n'en montre qu'une. Le langage a deux
orthographes ; l'outillage en cache une.

**Cible** : une seule forme acceptée par le parseur — parenthèses sur
`if`/`while`/`for…of`, aucune sur `match`.

---

## 5. Déclarations et types

### API-26 — Trois évaluateurs de constantes

```axle
const MAX : i32 = 1000;        // ✓ littéral
const PAGE : i32 = 2 * 8;      // ✗ E0720 — opérateur refusé

struct Grid { size : i32 = 2 * 8; }    // ✓ opérateur accepté
class Buf  { cap  : i32 = 2 * 8; }     // ✓ tout est accepté
```

**Verdict ✗** : la même expression est constante pour un défaut de `struct`,
pas pour un `const`. Le cas « négation seule » (`-5`) existe parce que
l'évaluateur refuse les opérateurs unaires.

**Cible** : un évaluateur unique (littéraux, opérateurs purs, chemins `::`) pour
`const`, `static`, défauts de struct et de classe.

```axle
const MAX : i32 = 1000;
const PAGE : i32 = 2 * 8;
const NEG : i32 = 0 - 5;
struct Grid { size : i32 = PAGE; }
```

---

### API-27 — `type X = Y` n'est pas un alias

```axle
type UserId = i64;

fn main() : i32 {
    let u : UserId = 4;        // ✗ E0001 — le littéral est i32, UserId est distinct
    let n : i64 = u;           // ✗ E0001 — UserId n'est pas i64
    return 0;
}
```

**Verdict ✗** : le mot `type` et la doc disent « alias » ; le compilateur crée
un `TypeId` distinct et un wrapper d'un champ. C'est un `newtype` qui s'ignore.

**Cible** : nommer les deux notions.

```axle
type UserId = i64;             // alias transparent, zéro TypeId
newtype UserId = i64;          // type nominal, conversions explicites
```

---

### API-28 — Le backing d'un enum vit dans la liste des supertypes

```axle
enum Level : i8, Area { Low, High }    // ✓ parse : i8 = backing, Area = trait
class Sprite : Node, Renderable { … }  // Node = base, le reste = traits
exception ConfigError : AppError { … } // AppError = base
```

**Verdict ✗** : la même position change de nature selon le mot-clé. Un outil
doit connaître la déclaration pour lire la liste.

**Cible** : le backing dans le nom.

```axle
enum Level(i8) : Area { Low, High }
class Sprite : Node, Renderable { … }
```

---

### API-29 — `@derive` manque exactement là où le boilerplate est

```axle
@derive(Eq, ToString)
class Tag { id : i32; }          // ✓

@derive(Eq)
struct Point { x : i32; y : i32; }   // ✗ E0012 — @derive does not apply to a struct

@derive(Eq)
enum Shape { Circle(i32), Rect(i32, i32) }   // ✗ E0012

@derive(Eq)
class Box<T> { v : T; }          // ✗ parse — @derive is not supported on a generic class
```

**Verdict ✗** : le boilerplate que `@derive` existe pour tuer est préservé sur
les types de données (struct, enum) et les génériques.

**Cible** :

```axle
@derive(Eq, Ord, ToString)
struct Point { x : i32; y : i32; }

@derive(Eq)
enum Shape { Circle(i32), Rect(i32, i32) }
```

---

### API-30 — Impossible d'écrire un AST, un JSON ou un arbre de décision

```axle
enum Expr {
    Num(f64),
    Add(Expr, Expr),      // ✗ E0001 — payload of a payload-bearing enum
    Pair(Point),          // ✗ E0001 — struct payload
}
```

**Verdict ✗** : le langage vend le `match` exhaustif, puis refuse la structure
qui le justifie. Le contournement est `Shared<Expr>` partout, avec refcount et
allocation par nœud.

**Cible** : boxage automatique des payloads non inline.

```axle
enum Expr {
    Num(f64),
    Add(Expr, Expr),      // boxé par le compilateur
    Pair(Point),          // inline si petite
}
```

---

### API-32 — Variante nue dans un `match`, qualifiée partout ailleurs

```axle
enum Shape { Circle(i32), Rect(i32, i32), Empty }

fn main() : i32 {
    let s = Shape::Circle(5);        // dehors : `Shape::` obligatoire

    return match s {
        Circle(r) => r,              // dedans : nu autorisé
        Rect(w, h) => w * h,
        Empty => 0,
    };
}
```

**Verdict ✗ (mineur)** : la même variante s'écrit de deux façons selon la
position. Une résolution par type attendu marcherait aussi bien dehors
(`let s : Shape = .Circle(5)`).

---

## 6. Modules, annotations, diagnostics

### API-33 — Un import dépend de l'unicité globale du dernier segment

```axle
use std::math;            // ✓ tant que `math` est unique dans la stdlib
use std::numeric::math;   // ✓ stable par construction, mais jamais montré

// demain, un second module `math` dans une dépendance :
use std::math;            // ✗ E0014 — undefined, sans qu'aucune ligne locale n'ait changé
```

**Verdict ✗** : la validité d'un `use` dépend de l'état global de la
bibliothèque. C'est la non-localité que le système de modules existe pour
empêcher.

**Cible** : chemin entier uniquement.

```axle
use std::numeric::math;
```

---

### API-34 — Trois grammaires d'arguments pour un même `@`

```axle
@derive(Eq, ToString)         // positionnel
@vectorize(width: 4)          // nommé, deux-points
@link(symbol = "write")       // nommé, égal
```

**Verdict ✗** : trois mini-grammaires pour le même rôle, documentées sur trois
pages. Le lecteur doit reconnaître les trois.

**Cible** : positionnel pour les ensembles, `key: value` partout ailleurs.

```axle
@derive(Eq, ToString)
@vectorize(width: 4)
@link(symbol: "write")
```

---

### API-35 — `E0001` pour huit diagnostics différents

```axle
match c { SPACE => 1 }             // E0001 — non-exhaustive
enum E { P(S) }                    // E0001 — payload struct refusé
match c { 'a'..9 => 1 }            // E0001 — bornes de natures mixtes
let x = parse(t) catch e { print("x"); }   // E0001 — handler sans valeur
```

**Verdict ✗** : chercher `E0001` ne mène à rien d'unique ; un éditeur ne peut
pas associer d'aide stable, une équipe ne peut pas citer un diagnostic.

**Cible** : un code par diagnostic (le format `E0501-use-after-move` est déjà
la preuve que c'est faisable).

---

### API-36 — Trois séparateurs pour le même « ou »

```axle
fn load() : Config ! IOException, ParseException { … }   // erreur : virgule

try {
    load();
} catch e : IOException | ParseException { … }           // union : pipe

let v : Config | null;                                    // absence : pipe
```

**Verdict ✗** : `!` sépare par virgule, `catch` et `| null` par pipe. Trois
listes de types, deux ponctuations, aucune règle.

**Cible** : le pipe partout.

```axle
fn load() : Config ! IOException | ParseException { … }
```

---

### API-37 — `let` déstructure un tuple, `match` refuse le même tuple

Le problème n'est pas `let` : c'est que **`let` et `match` n'ont pas la même
grammaire de motif**, alors que les deux déstructurent une valeur.

```axle
fn main() : i32 {
    let pair = (1, 2);

    let (a, b) = pair;           // ✓ `let` sait déstructurer un tuple
    return a + b;

    return match pair {          // ✗ PARSE — Expected pattern, found `(`
        (x, y) => x + y,
    };
}
```

Ce que ça interdit, concrètement — brancher sur deux valeurs à la fois :

```axle
fn quadrant(x : i32, y : i32) : string {
    return match (x, y) {        // ✗ ne parse pas
        (0, 0) => "origin",
        (_, 0) => "x-axis",
        (0, _) => "y-axis",
        _      => "elsewhere",
    };
}

// aujourd'hui : une cascade de if, ou deux match imbriqués
```

Et le même motif dépend du mot-clé de déclaration :

```axle
struct P { x : i32; y : i32; }
class  Q { pub x : i32; pub y : i32; constructor() { self.x = 1; self.y = 2; } }

fn main() : i32 {
    let p = P { x: 1, y: 2 };
    let a = match p { P { x: v, y: _ } => v };   // ✗ E0776
                                                  // "a value-type struct has no pointer
                                                  //  for the pattern to read through"

    let q = new Q();
    let b = match q { Q { x: v, y: _ } => v };   // ✓
    return a + b;
}
```

**Pourquoi E0776** : le lowering d'un motif de struct lit les champs **à travers
un pointeur**. Une classe en est un ; un `struct` valeur est inline, donc il
faudrait lire les créneaux sur place (ou copier la valeur). C'est un manque
d'implémentation, pas une impossibilité sémantique — et le message expose la
raison interne (« no pointer ») au lieu de dire quoi faire.

**Pourquoi c'est un problème** : `match` est vendu comme le choix exhaustif.
Un tuple et un struct sont les formes de données quotidiennes. Aujourd'hui,
`let` déstructure les tuples (sans branches ni exhaustivité), `match`
déstructure les classes et les enums, et aucun des deux ne couvre les deux.
On ne peut donc pas écrire le `match` à quatre cas qui est le cas d'école.

**Cible** — exigence confirmée : le motif de tuple doit fonctionner, et un
`struct` valeur doit se déstructurer comme une classe.

```axle
fn quadrant(x : i32, y : i32) : string {
    return match (x, y) {
        (0, 0) => "origin",
        (_, 0) => "x-axis",
        (0, _) => "y-axis",
        _      => "elsewhere",
    };
}

fn origin(p : P) : bool {
    return match p {
        P { x: 0, y: 0 } => true,
        P { .. }         => false,
    };
}
```

---

## 7. API de la bibliothèque standard

### API-38 — `length` est une propriété, `size` une méthode

```axle
use std::collections::ArrayList;

fn main() : i32 {
    let s = "abc";
    let n = s.length;              // propriété

    let xs : ArrayList<i32> = new ArrayList<i32>();
    let m = xs.size();             // méthode

    return n + m;
}
```

**Verdict ✗** : la règle annoncée (« méthodes OO, `size()` not `len` ») est
contredite par la string, sans justification dans la doc utilisateur.

**Cible** : une règle unique — propriété pour un état stocké, méthode pour un
calcul — et l'appliquer aux deux.

---

### API-39 — Quatre niveaux pour « écrire »

```axle
fn main() : i32 {
    print("a");                    // builtin préimporté
    println("b");                  // builtin préimporté
    Console::print("c");           // classe du runtime
    Console::println("d");         // classe du runtime

    let w = new PrintWriter(stream);
    w.print("e");                  // méthode de flux
    return 0;
}
```

**Verdict ✗** : le même verbe à quatre niveaux, sans règle de choix. Un débutant
ne sait pas lequel est « le bon ».

**Cible** : un point d'entrée par intention.

```axle
println("hi");                 // console, cas courant
Console.errorln("boom");       // erreur
w.println("hi");               // flux
```

---

### API-40 — `Thread` n'est pas dans le prélude, `Future` si

```axle
fn work() : i32 { return 1; }

fn main() : i32 {
    let f : Future<i32> = spawn work();   // ✓ type du langage, aucun import
    let r = await f;

    let t : Thread = Thread::run(work);   // ✗ E0002 — `Thread` is not in scope
    return r;
}
```

**Verdict ✗** : deux types de la même famille de concurrence, deux statuts de
préimport.

**Cible** : `Future`, `Shared`, `Weak`, `Thread` ensemble, au prélude.

---

### API-41 — Les mutations ne retournent jamais la même chose

```axle
use std::collections::{ArrayList, HashMap};

fn main() : i32 ! IndexOutOfBoundsException {
    let mut xs : ArrayList<i32> = new ArrayList<i32>();
    let a = xs.add(1);        // bool — et toujours true
    let b = xs.set(0, 2);     // bool — false si hors-bornes
    let c = xs.pop();         // i32 | null
    let d = xs.removeAt(0);   // i32 ! IndexOutOfBoundsException

    let mut m : HashMap<string, i32> = new HashMap<string, i32>();
    m.put("k", 1);            // void — rien à inspecter
    return 0;
}
```

**Verdict ✗** : `add` retourne un bool qui ne peut pas être faux, `put` ne
retourne rien, `pop` un nullable, `removeAt` une exception. Quatre conventions
pour des mutations de conteneur.

**Cible** : une règle — `add`/`put` retournent `void` (ils ne peuvent pas
échouer), `set` un bool (il peut rater), `pop`/`removeAt` un nullable, et
l'accès vérifié qui lève s'appelle `at`/`removeAtChecked`.

---

### API-42 — Deux façons de fournir un défaut

```axle
use std::collections::HashMap;

fn main() : i32 {
    let m : HashMap<string, i32> = new HashMap<string, i32>();

    let a = m.get("k") ?? 0;              // ✓
    let b = m.getOrDefault("k", 0);       // ✓ la même chose
    return a + b;
}
```

**Verdict ✗ (mineur)** : `??` et `getOrDefault` coexistent sur chaque lecture.
Deux API pour une intention, donc deux styles dans une base.

**Cible** : garder `get` + `??`, retirer `getOrDefault` (ou l'inverse, mais un
seul).

---

### API-43 — Une méthode qui échoue, un opérateur qui abort, une méthode qui rend null

```axle
fn main() : i32 {
    let s = "12x";
    let n = s.toI32();        // ✗ throw ParseException (checked ; exige try ou `!`)
    let m = "12".toI32();     // ✓ 12

    let neg : f64 = -1.0;
    let r = neg.sqrt();       // → NaN, pas d'exception
    return 0;
}
```

**Verdict ✓/✗** : `toI32` est checked, `sqrt` rend NaN, `get` rend null,
`removeAt` lève. Chaque famille a choisi son canal — mais rien ne dit lequel
s'applique sans lire la signature. La règle « absence = nullable, bug = abort,
condition récupérable = `!` » doit être écrite et appliquée.

---

---

> **Le contrat mémoire cible** (ex-§8 et §9 de ce fichier) vit désormais dans [`proposals/memory/ownership-contract.md`](../proposals/memory/ownership-contract.md), avec ce qui en est livré.
