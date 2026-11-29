# 01 — The syntax, from the point of view of the person who writes it

> Last review: 2026-11-29

The tour is made declaration by declaration, in the order in which a developer meets them. Each point carries a **verdict**: *keep*, *adjust*, *correct*, or *gap*.

---

## What is excellent, and must not be broken

Before the criticisms, because a review that does not say what works says nothing about what must be preserved.

**1. The error is in the return type.**
```axle
fn read(path : string) : string ! IOException { … }
fn parse(src : string) : Config ! IOException, ParseException { … }
```
`! E` reads as a sum (« an `R`, **or** an `E` »). At the call, three outcomes, all of one line:

| | |
|---|---|
| propagate | `let raw : string = read(p);` |
| handle on the spot | `let cfg = load("app.toml") catch e { defaultConfig() };` |
| handle as a block | `try { … } catch e : IOException { … }` |

It is Rust's `Result` + `?` **without the `match` and without a marker at the call site**: the `!` of the signature is the contract, and the site has nothing to say (see [« The operators »](#the-operators)). No family is exempted, `RuntimeException` included. The `catch` in expression position is the part nobody else has: the fallback path is written **where the value is consumed**, not three screens lower. Level with `defer`, it is the best piece of the language.

**2. Memory is inferred without being magic.**
Three prefixes on the parameters (`own` / `mut` / nothing) + a type (`Shared<T>`) + four tiers chosen by the escape analysis. The practical consequence is smalt's: *a handle that must be closed cannot be forgotten, it is E0511*. It replaces a whole class of bugs with a compilation error, and it costs **no** annotation in the usual case.

**3. `defer`, and `try (r : T = init) { … }` as its one-line form.**
Both compose with the synthesised destructors and with the order of `finally`/`catch`, and the order is *specified* (the `defer`s run before the `catch`, themselves before the `finally`) instead of being left to the implementation.

