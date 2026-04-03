# Design Document : Langage Bas Niveau Statiquement Typé

## Vue d'ensemble

Langage compilé, statiquement typé, générant du code LLVM IR. Syntaxe inspirée de Java/C++ avec une approche minimaliste et sans-magic pour la programmation bas niveau.

**Philosophie clé** : Simplicité, contrôle mémoire, zéro surprises à runtime.

---

## 1. Syntaxe générale

### 1.1 Ordre des déclarations

```
[visibilité] [static] [final] [volatile] [async] [type] [name] [= initializer]
```

Exemples :
```java
int x = 42;
final int MAX = 100;
volatile int flag = 0;
public static final int VERSION = 1;
private volatile mutable int counter = 0;
async Future<int> fetch() { ... }
public static volatile List<string> cache = ...;
```

**Pourquoi cet ordre ?**
- **Modifieurs à gauche** : Visibilité + static en premier
- **Qualifieurs mémoire** : final/volatile au milieu
- **Type puis nom** : Ordre Java standard
- **Pas de `let`** : Inutile en langage statiquement typé
- **Ordre prévisible** : Le parser avance de gauche à droite sans lookahead complexe

### 1.2 Pas de `let`, `const`, ou `var`

```java
// ❌ N'existe pas
let x: int = 42;
const x: int = 42;
var x = 42;

// ✅ À la place
int x = 42;
final int x = 42;
volatile int x = 0;
```

La mutabilité est déterminée par la présence/absence de `final`. Le type suffit pour tout dire.

---

## 2. Système de types

### 2.1 Types primitifs

```java
int x = 42;           // 32-bit signed integer
long y = 42L;         // 64-bit signed integer
float f = 3.14;       // 32-bit float
double d = 3.14;      // 64-bit double
bool b = true;        // boolean
string s = "hello";   // immutable string (sous le hood, pointer)
```

### 2.2 Pointeurs

```java
int* ptr = &x;        // Pointer to int
int** ptr_ptr = &ptr; // Pointer to pointer
string* str_ptr = &s; // Pointer to string

// Dereference
int val = *ptr;
ptr->method();  // C++ style syntax
```

### 2.3 Structures et classes

```java
struct Point {
  int x;
  int y;
}

class MyClass {
  private int value;
  public void setValue(int v) { ... }
}

// Tous les objets sont des pointers en mémoire
// Taille uniforme = 8 bytes (64-bit)
```

### 2.4 Génériques minimalistes

```java
List<int> items = ...;
Map<string, int> config = ...;
Box<T> generic = ...;

// Les génériques sont du sucre syntaxique
// Pas d'union types complexes, de pattern matching sucré, etc.
```

### 2.5 Arrays

```java
int[10] buffer = ...;     // Stack-allocated
int[] dynamic = ...;      // Pointer + size (sugar pour un struct)
```

---

## 3. Nullable vs Non-Nullable Types

### 3.1 Règle fondamentale

**Nullable types sont réservés aux objets et pointers. Les primitifs ne sont JAMAIS nullables.**

```java
// ❌ Primitifs ne peuvent PAS être null
int x = null;           // ERROR: null n'est pas assignable à int
float f = null;         // ERROR: null n'est pas assignable à float
bool b = null;          // ERROR: null n'est pas assignable à bool
string s = null;        // ERROR: null n'est pas assignable à string

// ✅ Nullable réservé aux objets/pointers
User? user = null;           // OK: nullable object
List<int>? items = null;     // OK: nullable generic object
int* ptr = null;             // OK: pointer naturellement nullable
string* str_ptr = null;      // OK: pointer to string

// ✅ Si tu veux un primitif "optional", utilise un wrapper class
Integer? maybe = null;       // Wrapper class = object = pointer
Float? f = null;
Boolean? b = null;
```

### 3.1.1 Philosophie

