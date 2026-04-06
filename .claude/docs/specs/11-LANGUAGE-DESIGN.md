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
12. [Interopérabilité C](#12-interopérabilité-c)
13. [Optimisations compile-time](#13-optimisations)
14. [Exemples complets](#14-exemples-complets)

---

## 1. Philosophie

**Axle = Java/C++ syntaxe + contrôle mémoire + zéro surprises runtime**

| Propriété | Décision |
|-----------|---------|
| Déclaration variable | `Type nom = valeur;` — toujours explicite |
| Inférence de type | ❌ Aucune — le type est toujours écrit |
| `var` / `auto` / `let` | ❌ N'existent pas |
| Mutation | Mutable par défaut, `final` pour bloquer la réassignation |
| Null | Uniquement pour types annotés `?` (objets et pointeurs) |
| Primitifs nullables | ❌ Impossible — `int?` est une erreur de compilation |
| Gestion mémoire | Manuelle (`malloc`/`free`) + auto-defer + RAII |

---

## 2. Ordre des Déclarations

### Ordre canonique

```
[visibilité] [static] [final/const] [volatile/atomic/shared] [async] Type nom = valeur;
```

```axle
// Ordre correct
int x = 42;
final int MAX = 100;
volatile int flag = 0;
public static final int VERSION = 1;
shared long counter = 0;
atomic boolean running = true;

// Fonctions
public void foo() { }
public static int getValue() { return 42; }
async string fetchData(string url) { }
public static async void startServer() { }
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
let x: int = 42;
const x: int = 42;
var x = 42;
auto x = 42;
x := 42;

// ✅ CORRECT
int x = 42;           // mutable
final int x = 42;     // immutable (binding)
```

La mutabilité est portée par `final`, pas par un mot-clé de déclaration.

---

## 3. Système de Types

### 3.1 Primitifs

```axle
int x = 42;           // 32-bit signed (→ i32 LLVM)
long y = 42L;         // 64-bit signed (→ i64 LLVM)
short s = 10;         // 16-bit signed (→ i16 LLVM)
float f = 3.14;       // 32-bit float  (→ f32 LLVM)
double d = 3.14;      // 64-bit double (→ f64 LLVM)
boolean b = true;     // 1-bit logique (→ i1 LLVM, 1 byte mémoire)
char c = 'A';         // Codepoint Unicode 32-bit (→ i32 LLVM)
string s = "hello";   // Struct { ptr<byte>, long length }
```

**Note** : Les noms `i32`, `i64`, `u8`, etc. ne sont **PAS** des keywords. Ils peuvent exister comme alias dans la stdlib mais ne sont jamais des tokens du lexer.

### 3.2 Pointeurs

```axle
int x = 42;
ptr<int> p = &x;          // Pointeur vers int
ptr<ptr<int>> pp = &p;    // Pointeur vers pointeur

// Déréférencement
int val = *p;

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
defer free(dynamic);
```

### 3.4 Génériques

Les génériques utilisent la monomorphisation (comme C++ templates, Rust generics).

```axle
// Déclaration d'une classe générique
class ArrayList<T> {
    ptr<T>? data;
    long size;
    long capacity;
    // ...
}

// Déclaration d'une fonction générique
<T> void swap(ptr<T> a, ptr<T> b) {
    T tmp = *a;
    *a = *b;
    *b = tmp;
}

// Usage
ArrayList<int> list = new ArrayList<int>();
ArrayList<string> strs = new ArrayList<string>();
```

Chaque instanciation concrète génère un type LLVM spécialisé.

### 3.5 Types composés

```axle
// Struct (stack-allocated, value type)
struct Point {
    int x;
    int y;
}
Point p = { x: 10, y: 20 };

// Class (heap-allocated, reference type, avec vtable)
class User {
    private string name;
    private int age;

    User(string name, int age) {
        this.name = name;
        this.age = age;
    }
    string getName() { return this.name; }
    int getAge()     { return this.age; }
}

User user = new User("Alice", 30);
```

---

## 4. Nullable et Null Safety

### 4.1 Règle fondamentale

**Les primitifs ne peuvent JAMAIS être null. Le nullable `?` est réservé aux objets et pointeurs.**

```axle
// ❌ ERREUR — primitifs non-nullables
int x    = null;      // E0220: int ne peut pas être null
double d = null;      // E0220
boolean b = null;     // E0220
char c    = null;     // E0220
string s  = null;     // E0220 (string est un primitif Axle)

// ✅ CORRECT — nullable pour objets et pointeurs
User? user       = null;     // Object nullable
ArrayList<int>?  list = null; // Generic object nullable
ptr<int>         p    = null; // Pointer (nullable par nature)
```

**Philosophie** : En bas niveau, les primitifs sont des valeurs directes (pas de pointer). Ajouter nullable à un `int` rajouterait un overhead (flag + padding) contraire à la philosophie d'Axle.

### 4.2 Wrapper classes pour primitifs optionnels

Si tu as besoin d'un primitif "optionnel", utilise une wrapper class :

```axle
// Integer?, Long?, Double?, Boolean?, Character? sont des objets
// (wrappers de la stdlib, comme Java)
Integer? maybeAge = null;    // OK — Integer est une class (pointer)
if (maybeAge != null) {
    int age = maybeAge.intValue();
}
```

### 4.3 Assignabilité

```axle
User user       = new User("Alice", 30);
User? maybe     = user;   // ✅ T est assignable à T?
User? nullUser  = null;   // ✅ null → T?

// ❌ T? n'est PAS assignable à T sans null check
User guaranteed = maybe;  // E0221 : maybe est nullable, accès non protégé

// ✅ Après null check, le compilateur narrow le type
if (maybe != null) {
    User guaranteed = maybe;  // OK — le compilateur sait que maybe != null
}
```

### 4.4 Null narrowing (flow analysis)

```axle
User? user = findUser("123");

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
if (user == null) return;
user.getName();  // ✅ OK — compilateur voit le early return
```

### 4.5 Safe navigation (?.)

```axle
User? user = findUser("123");
string? name = user?.getName();  // OK — retourne null si user est null
int? len = user?.getName()?.length();
```

### 4.6 Représentation mémoire

```
int x = 42;           →  i32 (4 bytes)
double d = 3.14;      →  f64 (8 bytes)
boolean b = true;     →  i1 (1 byte en mémoire)
User user = new...    →  ptr opaque (8 bytes) → heap
User? maybe = ...     →  ptr opaque (8 bytes, peut valoir null)
ptr<int> p = &x;      →  ptr opaque (8 bytes)
```

Les objets nullable et les objets non-nullable ont **la même représentation mémoire** (8 bytes, un pointer). La distinction est uniquement compile-time.

---

## 5. Modificateurs

### 5.1 `final` — immutable binding

```axle
final int MAX = 100;
MAX = 200;              // E0230 : assignment to final variable

// Objets : final bloque la réassignation, pas la mutation interne
final ArrayList<int> items = new ArrayList<int>();
items = new ArrayList<int>();  // E0230
items.add(1);                  // ✅ OK — contenu mutable
```

### 5.2 `const` — constante compile-time

```axle
const double PI = 3.14159265;
const int VERSION = 1;
const string APP_NAME = "MyApp";

// La valeur est inlinée par le compilateur (constant folding)
double circumference = 2 * PI * radius;  // → 2 * 3.14159265 * radius
```

Différence avec `final` : `const` exige une valeur littérale connue à la compilation.

### 5.3 `volatile` — visibilité mémoire cross-thread

```axle
volatile boolean shouldStop = false;
volatile int sensorValue = 0;

// Génère des volatile loads/stores dans LLVM IR
// Empêche le CPU de cacher la valeur dans un registre
void worker() {
    while (!shouldStop) {   // shouldStop relu depuis la mémoire à chaque fois
        doWork();
    }
}
```

### 5.4 `shared` — variable partagée entre threads

```axle
shared long requestCount = 0;
shared ArrayList<string> log = new ArrayList<string>();

// axle_safety vérifie que tout accès à une shared var est protégé par un lock
void handleRequest() {
    synchronized {
        requestCount++;  // ✅ OK sous synchronized
    }
}

requestCount++;  // E0303 : data race — shared without lock
```

### 5.5 `atomic` — opérations atomiques

```axle
atomic int counter = 0;

// Les opérations sur atomic sont threadMsafe sans lock
counter++;          // → fetch_add atomique (LLVM atomic RMW)
counter--;          // → fetch_sub atomique
int val = counter;  // → atomic load
```

### 5.6 `static` — scope global (classe ou module)

```axle
class Config {
    public static final string DEFAULT_HOST = "localhost";
    public static int port = 8080;

    public static Config getInstance() {
        // Singleton pattern
    }
}

// Accès sans instance
string host = Config.DEFAULT_HOST;
int port    = Config.port;
```

### 5.7 Visibilité

```axle
public int x = 0;        // Accessible partout
private int y = 0;       // Privé à la classe
protected int z = 0;     // Accessible par sous-classes

// Par défaut (sans mot-clé) : privé si dans une classe, public sinon
```

### 5.8 `inline` — hint d'inlining

```axle
inline int add(int a, int b) {
    return a + b;
}
// Le compilateur PEUT inliner — c'est un hint, pas une garantie
```

---

## 6. Fonctions

### 6.1 Syntaxe

```axle
// Syntaxe de base : Type nom(params) { body }
// Le mot-clé "func" est optionnel (omis dans les exemples ci-dessous)
void printHello() {
    print("Hello");
}

int add(int a, int b) {
    return a + b;
}

string greet(string name) {
    return "Hello, ${name}";
}

// Avec modificateurs
public static int getValue() { return 42; }
private boolean check(string s) { return s.length() > 0; }

// Avec throws
string readFile(string path) throws IOException {
    // ...
}

// Async
async string fetchUser(long id) {
    string data = await http.get("api/users/${id}");
    return data;
}
```

### 6.2 Paramètres

```axle
// Passage par valeur (primitifs)
void double(int x) { x = x * 2; }  // Ne modifie pas l'original
int y = 5;
double(y);
print(y);  // 5 — y inchangé

// Passage par référence (objets = pointers)
void rename(User user, string name) {
    user.name = name;  // Modifie l'objet original
}

// Paramètre nullable
void saveIfPresent(User? user) {
    if (user != null) {
        db.save(user);
    }
}

// Paramètre final (ne peut pas être réassigné dans la fonction)
void process(final string data) {
    data = "modified";  // E0230 — final parameter
}
```

### 6.3 Lambdas

```axle
// Lambda simple
fn(int, int) : int add = (int a, int b) => a + b;

// Lambda multiline
fn(string) : boolean isValid = (string s) => {
    return s.length() > 0 && s.length() < 100;
};

// Usage dans une fonction d'ordre supérieur
ArrayList<int> numbers = [1, 2, 3, 4, 5];
ArrayList<int> evens = numbers.filter((int n) => n % 2 == 0);

// Callback dans un serveur HTTP
server.get("/users", (Request req, Response res) => {
    res.json(200, "{ \"users\": [] }");
});
```

### 6.4 Fonctions variadiques

```axle
void print(string format, ...) {
    // Appel à printf C sous le capot
}

int sum(int... values) {
    int total = 0;
    for (int v of values) { total += v; }
    return total;
}

sum(1, 2, 3, 4, 5);  // 15
```

---

## 7. Classes et Héritage

### 7.1 Déclaration

```axle
class Animal {
    protected string name;
    protected int age;

    Animal(string name, int age) {
        this.name = name;
        this.age = age;
    }

    public string getName()  { return this.name; }
    public int    getAge()   { return this.age; }

    // Méthode virtuelle (surchargeable)
    public string speak() {
        return "${this.name} says something";
    }

    // Destructeur (RAII)
    ~Animal() {
        // Libérer les ressources si nécessaire
    }
}
```

### 7.2 Héritage

```axle
class Dog extends Animal {
    private string breed;

    Dog(string name, int age, string breed) {
        super(name, age);
        this.breed = breed;
    }

    // Override de méthode virtuelle
    @override
    public string speak() {
        return "${this.name} says: Woof!";
    }

    public string getBreed() { return this.breed; }
}

class Cat extends Animal {
    @override
    public string speak() {
        return "${this.name} says: Meow!";
    }
}
```

### 7.3 Polymorphisme

```axle
Animal? a = new Dog("Rex", 3, "Labrador");
if (a != null) {
    print(a.speak());  // "Rex says: Woof!" — virtual dispatch via vtable
}

// Downcasting
if (a is Dog) {
    Dog d = a as Dog;
    print(d.getBreed());  // "Labrador"
}
```

### 7.4 Classes abstraites

```axle
abstract class Shape {
    abstract double area();    // Pas d'implémentation
    abstract double perimeter();

    // Méthodes concrètes
    string describe() {
        return "Area: ${this.area()}, Perimeter: ${this.perimeter()}";
    }
}

class Rectangle extends Shape {
    double width;
    double height;

    Rectangle(double w, double h) { this.width = w; this.height = h; }

    @override double area()      { return this.width * this.height; }
    @override double perimeter() { return 2 * (this.width + this.height); }
}
```

---

## 8. Interfaces

```axle
interface Drawable {
    void draw();
    int getWidth();
    int getHeight();

    // Méthode par défaut (optionnel)
    default string describe() {
        return "A ${this.getWidth()}x${this.getHeight()} drawable";
    }
}

interface Serializable {
    string toJSON();
    static Serializable fromJSON(string json) throws ParseException;
}

// Implémentation multiple
class Widget implements Drawable, Serializable {
    private int w;
    private int h;
    private string id;

    Widget(int w, int h, string id) { this.w = w; this.h = h; this.id = id; }

    @override void draw()      { print("Drawing widget ${this.id}"); }
    @override int getWidth()   { return this.w; }
    @override int getHeight()  { return this.h; }
    @override string toJSON()  { return "{ \"id\": \"${this.id}\" }"; }
    @override static Widget fromJSON(string json) throws ParseException { /* ... */ }
}

// Usage polymorphe
Drawable? shape = new Widget(100, 50, "btn1");
if (shape != null) {
    shape.draw();
    print(shape.describe());  // Appel de la méthode par défaut
}
```

---

## 9. Enums

### 9.1 Enum simple

```axle
enum Direction {
    NORTH,
    SOUTH,
    EAST,
    WEST
}

Direction d = Direction.NORTH;
```

### 9.2 Enum avec données (ADT)

```axle
enum Color {
    RED,
    GREEN,
    BLUE,
    CUSTOM(int r, int g, int b)
}

Color c = Color.CUSTOM(255, 128, 0);
```

### 9.3 Enum avec méthodes

```axle
enum Status {
    OK(200),
    NOT_FOUND(404),
    SERVER_ERROR(500);

    private int code;
    Status(int code) { this.code = code; }

    int getCode() { return this.code; }
    boolean isSuccess() { return this.code < 400; }
}

Status s = Status.OK;
print(s.getCode());      // 200
print(s.isSuccess());    // true
```

---

## 10. Pattern Matching

### 10.1 Match sur enum

```axle
Color color = Color.CUSTOM(255, 128, 0);

match (color) {
    case RED   => print("Red");
    case GREEN => print("Green");
    case BLUE  => print("Blue");
    case CUSTOM(int r, int g, int b) => {
        print("Custom: ${r}, ${g}, ${b}");
    }
}
```

### 10.2 Match avec null

```axle
User? user = findUser("123");

match (user) {
    case null           => print("User not found");
    case User u if u.getAge() >= 18 => print("Adult: ${u.getName()}");
    case User u         => print("Minor: ${u.getName()}");
}
```

### 10.3 Match sur types (instanceof)

```axle
Shape? shape = getShape();

match (shape) {
    case null        => print("No shape");
    case Rectangle r => print("Rect ${r.area()}");
    case Circle c    => print("Circle ${c.area()}");
    case default     => print("Unknown shape");
}
```

### 10.4 Match sur primitifs

```axle
int statusCode = getStatusCode();

match (statusCode) {
    case 200 => print("OK");
    case 404 => print("Not Found");
    case 500 => print("Server Error");
    case int n if n >= 400 && n < 500 => print("Client error ${n}");
    case default => print("Unknown ${statusCode}");
}
```

---

## 11. Gestion Mémoire

### 11.1 Stack vs Heap

```axle
// Stack : automatique, freed quand le scope se termine
struct Point { int x; int y; }
Point p = { x: 10, y: 20 };  // Sur la stack

// Heap : manuel ou RAII
ptr<int> buf = malloc<int>(1024);
defer free(buf);   // Libéré automatiquement en fin de scope

// Objet sur le heap (via new)
User user = new User("Alice", 30);
// Freed par le destructeur ~User() quand user sort de scope
// OU manuellement (rare)
```

### 11.2 RAII via destructeurs

```axle
class FileHandle {
    private int fd;

    FileHandle(string path) throws IOException {
        this.fd = sys_open(path);
        if (this.fd < 0) throw IOException { message: "Cannot open ${path}" };
    }

    string read() throws IOException { /* ... */ }

    // Destructeur appelé automatiquement quand FileHandle sort de scope
    ~FileHandle() {
        if (this.fd >= 0) { sys_close(this.fd); }
    }
}

// Usage : le fichier est fermé automatiquement
{
    FileHandle f = new FileHandle("data.txt");
    string content = f.read();
    // ~FileHandle() appelé ici automatiquement
}
```

### 11.3 defer

```axle
ptr<int> buf = malloc<int>(1024);
defer free(buf);         // Exécuté en fin de scope, ordre LIFO

ptr<byte> tmp = malloc<byte>(512);
defer free(tmp);         // Exécuté AVANT free(buf) (LIFO)

// Plusieurs defers : exécutés en ordre inverse de déclaration
```

### 11.4 Règles de l'auto-defer

Si un pointeur alloué avec `malloc` ne s'échappe pas du scope (pas retourné, pas stocké dans un champ), le compilateur insère automatiquement un `defer free()` :

```axle
void process() {
    ptr<int> tmp = malloc<int>(100);
    // Auto-defer inseré : defer free(tmp);
    // tmp n'est pas retourné, pas stocké → auto-defer
    doWork(tmp);
    // free(tmp) inséré automatiquement ici
}
```

---

## 12. Interopérabilité C

### 12.1 Déclarer une fonction C externe

```axle
// Déclaration explicite
extern int strlen(ptr<byte> s);
extern void printf(ptr<byte> format, ...);
extern ptr<void> malloc(long size);

void main() {
    string msg = "Hello";
    int len = strlen(msg.data);
    printf("Length: %d\n", len);
}
```

### 12.2 Import depuis une bibliothèque dynamique

```axle
import { nativeFunc } from "./libcustom.so";

void main() {
    int result = nativeFunc(42);
}
```

### 12.3 ABI compatibility

Les types Axle se mappent directement sur l'ABI C :

```
Axle type   → C type      → LLVM IR
──────────────────────────────────────
int         → int32_t     → i32
long        → int64_t     → i64
short       → int16_t     → i16
float       → float       → f32
double      → double      → f64
boolean     → bool/_Bool  → i1
char        → int32_t     → i32 (codepoint)
ptr<T>      → T*          → ptr (opaque, LLVM 17+)
string      → struct*     → ptr (vers { ptr<i8>, i64 })
```

### 12.4 `extern "C"` pour exporter depuis Axle

```axle
// Exporter une fonction Axle utilisable depuis du C
extern "C" int axle_add(int a, int b) {
    return a + b;
}
```

---

## 13. Optimisations

### 13.1 `inline` — inlining

```axle
inline int square(int x) { return x * x; }

// Le compilateur génère directement :
// int y = x * x;
// au lieu d'un appel de fonction
int y = square(5);
```

### 13.2 `const` et constant folding

```axle
const double PI = 3.14159265;
double area = PI * radius * radius;
// → area = 3.14159265 * radius * radius
// PI est inlinée par le compilateur
```

### 13.3 `volatile` et anti-optimisation

```axle
volatile int sensorRead = 0;
// Le compilateur NE cache PAS la valeur dans un registre
// Chaque accès relit depuis la mémoire (bon pour MMIO, flags inter-threads)
while (sensorRead == 0) { /* busy-wait */ }
```

### 13.4 Optimisations LLVM activées avec `--optimize`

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

## 14. Exemples Complets

### 14.1 Stack data structure

```axle
class Stack<T> {
    private ptr<T>? data;
    private long top;
    private long capacity;

    Stack(long initialCapacity) {
        this.capacity = initialCapacity;
        this.data = malloc<T>(this.capacity);
        this.top = -1;
    }

    void push(T item) throws StackOverflowException {
        if (this.top >= this.capacity - 1) {
            throw StackOverflowException { message: "Stack full" };
        }
        this.top++;
        *(this.data + this.top) = item;
    }

    T pop() throws EmptyStackException {
        if (this.top < 0) {
            throw EmptyStackException { message: "Stack empty" };
        }
        T item = *(this.data + this.top);
        this.top--;
        return item;
    }

    boolean isEmpty() { return this.top < 0; }
    long size()       { return this.top + 1; }

    ~Stack() {
        if (this.data != null) { free(this.data); }
    }
}

void main() {
    Stack<int> s = new Stack<int>(10);
    try {
        s.push(1);
        s.push(2);
        s.push(3);
        print(s.pop());  // 3
        print(s.pop());  // 2
    } catch (StackOverflowException e) {
        print("Stack overflow: ${e.message}");
    } catch (EmptyStackException e) {
        print("Stack empty: ${e.message}");
    }
}
```

### 14.2 Serveur HTTP simple

```axle
import { HttpServer, Request, Response } from "std/http";
import { JSON } from "std/json";

class User {
    string id;
    string name;
    int age;
    User(string id, string name, int age) {
        this.id = id; this.name = name; this.age = age;
    }
    string toJSON() {
        return "{ \"id\": \"${this.id}\", \"name\": \"${this.name}\", \"age\": ${this.age} }";
    }
}

shared ArrayList<User> users = new ArrayList<User>();

public void main() {
    HttpServer server = new HttpServer(8080);

    server.get("/users", (Request req, Response res) => {
        // Construire le tableau JSON manuellement
        string body = "[";
        for (long i in 0..users.size() - 1) {
            if (i > 0) body = body + ",";
            body = body + users.get(i).toJSON();
        }
        body = body + "]";
        res.json(200, body);
    });

    server.post("/users", (Request req, Response res) => {
        // Parsers le body JSON
        User u = new User("u_${users.size()}", "New User", 25);
        synchronized { users.add(u); }
        res.json(201, u.toJSON());
    });

    print("Server running on :8080");
    server.start();
}
```

### 14.3 Pattern matching avancé

```axle
enum Result<T> {
    Ok(T),
    Err(string message)
}

Result<int> divide(int a, int b) {
    if (b == 0) return Result.Err("Division by zero");
    return Result.Ok(a / b);
}

void main() {
    Result<int> r = divide(10, 2);
    match (r) {
        case Ok(int v)      => print("Result: ${v}");
        case Err(string msg) => print("Error: ${msg}");
    }

    // Match chaîné
    int[] values = [10, 0, 5, 0, 3];
    for (int v of values) {
        match (divide(100, v)) {
            case Ok(int result) => print("100 / ${v} = ${result}");
            case Err(string e)  => print("Error for ${v}: ${e}");
        }
    }
}
```
