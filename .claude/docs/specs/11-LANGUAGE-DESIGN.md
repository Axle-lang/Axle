# 11 — DESIGN DU LANGAGE AXLE

> **Destinataire** : Agent Claude Code
> **Objectif** : Référence complète des décisions de design du langage — syntaxe, types, modificateurs, OOP, pattern matching, interop C.
> **Prérequis** : 00-SETUP (architecture), 01-03 (lexer/parser/AST)
> **Estimation** : Document de référence, pas d'implémentation directe

---

## SOMMAIRE

1. [Philosophie](#1-philosophie)
2. [Ordre des déclarations](#2-ordre-des-déclarations)
3. [Système de types](#3-système-de-types)
4. [Nullable et null safety](#4-nullable-et-null-safety)
5. [Modificateurs](#5-modificateurs)
6. [Fonctions](#6-fonctions)
7. [Classes et héritage](#7-classes-et-héritage)
8. [Interfaces](#8-interfaces)
9. [Enums](#9-enums)
10. [Pattern matching](#10-pattern-matching)
11. [Gestion mémoire](#11-gestion-mémoire)
11.5. [Erreurs et exceptions](#115-erreurs-et-exceptions-système-hybride)
12. [Interopérabilité C](#13-interopérabilité-c)
13. [Optimisations compile-time](#14-optimisations)
14. [Exemples complets](#15-exemples-complets)

---

## 1. Philosophie

**Axle = TypeScript syntaxe + contrôle mémoire + système hybride d'erreurs**

| Propriété | Décision |
|-----------|---------|
| Déclaration variable | `const`/`let` explicite avec types |
| Inférence de type | ❌ Aucune — le type est toujours écrit |
| `var` / `auto` | ❌ N'existent pas |
| Mutation | Immutable par défaut (`const`), mutable via `let` |
| Null | Uniquement pour types annotés `\| null` (objets et pointeurs) |
| Primitifs nullables | ❌ Impossible — `i32 \| null` est une erreur de compilation |
| Gestion mémoire | Manuelle (`malloc`/`free`) + auto-defer + RAII |
| **Gestion erreurs** | **Hybride : `throws/try-catch` + `Result<T>` + `panic!()`** |

---

### Système hybride d'erreurs

**3 mécanismes, chacun à son usage** :

1. **`throws` + `try/catch`** → Erreurs attendues que le compilateur FORCE à traiter (comme Java)
   - Ex: `IOException`, `FileNotFound`, réseau, I/O
   - Le compilateur refuse le code tant qu'elles ne sont pas traitées

2. **`Result<T>`** → Erreurs métier (business logic)
   - Ex: `divide()`, validation, calculs complexes
   - Le compilateur recommande de les traiter (lint warning sinon)
   - Permet la composition sans imbrication try/catch

3. **`panic!()`** → Bugs non-recoverables
   - Ex: assertions échouées, index hors limites, invariants violés
   - Crashes avec stacktrace = bug à fixer avant la prod

---

## 2. Ordre des Déclarations

### Ordre canonique

```
[visibilité] [static] [final/const] [volatile/atomic/shared] [async] Type nom = valeur
```

```axle
// Ordre correct
const x: i32 = 42
const MAX: i32 = 100
let volatile flag: i32 = 0
public static final VERSION: i32 = 1
let shared counter: i64 = 0
let atomic running: boolean = true

// Fonctions
public foo():  void { }
public static getValue(): i32 { return 42; }
public async fetchData(url: string): string { }
public static async startServer():  void { }
```

**Règles** :
- Visibilité en premier (`public`, `private`, `protected`)
- `static` après la visibilité
- `final` ou `const` après `static`
- `volatile`, `atomic`, `shared` ensuite
- `async` juste avant le type de retour
- Type puis nom — jamais l'inverse

### Pas de `let`, `const` (mot-clé), `var`, `auto`

```axle
// ❌ INTERDIT — n'existe pas en Axle
let x: i32 = 42
const x: i32 = 42
var x = 42
auto x = 42
x := 42

// ✅ CORRECT
const x: i32 = 42           // immutable (const)
let x: i32 = 42            // mutable (let)
```

La mutabilité est portée par `final`, pas par un mot-clé de déclaration.

---

## 3. Système de Types

### 3.1 Primitifs

```axle
const x: i32 = 42           // 32-bit signed (→ i32 LLVM)
const y: i64 = 42         // 64-bit signed (→ i64 LLVM)
const s: i16 = 10         // 16-bit signed (→ i16 LLVM)
const f: f32 = 3.14       // 32-bit float  (→ f32 LLVM)
const d: f64 = 3.14      // 64-bit double (→ f64 LLVM)
const b: boolean = true     // 1-bit logique (→ i1 LLVM, 1 byte mémoire)
const c: char = 'A'         // Codepoint Unicode 32-bit (→ i32 LLVM)
const s: string = "hello"   // Struct { ptr<byte>, i64 length }
```

**Note** : Les noms `i32`, `i64`, `u8`, etc. ne sont **PAS** des keywords. Ils peuvent exister comme alias dans la stdlib mais ne sont jamais des tokens du lexer.

### 3.2 Pointeurs

```axle
const x: i32 = 42
const p: ptr<i32> = addressof x;          // Pointeur vers int
const pp: ptr<ptr<i32>> = addressof p;    // Pointeur vers pointeur

// Déréférencement
const val: i32 = *p

// Accès méthode via pointeur (sucre syntaxique)
p->field;       // Équivalent à (*p).field
```

**Note** : La syntaxe Axle utilise `ptr<T>` plutôt que `T*`. La flèche `->` est supportée comme sugar.

### 3.3 Tableaux

```axle
// Tableau statique (taille compile-time)
int[10] buffer;            // Stack-allocated, 10 ints
int[3] arr = [1, 2, 3];   // Avec initialisation

// Tableau dynamique (pointer + taille)
ptr<int> dynamic = malloc<int>(100);   // 100 ints sur le heap
defer free(dynamic)
```

### 3.4 Génériques

Les génériques utilisent la monomorphisation (comme C++ templates, Rust generics).

```axle
// Déclaration d'une classe générique
public class ArrayList<T> {
    private data: ptr<T> | null
    private size: i64
    private capacity: i64
    // ...
}

// Déclaration d'une fonction générique
public <T> swap(a: ptr<T>, b: ptr<T>): void {
    const tmp: T = *a
    *a = *b
    *b = tmp
}

// Usage
const list: ArrayList<i32> = new ArrayList<i32>()
const strs: ArrayList<string> = new ArrayList<string>()
```

Chaque instanciation concrète génère un type LLVM spécialisé.

### 3.5 Types composés

```axle
// Struct (stack-allocated, value type)
public struct Point {
    x: i32
    y: i32
}
const p: Point = { x: 10, y: 20 }

// Class (heap-allocated, reference type, avec vtable)
public class User {
    private name: string
    private age: i32

    public constructor(name: string, age: i32) {
        this.name = name
        this.age = age
    }
    public getName(): string { return this.name }
    public getAge(): i32 { return this.age }
}

const user: User = new User("Alice", 30)
```

---

## 4. Nullable et Null Safety

### 4.1 Règle fondamentale

**Les primitifs ne peuvent JAMAIS être null. Le nullable `| null` est réservé aux objets et pointeurs.**

```axle
// ❌ ERREUR — primitifs non-nullables
const x: i32 = null      // E0220: i32 ne peut pas être null
const d: f64 = null      // E0220
const b: boolean = null  // E0220
const c: char = null     // E0220
const s: string = null   // E0220 (string est un primitif Axle)

// ✅ CORRECT — nullable pour objets et pointeurs
User| null user       = null;     // Object nullable
ArrayList<i32>| null  list = null; // Generic object nullable
ptr<int>         p    = null; // Pointer (nullable par nature)
```

**Philosophie** : En bas niveau, les primitifs sont des valeurs directes (pas de pointer). Ajouter nullable à un `int` rajouterait un overhead (flag + padding) contraire à la philosophie d'Axle.

### 4.2 Wrapper classes pour primitifs optionnels

Si tu as besoin d'un primitif "optionnel", utilise une wrapper class :

```axle
// Integer| null, Long| null, Double| null, Boolean| null, Character| null sont des objets
// (wrappers de la stdlib, comme Java)
Integer | null maybeAge = null    // OK — Integer est une class (pointer)
if (maybeAge != null) {
    const age: i32 = maybeAge.intValue()
}
```

### 4.3 Assignabilité

```axle
const user: User = new User("Alice", 30)
let maybe: User | null = user    // ✅ T est assignable à T | null
User| null nullUser  = null;   // ✅ null → T| null

// ❌ T| null n'est PAS assignable à T sans null check
User guaranteed = maybe;  // E0221 : maybe est nullable, accès non protégé

// ✅ Après null check, le compilateur narrow le type
if (maybe != null) {
    User guaranteed = maybe;  // OK — le compilateur sait que maybe != null
}
```

### 4.4 Null narrowing (flow analysis)

```axle
User| null user = findUser("123")

// AVANT le null check : user est nullable
user.getName();  // E0221 : Nullable accessed without null check

// DANS le null check : narrowing actif
if (user != null) {
    user.getName();  // ✅ OK — user est garanti non-null ici
    user.getAge();   // ✅ OK
}

// APRÈS le if : de nouveau nullable
user.getName();  // E0221 : de nouveau nullable

// Pattern alternatif : early return
if (user == null) return
user.getName();  // ✅ OK — compilateur voit le early return
```

### 4.5 Safe navigation (| null.)

```axle
User| null user = findUser("123")
string| null name = user| null.getName();  // OK — retourne null si user est null
int| null len = user| null.getName()| null.length()
```

### 4.6 Représentation mémoire

```
const x: i32 = 42           →  i32 (4 bytes)
const d: f64 = 3.14      →  f64 (8 bytes)
const b: boolean = true     →  i1 (1 byte en mémoire)
User user = new...    →  ptr opaque (8 bytes) → heap
User| null maybe = ...     →  ptr opaque (8 bytes, peut valoir null)
const p: ptr<i32> = addressof x;      →  ptr opaque (8 bytes)
```

Les objets nullable et les objets non-nullable ont **la même représentation mémoire** (8 bytes, un pointer). La distinction est uniquement compile-time.

---

## 5. Modificateurs

### 5.1 `final` — immutable binding

```axle
const MAX: i32 = 100
MAX = 200;              // E0230 : assignment to final variable

// Objets : final bloque la réassignation, pas la mutation interne
final ArrayList<i32> items = new ArrayList<i32>()
items = new ArrayList<i32>();  // E0230
items.add(1);                  // ✅ OK — contenu mutable
```

### 5.2 `const` — constante compile-time

```axle
const PI: f64 = 3.14159265
const VERSION: i32 = 1
const APP_NAME: string = "MyApp"

// La valeur est inlinée par le compilateur (constant folding)
const circumference: f64 = 2 * PI * radius  // → 2 * 3.14159265 * radius
```

Différence avec `final` : `const` exige une valeur littérale connue à la compilation.

### 5.3 `volatile` — visibilité mémoire cross-thread

```axle
let volatile shouldStop: boolean = false
volatile sensorValue: i32 = 0

// Génère des volatile loads/stores dans LLVM IR
// Empêche le CPU de cacher la valeur dans un registre
 worker(): void {
    while (!shouldStop) {   // shouldStop relu depuis la mémoire à chaque fois
        doWork()
    }
}
```

### 5.4 `shared` — variable partagée entre threads

```axle
shared requestCount: i64 = 0
let shared log: ArrayList<string> log = new ArrayList<string>()

// axle_sema (walker HirVisit) vérifie que tout accès à une shared var est protégé par un lock
 handleRequest(): void {
    synchronized {
        requestCount++;  // ✅ OK sous synchronized
    }
}

requestCount++;  // E0303 : data race — shared without lock
```

### 5.5 `atomic` — opérations atomiques

```axle
let atomic counter: i32 = 0

// Les opérations sur atomic sont threadMsafe sans lock
counter++;          // → fetch_add atomique (LLVM atomic RMW)
counter--;          // → fetch_sub atomique
const val: i32 = counter;  // → atomic load
```

### 5.6 `static` — scope global (classe ou module)

```axle
public class Config {
    public static final DEFAULT_HOST: string = "localhost"
    public static port: i32 = 8080

    public static getInstance(): Config {
        // Singleton pattern
    }
}

// Accès sans instance
const host: string = Config.DEFAULT_HOST
const port: i32 = Config.port
```

### 5.7 Visibilité

```axle
const x: i32 = 0           // Accessible partout
private y: i32 = 0         // Privé à la classe
protected z: i32 = 0       // Accessible par sous-classes

// Par défaut (sans mot-clé) : privé si dans une classe, public sinon
```

### 5.8 `inline` — hint d'inlining

```axle
public inline add(a: i32, b: i32): i32 {
    return a + b
}
// Le compilateur PEUT inliner — c'est un hint, pas une garantie
```

---

## 6. Fonctions

### 6.1 Syntaxe

```axle
// Syntaxe de base : Type nom(params) { body }
// Le mot-clé "func" est optionnel (omis dans les exemples ci-dessous)
 printHello(): void {
    print("Hello")
}

public add(a: i32, b: i32): i32 {
    return a + b
}

string greet(string name) {
    return "Hello, ${name}"
}

// Avec modificateurs
public static getValue(): i32 { return 42; }
private check(string s) { return s.length() > 0; }

// Avec throws
string readFile(string path) throws IOException {
    // ...
}

// Async
public async fetchUser(id: i64): string {
    const data: string = await http.get("api/users/${id}")
    return data
}
```

### 6.2 Paramètres

```axle
// Passage par valeur (primitifs)
public doubleValue(x: i32): void { x = x * 2 }  // Ne modifie pas l'original
const y: i32 = 5
doubleValue(y)
print(y)  // 5 — y inchangé

// Passage par référence (objets = pointers)
public rename(user: User, name: string): void {
    user.name = name  // Modifie l'objet original
}

// Paramètre nullable
 saveIfPresent(user: User | null): void {
    if (user != null) {
        db.save(user)
    }
}

// Paramètre final (ne peut pas être réassigné dans la fonction)
 process(data: string): void {
    data = "modified";  // E0230 — final parameter
}
```

### 6.3 Lambdas

```axle
// Lambda simple
fn(a: i32, b: i32): i32 add = (a: i32, b: i32) => a + b

// Lambda multiline
fn(string) : boolean isValid = (string s) => {
    return s.length() > 0 && s.length() < 100
}

// Usage dans une fonction d'ordre supérieur
ArrayList<i32> numbers = [1, 2, 3, 4, 5]
ArrayList<i32> evens = numbers.filter((n: i32) => n % 2 == 0)

// Callback dans un serveur HTTP
server.get("/users", (Request req, Response res) => {
    res.json(200, "{ \"users\": [] }")
})
```

### 6.4 Fonctions variadiques

```axle
 print(format: string, ...) {
    // Appel à printf C sous le capot
}

sum(values: i32...): i32 {
    const total: i32 = 0
    for (const v of values) { total += v }
    return total
}

sum(1, 2, 3, 4, 5)  // 15
```

### 6.5 Propagation d'erreurs avec `?` operator

```axle
// Sans ? — verbose
public computeTotal(a: i32, b: i32): Result<i32, DivideError> {
    const result: Result<i32, DivideError> = divide(a, b)
    
    match (result) {
        case Ok(v: i32) => return Result.Ok(v * 2)
        case Err(e: DivideError) => return Result.Err(e)
    }
}

// Avec ? — concis et lisible
public computeTotal(a: i32, b: i32): Result<i32, DivideError> {
    const divided: i32 = divide(a, b)?
    return Result.Ok(divided * 2)
}

// Avec throws aussi
public readAndCompute(path: string, a: i32, b: i32): Result<i32, DivideError> throws IOException {
    const content: string = readFile(path)? throws IOException
    const result: i32 = divide(a, b)?
    return Result.Ok(result)
}

// Le ? s'utilise sur Result ou sur throws
public main(): void {
    try {
        const value: i32 = readAndCompute("data.txt", 10, 2)? throws IOException
        print("Computed: ${value}")
    } catch (e: IOException) {
        print("IO error: ${e.message}")
    } catch (e: DivideError) {
        print("Math error: ${e}")
    }
}
```

**Règle du `?` operator** :
- Sur `Result<T, E>` → `?` retourne `T` ou propage `Err(E)`
- Sur `throws` → `?` retourne `T` ou propage l'exception
- Impossible à utiliser en dehors d'une fonction qui retourne `Result` ou `throws`

---

## 7. Classes et Héritage

### 7.1 Déclaration

```axle
public class Animal {
    protected name: string
    protected age: i32

    public constructor(name: string, age: i32) {
        this.name = name
        this.age = age
    }

    public getName(): string { return this.name }
    public getAge(): i32 { return this.age }

    // Méthode virtuelle (surchargeable)
    public speak(): string {
        return "${this.name} says something"
    }

    // Destructeur (RAII)
    destructor {
        // Libérer les ressources si nécessaire
    }
}
```

### 7.2 Héritage

```axle
public class Dog extends Animal {
    private breed: string

    public constructor(name: string, age: i32, breed: string) {
        super(name, age)
        this.breed = breed
    }

    // Override de méthode virtuelle
    @override
    public speak(): string {
        return "${this.name} says: Woof!"
    }

    public getBreed(): string { return this.breed }
}

public class Cat extends Animal {
    @override
    public speak(): string {
        return "${this.name} says: Meow!"
    }
}
```

### 7.3 Polymorphisme

```axle
Animal| null a = new Dog("Rex", 3, "Labrador")
if (a != null) {
    print(a.speak());  // "Rex says: Woof!" — virtual dispatch via vtable
}

// Downcasting
if (a is Dog) {
    Dog d = a as Dog
    print(d.getBreed());  // "Labrador"
}
```

### 7.4 Classes abstraites

```axle
public abstract class Shape {
    public abstract area(): f64    // Pas d'implémentation
    public abstract perimeter(): f64

    // Méthodes concrètes
    public describe(): string {
        return "Area: ${this.area()}, Perimeter: ${this.perimeter()}"
    }
}

public class Rectangle extends Shape {
    private width: f64
    private height: f64

    public constructor(w: f64, h: f64) {
        this.width = w
        this.height = h
    }

    @override public area(): f64 { return this.width * this.height }
    @override public perimeter(): f64 { return 2 * (this.width + this.height) }
}
```

---

## 8. Interfaces

```axle
public interface Drawable {
    draw(): void
    getWidth(): i32
    getHeight(): i32

    // Méthode par défaut (optionnel)
    default describe(): string {
        return "A ${this.getWidth()}x${this.getHeight()} drawable"
    }
}

public interface Serializable {
    toJSON(): string
    public static fromJSON(json: string): Serializable throws ParseException
}

// Implémentation multiple
public class Widget implements Drawable, Serializable {
    private w: i32
    private h: i32
    private id: string

    public constructor(w: i32, h: i32, id: string) {
        this.w = w
        this.h = h
        this.id = id
    }

    @override draw(): void { print("Drawing widget ${this.id}") }
    @override getWidth(): i32 { return this.w }
    @override getHeight(): i32 { return this.h }
    @override toJSON(): string { return "{ \"id\": \"${this.id}\" }" }
    @override public static fromJSON(json: string): Widget throws ParseException { /* ... */ }
}

// Usage polymorphe
const shape: Drawable | null = new Widget(100, 50, "btn1")
if (shape != null) {
    shape.draw()
    print(shape.describe())  // Appel de la méthode par défaut
}
```

---

## 9. Enums

### 9.1 Enum simple

```axle
public enum Direction {
    NORTH,
    SOUTH,
    EAST,
    WEST
}

const d: Direction = Direction.NORTH
```

### 9.2 Enum avec données (ADT)

```axle
public enum Color {
    RED,
    GREEN,
    BLUE,
    CUSTOM(r: i32, g: i32, b: i32)
}

const c: Color = Color.CUSTOM(255, 128, 0)
```

### 9.3 Enum avec méthodes

```axle
public enum Status {
    OK(200),
    NOT_FOUND(404),
    SERVER_ERROR(500)

    private code
    Status(code: i32) { this.code = code; }

    getCode(): i32 { return this.code; }
    boolean isSuccess() { return this.code < 400; }
}

Status s = Status.OK
print(s.getCode());      // 200
print(s.isSuccess());    // true
```

---

## 10. Pattern Matching

### 10.1 Match sur enum

```axle
const color: Color = Color.CUSTOM(255, 128, 0)

match (color) {
    case RED   => print("Red")
    case GREEN => print("Green")
    case BLUE  => print("Blue")
    case CUSTOM(r: i32, g: i32, b: i32) => {
        print("Custom: ${r}, ${g}, ${b}")
    }
}
```

### 10.2 Match avec null

```axle
let user: User | null = findUser("123")

match (user) {
    case null => print("User not found")
    case u: User if u.getAge() >= 18 => print("Adult: ${u.getName()}")
    case u: User => print("Minor: ${u.getName()}")
}
```

### 10.3 Match sur types (instanceof)

```axle
let shape: Shape | null = getShape()

match (shape) {
    case null => print("No shape")
    case r: Rectangle => print("Rect ${r.area()}")
    case c: Circle => print("Circle ${c.area()}")
    case default => print("Unknown shape")
}
```

### 10.4 Match sur primitifs

```axle
const statusCode: i32 = getStatusCode()

match (statusCode) {
    case 200 => print("OK")
    case 404 => print("Not Found")
    case 500 => print("Server Error")
    case n: i32 if n >= 400 && n < 500 => print("Client error ${n}")
    case default => print("Unknown ${statusCode}")
}
```

---

## 11. Gestion Mémoire

### 11.1 Stack vs Heap

```axle
// Stack : automatique, freed quand le scope se termine
public struct Point { x: i32, y: i32 }
const p: Point = { x: 10, y: 20 }  // Sur la stack

// Heap : manuel ou RAII
const buf: ptr<i32> = malloc<i32>(1024)
defer free<i32>(buf)   // Libéré automatiquement en fin de scope

// Objet sur le heap (via new)
const user: User = new User("Alice", 30)
// Freed par le destructeur quand user sort de scope
// OU manuellement (rare)
```

### 11.2 RAII via destructeurs

```axle
public class FileHandle {
    private fd: i32

    public constructor(path: string) throws IOException {
        this.fd = sys_open(path)
        if (this.fd < 0) { throw new IOException { message: "Cannot open ${path}" } }
    }

    public read(): string throws IOException { /* ... */ }

    // Destructeur appelé automatiquement quand FileHandle sort de scope
    destructor {
        if (this.fd >= 0) { sys_close(this.fd) }
    }
}

// Usage : le fichier est fermé automatiquement
{
    const f: FileHandle = new FileHandle("data.txt")
    const content: string = f.read()
    // Destructeur appelé ici automatiquement
}
```

### 11.3 defer

```axle
const buf: ptr<i32> = malloc<i32>(1024)
defer free<i32>(buf)         // Exécuté en fin de scope, ordre LIFO

const tmp: ptr<byte> = malloc<byte>(512)
defer free<byte>(tmp)         // Exécuté AVANT free(buf) (LIFO)

// Plusieurs defers : exécutés en ordre inverse de déclaration
```

### 11.4 Règles de l'auto-defer

Si un pointeur alloué avec `malloc` ne s'échappe pas du scope (pas retourné, pas stocké dans un champ), le compilateur insère automatiquement un `defer free()` :

```axle
public process(): void {
    const tmp: ptr<i32> = malloc<i32>(100)
    // Auto-defer inséré : defer free(tmp)
    // tmp n'est pas retourné, pas stocké → auto-defer
    doWork(tmp)
    // free(tmp) inséré automatiquement ici
}
```

---

## 11.5 Erreurs et Exceptions (système hybride)

### Throws + Try/Catch (erreurs attendues)

```axle
// Le compilateur FORCE à traiter ces erreurs

public readFile(path: string): string throws IOException {
    const handle: FileHandle = open(path) throws IOException
    defer close(handle)
    return handle.read() throws IOException
}

public main(): void {
    try {
        const content: string = readFile("data.txt")
        print(content)
    } catch (e: IOException) {
        print("File error: ${e.message}")
    }
}
```

**Règle** : Si une fonction déclare `throws X`, tous les appels doivent être dans un `try/catch` ou propager l'exception.

### Result<T> (erreurs métier)

```axle
// Le compilateur recommande (lint) mais ne force pas

public enum DivideError {
    DivideByZero,
    Overflow
}

public divide(a: i32, b: i32): Result<i32, DivideError> {
    if (b == 0) { return Result.Err(DivideError.DivideByZero) }
    return Result.Ok(a / b)
}
```

#### Pattern matching explicite

```axle
const result: Result<i32, DivideError> = divide(10, 2)

match (result) {
    case Ok(v: i32) => print("Result: ${v}")
    case Err(e: DivideError) => print("Error: ${e}")
}
```

#### Accesseurs et helpers

```axle
// Vérifier l'état
if (result.isOk()) { print("Success") }
if (result.isErr()) { print("Failed") }

// Extraire la valeur (panic si Err)
const value: i32 = result.unwrap()

// Extraire l'erreur (panic si Ok)
const error: DivideError = result.unwrapErr()

// Extraire avec default
const value: i32 = result.unwrapOr(0)

// Map et transform
const doubled: Result<i32, DivideError> = result.map((v: i32) => v * 2)

// Chaîner les appels
const final: Result<i32, DivideError> = divide(10, 2).map((v: i32) => v + 5)
```

#### If/else sur Result

```axle
const result: Result<i32, DivideError> = divide(10, 2)

if (result.isOk()) {
    const value: i32 = result.unwrap()
    print("Got: ${value}")
} else {
    const error: DivideError = result.unwrapErr()
    print("Error: ${error}")
}
```

#### Propagation automatique avec `?` operator

```axle
public computeTotal(a: i32, b: i32): Result<i32, DivideError> {
    // ? = unwrap ou return Err automatiquement
    const divided: i32 = divide(a, b)?
    return Result.Ok(divided * 2)
}

public main(): void {
    match (computeTotal(10, 2)) {
        case Ok(v: i32) => print("Total: ${v}")
        case Err(e: DivideError) => print("Failed: ${e}")
    }
}
```

#### Combinaison avec throws

```axle
// Result pour la business logic
public divide(a: i32, b: i32): Result<i32, string> {
    if (b == 0) { return Result.Err("Cannot divide by zero") }
    return Result.Ok(a / b)
}

// Throws pour l'I/O
public saveResult(path: string, value: i32): void throws IOException {
    writeFile(path, value.toString()) throws IOException
}

public main(): void {
    try {
        // Combiner Result + throws
        const result: Result<i32, string> = divide(10, 2)
        
        match (result) {
            case Ok(v: i32) => saveResult("output.txt", v) throws IOException
            case Err(msg: string) => print("Error: ${msg}")
        }
    } catch (e: IOException) {
        print("IO error: ${e.message}")
    }
}
```

#### Méthodes de Result<T, E>

```axle
public struct Result<T, E> {
    // Vérification
    public isOk(): boolean
    public isErr(): boolean
    
    // Extraction
    public unwrap(): T throws PanicException
    public unwrapErr(): E throws PanicException
    public unwrapOr(default_value: T): T
    public unwrapOrElse(f: (e: E) => T): T
    
    // Transformation
    public map<U>(f: (v: T) => U): Result<U, E>
    public mapErr<F>(f: (e: E) => F): Result<T, F>
    public flatMap<U>(f: (v: T) => Result<U, E>): Result<U, E>
    
    // Accès
    public ok(): T | null              // Retourne T ou null
    public err(): E | null             // Retourne E ou null
    
    // Itération
    public iter(): Iterator<T>         // Itère sur Ok, vide sur Err
    
    // Défaut
    public getOrDefault(default_value: T): T
    public getOrElse(f: (e: E) => T): T
}
```


### Panic! (bugs irrecuperables)

```axle
// Crashes = arrêt du programme avec stacktrace

public unsafeGet(arr: i32[], index: i32): i32 {
    if (index < 0 || index >= arr.length) {
        panic("Array bounds violation: index ${index}, length ${arr.length}")
    }
    return arr[index]
}

public main(): void {
    const arr: i32[] = [1, 2, 3]
    print(arr[10])  // → panic! Stacktrace et exit
}
```

---

## 13. Interopérabilité C

### 13.1 Déclarer une fonction C externe

```axle
// Déclaration explicite
extern strlen(s: ptr<byte>): i32
extern printf(format: ptr<byte>, ...): void
extern malloc(size: i64): ptr<void>

public main(): void {
    const msg: string = "Hello"
    const len: i32 = strlen(msg.data)
    printf("Length: %d\n", len)
}
```

### 13.2 Import depuis une bibliothèque dynamique

```axle
import { nativeFunc } from "./libcustom.so"

public main(): void {
    const result: i32 = nativeFunc(42)
}
```

### 13.3 ABI compatibility

Les types Axle se mappent directement sur l'ABI C :

```
Axle type   → C type      → LLVM IR
──────────────────────────────────────
i32         → int32_t     → i32
i64         → int64_t     → i64
i16         → int16_t     → i16
f32         → float       → f32
f64         → double      → f64
boolean     → bool/_Bool  → i1
char        → int32_t     → i32 (codepoint)
ptr<T>      → T*          → ptr (opaque, LLVM 17+)
string      → struct*     → ptr (vers { ptr<i8>, i64 })
```

### 13.4 `extern "C"` pour exporter depuis Axle

```axle
// Exporter une fonction Axle utilisable depuis du C
extern "C" public axle_add(a: i32, b: i32): i32 {
    return a + b
}
```

---

## 14. Optimisations

### 14.1 `inline` — inlining

```axle
public inline square(x: i32): i32 { return x * x }

// Le compilateur génère directement :
// const y: i32 = x * x
// au lieu d'un appel de fonction
const y: i32 = square(5)
```

### 14.2 `const` et constant folding

```axle
const double PI = 3.14159265
double area = PI * radius * radius
// → area = 3.14159265 * radius * radius
// PI est inlinée par le compilateur
```

### 14.3 `volatile` et anti-optimisation

```axle
let volatile sensorRead: i32 = 0
// Le compilateur NE cache PAS la valeur dans un registre
// Chaque accès relit depuis la mémoire (bon pour MMIO, flags inter-threads)
while (sensorRead == 0) { /* busy-wait */ }
```

### 14.4 Optimisations LLVM activées avec `--optimize`

```bash
axle build main.axle --optimize
```

Passe LLVM O2 appliquée :
- instruction combining
- GVN (Global Value Numbering)
- loop unrolling
- dead code elimination
- CFG simplification
- mem2reg (promotiondes allocas en registres)

---

## 15. Exemples Complets

### 15.1 Stack data structure

```axle
public class Stack<T> {
    private data: ptr<T> | null
    private top: i64
    private capacity: i64

    public constructor(initialCapacity: i64) {
        this.capacity = initialCapacity
        this.data = malloc<T>(this.capacity)
        this.top = -1
    }

    public push(item: T) throws StackOverflowException {
        if (this.top >= this.capacity - 1) {
            throw new StackOverflowException { message: "Stack full" }
        }
        this.top++
        // *(this.data + this.top) = item
    }

    public pop(): T throws EmptyStackException {
        if (this.top < 0) {
            throw new EmptyStackException { message: "Stack empty" }
        }
        const item: T = *(this.data + this.top)
        this.top--
        return item
    }

    public isEmpty(): boolean { return this.top < 0 }
    public size(): i64 { return this.top + 1 }

    destructor {
        if (this.data != null) { free<T>(this.data) }
    }
}

public main(): void {
    const s: Stack<i32> = new Stack<i32>(10)
    try {
        s.push(1)
        s.push(2)
        s.push(3)
        print(s.pop().toString())  // 3
        print(s.pop().toString())  // 2
    } catch (e: StackOverflowException) {
        print("Stack overflow: ${e.message}")
    } catch (e: EmptyStackException) {
        print("Stack empty: ${e.message}")
    }
}
```

### 15.2 Serveur HTTP simple

```axle
import { HttpServer, Request, Response } from "std/http"
import { JSON } from "std/json"

public class User {
    id: string
    name: string
    age: i32
    
    public constructor(id: string, name: string, age: i32) {
        this.id = id
        this.name = name
        this.age = age
    }
    
    public toJSON(): string {
        return "{ \"id\": \"${this.id}\", \"name\": \"${this.name}\", \"age\": ${this.age} }"
    }
}

let shared users: ArrayList<User> = new ArrayList<User>()

public main(): void {
    const server: HttpServer = new HttpServer(8080)

    server.get("/users", (req: Request, res: Response) => {
        // Construire le tableau JSON manuellement
        let body: string = "["
        for (const i of [0..(users.size() - 1)]) {
            if (i > 0) { body = body + "," }
            body = body + users.get(i).toJSON()
        }
        body = body + "]"
        res.json(200, body)
    })

    server.post("/users", (req: Request, res: Response) => {
        // Parser le body JSON
        const u: User = new User("u_${users.size()}", "New User", 25)
        synchronized {
            users.add(u)
        }
        res.json(201, u.toJSON())
    })

    print("Server running on :8080")
    server.start()
}
```

### 15.3 Gestion hybride des erreurs : throws + Result

```axle
// === THROWS : erreurs attendues que le compilateur FORCE à traiter ===
// (comme IOException en Java)

public readFile(path: string): string throws IOException {
    const handle: FileHandle = open(path) throws IOException
    defer close(handle)
    return handle.read() throws IOException
}

public main(): void {
    try {
        const content: string = readFile("data.txt")
        print(content)
    } catch (e: IOException) {
        print("Error reading file: ${e.message}")
    }
}

// === RESULT<T> : erreurs métier (business logic) ===
// Le compilateur ne FORCE pas, mais encourage à les traiter

public enum Result<T> {
    Ok(value: T),
    Err(reason: string)
}

public divide(a: i32, b: i32): Result<i32> {
    if (b == 0) {
        return Result.Err("Division by zero")
    }
    return Result.Ok(a / b)
}

public main(): void {
    const result: Result<i32> = divide(10, 2)
    
    // Pattern matching — pas forcé, mais recommandé
    match (result) {
        case Ok(v: i32) => print("Result: ${v}")
        case Err(msg: string) => print("Error: ${msg}")
    }
    
    // Ou ignorer (mais linter va crier)
    // const value: i32 = divide(10, 2).Ok  ❌ unsafe, warnings
}

// === PANIC : bugs non-recoverables ===
// Crashes = stack traces = bug à fix

public unsafeArrayAccess(arr: i32[], index: i32): i32 {
    if (index < 0 || index >= arr.length) {
        panic("Array index out of bounds: ${index}")  // → crash + stacktrace
    }
    return arr[index]
}
```

**Règles du système hybride** :

| Catégorie | Mécanisme | Compilateur | Exemple |
|-----------|-----------|------------|---------|
| Erreurs attendues | `throws` + `try/catch` | **FORCE** | `IOException`, `FileNotFound` |
| Erreurs métier | `Result<T>` + `match` | Recommande (lint) | `divide() → Result<i32>` |
| Bugs/invariants | `panic!()` | Crashes + stacktrace | `array[idx]` out of bounds |

**Avantages** :
- ✅ Les `throws` force la gestion (fiabilité)
- ✅ Les `Result<T>` permettent de **composer** sans try/catch anidés
- ✅ Les `panic!()` attrapent les bugs avant prod
- ✅ Linter avertit si tu ignores un Result
- ✅ Simple et pragmatique (pas de monades complexes)
```

---

### 15.4 Calculs avec Result et `?` operator

```axle
// Erreurs métier
public enum ParseError {
    InvalidFormat,
    OutOfRange
}

public parseNumber(s: string): Result<i32, ParseError> {
    if (s.length() == 0) { return Result.Err(ParseError.InvalidFormat) }
    // ... parsing logic
    return Result.Ok(42)
}

// Composition sans try/catch imbriqués
public divide(a: i32, b: i32): Result<i32, ParseError> {
    if (b == 0) { return Result.Err(ParseError.OutOfRange) }
    return Result.Ok(a / b)
}

// Propagation automatique avec ?
public computeFromStrings(a: string, b: string): Result<i32, ParseError> {
    const aVal: i32 = parseNumber(a)?
    const bVal: i32 = parseNumber(b)?
    const result: i32 = divide(aVal, bVal)?
    return Result.Ok(result * 2)
}

// Utilisation
public main(): void {
    match (computeFromStrings("10", "2")) {
        case Ok(v: i32) => print("Success: ${v}")
        case Err(e: ParseError) => print("Error: ${e}")
    }
    
    // Ou avec helpers
    const result: Result<i32, ParseError> = computeFromStrings("10", "2")
    if (result.isOk()) {
        print("Got: ${result.unwrap()}")
    } else {
        print("Failed with: ${result.unwrapErr()}")
    }
    
    // Ou map pour transformer
    const doubled: Result<i32, ParseError> = computeFromStrings("10", "2").map((v: i32) => v * 3)
}
```

**Points clés** :
- ✅ Le `?` retourne automatiquement en cas d'erreur
- ✅ Pas d'imbrication try/catch inutile
- ✅ Code lisible et composable
- ✅ Erreurs propagées correctement

---