En bas niveau :
- **Primitifs** = valeurs directes (int, float, bool) → pas de null, pas d'overhead
- **Objets** = pointers (8 bytes) → peuvent être null
- **Pointers explicites** (`Type*`) → naturellement nullables

Aucun flag/overhead inutile. Chaque byte compte.

### 3.2 Assignabilité

```java
// ✅ Objets/pointers peuvent être null
User user = new User();
User? maybe_user = user;   // ✅ OK: User → User?
User? null_user = null;    // ✅ OK

int* ptr = &x;
int* null_ptr = null;      // ✅ OK

// ❌ Primitifs ne peuvent jamais être null
int x = 10;
int? y = x;                // ❌ ERROR: int n'a pas de type nullable
int z = y;                 // ❌ ERROR: impossible, int? n'existe pas

// ✅ Wrapper classes pour primitifs optionnels
Integer? maybe = 42;       // OK: Integer est une class (object/pointer)
Integer? null_int = null;  // OK
```

### 3.3 Type narrowing

```java
// Type narrowing ne s'applique qu'aux objets/pointers
User? maybe = ...;

if (maybe != null) {
  // À partir d'ici, le compiler sait que maybe n'est pas null
  string name = maybe.getName();  // ✅ OK (compiler a fait le narrowing)
  maybe.getAge();                  // ✅ OK
}

// En dehors du if, c'est de nouveau nullable
maybe.getName();  // ❌ ERROR: maybe est nullable ici

// Les primitifs ne ont pas besoin de narrowing (jamais null)
int x = 42;
if (x != null) { ... }  // ❌ ERROR: x est toujours non-null, test inutile
```

### 3.4 Utilité pratique

```java
// Fonction qui accepte un objet non-null
func void saveUser(User user) {
  // user est garanti non-null
  string name = user.getName();
}

// Fonction qui accepte un objet optionnel
func void findUser(string? id) {
  // id est nullable (objet/pointer)
  if (id != null) {
    User u = searchDatabase(id);
  }
}

// Les primitifs ne peuvent jamais être null
func void setAge(int age) {
  // age est toujours une valeur valide
  // Pas besoin de vérifier age != null
}

// Si tu veux un "âge optionnel", utilise un wrapper
func void setOptionalAge(Integer? age) {
  if (age != null) {
    database.updateAge(age);
  }
}

// Appels
User john = new User();
saveUser(john);           // ✅ OK

User? maybe = findUser("123");
saveUser(maybe);          // ❌ ERROR: User? n'est pas assignable à User
if (maybe != null) {
  saveUser(maybe);        // ✅ OK après narrowing
}

int x = 30;
setAge(x);                // ✅ OK

Integer? opt_age = null;
setAge(opt_age);          // ❌ ERROR: Integer? n'est pas assignable à int
setOptionalAge(opt_age);  // ✅ OK
```

### 3.5 Représentation mémoire

```java
// Primitif non-nullable (4 bytes)
int x = 42;
// → i32 en LLVM IR

// Objet non-nullable (8 bytes pointer)
User user = new User();
// → i64* en LLVM IR

// Objet nullable (8 bytes pointer, peut être null)
User? maybe_user = null;
// → i64* en LLVM IR (null est un cas spécial du pointer)

// Wrapper class pour primitif optionnel (8 bytes pointer)
Integer? maybe_int = null;
// → i64* pointant vers Integer object
// - Integer est une class (pas un primitif)
// - Donc c'est un pointer = 8 bytes = peut être null

// Pointer explicite nullable (8 bytes)
int* ptr = null;
// → i64* en LLVM IR

// ✅ Avantage : zéro overhead pour les primitifs
// Les primitifs restent compacts, sans flag inutile
```

---

## 4. Modifieurs

### 4.1 `final` : Immuabilité

```java
final int MAX = 100;
MAX = 200;  // ❌ ERROR: final ne peut pas être réassigné

final List<int> items = new List<>();
items = new List<>();  // ❌ ERROR: final
items.add(1);          // ✅ OK: le contenu peut changer, juste pas la référence
```

