# Axle API and syntax incoherences — by example

> Last review: 2026-11-29

**Date**: 2026-11-05
**Method**: each card is a pair of Axle code snippets. The first shows what the surface **promises** (doc, keyword, signature), the second what the compiler **does**. The results marked `// →` were obtained with `target/debug/axle` (0.19.0-dev, f46f889); the others are read from the doc or the stdlib signature.
**Long version (analysis + remediations)**: [`axle-surface-syntax-review-2026-11.md`](axle-surface-syntax-review-2026-11.md).

Legend: `// ✗` = incoherence, `// ✓` = what already works and must be kept, `// →` = observed result. **In the same block, each `✗` line is a separate attempt**: the complete program would not compile, that is the point.

---

## 1. Memory and ownership — the core

### API-09 — `mut` is not exclusive

```axle
class C { pub n : i32; constructor() { self.n = 0; } }

fn f(mut a : C, mut b : C) : void { a.n = 1; b.n = 2; }

fn main() : i32 {
    let c = new C();
    f(c, c);          // ✓ two `mut` on the same object
    return c.n;       // → 2
}
```

**Verdict ✗ (by the doc, not by the code)**: `mut` means « can write », not « unique write ». A reader coming from Rust believes in an exclusive `&mut`. The inferred `noalias` needs a sole `own`; an explicit `@noalias` annotation is the author's responsibility (`.claude/docs/memory/runtime/abi-attributes.md`), so the inferred path is not a miscompile — but the name lies about its contract.

**Target**: either write it black on white, or name the exclusivity:

```axle
fn f(unique a : C, unique b : C)   // exclusivity proven
fn f(mut a : C, mut b : C)         // non-exclusive write, documented
```

---

### API-10 — Lambdas capture scalars and `Shared`, not the rest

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

**Verdict ✗**: a callback that captures a `struct`, a `string`, a `self` or another closure is refused. Three quarters of the uses of a callback.

**Target**:

```axle
let f = () => p.x;              // copyable struct: captured by value
let cb = () => self.n;          // `self` copied (struct) or co-owned (Shared)
let g = move (x : i32) => buf[x];   // explicit capture of an owned value
```

---

## 2. Equality

### API-11 — Five regimes for `==`

```axle
enum Color { Red, Green }
class Box { pub n : i32; constructor() { self.n = 0; } }
struct P { pub x : i32; }

fn main() : i32 {
    let c1 = Color::Red;
    let c2 = Color::Red;
    if (c1 == c2) { … }            // ✓ compares the tag

    let s1 = "abc";
    let s2 = "ab" + "c";
    if (s1 == s2) { … }            // ✓ compares the content

    let b1 = new Box();
    let b2 = new Box();
    if (b1 == b2) { … }            // ✓ compares the address — false for two empty boxes

    let p1 = P { x: 1 };
    let p2 = P { x: 1 };
    if (p1 == p2) { … }            // ✗ E0761 — aggregate has no equality
    return 0;
}
```

And the « equal by value » class requires a third path:

```axle
@derive(Eq)
class Money { pub cents : i64; }
if (m1.equals(m2)) { … }          // neither `==` nor `===`
```

**Verdict ✗**: tag, content, address, refusal, plus `equals()` — five rules for one operator. `==` on two classes compares identity, which no one expects when reading « equal ».

**Target**:

```axle
if (a == b) { … }    // structural: struct field by field, enum tag+payload,
                     // class → @derive(Eq) or an error
if (a === b) { … }   // referential identity, classes/handles only (`===`, ledger §582)
```

---

### API-12 — `==` converts silently

```axle
fn main() : i32 {
    let n : i64 = 1;
    let m : i32 = 2;

    if (n == m) { … }          // ✓ compiles: silent widening
    if (n == (m as i64)) { … } // the same thing, but written out
    return 0;
}
```

```axle
fn main() : i32 {
    let a : u32 = 1;
    let b : i32 = 1;
    let c = a + b;             // ✗ E0037 — signed and unsigned do not mix
    return 0;
}
```