**4. `T | null` is the only marker of nullity**, and `?.` / `??` / `??=` are its operators. No `Option<T>` to unwrap, no postfix `!`, no `guard let`. `x?.field` yields `R | null` and `x ?? d` closes the loop. It is lighter than TS (`?.` and `??` are there, but TS's narrowing is weaker and has no clear value/non-value variant).

**5. The `struct` / `class` pair is a decision, not a detail.**
A `struct` is its data (copied at assignment, `mut self` visible to the caller, traits possible, no inheritance). A `class` has an identity. `struct` also gains: defaults per field, `..base`, *field shorthand* (`Vec3 { x, y, z }`), an empty literal (`Opts { }`) when all fields have a default. The « modelling data » layer is better than TS's.

**6. `enum` + exhaustive `match` + `match type`.**
An `enum` is an *inline* tagged union (never allocated), `match` is an expression, exhaustiveness is checked, the arm can name the variant without a prefix, and `match type T` gives the *dispatch* on a type parameter at compile time. It is exactly what TS does wrongly (union of types + unchecked `switch` + hand-written narrowing).

**7. String comparison by content under `==`.** The Java trap (`a == b` = identity) does not exist.

**8. The port system.** An `axle.toml` declares `[port.win32] when = { os = "windows" } dirs = ["win32"]`, and `use crate::platform::sys_clock::SysClock` resolves to the file of the active port. The portable file **never learns which OS it is on**. Neither Go, Rust nor TS has it as cleanly, and smalt draws three backends from a single tree.

**9. The low level is truly confined.** `extern "C" struct` + `@layout(packed)` + `sizeof`/`offsetof` + `ptr<T>` + `unsafe { }`. smalt wrote Win32, X11, Wayland, ALSA and the BMP format **without a line of C**. What is gated by `unsafe` (dereferencing a `ptr`, cast `i64 ↔ ptr`) is short and grep-exhaustible.

---

## The tour, with the verdicts

### Declarations and visibility

```axle
class Cache {
    entries : i32 = 0;                       // private to the class
    pub(file) hits : i32 = 0;                // this whole file
    pub(crate) tag : i64 = 0;                // the whole crate
    pub fn get(self, k : string) : i32 { … } // everywhere
}
```

**Verdict: correct the default.** The scale `(nothing) → pub(derived) → pub(file) → pub(crate) → pub` is well designed, and the fact that **a single word** governs fields and methods is a real gain. But the default of a `class` member is **the class**, not the file.

Measured consequence on smalt: **1,544 visibility markers**, of which **586 are explicit restrictions** (491 `pub(crate)` lines + 95 `pub(file)`). In a library split into modules, almost all members are consumed by *another file of the same crate*. One therefore writes hundreds of times the same word to say « the default should be that ».

> It is all the more visible because a `struct` **already** has the file as its default (« a struct *is* its state, hiding it from the file that wrote it would make the literal unwritable »). The reasoning is good; it is also valid for a class method. Proposal: file default for both, `pub(derived)` stays the fine rule, and class-private becomes an explicit word.

**`static` on a field is a constant, not storage** ([`§38`]): `Class::MAX = 7` has no form. The initialiser is folded at compile time by the evaluator of a top-level `const`: a literal, an operator over constants, or the name of another constant. A call is refused with E0720.

```axle
const FIGURE_BYTES : i32 = 32;
class Scratch {
    pub(file) static HEADROOM : i32 = FIGURE_BYTES;   // accepted
}
```

**Verdict: done** for constant initialisers (`hir_builder/passes/global_const_eval.rs`). The storage question stays open under §38.

### `let`/`let mut` and the double meaning of `mut`

Since 0.17.0, `let` is immutable and `let mut` is the only permitted write. It is a **very good default** (it feeds the bounds analysis, which exists only on immutable bindings, and it catches accidental reassignments). But it creates a vocabulary collision that the doc itself must explain in three paragraphs:

| Writing | Meaning | Channel |
|---|---|---|
| `let mut n = 0;` | the **binding** is reassignable | mutability |
| `fn f(mut x : Point)` | the callee can write **through** the argument | ownership |
| `fn m(mut self)` | the method writes into the instance's fields | ownership |

Three meanings for one word, on two channels, a line apart. A parameter is bound immutable unless it is `mut` and held by value (a struct, a tuple, a `T[N]`), in which case the name writes the caller (`bind_param`, `hir_builder/function/lower_param.rs`). So a plain `fn f(x : i32) { x = 7; }` is not a reassignable binding, and the `mut` word keeps two meanings on two channels for a value parameter.

**Verdict: adjust.** Two routes, to be settled:
- rename the ownership prefix (`take` / `move`? — but `change`/`mut` for a mutable borrow), or
- make a parameter non-reassignable like a `let`, so that the word `mut` regains a single meaning (which has a cost: `args[i] = …` on a parameter becomes illegal).

**`const` is a synonym of `let` at file level, and a forbidden word in a body.** The doc accepts it (`declarations.md`: « The two spellings are synonyms *there* and nowhere else »), and it is twice the surface for a single concept. **Verdict: remove the old one**, now that 0.17 has already broken on this subject — the marginal cost is nil and the doc gains a whole rule line.

### Types

**What works well:** literals **without a suffix** that take the type of the slot (`let x : u8 = 300;` is E0001, `n != 4000000000` compares two `u32`s), and the rule that **descends into the expression** (`let c : u32 = ~0;`, `let d : i64 = 2147483647 + 1;`) but **stops at the first typed operand** (`g + 100` on an `i8` promotes to `i32`). It is precise, it avoids the leprosy of `1i64u32`, and the asymmetry is justified in one sentence (« promotion already accepts the literal, typing it `i8` would silently change the answer »).

**What costs:**

- **`.length` is a property on `string`/array, `size()` is a method on `ArrayList`.** And `.length` on `string` counts **code points** whereas `.byteLength` counts bytes — two words for two things, but the short word is the one that surprises. **Verdict: adjust** (`size` everywhere, or a property everywhere; and `charCount` rather than `length` if the mix is kept).

- **Type aliases are not transparent.** `type UserId = i64;` creates its own `TypeId` and codegen materialises **a struct with one field** wrapping the target. It is not a zero-cost synonym, and the doc says so. **Verdict: adjust** — either make the alias transparent (which is what everyone expects of the word « alias »), or name it `newtype`, which is what it is.

- **`T | null` is refused on a `struct` that owns a resource** ([`§21.8`]). A `struct` carrying a `string` cannot be nullable, and becomes an error message rather than a possibility. The blocker is named (conditional teardown does not exist) and it is a real blocker. **Verdict: gap, to watch** — but the diagnostic is good, so it costs little while waiting.

### The operators

**What works well:** the table is complete (including `??=`, `&&=`, `||=`, `>>>=`, `++`/`--`), the literals accept `0xFF` / `0b1010_0011` / `0o17` / `1_000_000`, compound assignments **evaluate their target once** (`a[f()] += 1` calls `f` only once — it is a defined property, not an optimisation), and the compiler **re-joins** the two evaluations when it can prove that they are indistinguishable.

**`?` now belongs to absence.** The postfix `?` of error propagation has been **removed**: it did nothing (sema erased it — the `!` of the signature is the only contract) and it cost a pair of parentheses as soon as it was chained (`(read()?) + 1`), because of the ambiguity with the ternary. The three forms that remain — `c ? a : b` (ternary), `x ?? d` (coalescing), `x?.f` (safe navigation) — have no grammatical ambiguity any more: `read()?` is a named parse error (« `?` does not propagate a failure — it is the absence operator »), not a silent propagation.

**`!` has two meanings**: logical NOT, and *error set* in the return type. `fn f() : i32 ! E` causes no confusion in practice (the context is totally different), but `x !is T` (negative type test) sits beside `x ! E` in the same file. **Verdict: keep**, it is readable.

**No operator overloading** ([`§77`], red). It is the biggest ergonomic gap of the language for computation, and smalt suffers it directly (LIMITATIONS §2.4): `Vec3`, `Mat4`, `Quat` are written `a.plus(b)`, `m.times(v)`, `a.cross(b)`. The blocker is named and serious: overload resolution **detects no ambiguity** ([`§5.12`]), so delivering overloading on top would give silently mis-resolved calls. **Verdict: workstream**, but it is the one that would bring the language closest to its promise.

**Division by zero.** A literal zero divisor is E0019; a zero run-time divisor on integers **traps**. Float division follows IEEE-754 (commit `fa192b021`, "feat(arith): float division follows IEEE-754"): it produces `±Inf` / `NaN` as the standard prescribes, and the trap is no longer a float property. The integer trap remains a deliberate choice — « the error is data » for integers — that smalt keeps out of the way by keeping every non-zero divisor non-zero by construction (LIMITATIONS §2.13).

### Control flow

**What works well:** `match` as an expression, `for (x of 0..n)` / `for (x of 0..=n)`, the equivalence of `for (v of xs)` with the indexed form *as a definition* (so the ownership semantics of the elements follows), `defer` **block-scoped** and ordered LIFO with the compiler's cleanup, `try (r : T = init)` which lowers exactly to `let` + `defer`.

**What costs:**

- **No value-carrying block** ([`§71`]). So: no `if`-expression, no `unsafe`-expression (`let h = unsafe { … };` is a syntax error), no `let x = match … { }` — no, that works — but nor `let x = if (c) { a } else { b };`. The ternary `?:` covers the scalar and **nothing else**. A TS/Kotlin/Rust developer hits this wall three times a day, because it is the gesture.
  **Verdict: gap, large.** The blocker is named and it is the right one: a *tail-store* transfers ownership, and `drop_insertion` does not have the shape. It is a workstream, not a grammar line.

- **No loop label.** `StatementKind::Break` carries no label (verified: `crates/0-base/axle_ast/src/statement.rs`), and the doc states it without deploring it (« nested loops are swallowed by the inner-most »). So leaving a double loop is done with a sentinel boolean or an extracted function. **Verdict: gap, cheap.** One case in the AST, one field in the HIR, one LLVM label. It is the best benefit/cost ratio of the list.

- **`for` takes a range, an array, or a class with an iteration protocol** (`hasNext` / `next`, or `nextSlot` / `elementAt`); anything else is E0517, and a `string` still needs the index form. It is the review's gap number 2 — see [`03-ce-qui-manque.md`](LANGUAGE_REVIEW_03_MANQUES_2026-10-14.md).

- **`do { } while` exists**, but the doc mentions it once, in a list. It is consistent with the whole; nothing to say.

### Classes and inheritance

**The hard point: there is no vtable.** A method that redefines its base's is resolved on the **static type of the receiver**, at compile time. So:

```axle
class Biome { fn surface(self) : i32 { return 0; } }
class Dirt : Biome { fn surface(self) : i32 { return 1; } }

fn f(b : Biome) : i32 { return b.surface(); }   // → 0, even on a Dirt
```

To regain polymorphism, one needs either a `trait` (RTTI dispatch) or an `is` test + narrowing. It is a claimed choice (« for a base that supplies shared state and a default body that subclasses override, a plain `class` suffices »), and it is consistent with performance. But **it head-on contradicts the expectation of a Kotlin/TS developer**, who will write `class Chien : Animal` + `override` and will have **no signal** that it does not dispatch dynamically — the code compiles, runs, and calls the wrong method.

**Verdict: missing signal.** At least, a warning when a method overrides a base method **and** a receiver of base type receives the call. Better: `override` mandatory, or a word that marks non-virtuality. The `dyn Trait` which is only a « clarity marker » above the same RTTI does not help: it promises a distinction that does not exist yet.

**`is` / `!is` + narrowing + `as`.** The narrowing is *flow-scoped* and correct (it falls if the binding is reassigned). The downcast `as` is refused without a prior `is` — « there is no unchecked downcast ». It is **better than Java and than TS** (`as` is always allowed there). Good design to keep.

**Constructor overloading exists**: a `class` may declare several `constructor`s, and `new C(args)` / `super(args)` choose by arity then by argument type (an argument that the compiler would widen reaching several candidates is **E0774**, refused rather than resolved by declaration order). The *options record* pattern (`platform.open(WindowDesc { title: "game", w: 1280, h: 720, resizable: true })`) remains good — it reads, it has defaults per field, it grows without breaking callers — but it is no longer the only way out for a type that wants two construction paths.

### Structs

Nothing to say about the syntax: defaults per field, `..base` evaluated once, *field shorthand*, empty literal, intrinsic methods and associated functions. The guard-rails are clear (« a literal names every field », E0743; naming twice, E0744; `..base` of another type, E0747; a non-constant default, E0760).

A `struct` method **resolves over the whole body**: a call to a sibling method declared further down compiles.

`@derive` on a `struct` is refused cleanly — `E0012: @derive does not apply to a struct`.

### Enums and `match`

Nothing to say about the core. The patterns cover literals (integer, bool, char, string, null), ranges (integers and characters), `_`, bindings, guards, or-patterns, variants with destructuring of the payload, and the destructuring of `class`. The comparison of `string` goes by content (not by identity of pointers), and `match` on a `string | null` keeps the presence test. The constant pattern (`match c { SPACE => … }` when `SPACE` is a file `const`) is a nice resolution of ambiguity, and the rule is stated without exception (« any other identifier binds »).

**What is missing:**

- **No tuple pattern, no float pattern** ([`§112`]). The blocker for the float is *intellectually honest* (`-0.0 == 0.0` is true, `NaN == NaN` is false: which `==`?), and the stdlib itself decides in two incompatible ways — so it is a real problem, not an omission. But the **tuple** pattern has only an exhaustiveness blocker, and the absence is paid at every `let (a, b) = f(); match a { … }`.
- **No total `match` on a class hierarchy** ([`§5.6`]): no `sealed`, so no exhaustive arms over subclasses. On a language that promotes `enum` and refuses the vtable, it is a real asymmetry.

### Traits and generics

`trait` is the only contract (no `interface` — verified: `interface` lexes as an ordinary identifier), with default bodies, `impl Self` to equip a type one does not own, and `when T : Bound` for a conditional group of methods. The bounds `<T : A + B>` are verified at the instantiation site. Everything is **monomorphised** (each type argument produces its instance), so there is no erasure, no boxing.

**What is missing:**

- **`@derive` exists only on a concrete class** — refused cleanly (E0012) on a `struct`, an `enum`, a `fn` and an `exception`, and refused on a generic class. So `Vec3`, `Mat4`, `Rect` of smalt — all value types — have no derived `equals`, only written by hand or absent. The gap is real (see [`03`](LANGUAGE_REVIEW_03_MANQUES_2026-10-14.md)); the diagnostic is not.

### Exceptions

Already covered at the start and in [`08`](LANGUAGE_REVIEW_08_EXCEPTIONS_2026-10-14.md). Two finishing details:

- **`throw NotFound(path)` constructs *and* throws**, without `new`, and `throw new X()` is an error. It is concise, but it is a **positional magic**: the same expression `NotFound(path)` is a construction in a `let` and a construction + abort in a `throw`. Defensible (the context is explicit) but to be noted.
- **No runtime `assert`.** The stdlib has `checks::requireTrue` (which **throws** `IllegalArgumentException`) and the hard abort goes through `std::ffi::runtime::panicMsg` — an `extern "C" fn` declared in an `ffi/` module. For a program assertion, the recommended route therefore goes through an FFI module. **Verdict: gap, cheap** (see [`02-nomenclature-et-chemins.md`](LANGUAGE_REVIEW_02_NOMENCLATURE_2026-10-14.md#paths-to-shorten)).

### Modules and FFI

`use` does three things with one syntax — a symbol, a brace list, or a module — and **it is the list of stdlib modules that decides** (`use std::io;` vs `use std::io::File;` differ only by the last segment). Clever, but the reader cannot know without the list.

The **short path** (`use std::math;` for `std/numeric/math`) is derived from a rule, not a table (« the module whose last segment matches, and only if it is unique »). A good rule — a new module inherits it without a line to add — but the ambiguity is **silent**: `std::time` (the module) and `std/time/datetime` coexist, and `use std::core;` does not tell the reader what it took.

**No glob** (`use std::collections::*;` does not parse). It is defensible (readable diff, faster grep), but a folder of modules with a convention « import the module for its free functions, import the symbol for a type » requires knowing the form of each name before writing it. Measured practical consequence: **the concept index itself has two separate entries** to explain « you want a type → import the name / you want a function → import the module ».

**FFI:** `extern "C" struct` + `@layout(packed)` + `sizeof`/`offsetof` + `extern "C" fn` + `@link(symbol = …)` + `extern "C" from "lib" { … }` + thin function pointers with `null` by default. It is **complete, coherent (one `extern "<abi>"` marker, applied in 5 positions) and much better than what Rust requires** for the same work. The only flaw is a silence:

> **A `extern "C"` call outside `unsafe` compiles** ([`§72`]). The `unsafe` gate covers the *dereferencing* of `ptr<T>`, the casts `i64 ↔ ptr<T>` and the casts `ptr ↔ thin function pointer` (E0707), not the foreign call. It is a hole in the **promise**, not in safety (the call is declared, typed, and the compiler knows its signature). **Verdict: decide and write.** An `extern "C" fn` is a frontier where the invariant can die; either gate it, or write in black and white that it is not gated.

### Concurrency and closures

`Future<T>` is the single handle since 0.16, with one verb `await`, and `Thread` for an OS thread consumed by `.join()`. The wrong verb is E0719 in both directions. `spawn` takes **a function call, never a block**. `.isAlive()` is a non-consuming read, `t.timeout(ms)` a bounded wait. It is a very clean model, and simpler than JS's `Promise`/`async`/`await` **plus** `Worker`/`SharedArrayBuffer`.

**What costs:**

- **Closure captures are tiny**: a scalar by value, or a `Shared<T>`. Refused: an owning value (E0731), writing into a capture (E0733), a capturing closure to `spawn` or living across an `await` (E0734), an untyped parameter without context (E0730), `async (…) => …`, a closure referring to `self`, a nested capturing closure (E0700). In practice, **an Axle closure cannot capture the object it works on**, which is the number one use case of a closure. It is the greatest divergence from TypeScript of this entire review, after iteration. **Verdict: gap, large.**
- **`spawn` accepts no capturing closure** — so real parallelism goes through free functions + a `Shared<T>` argument (a pattern that smalt documents: `spawn mixerLoop(mixer)` + `mixer.requestStop()` + `audio.join()`). It works, but it forces hoisting by hand what a closure would do.
- **`Thread` is not in the prelude** while `Future` is. A gratuitous asymmetry: `use std::concurrent::Thread;` in each file.

---

## (A) Surface bugs

Only one remains, the others having been corrected since the writing (see the summary of the [README](LANGUAGE_REVIEW_2026-10-14.md#verdict-global)).

## The cost in typing, measured on smalt

| Measure | Value | What it says |
|---|---|---|
| Visibility markers | 1,544 | of which **586 explicit restrictions** (491 `pub(crate)`, 95 `pub(file)`) |
| `unsafe` blocks | 174 | all confined to the OS edge + `kernel/raw` + `io/bmp` |
| `extern "C"` declarations | 107 | no binding, no C layer |
| Signatures with `! E` | 12 | non-silence **costs little** when the code does not throw |
| `for (… of 0..…)` | 79 | **the tax of the absence of an iterator** |
| manual `hasNext()` / `next()` | 12 | the same tax, on event queues |

The line that carries the review: **79 indexed loops** where TS would write `for (const xs of list)`.

---

## Verdict of this file, in five lines

1. The core (typed errors, inferred memory, `struct`/`class`, `enum`/`match`, ports, FFI) is **above TS** and must not move.
2. The convenience breaks on **iteration**, **value blocks**, **closure captures** and **operators** — four gaps, three of which are in an identified workstream.
3. The postfix `?` has been removed: the call site has no marker, and the `!` of the signature alone takes the role of contract.
4. The **visibility verbosity** (file default) is the only friction that costs *every* file of a library.
5. The **breakage of renamings** (0.16, 0.17) is the only point where the language betrays its user — see [`04`](LANGUAGE_REVIEW_04_VERBOSITE_2026-10-14.md).

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| Visibility default of a `class` member (file-level, as for `struct`) | Not started | visibility rules | §472 |
| Parameter reassignability and the double meaning of `mut` (decision) | Not started | parameter lowering (`lower_param`) | §474 |
| `const` at file level: remove the duplicate | Not started | keyword table | §995 |
| `.length` against `size()`; `charCount` / `byteCount` | Not started | builtin properties, collections | §998, §994 |
| Type alias transparent, or the word `newtype` | Not started | type alias lowering | §1002 |
| `T \| null` on a struct owning a resource | Not started | `hir_checks::nullable_repr`, conditional teardown | §21.8 |
| Operator overloading, after the ambiguity check | Not started | overload resolution | §77, §5.12 |
| Value-carrying blocks (`if`, `unsafe`, `match`) | Not started | parser expression forms, `drop_insertion` tail-store | §71 |
| Loop labels | Not started | `StatementKind::Break`, HIR, LLVM labels | §251 |
| `for` over a string (E0517) | Not started | the `for…of` lowering | §230 |
| Override signal: no vtable, an override silently resolved statically | Not started | override check on a base-typed receiver | §981 |
| Tuple and float patterns; total `match` on a class hierarchy | Not started | pattern model, `sealed` | §112, §5.6 |
| `@derive` on a `struct` and on value types | Not started | the derive rules | §1003 |
| Runtime `assert` | Not started | runtime and stdlib | §497 |
| `use` module versus symbol; ambiguity of the short path | Not started | `use` resolution | §991 |
| `extern "C"` call outside `unsafe` (the promise hole) | Not started | the foreign call lowering and the `unsafe` gate | §72 |
| Closure captures, and `spawn` of a capturing closure | Not started | lambda capture | §3.5 |
| `Thread` in the prelude | Not started | `crates/5-stdlib/axle_stdlib/axle/prelude.toml` | §300 |
| Exception chaining, conversion at propagation, masked catch clause | Not started | see [`08`](LANGUAGE_REVIEW_08_EXCEPTIONS_2026-10-14.md) | §257, §301 |