### 4.2 `volatile` : Visibilité mémoire

```java
volatile int flag = 0;  // Visible across threads, pas de caching agressif
volatile mutable int counter = 0;  // Mutable ET volatile
```

En LLVM IR, génère des `volatile` loads/stores.

### 4.3 `static` : Scope global

```java
public static int VERSION = 1;
static final string CONFIG_FILE = "config.txt";
```

### 4.4 Visibilité

```java
public int x = 0;       // Accessible partout
private int y = 0;      // Privé à la classe/module
// (protected, internal, etc. si besoin)
```

### 4.5 `async` : Programmation asynchrone

```java
async func Future<int> fetch(string url) {
  // Corps asynchrone
  return await someAsyncCall();
}

async Future<int> result = fetch("...");
```

---

## 5. Fonctions

### 5.1 Syntaxe

```java
func [return_type] name([params]) { ... }

// Exemples
func void printHello() {
  println("Hello");
}

func int add(int a, int b) {
  return a + b;
}

func string greet(string name) {
  return "Hello, " + name;
}

// Avec modifieurs
public static func int getValue() {
  return 42;
}

async func Future<int> asyncAdd(int a, int b) {
  return a + b;
}

// Avec nullable (uniquement objets/pointers)
func User? findUser(string id) {
  // Peut retourner null (User est un objet/pointer)
  return null;
}

func void processUser(User? user) {
  if (user != null) {
    // ...
  }
}
```

### 5.2 Paramètres nullable

```java
// Paramètre d'objet non-null (garanti)
func void process(User user) {
  // user ne peut pas être null
}

// Paramètre d'objet nullable (peut être null)
func void processOptional(User? maybe_user) {
  if (maybe_user != null) {
    // ...
  }
}

// Les primitifs ne peuvent jamais être nullable
func void setValue(int value) {
  // value est toujours une valeur valide
  // Pas besoin d'être nullable
}

// Si tu veux un paramètre "primitif optionnel", utilise un wrapper
func void setOptionalAge(Integer? age) {
  if (age != null) {
    // ...
  }
}

// Appels
User john = new User();
process(john);           // ✅ OK
processOptional(john);   // ✅ OK (User → User?)

User? maybe = null;
process(maybe);          // ❌ ERROR: User? n'est pas assignable à User
processOptional(maybe);  // ✅ OK

int x = 10;
setValue(x);             // ✅ OK

Integer? y = null;
setValue(y);             // ❌ ERROR: Integer? n'est pas assignable à int
setOptionalAge(y);       // ✅ OK
```

---

## 6. Pas d'unions complexes

### 6.1 Pourquoi : complexité bas niveau

En bas niveau, les unions taggées (discriminated unions) deviennent vite complexes :
- Quelle taille en mémoire ?
- Quel alignment ?
- Comment accéder aux champs ?
- Comment générer du LLVM IR efficace ?

### 6.2 Solutions recommandées

**Option 1 : Polymorphisme/Héritage**

```java
interface Result { }

class Success implements Result {
  int value;
}

class Error implements Result {
  string message;
}

// Usage
Result r = new Success(42);  // Pointer, 8 bytes, done

// Cast/check à l'utilisation
if (r instanceof Success) {
  Success s = (Success) r;
  println(s.value);
}
```

**Option 2 : Nullable types**

```java
class Result {
  int? value;
  string? error;
}

// Success
Result r = new Result();
r.value = 42;
r.error = null;

// Error
Result e = new Result();
r.value = null;
e.error = "Something went wrong";
```

**Option 3 : Enum simple**

```java
enum FileError {
  NOT_FOUND,
  PERMISSION_DENIED,
  IO_ERROR
}

// Usage
func void handle(FileError err) {
  match (err) {
    case NOT_FOUND => println("File not found");
    case PERMISSION_DENIED => println("Permission denied");
    default => println("Other error");
  }
}
```