**Verdict ✗**: arithmetic requires an explicit cast, equality does not. Two disciplines for the same question (« are these two values comparable? »).

**Target**: same static type, adaptable literals.

```axle
if (n == m) { … }             // E0772
if (n == (m as i64)) { … }    // ✓
if (n == 0) { … }             // ✓ the literal adapts
```

---

## 3. Failure and absence

### API-14 — Four protocols for one out-of-bounds index

```axle
use std::collections::ArrayList;

fn main() : i32 {
    let xs : ArrayList<i32> = new ArrayList<i32>();
    xs.add(10);

    let a = xs[3];            // → process abort, uncatchable
    let b = xs.get(3);        // → null
    let c = xs.set(3, 7);     // → false, nothing is written
    let d = xs.removeAt(3);   // → throw IndexOutOfBoundsException (checked)
    return 0;
}
```

**Verdict ✗**: the same condition crosses the library through four channels. The `[]` operator aborts, `removeAt` throws: the same index has two behaviours depending on the spelling.

**Target** — one channel per intention:

```axle
let x = xs.get(10);        // read: T | null
let ok = xs.set(10, v);    // write: bool
let rm = xs.removeAt(10);  // removal: T | null
let y = xs[10];            // abort: program bug, documented
let z = xs.at(10);         // checked: T ! IndexOutOfBoundsException
```

---

### API-15 — The value of a `catch` expression depends on a semicolon

```axle
fn parse(t : string) : Config ! ParseException { … }

fn main() : i32 {
    let cfg = parse(text) catch e {
        defaultConfig();       // ✓ handler value (semicolon)
    };

    let v = parse(text) catch e {
        println("boom");       // ✗ E0001 — handler with neither a value nor an exit
    };
    return 0;
}
```

**Verdict ✗**: a `;` changes the meaning (statement vs expression), and the diagnostic is the catch-all E0001.

**Target** — the handler is a block-expression, like a match body:

```axle
let cfg = parse(text) catch e { defaultConfig() };
let v   = parse(text) catch e { fallback };
```

---

### API-16 — `throw NotFound(path)` yes, `throw new NotFound(path)` no

```axle
class Config { constructor(name : string) { } }

exception NotFound {
    path : string;
    constructor(path : string) { super("not found"); self.path = path; }
}

fn main() : i32 {
    let c = new Config("x");        // ✓ a class is built with new
    throw NotFound("a.txt");        // ✓ an exception is built without new

    throw new NotFound("a.txt");    // ✗ E0001 — redundant `new` in throw position
}
```

**Verdict ✗**: two construction grammars for identical bodies, depending on the position of use. A reader coming from Java/C#/TS unlearns `new`.

**Target**: `throw` takes an expression; `new` remains accepted everywhere.

```axle
let e = new NotFound("a.txt");
throw e;
throw new NotFound("a.txt");    // ✓ accepted sugar
```

---

### API-17 — `panicMsg` cannot occupy a value position

```axle
use std::ffi::runtime::panicMsg;

fn f(x : i32 | null) : i32 {
    if (x == null) {
        panicMsg("null");       // type `void` — the flow does not know that the branch dies
    }
    return x.value;             // ✓ compiles, but without narrowing
}
```

**Verdict ✗**: there is no `Never` type; the language's only abort narrows nothing and fills no slot.

**Status**: a wrapper function that calls `panicMsg` does not end its caller's path: the `never_returning_call` tests pin that case as not stamped, because the wrapper's body is unknown while its callers are lowered (ledger §472). The narrowing of a direct call is not re-verified here.

**Target**:

```axle
fn f(x : i32 | null) : i32 {
    if (x == null) { panic("null"); }   // Never: non-returning branch
    return x.value;                      // narrowing applied
}
```

---

### API-19 — `Thread.join()` raises a checked exception on the happy path

