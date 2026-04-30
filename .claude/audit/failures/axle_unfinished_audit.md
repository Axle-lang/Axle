# Axle — Audit Profond : Potentiel Inexploité & Features Non Finies

> **Source** : lecture complète de tous les fichiers `.rs` — sema, codegen, stdlib, hir, ast  
> **Périmètre** : features partiellement implémentées, bugs silencieux, optimisations manquées, potentiel architectural

---

## Sommaire

1. [Concurrence — implémentation fragile avec footguns](#1-concurrence)
2. [Enums — AST complet, HIR et codegen inexistants](#2-enums)
3. [Lambdas / Closures — stub Unsupported](#3-lambdas--closures)
4. [RTTI & Downcast — bloqués par conception](#4-rtti--downcast)
5. [Match — patterns primitifs seulement](#5-match--patterns-primitifs-seulement)
6. [Exceptions — pas de vraie stack unwinding](#6-exceptions)
7. [Collections stdlib — overhead mémoire massif](#7-collections-stdlib)
8. [Types Nullable — dans le HIR, ignorés partout](#8-types-nullable)
9. [Generics — présents dans l'AST, non lowered](#9-generics)
10. [ImplBlock — déclaré, non implémenté](#10-implblock)
11. [switch — folding adjacent cases non implémenté](#11-switch)
12. [Async block — Unsupported permanent](#12-async-block)
13. [Optimisations HIR manquantes](#13-optimisations-hir-manquantes)
14. [Réseau & I/O stdlib](#14-réseau--io-stdlib)
15. [Priorités recommandées](#15-priorités-recommandées)

---

## 1. Concurrence

**Fichiers** : `hir_codegen/concurrency.rs`, `hir_codegen/synchronized.rs`

### Ce qui est implémenté

`spawn fn(args)` et `await future` fonctionnent pour les cas simples : un OS thread par spawn, ABI `i64` uniforme, packing des args dans un heap struct.

### Problème 1 — Un thread OS par `spawn`

```axle
for (i of 0..10000) {
    spawn compute(i);  // ← 10 000 threads OS créés
}
// Un thread OS = ~8MB de stack réservée, ~10μs de création
// 10 000 spawns = 80GB de stack virtuelle, 100ms de création
```

Le modèle actuel est `spawn = pthread_create`. Pour la concurrence fine-grained, il faut un **thread pool + task queue**. Le code documente lui-même : *"Full state-machine async (event loop + scheduler) is a follow-up."*

**Fix** : `axle_spawn_i64` doit soumettre au thread pool, pas créer un thread OS.

### Problème 2 — `synchronized` ne déverrouille pas sur `return` ou `throw`

```rust
// synchronized.rs
pub(super) fn synchronized_stmt(...) {
    mutex_call(cg, symbol::MUTEX_LOCK, lock_ptr)?;
    super::stmt::lower_block(cg, body)?;
    if !cg.current_block_is_terminated() {
        mutex_call(cg, symbol::MUTEX_UNLOCK, lock_ptr)?;  // ← seulement si pas terminé
    }
}
```

```axle
synchronized (lock) {
    if (error) {
        return;   // ← le mutex n'est JAMAIS déverrouillé → deadlock permanent
    }
    throw MyException();  // ← idem
}
```

C'est un **bug de correctness critique**. Le commentaire le reconnaît : *"Matches Go-style semantics where defer is the idiomatic way to guarantee release"* — mais Axle n'a pas de `defer`.

**Fix** : émettre un `defer mutex_unlock` dans tous les chemins de sortie du bloc (return, throw, break), ou implémenter `defer`.

### Problème 3 — Return type composite non supporté dans `spawn`

```axle
class Result { value: i32, error: string }
let fut = spawn computeResult();   // ← Unsupported : struct return
let r = await fut;
```

Le commentaire : *"Composite return types (structs / tuples) — need boxing, currently register-only."* Les fonctions qui retournent des classes ou des tuples ne peuvent pas être spawnées.

### Problème 4 — `spawn` sur stdlib handle classes échoue silencieusement

```rust
// concurrency.rs
if cg.hir.stdlib_handle_classes.contains(&class) {
    return Err(unsupported("spawn on a stdlib handle-class method is not supported"));
}
```

`ArrayList`, `UnboundedChannel`, `AtomicInteger` — toutes les collections stdlib — ne peuvent pas être utilisées dans des spawns. C'est une limitation majeure pour la concurrence pratique.

### Ce qu'il faudrait

```axle
// Modèle cible : task pool, pas threads OS
spawn task computeHeavy(data);       // → soumis au pool, pas pthread_create
spawn thread computeHeavy(data);     // → thread OS explicite si nécessaire

// defer pour synchronized correct
synchronized (lock) {
    defer unlock(lock);              // → déverrouillage garanti dans tous les chemins
    if (error) { return; }          // ← lock libéré correctement
}
```

---

## 2. Enums

**Fichiers** : `axle_ast/src/declaration/enum_decl.rs`, aucun fichier sema/HIR correspondant

### État actuel

L'AST a une définition complète :

```rust
// axle_ast/src/declaration/enum_decl.rs
pub struct EnumDecl {
    pub name: String,
    pub variants: Vec<EnumVariant>,
}
pub struct EnumVariant {
    pub name: String,
    pub fields: Vec<AxleType>,  // ← variantes avec données !
    pub span: Span,
}
```

**Mais** : aucun `HirTypeDef::Enum` dans `axle_hir`. Aucun traitement dans `hir_builder/type_def.rs`. Aucun codegen. Les enums parsent sans erreur et disparaissent silencieusement.

### Potentiel

Les enums avec données (algebraic data types) sont l'une des features les plus puissantes d'un langage moderne. Avec le `match` existant, ça permettrait :

```axle
enum Shape {
    Circle(f64),
    Rectangle(f64, f64),
    Triangle(f64, f64, f64),
}

fn area(s : Shape) : f64 {
    match s {
        Circle(r)        → 3.14159 * r * r,
        Rectangle(w, h)  → w * h,
        Triangle(a, b, c) → /* formule de Héron */
    }
}
```

Et avec le bounds checker du sema, les `match` exhaustifs seraient prouvés complets à la compilation.

### Implémentation

**HIR** — ajouter `HirTypeDef::Enum { variants: Vec<HirEnumVariant> }` et un tag discriminant `i32` dans le layout mémoire.

**Codegen** — chaque variant = struct `{ tag: i32, payload: union_type }`. Le tag est vérifié dans le match.

**Sema** — vérification d'exhaustivité : tous les variants couverts ou wildcard présent → E0300.

---

## 3. Lambdas / Closures

**Fichier** : `hir_codegen/pending.rs`

```rust
const FEATURE_LAMBDA: &str = "lambda — closure lowering not yet implemented";

pub(super) fn lambda<'ctx, 'hir>(...) -> Result<...> {
    Err(unsupported(FEATURE_LAMBDA))  // ← stub permanent
}
```

Les lambdas existent dans l'AST (`axle_ast/src/expression/lambda.rs`) et sont partiellement lowered dans le sema, mais le codegen émet `Unsupported` systématiquement.

### Ce qui manque

**Closure conversion** : transformer `let f = (x) => x * 2` en une fonction anonyme interne + une struct de capture pour les variables libres.

```axle
let factor : i32 = 3;
let multiply = (x : i32) => x * factor;   // capture 'factor'
// → génère :
//   struct Closure_0 { factor: i32 }
//   fn Closure_0_call(env: Closure_0, x: i32) : i32 { return x * env.factor; }
```

### Impact

Sans lambdas, `spawn` ne peut pas prendre de closures, les callbacks sont impossibles, les APIs de collections (`map`, `filter`, `reduce`) ne peuvent pas être fonctionnelles. C'est un blocage majeur pour l'ergonomie.

---

## 4. RTTI & Downcast

**Fichier** : `hir_codegen/casts.rs`

```rust
// Downcast (parent → child) needs a runtime type check.
// Until RTTI lowering lands, refuse the cast at codegen time.
CastKind::Downcast => return Err(unsupported(msg::DOWNCAST_NEEDS_RTTI)),
```

```rust
// pending.rs
const FEATURE_IS_CHECK: &str = "is-check (RTTI) — vtable lowering not yet implemented";
pub(super) fn type_check(...) -> Result<...> {
    Err(unsupported(FEATURE_IS_CHECK))
}
```

`x is Animal` et `x as Dog` (downcast) sont tous les deux `Unsupported`.

### Ce qu'il faudrait

Chaque objet alloué porte un **TypeId** (entier `i32`) en premier champ de son struct LLVM :

```
struct Dog {
    __type_id: i32,   // ← 0 = Dog, 1 = Animal, etc.
    name: string,
    age: i32,
}
```

`x is Dog` → lire `x.__type_id`, comparer à `TypeId(Dog)`.  
`x as Dog` → `is Dog` → si vrai, bitcast du pointeur; si faux → throw ClassCastException.

L'escape analysis doit être mise à jour pour ne pas supprimer le TypeId slot des objets stack-allocés.

---

## 5. Match — patterns primitifs seulement

**Fichier** : `hir_codegen/match_expr.rs`

```rust
// pattern_matches() — ce qui est supporté :
HirPattern::Wildcard | HirPattern::Binding(_) => ...
HirPattern::IntLiteral(n) => ...
HirPattern::BoolLiteral(b) => ...
HirPattern::CharLiteral(c) => ...
HirPattern::Unsupported(what) => Err(unsupported(...))  // tout le reste
```

### Ce qui ne fonctionne pas

```axle
match point {
    Point { x: 0, y: 0 } => "origin",   // ← Unsupported : struct pattern
    Point { x, y }       => "other",     // ← Unsupported : field binding
}

match shape {
    Circle(r) => r * r * 3.14,           // ← Unsupported : enum variant (+ pas d'enums)
    _         => 0.0,
}

match n {
    0..10 => "small",                    // ← Unsupported : range pattern
    _     => "large",
}
```

### Ce qui est nécessaire

Avec les enums (§2) et le RTTI (§4), les patterns manquants à ajouter dans cet ordre :

1. **Range pattern** `0..10` → `icmp sge + icmp slt` combinés
2. **Struct pattern** `Point { x: 0 }` → GEP + comparaison champ par champ
3. **Enum variant pattern** `Circle(r)` → check du tag + extraction du payload
4. **Guard pattern** `n if n > 0` → condition supplémentaire après le match

Et en sema : **vérification d'exhaustivité** — le compilateur doit savoir si tous les cas sont couverts.

---

## 6. Exceptions

**Fichier** : `hir_codegen/exceptions.rs`

```
// Audit W5.1 ships a compile-time matching MVP.
// Direct throws inside a try { … } body are caught by class-id comparison —
// no LLVM invoke / landingpad, no RTTI, no stack unwinding.
// Throws that escape via a function call still abort through __axle_throw.
```

### Ce que ça veut dire concrètement

```axle
fn riskyOperation() : void {
    throw new NetworkError("timeout");   // ← appelle __axle_throw → abort
}

fn main() : void {
    try {
        riskyOperation();   // ← le throw de riskyOperation n'est PAS catchable ici
    } catch (NetworkError e) {
        println("caught");  // ← jamais atteint — le process a déjà aborted
    }
}
```

Seuls les `throw` **directement dans le bloc try** sont catchables. Les throws venant d'appels de fonctions passent à travers.

### Ce qu'il faudrait : LLVM EH (`invoke` + `landingpad`)

Chaque call dans un `try` block doit être émis avec `invoke` au lieu de `call` :

```llvm
; call ordinaire (actuel)
call void @riskyOperation()

; call avec exception handling (cible)
invoke void @riskyOperation()
    to label %ok
    unwind label %landingpad

landingpad:
    ; extraire l'exception, dispatcher vers les catch
```

C'est un changement significatif dans `hir_codegen/calls.rs` et `hir_codegen/exceptions.rs`, mais c'est le seul moyen d'avoir des exceptions vraiment fonctionnelles.

---

## 7. Collections stdlib

**Fichier** : `axle_stdlib/native/collections.rs`

### Le problème

`ArrayList<T>` est implémentée comme :

```rust
pub struct ArrayList<T> {
    inner: Arc<parking_lot::Mutex<Vec<T>>>,
}
```

**Chaque opération** (`add`, `get`, `remove`) acquiert un mutex. Pour du code single-threaded (l'immense majorité des usages) :

```axle
let list : ArrayList<i32> = new ArrayList();
for (i of 0..1000000) {
    list.add(i);   // ← 1M acquisitions de mutex inutiles
}
```

C'est environ **10-20× plus lent** qu'un simple tableau Axle.

### Ce qu'il faudrait

Deux implémentations distinctes :

```axle
// Non thread-safe — usage courant (rapide)
let list : List<i32> = new List();

// Thread-safe — usage concurrent explicite
let list : ConcurrentList<i32> = new ConcurrentList();
```

`List<T>` en interne = `Vec<T>` Rust sans mutex. Allocated sur le heap Axle, pas dans la stdlib Rust.

---

## 8. Types Nullable

**Fichier** : `axle_hir/src/ty.rs`

```rust
pub enum HirType {
    // ... autres types ...
    Nullable(Box<HirType>),   // ← existe mais jamais utilisé
}
```

`HirType::Nullable` est dans le HIR mais :
- Aucun sema ne le produit
- Aucun codegen ne le traite
- L'`is_pointer_like` dans `casts.rs` ne le liste pas

### Le potentiel

Le Nullable est la base pour faire des APIs null-safe à la Kotlin/Swift :

```axle
fn findUser(id : i32) : User? {        // User? = Nullable<User>
    if (id == 0) { return null; }
    return db.getUser(id);
}

let user = findUser(42);
if (user != null) {
    println(user.name);   // ← le sema sait que user n'est pas null ici
}

// Ou avec l'opérateur elvis
let name = findUser(42)?.name ?? "anonymous";
```

Sans Nullable typé, les fonctions qui peuvent échouer utilisent soit des exceptions (lentes), soit retournent une valeur sentinelle (unsafe). Nullable est le compromis moderne.

---

## 9. Generics

**Fichier** : `axle_ast/src/types.rs`

```rust
pub enum AxleType {
    Named {
        name: String,
        generic_args: Vec<AxleType>,   // ← présent dans l'AST
    },
    // ...
}
```

Les generics existent dans l'AST. Le sema les ignore. `List<i32>` est parsé mais `generic_args` est simplement ignoré → `List` seul.

### Ce qu'il faudrait — monomorphisation

Comme Rust et C++, la stratégie la plus simple est la **monomorphisation** à la compilation :

```axle
fn max<T>(a : T, b : T) : T {
    if (a > b) { return a; }
    return b;
}

max(3, 5)      // → génère max_i32(a: i32, b: i32) : i32
max(3.0, 5.0)  // → génère max_f64(a: f64, b: f64) : f64
```

Chaque instantiation génère une fonction LLVM spécialisée. Zero overhead runtime, LLVM peut optimiser chaque instance indépendamment.

Le sema devrait maintenir une `MonoCache` : `HashMap<(FunctionId, Vec<HirType>), FunctionId>` pour éviter de regénérer la même spécialisation.

---

## 10. ImplBlock

**Fichier** : `axle_ast/src/declaration/impl_block.rs`

```rust
// impl_block.rs existe dans l'AST
pub struct ImplBlock {
    pub type_name: String,
    pub methods: Vec<FunctionDecl>,
    pub span: Span,
}
```

Permet d'ajouter des méthodes à une classe existante sans en hériter — comme les `extension` de Swift ou les `impl` de Rust sur des types existants. Parsé, non lowered dans le sema.

### Potentiel

```axle
class Point { x: f64, y: f64 }

impl Point {
    fn distanceTo(other : Point) : f64 {
        let dx = this.x - other.x;
        let dy = this.y - other.y;
        return sqrt(dx * dx + dy * dy);
    }

    fn normalize() : Point {
        let len = this.distanceTo(Point(0.0, 0.0));
        return Point(this.x / len, this.y / len);
    }
}

// Ou sur des types stdlib
impl i32 {
    fn abs() : i32 {
        if (this < 0) { return -this; }
        return this;
    }
}
```

Avec les generics (§9) et les ImplBlocks, Axle peut avoir des **traits/interfaces implémentés** sans les surcharger syntaxiquement.

---

## 11. Switch

**Fichier** : `hir_builder/stmt/switch.rs`

```rust
// switch.rs
// grouping is a later optimisation
let hir_cases = cases.iter().map(|c| HirSwitchCase {
    values: vec![...],  // ← toujours un seul value par case
    body: block::convert(ctx, &c.body),
}).collect();
```

Et dans le codegen (`stmt.rs`) :

```rust
HirStmtKind::Switch(_) => {
    return Err(unsupported("switch statement"));  // ← Unsupported !
}
```

**Le `switch` ne compile pas du tout.** Il est lowered dans le sema mais le codegen l'éjecte.

### Fix

Le codegen doit émettre un `switch` LLVM — `build_switch` dans inkwell — qui génère une jump table optimisée pour les cas entiers denses :

```llvm
switch i32 %value, label %default [
    i32 0, label %case_0
    i32 1, label %case_1
    i32 2, label %case_2
]
```

LLVM transforme automatiquement en jump table si les valeurs sont denses, ou en arbre de comparaisons sinon. C'est souvent 2-3× plus rapide qu'une chaîne de `if/else`.

---

## 12. Async Block

**Fichier** : `hir_codegen/pending.rs`

```rust
const FEATURE_ASYNC_BLOCK: &str =
    "async block — closure conversion for async bodies not yet implemented";

pub(super) fn async_block(...) -> Result<...> {
    Err(unsupported(FEATURE_ASYNC_BLOCK))
}
```

```axle
// Ne compile pas :
let fut = async {
    let data = fetch(url);
    process(data)
};

// Compile (spawn sur fonction nommée seulement) :
let fut = spawn fetchAndProcess(url);
```

Dépend directement de la closure conversion (§3). Pas de lambdas → pas d'async blocks.

---

## 13. Optimisations HIR Manquantes

### 13.1 Constant folding à l'HIR

Le sema ne fait pas de constant folding. `2 + 3` génère un `add` LLVM que les passes O2 éliminent — mais à O0 il reste :

```axle
let x : i32 = 2 + 3;   // → IntLiteral(5) si constant folding en sema
                         // → add i32 2, 3 actuellement à O0
```

Implémenter `eval_const_expr` dans le sema pour les expressions purement littérales éliminerait du bruit IR et accélérerait le O0.

### 13.2 Inline hint sur les fonctions triviales

Le sema connaît la taille des fonctions. Des fonctions comme `add(a, b)` ou `manhattan(p)` (une addition) devraient recevoir l'attribut LLVM `alwaysinline` automatiquement :

```rust
// functions.rs — dans emit_function_decl
if function_is_trivial(hir_fn) {
    fn_val.add_attribute(
        AttributeLoc::Function,
        ctx.context.create_enum_attribute(Attribute::get_named_enum_kind_id("alwaysinline"), 0)
    );
}

fn function_is_trivial(f: &HirFunction) -> bool {
    f.body.stmts.len() == 1  // une seule instruction (return expr)
}
```

À O0, `add(a, b)` serait inliné même sans les passes LLVM. Gain sur les micro-benchmarks et le debugging.

### 13.3 Dead store elimination à l'HIR

Le sema pourrait détecter les stores dans des variables jamais lues après l'affectation, sans attendre la passe DSE de LLVM :

```axle
let tmp : i32 = expensiveComputation();  // ← tmp jamais lu → calcul inutile
println("done");
```

Signal : `unused_variable` est déjà détecté. Passer de "warning" à "élaguer le HIR" évite d'émettre le code inutile dans le premier place.

### 13.4 Loop strength reduction à l'HIR

```axle
for (i of 0..n) {
    let idx = i * stride + base;   // ← multiplication à chaque itération
    data[idx] = data[idx] + 1;
}
```

Le sema peut reconnaître ce pattern et réécrire :

```axle
// Version réduite : induction variable directe
let idx = base;
for (i of 0..n) {
    data[idx] = data[idx] + 1;
    idx = idx + stride;   // ← addition au lieu de multiplication
}
```

Les additions sont 3-5× plus rapides que les multiplications sur certains pipelines. Cette réduction est triviale à détecter quand `stride` et `base` sont des constantes.

---

## 14. Réseau & I/O stdlib

**Fichier** : `axle_stdlib/native/net.rs`

La stdlib réseau existe : TCP sockets, TCP server, fonctions HTTP basiques. Mais elle est entièrement implémentée en Rust natif avec des handles `i32` opaques — une API low-level non ergonomique.

### Ce qui manque pour une stdlib réseau utilisable

```axle
// Ce qu'on peut écrire maintenant (bas niveau)
let s : Socket = new Socket("google.com", 80);
s.connect();
s.send("GET / HTTP/1.0\r\n\r\n");
let response = s.receive();

// Ce qu'on devrait pouvoir écrire
let response = http.get("https://api.example.com/users");
let users = json.parse(response.body);
```

Les primitives sont là. Il faut les wrapper dans une API Axle ergonomique exposée via des classes stdlib.

---

## 15. Priorités recommandées

### 🔴 Bloquants — empêchent des patterns courants

| Feature | Effort | Impact |
|---|---|---|
| **Switch codegen** | ~2h | `switch` compile, jump tables LLVM |
| **synchronized unlock sur return/throw** | ~3h | Deadlocks impossibles |
| **Collections sans mutex** (`List<T>` rapide) | ~1 jour | Perf collections ×10-20 |
| **Spawn avec return type composite** | ~2 jours | `spawn fn_retournant_objet()` |

### 🟡 Fort potentiel — différencient le langage

| Feature | Effort | Impact |
|---|---|---|
| **Enums avec données + match exhaustif** | ~2 semaines | Algebraic data types complets |
| **Generics monomorphisation** | ~2 semaines | `List<T>`, `fn max<T>` |
| **Nullable + opérateurs `?.` et `??`** | ~1 semaine | Null-safety à la Kotlin |
| **Lambdas + closure conversion** | ~2 semaines | Callbacks, `async {}`, collections fonctionnelles |
| **RTTI + downcast** | ~1 semaine | `x is T`, `x as T` sûrs |

### 🟢 Améliorations de qualité

| Feature | Effort | Impact |
|---|---|---|
| **Constant folding au sema** | ~2 jours | O0 plus propre |
| **alwaysinline sur fonctions triviales** | ~1h | Inlining garanti à O0 |
| **match étendu** (ranges, structs, enums) | ~1 semaine | Pattern matching complet |
| **Exceptions LLVM-EH réelles** | ~3 semaines | try/catch cross-function |
| **ImplBlock lowering** | ~1 semaine | Extension de types existants |
| **Thread pool pour spawn** | ~1 semaine | Concurrence scalable |

---

## Conclusion

Le compilateur est plus complet qu'il n'y paraît — la concurrence, les exceptions basiques, les casts, le match primitif, le réseau, les collections sont tous là. Mais plusieurs features critiques sont bloquées à la même frontière : **closures + generics**. Une fois ces deux-là débloquées, les enums, les async blocks, les collections fonctionnelles et les APIs typées suivent naturellement.

La séquence optimale :

```
1. Switch codegen            (2h  — bug évident)
2. synchronized fix          (3h  — bug de correctness)
3. Collections sans mutex    (1j  — perf)
4. Generics monomorphisation (2s  — déblocage majeur)
5. Lambdas + closures        (2s  — dépend de generics)
6. Enums + match complet     (2s  — dépend de lambdas pour les handlers)
7. Nullable                  (1s  — dépend de generics pour Option<T>)
```