### 6.3 Pas de `Type1 | Type2`

```java
// ❌ N'existe pas en bas niveau
(int | string) value = ...;

// ✅ À la place
Object value = ...;  // Polymorphe
```

Tous les objets sont des pointers (8 bytes), donc polymorphisme c'est trivial.

---

## 7. Codegen LLVM IR

### 7.1 Exemple simple

```java
func int add(int a, int b) {
  return a + b;
}
```

Devient :

```llvm
define i32 @add(i32 %a, i32 %b) {
entry:
  %result = add i32 %a, %b
  ret i32 %result
}
```

### 7.2 Avec variables locales

```java
func int compute(int x) {
  int result = x * 2;
  return result;
}
```

Devient :

```llvm
define i32 @compute(i32 %x) {
entry:
  %result = alloca i32
  %mul = mul i32 %x, 2
  store i32 %mul, i32* %result
  %loaded = load i32, i32* %result
  ret i32 %loaded
}
```

### 7.3 Avec nullable

```java
int? maybe = null;
```

Représentation possible :

```llvm
; Struct { i32 value, i1 is_null }
%maybe = alloca { i32, i1 }

; Stocker null
%null_struct = insertvalue { i32, i1 } undef, i1 1, 1
store { i32, i1 } %null_struct, { i32, i1 }* %maybe

; Stocker une valeur
%loaded = load { i32, i1 }, { i32, i1 }* %maybe
%with_value = insertvalue { i32, i1 } %loaded, i32 42, 0
%not_null = insertvalue { i32, i1 } %with_value, i1 0, 1
store { i32, i1 } %not_null, { i32, i1 }* %maybe
```

### 7.4 Avec objets (pointers)

```java
class MyClass {
  int value;
}

func void process(MyClass obj) {
  int v = obj.value;
}
```

Becomes :

```llvm
%class_ptr = ...  ; i64* (8 bytes pointer)
%value_ptr = getelementptr %MyClass, i64* %class_ptr, i32 0, i32 0
%value = load i32, i32* %value_ptr
```

---

## 8. Règles de type et vérification sémantique

### 8.1 Assignabilité

```
// Objets/pointers peuvent être null
User      → User?     ✅
User?     → User      ❌
User      → User      ✅
User?     → User?     ✅
null      → User?     ✅
null      → User      ❌

// Pointers naturellement nullables
int*      → int*      ✅
null      → int*      ✅

// Les primitifs NE PEUVENT PAS être nullables
int       → int?      ❌ (int? n'existe pas)
int?      → int       ❌ (int? n'existe pas)
int       → int       ✅
null      → int       ❌

// Wrapper classes pour primitifs optionnels
Integer   → Integer?  ✅
Integer?  → Integer   ❌
null      → Integer?  ✅
```

### 8.2 Appels de fonction

```java
func void foo(User user, int age) { ... }

User john = new User();
int x = 30;
foo(john, x);              // ✅ OK

User? maybe_user = null;
foo(maybe_user, x);        // ❌ ERROR: User? n'est pas assignable à User

foo(john, maybe_user);     // ❌ ERROR: Integer? n'est pas assignable à int
```

### 8.3 Retours de fonction

```java
func int getValue() {
  return null;  // ❌ ERROR: null n'est pas assignable à int
}

func User? findUser(string id) {
  return null;  // ✅ OK: User est un objet/pointer
}

func Integer? getOptionalInt() {
  return null;  // ✅ OK: Integer est une classe (wrapper)
}
```

### 8.4 Contrôle de flux (type narrowing)

```java
User? maybe_user = ...;

if (maybe_user != null) {
  string name = maybe_user.getName();  // ✅ OK: compiler sait que maybe_user n'est pas null
}

// En dehors du if, maybe_user est de nouveau nullable
maybe_user.getName();  // ❌ ERROR: maybe_user est nullable ici

// Switch/match aussi
match (maybe_user) {
  case null => println("null");
  case _ => println("name: " + maybe_user.getName());  // ✅ maybe_user n'est pas null ici
}

// Les primitifs n'ont jamais besoin de narrowing (jamais null)
int x = 42;
if (x != null) { ... }  // ❌ ERROR: x est toujours non-null, test inutile
```