```axle
use std::concurrent::Thread;

fn work() : void { }

fn main() : i32 {
    let t : Thread = Thread::run(work);
    t.join();                 // ✗ E0005 — join may raise IllegalStateException
    return 0;
}
```

**Verdict ✗**: normal use of a valid handle forces one to declare `! IllegalStateException` or wrap it in a `try`. A wait that succeeds should not be a declared failure.

**Target**: `join` infallible on a valid handle; the throw reserved for a double join, with a distinct error type.

---

## 4. Control flow

### API-20 — `if` is a statement, `match` and `?:` are expressions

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

**Verdict ✗**: three neighbouring constructs for choice, two expressions and one statement. The nested `?:` is the only recourse for choosing a value.

**Target**: `if` expression, branches of a common type.

```axle
let level = if (lum > 0.5) { 7 } else { 3 };
```

---

### API-21 — `for…of` refuses a string and a named range

```axle
fn main() : i32 {
    let s = "abc";
    let r = 0..3;

    for (c of s) { … }       // ✗ E0517 — string is not iterable
    for (i of r) { … }       // ✗ E0517 — range must be written in the header
    for (i of 0..3) { … }    // ✓
    for (c of "abc") { … }   // ✗ E0517 — the same string literal
    return 0;
}
```

**Verdict ✗**: « ranges are first-class values », but a named range is not iterable; a string is never iterable, even to read characters.

**Target**:

```axle
for (c of s) { … }       // char, in code-point order
for (i of r) { … }       // a range is a value, hence iterable
```

---

### API-23 — No label, so a flag to leave two loops

```axle
fn main() : i32 {
    let mut found : bool = false;
    for (r of rows) {
        for (c of r.cells) {
            if (c.id == needle) { found = true; break; }
        }
        if (found) { break; }
    }

    outer: for (r of rows) {          // ✗ PARSE — no such labels
        for (c of r.cells) {
            if (c.id == needle) { break outer; }
        }
    }
    return 0;
}
```

**Verdict ✗**: a mutable state, two tests and a reader who reconstructs the intent, for a standard construct since Java 1995.

**Target**: optional labels.

```axle
outer: for (r of rows) {
    for (c of r.cells) {
        if (c.id == needle) { break outer; }
    }
}
```

---

### API-24 — Two spellings of each control head, only one documented

```axle
fn main() : i32 {
    if (1 < 2) { … }        // ✓
    if 1 < 2 { … }          // ✓ too
    while (true) { break; } // ✓
    while true { break; }   // ✓ too
    match (1) { _ => 0 };   // ✓
    match 1 { _ => 0 };     // ✓ too
    return 0;
}
```

`axle fmt` normalises:

```text
if 1 < 2 { … }      →  if (1 < 2) { … }
for i of 0..3 { … } →  for (i of 0..3) { … }
```

**Verdict ✗ (coherence, not bug)**: the parser accepts two grammars, the formatter chooses one, the doc shows only one. The language has two spellings; the tooling hides one.

**Target**: a single form accepted by the parser — parentheses on `if`/`while`/`for…of`, none on `match`.

---

## 5. Declarations and types

### API-27 — `type X = Y` is not an alias

```axle
type UserId = i64;

fn main() : i32 {
    let u : UserId = 4;        // ✗ E0001 — the literal is i32, UserId is distinct
    let n : i64 = u;           // ✗ E0001 — UserId is not i64
    return 0;
}
```

**Verdict ✗**: the word `type` and the doc say « alias »; the compiler creates a distinct `TypeId` and a one-field wrapper. It is a `newtype` that ignores itself.

**Target**: name the two notions.

```axle
type UserId = i64;             // transparent alias, zero TypeId
newtype UserId = i64;          // nominal type, explicit conversions
```

---

### API-29 — `@derive` is missing exactly where the boilerplate is

```axle
@derive(Eq, ToString)
class Tag { id : i32; }          // ✓

@derive(Eq)
struct Point { x : i32; y : i32; }   // ✓ accepted (`derive/value.rs`)

@derive(Eq)
enum Shape { Circle(i32), Rect(i32, i32) }   // ✓ accepted

@derive(Eq)
class Box<T> { v : T; }          // ✗ parse — @derive is not supported on a generic class
```