---

## 9. Architecture du compilateur

```
Source Code (.lang)
        ↓
    Lexer
        ↓
    Tokens
        ↓
    Parser
        ↓
    AST (Abstract Syntax Tree)
        ↓
    Type Checker / Semantic Analyzer
        ↓
    LLVM IR Code Generator
        ↓
    LLVM IR (.ll)
        ↓
    LLVM Compiler (llvm-as, llc, etc.)
        ↓
    Machine Code / Executable
```

### 9.1 Phase de type checking

- Vérifier nullabilité (non-null vs nullable)
- Vérifier assignabilité
- Vérifier présence de type narrowing
- Vérifier appels de fonction
- Vérifier retours de fonction

### 9.2 Phase de codegen

- Traverser l'AST
- Appeler les APIs LLVM (ou générer du texte .ll)
- Gérer l'allocation mémoire (stack vs heap)
- Générer des loads/stores pour nullable types
- Insérer des checks de null si nécessaire

---

## 10. Exemple complet

```java
// Déclaration de classe
class User {
  private string name;
  private int age;
  
  public User(string n, int a) {
    name = n;
    age = a;
  }
  
  public string getName() {
    return name;
  }
  
  public int getAge() {
    return age;
  }
}

// Fonction qui peut retourner null
func User? findUser(string id) {
  // Rechercher utilisateur dans une DB
  // Retourner null si pas trouvé
  return null;
}

// Fonction main
func void main() {
  // Variable non-nullable
  User john = new User("John", 30);
  println(john.getName());  // ✅ OK
  
  // Variable nullable
  User? maybe = findUser("123");
  
  // Type narrowing
  if (maybe != null) {
    println(maybe.getName());  // ✅ OK: maybe n'est pas null ici
    int age = maybe.getAge();
  }
  
  // Sans vérification
  maybe.getName();  // ❌ ERROR: maybe est nullable ici
}
```

Codegen LLVM (simplifié) :

```llvm
%User = type { i64, i64 }  ; Pointers vers strings et ints

define i64 @main() {
entry:
  ; User john = new User("John", 30);
  %john = call i64 @User_constructor(...)
  ; john est un i64* (pointer), pas besoin de flag
  
  ; User? maybe = findUser("123");
  ; Option 1 : Utiliser un pointer comme unique valeur
  ; User? c'est juste un i64* qui peut être null
  %maybe = call i64 @findUser(...)
  
  ; if (maybe != null) { ... }
  %is_not_null = icmp ne i64 %maybe, null
  br i1 %is_not_null, label %if_true, label %if_end
  
if_true:
  ; ... code sécurisé ...
  ; maybe ne peut pas être null ici (compiler a fait le narrowing)
  br label %if_end
  
if_end:
  ret i32 0
}
```

**Note :** Puisque tous les objets sont déjà des pointers (8 bytes), 
un objet nullable est simplement un pointer qui peut valoir `null`.
Zéro overhead par rapport à un objet non-nullable.

---

## 11. Checklist de design

- [x] Syntaxe Java-style (type avant nom)
- [x] Pas de `let`, `const`, `var`
- [x] Modifieurs dans l'ordre logique
- [x] Nullable types explicites (`Type?`)
- [x] Non-nullable par défaut
- [x] Type narrowing (compiler tracks null-safety)
- [x] Pas d'unions complexes
- [x] Polymorphisme via héritage/interfaces
- [x] Tous les objets = pointers (8 bytes)
- [x] Codegen LLVM IR simple et prédictible
- [x] Zero magic, full control

---

## 12. Erreurs courantes et pièges

### 12.1 Confondre objet et primitif

```java
// ❌ ERREUR : Penser que string peut être nullable
string? name = null;  // ERROR: string est un primitif, pas un objet

// ✅ CORRECT : string est immuable mais c'est un objet
class String {
  private char[] data;
  // ...
}
// Donc String? est autorisé

// ❌ ERREUR : Oublier que int ne peut pas être nullable
int? x = null;  // ERROR

// ✅ CORRECT : Utiliser Integer wrapper si nécessaire
Integer? x = null;  // OK
```

### 12.2 Type narrowing incomplet

```java
User? user = ...;

// ❌ ERREUR : Oublier de vérifier null avant d'accéder
String name = user.getName();  // ERROR: user est nullable

// ✅ CORRECT : Vérifier d'abord
if (user != null) {
  String name = user.getName();  // OK
}

// ✅ CORRECT : Match pattern
match (user) {
  case null => println("No user");
  case _ => println(user.getName());  // OK: user n'est pas null ici
}
```

### 12.3 Mélanger volatile et final

```java
// ❌ ERREUR : Sens logique inversé
volatile final int x = 0;
// Ça veut dire : "volatile ET final" → thread-safe ET immutable
// C'est valide mais rare et souvent confus

// ✅ CORRECT : Ordre naturel
final volatile int x = 0;
// "final" (immuabilité) puis "volatile" (visibilité mémoire)
```

### 12.4 Oublier le type de retour

```java
// ❌ ERREUR
func add(int a, int b) {
  return a + b;
}

// ✅ CORRECT
func int add(int a, int b) {
  return a + b;
}

// ✅ CORRECT : Pas de retour
func void printHello() {
  println("Hello");
}
```

### 12.5 Pointers et références confus

```java
int x = 42;
int* ptr = &x;        // OK: pointeur vers x

int val = *ptr;       // OK: dereference
ptr->method();        // OK: C++ style

// ❌ ERREUR : Confondre * et &
int* ptr2 = x;        // ERROR: x est int, pas int*
int y = ptr;          // ERROR: ptr est int*, pas int
```

---

## 13. Exemples avancés

### 13.1 Classe avec héritage

```java
// Classe parent
class Animal {
  protected string name;
  
  public Animal(string n) {
    name = n;
  }
  
  public void speak() {
    println("Some sound");
  }
}

// Classe enfant
class Dog extends Animal {
  private int age;
  
  public Dog(string n, int a) {
    // Appeler constructeur parent
    super(n);
    age = a;
  }
  
  // Override
  public void speak() {
    println("Woof!");
  }
  
  public int getAge() {
    return age;
  }
}

// Usage
func void main() {
  Dog dog = new Dog("Rex", 5);
  dog.speak();          // Affiche "Woof!"
  println(dog.getAge()); // Affiche 5
  
  // Polymorphisme
  Animal? animal = dog;  // Dog est un Animal
  if (animal != null) {
    animal.speak();      // Appelle Dog.speak() (virtual dispatch)
  }
}
```

### 13.2 Génériques avec contraintes

```java
// Classe générique
class Container<T> {
  private T value;
  
  public Container(T v) {
    value = v;
  }
  
  public T getValue() {
    return value;
  }
  
  public void setValue(T v) {
    value = v;
  }
}

// Fonction générique
func <T> void printValue(Container<T> container) {
  T val = container.getValue();
  println(val);
}

// Usage
func void main() {
  Container<int> intContainer = new Container<>(42);
  Container<string> strContainer = new Container<>("hello");
  
  printValue(intContainer);    // ✅ OK
  printValue(strContainer);    // ✅ OK
  
  // Nullable avec génériques
  Container<int>? maybe = null;
  if (maybe != null) {
    int val = maybe.getValue();
  }
}
```

### 13.3 Interface et implémentation