**Verdict ✗ (partly)**: `Eq` and `Hashable` are accepted on `struct` and `enum`. The boilerplate remains on generic classes, on `Ord` and `ToString` for value types, and on `Clone` for enums (`docs/src/language/enums.md`).

**Target**:

```axle
@derive(Eq, Ord, ToString)
struct Point { x : i32; y : i32; }

@derive(Eq)
enum Shape { Circle(i32), Rect(i32, i32) }
```

---

### API-30 — Impossible to write an AST, a JSON or a decision tree

```axle
enum Expr {
    Num(f64),
    Add(Expr, Expr),      // ✗ E0001 — payload of a payload-bearing enum
    Pair(Point),          // ✗ E0001 — struct payload
}
```

**Verdict ✗**: the language sells the exhaustive `match`, then refuses the structure that justifies it. The workaround is `Shared<Expr>` everywhere, with refcount and an allocation per node.

**Target**: automatic boxing of non-inline payloads.

```axle
enum Expr {
    Num(f64),
    Add(Expr, Expr),      // boxed by the compiler
    Pair(Point),          // inline if small
}
```

---

### API-32 — Bare variant in a `match`, qualified everywhere else

```axle
enum Shape { Circle(i32), Rect(i32, i32), Empty }

fn main() : i32 {
    let s = Shape::Circle(5);        // outside: `Shape::` required

    return match s {
        Circle(r) => r,              // inside: bare form allowed
        Rect(w, h) => w * h,
        Empty => 0,
    };
}
```

**Verdict ✗ (minor)**: the same variant is written in two ways depending on the position. A resolution by expected type would work outside as well (`let s : Shape = .Circle(5)`).

---

## 6. Modules, annotations, diagnostics

### API-33 — An import depends on the global uniqueness of the last segment

```axle
use std::math;            // ✓ as long as `math` is unique in the stdlib
use std::numeric::math;   // ✓ stable by construction, but never shown

// tomorrow, a second `math` module in a dependency:
use std::math;            // ✗ E0014 — undefined, although no local line has changed
```

**Verdict ✗**: the validity of a `use` depends on the global state of the library. It is the non-locality that the module system exists to prevent.

**Target**: full path only.

```axle
use std::numeric::math;
```

---

### API-34 — Three argument grammars for the same `@`

```axle
@derive(Eq, ToString)         // positional
@vectorize(width: 4)          // named, colon
@link(symbol = "write")       // named, equals
```

**Verdict ✗**: three mini-grammars for the same role, documented on three pages. The reader must recognise all three.

**Target**: positional for sets, `key: value` everywhere else.

```axle
@derive(Eq, ToString)
@vectorize(width: 4)
@link(symbol: "write")
```

---

### API-35 — `E0001` for eight different diagnostics

```axle
match c { SPACE => 1 }             // E0001 — non-exhaustive
enum E { P(S) }                    // E0001 — struct payload refused
match c { 'a'..9 => 1 }            // E0001 — bounds of mixed kinds
let x = parse(t) catch e { print("x"); }   // E0001 — handler without a value
```

**Verdict ✗**: searching for `E0001` leads to nothing unique; an editor cannot attach a stable help, a team cannot cite a diagnostic.

**Target**: one code per diagnostic (the format `E0501-use-after-move` is already the proof that it is feasible).

---

### API-36 — Three separators for the same « or »

```axle
fn load() : Config ! IOException, ParseException { … }   // error: comma

try {
    load();
} catch e : IOException | ParseException { … }           // union: pipe

let v : Config | null;                                    // absence: pipe
```

**Verdict ✗**: `!` separates by comma, `catch` and `| null` by pipe. Three type lists, two punctuations, no rule.

**Target**: the pipe everywhere.

```axle
fn load() : Config ! IOException | ParseException { … }
```