```java
// Interface
interface Drawable {
  public void draw();
  public int getWidth();
}

// Implémentation 1
class Rectangle implements Drawable {
  private int width;
  private int height;
  
  public Rectangle(int w, int h) {
    width = w;
    height = h;
  }
  
  public void draw() {
    println("Drawing rectangle");
  }
  
  public int getWidth() {
    return width;
  }
}

// Implémentation 2
class Circle implements Drawable {
  private int radius;
  
  public Circle(int r) {
    radius = r;
  }
  
  public void draw() {
    println("Drawing circle");
  }
  
  public int getWidth() {
    return radius * 2;
  }
}

// Usage polymorphe
func void main() {
  Drawable? shape = new Rectangle(10, 20);
  if (shape != null) {
    shape.draw();  // Virtual dispatch → Rectangle.draw()
  }
}
```

### 13.4 Async/await

```java
// Retour asynchrone
async func Future<string> fetchUser(int userId) {
  // Simuler I/O asynchrone
  await sleep(1000);
  return "User #" + userId;
}

// Utilisation
async func void main() {
  // Await le résultat
  Future<string> future = fetchUser(123);
  string? result = await future;
  
  if (result != null) {
    println("Got: " + result);
  }
}
```

### 13.5 Pattern matching avancé

```java
enum Color {
  RED,
  GREEN,
  BLUE,
  CUSTOM(int r, int g, int b)
}

func void handleColor(Color? color) {
  match (color) {
    case null => println("No color");
    case RED => println("It's red");
    case GREEN => println("It's green");
    case BLUE => println("It's blue");
    case CUSTOM(int r, int g, int b) => {
      println("Custom: " + r + "," + g + "," + b);
    }
    case default => println("Unknown");
  }
}
```

---

## 14. Performance et optimisations

### 14.1 Stack vs Heap allocation

```java
// Stack-allocated (rapide, automatique)
struct Point {
  int x;
  int y;
}

Point p = Point { x: 10, y: 20 };  // Sur la stack

// Heap-allocated (slower, mais dynamique)
class User {
  string name;
  int age;
}

User user = new User();  // Sur la heap, accès via pointer
```

### 14.2 Inlining et optimisations

```java
// Petite fonction → bon candidat pour l'inlining
func int add(int a, int b) {
  return a + b;
}

// Gros work → pas d'inlining
func void processLargeDataset(List<int> data) {
  // Beaucoup de logique...
}

// Hint pour le compiler (optionnel)
inline func int multiply(int a, int b) {
  return a * b;
}
```

### 14.3 const vs volatile trade-offs

```java
// const : Compiler peut optimiser agressivement
final int MAX = 100;
for (int i = 0; i < MAX; i++) { ... }  // MAX peut être inlined

// volatile : Pas d'optimisation, valeur fresh à chaque accès
volatile int counter = 0;
for (int i = 0; i < counter; i++) { ... }  // counter relu à chaque itération
```

---

## 15. Interopérabilité C/LLVM

### 15.1 Appeler du code C externe

```java
// Déclarer une fonction C externe
extern func int strlen(string* s);
extern func void printf(string format, ...);

func void main() {
  string msg = "Hello";
  int len = strlen(&msg);
  printf("Length: %d\n", len);
}
```

### 15.2 LLVM IR inline

```java
// Générer du LLVM IR directement pour du code critique
func int fastAdd(int a, int b) {
  // Normal Rust-like syntax
  return a + b;
}

// Ou faire du LLVM inline si nécessaire (advanced)
func int veryFastAdd(int a, int b) {
  // Le compiler génère simplement : %result = add i32 %a, %b
  return a + b;
}
```

### 15.3 ABI compatibility

```java
// Les types doivent matcher l'ABI C
// int → i32
// long → i64
// float → f32
// double → f64
// Type* → i64*

extern func int c_function(int x, float y);

func void main() {
  int result = c_function(42, 3.14);  // Types match C ABI
}
```

---

## 16. Checklist avancée de design

- [x] Héritage et polymorphisme
- [x] Interfaces et implémentation multiple
- [x] Génériques avec type parameters
- [x] Enums simples et discriminés
- [x] Async/await et futures
- [x] Pattern matching
- [x] Stack vs heap allocation
- [x] Optimisations (inlining, const folding)
- [x] Interop C et LLVM IR
- [x] Memory safety via null-safety
- [x] Thread safety via volatile

---

## 17. Structure du projet compilateur recommandée

```
compiler/
├── src/
│   ├── lexer.cpp          # Tokenization
│   ├── parser.cpp         # AST building
│   ├── type_checker.cpp   # Semantic analysis + nullability
│   ├── codegen.cpp        # LLVM IR generation
│   ├── ast.h              # AST node definitions
│   ├── types.h            # Type system
│   └── main.cpp           # Entry point
├── include/
│   └── compiler.h         # Public API
├── tests/
│   ├── lexer_tests.cpp
│   ├── parser_tests.cpp
│   ├── type_checker_tests.cpp
│   └── codegen_tests.cpp
├── examples/
│   ├── hello_world.lang
│   ├── fibonacci.lang
│   └── user_class.lang
├── CMakeLists.txt         # Build config
└── README.md
```

---

## 18. Étapes d'implémentation recommandées

### Phase 1 : Fondations
1. **Lexer** → Tokens
2. **Parser** → AST pour expressions simples
3. **Codegen** → LLVM IR pour primitifs

### Phase 2 : Type system
1. Implémenter le **type checking**
2. Ajouter la **nullabilité**
3. Vérifier **assignabilité**

### Phase 3 : Objets et polymorphisme
1. Classes et structs
2. Héritage et interfaces
3. Virtual dispatch

### Phase 4 : Features avancées
1. Génériques
2. Async/await
3. Pattern matching

### Phase 5 : Optimisations
1. Inlining
2. Constant folding
3. Dead code elimination

---

## 19. Tests et validation

### 19.1 Test simple : Variable primitive

```
Input:
int x = 42;
int y = x;
println(y);

Expected output:
42
```

### 19.2 Test : Nullable type

```
Input:
User? user = null;
if (user != null) {
  println(user.getName());
}

Expected:
(nothing printed, car user est null)
```

### 19.3 Test : Fonction générique

```
Input:
func <T> void print(T value) {
  println(value);
}

func void main() {
  print(42);
  print("hello");
}

Expected output:
42
hello
```

---

## 20. Ressources et références

### LLVM
- LLVM Language Reference Manual: https://llvm.org/docs/LangRef/
- LLVM C++ API: https://llvm.org/doxygen/
- Creating an LLVM Backend: https://llvm.org/docs/WritingAnLLVMBackend/

### Compiler Design
- Crafting Interpreters (Robert Nystrom)
- Engineering a Compiler (Cooper & Torczon)
- Dragon Book (Aho, Lam, Sethi, Ullman)

### Type Systems
- Types and Programming Languages (Pierce)
- Practical Foundations for Programming Languages (Harper)

---

## 21. FAQ

**Q: Pourquoi pas de union types ?**
A: En bas niveau, les unions taggées coûtent cher en mémoire et en complexité de codegen. Polymorphisme via héritage c'est mieux.

**Q: Comment gérer les erreurs ?**
A: Utiliser des types de retour ou exceptions (si tu les supportes). Pas de sentinelles magiques.

**Q: Quel est le coût d'un objet nullable ?**
A: Zéro. C'est juste un pointer qui peut valoir `null`. Les primitifs restent compacts.

**Q: Supportez les closures ?**
A: À décider. Ça complique le codegen. D'abord les fondations.

**Q: Et les génériques : code duplication ou code unique ?**
A: Commencer par duplication (monomorphization), optimiser plus tard si besoin.

**Q: Comment déboguer le LLVM IR généré ?**
A: Utiliser `llvm-dis` pour convertir `.bc` en `.ll` readable, puis inspecter.

---

Bonne chance avec l'implémentation ! 🚀