---

### API-37 — `let` destructures a tuple, `match` refuses the same tuple

The problem is not `let`: it is that **`let` and `match` do not have the same pattern grammar**, although both destructure a value.

```axle
fn main() : i32 {
    let pair = (1, 2);

    let (a, b) = pair;           // ✓ `let` can destructure a tuple
    return a + b;

    return match pair {          // ✗ PARSE — Expected pattern, found `(`
        (x, y) => x + y,
    };
}
```

What it forbids, concretely — branching on two values at once:

```axle
fn quadrant(x : i32, y : i32) : string {
    return match (x, y) {        // ✗ does not parse
        (0, 0) => "origin",
        (_, 0) => "x-axis",
        (0, _) => "y-axis",
        _      => "elsewhere",
    };
}

// today: a cascade of `if`s, or two nested `match`es
```

And the same pattern depends on the declaration keyword:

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

**Why E0776**: the lowering of a struct pattern reads the fields **through a pointer**. A class is one; a value `struct` is inline, so the slots would have to be read in place (or the value copied). It is an implementation gap, not a semantic impossibility — and the message exposes the internal reason (« no pointer ») instead of saying what to do.

**Why it is a problem**: `match` is sold as the exhaustive choice. A tuple and a struct are the everyday data shapes. Today, `let` destructures tuples (without branches or exhaustiveness), `match` destructures classes and enums, and neither covers both. One therefore cannot write the four-case `match` that is the textbook example.

**Target** — requirement confirmed: the tuple pattern must work, and a value `struct` must destructure like a class.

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

## 7. Standard library API

### API-38 — `length` is a property, `size` a method

```axle
use std::collections::ArrayList;

fn main() : i32 {
    let s = "abc";
    let n = s.length;              // property

    let xs : ArrayList<i32> = new ArrayList<i32>();
    let m = xs.size();             // method

    return n + m;
}
```

**Verdict ✗**: the announced rule (« OO methods, `size()` not `len` ») is contradicted by strings, without justification in the user doc.

**Target**: one rule — property for stored state, method for a computation — and apply it to both.

---

### API-39 — Four levels for « write »

```axle
fn main() : i32 {
    print("a");                    // pre-imported builtin
    println("b");                  // pre-imported builtin
    Console::print("c");           // runtime class
    Console::println("d");         // runtime class

    let w = new PrintWriter(stream);
    w.print("e");                  // stream method
    return 0;
}
```

**Verdict ✗**: the same verb at four levels, without a rule for choosing. A beginner does not know which one is « the right one ».

**Target**: one entry point per intention.

```axle
println("hi");                 // console, common case
Console.errorln("boom");       // error
w.println("hi");               // stream
```

---

### API-40 — `Thread` is not in the prelude, `Future` is

```axle
fn work() : i32 { return 1; }

fn main() : i32 {
    let f : Future<i32> = spawn work();   // ✓ language type, no import
    let r = await f;

    let t : Thread = Thread::run(work);   // ✗ E0002 — `Thread` is not in scope
    return r;
}
```

**Verdict ✗**: two types of the same concurrency family, two pre-import statuses.

**Target**: `Future`, `Shared`, `Weak`, `Thread` together, in the prelude.

---

### API-41 — Mutations never return the same thing

```axle
use std::collections::{ArrayList, HashMap};

fn main() : i32 ! IndexOutOfBoundsException {
    let mut xs : ArrayList<i32> = new ArrayList<i32>();
    let a = xs.add(1);        // bool — and always true
    let b = xs.set(0, 2);     // bool — false if out of bounds
    let c = xs.pop();         // i32 | null
    let d = xs.removeAt(0);   // i32 ! IndexOutOfBoundsException

    let mut m : HashMap<string, i32> = new HashMap<string, i32>();
    m.put("k", 1);            // void — nothing to inspect
    return 0;
}
```

**Verdict ✗**: `add` returns a bool that cannot be false, `put` returns nothing, `pop` a nullable, `removeAt` an exception. Four conventions for container mutations.

**Target**: one rule — `add`/`put` return `void` (they cannot fail), `set` a bool (it can miss), `pop`/`removeAt` a nullable, and the checked access that throws is called `at`/`removeAtChecked`.

---

### API-42 — Two ways to supply a default

```axle
use std::collections::HashMap;

fn main() : i32 {
    let m : HashMap<string, i32> = new HashMap<string, i32>();

    let a = m.get("k") ?? 0;              // ✓
    let b = m.getOrDefault("k", 0);       // ✓ the same thing
    return a + b;
}
```

**Verdict ✗ (minor)**: `??` and `getOrDefault` coexist on every read. Two APIs for one intention, hence two styles in one codebase.

**Target**: keep `get` + `??`, remove `getOrDefault` (or the reverse, but only one).

---

### API-43 — One method fails, one operator aborts, one method returns null

```axle
fn main() : i32 {
    let s = "12x";
    let n = s.toI32();        // ✗ throws ParseException (checked; requires a try or a `!`)
    let m = "12".toI32();     // ✓ 12

    let neg : f64 = -1.0;
    let r = neg.sqrt();       // → NaN, no exception
    return 0;
}
```

**Verdict ✓/✗**: `toI32` is checked, `sqrt` returns NaN, `get` returns null, `removeAt` throws. Each family chose its channel — but nothing says which applies without reading the signature. The rule « absence = nullable, bug = abort, recoverable condition = `!` » must be written down and applied.

---

> **The target memory contract** (formerly §8 and §9 of this file) now lives in [`proposals/memory/ownership-contract.md`](../proposals/memory/ownership-contract.md), with what has been delivered.

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| `mut` is not exclusive; the name reads as Rust's `&mut` (API-09) | Not started | parameter prefixes, ownership facts | §1007 |
| Lambdas capture scalars and `Shared` only (API-10) | Not started | lambda capture | §3.5 |
| Four `==` regimes; `==` converts silently (API-11, API-12) | Not started | binary comparison lowering | §582 |
| Four failure channels; mutation return conventions; `??` against `getOrDefault` (API-14, API-41, API-42, API-43) | Not started | stdlib collections and conversions | §1004 |
| `catch` handler value depends on a `;` (API-15) | Not started | expression parser | §1005 |
| `throw new` refused; bare variants; two spellings of heads; three separators; three `@` grammars (API-16, API-24, API-32, API-34, API-36) | Not started | parser and formatter | §1005 |
| Type alias not transparent (API-27) | Not started | type alias lowering | §1002 |
| `@derive` on generic classes; `Ord`, `ToString` and `Clone` on value types (API-29) | Not finished | derive rules | §1003 |
| Recursive payloads of enums (API-30) | Not started | enum layout | §78 |
| Value-carrying `if` (API-20) | Not started | parser, `drop_insertion` tail-store | §71 |
| Iteration over strings and named ranges (API-21) | Not started | `for…of` lowering | §230 |
| Loop labels (API-23) | Not started | `StatementKind::Break`, HIR, LLVM labels | §251 |
| `Never` and `panicMsg` in a value position (API-17) | Not started | the type system | §472 |
| Tuple and struct patterns in `match` (API-37) | Not started | pattern model; struct pattern lowering (E0776) | §112 (features.md item 483) |
| `length` property versus `size()` (API-38) | Not started | builtin properties, collections | §998 |
| Four entry points for console writes (API-39) | Not started | prelude and `Console` | §1010 |
| `Thread` and `Future` in the prelude (API-40) | Not started | `crates/5-stdlib/axle_stdlib/axle/prelude.toml` | §300 |
| `join()` raises on a valid handle (API-19) | Not started | the thread `join` signature | §1008 |
| Import valid only by global uniqueness of the last segment (API-33) | Not started | `use` resolution | §1006 |
| One diagnostic code for eight causes (API-35) | Not started | the error code catalogue | §1009 |
