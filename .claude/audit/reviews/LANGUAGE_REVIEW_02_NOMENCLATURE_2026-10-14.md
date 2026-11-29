# 02 — Naming, stdlib, paths

> Last review: 2026-11-29

Three questions, in this order: **do the keywords say what they do?** then **do the stdlib names keep the promise of the language?** then **do the import paths cost what they bring?**

The naming convention of the project is explicit (`docs/src/language/conventions.md`): *« Stdlib follows mainstream OO conventions deliberately — coming from C#, Kotlin or Swift, every name maps to its expected shape (`size()` not `len`, `isEmpty()` not `is_empty`, `IOException` not `IoError`) »*. It is a good target. The review below measures the gap.

---

## The keywords

| Word | What it does | Verdict |
|---|---|---|
| `fn` | function | keep |
| `class` / `struct` / `enum` / `trait` / `exception` | the five kinds of types | keep — `exception` as a declaration of its own is a good idea (it has a `class` grammar and **cannot** be subclassed by an ordinary `class`) |
| `constructor` | the constructor | keep, but see below |
| `drop()` | the **destructor** | **rename** |
| `new` | the instantiation expression | keep |
| `let` / `let mut` | immutable / reassignable binding | keep |
| `own` / `mut` | ownership prefixes of a parameter | **see `01`** (clash with `let mut`) |
| `readonly` | field writable only in the `constructor` | keep |
| `static` | class member | keep, but **it is a constant**, not storage |
| `const` | file constant (and **synonym of `let`** at the same level) | **remove the duplicate** |
| `defer` | cleanup at block exit | keep — excellent |
| `spawn` / `await` | the two backings of a single handle | keep |
| `synchronized` | critical section | keep |
| `unsafe` | the low-level block | keep |
| `extern "C"` | the ABI boundary, in 5 positions | keep — one word, five uses, that is elegant |
| `when T : Bound` | conditional group of methods | keep |
| `is` / `!is` | runtime type test | keep |

### `drop()` is the wrong word

In Rust, `Drop` **frees the memory**. Here, `drop()` is a **user destructor**: the compiler already synthesises the per-field cleanup, and the body of `drop()` runs **before** it. A developer coming from Rust reads `drop()` as "I free", which is false (and dangerous if they free by hand what the compiler will free as well).

**Proposal:** `destructor` (which follows `constructor` and completes the pair) or `destroy()` / `finalize()`. The choice of the pair is better — it is self-documenting, and it aligns the vocabulary with that of `constructor`.

### `constructor` + `new`, and the constructor that throws

`constructor` is a long keyword for a concept that comes up constantly, and it is **not** the way to instantiate (`new T(…)` is). Two words for one concept, with a third (`super(…)`) inside it.

What really costs, on the other hand, is the **error contract of the constructor**: `constructor(...) ! E { … }` propagates `E`, and a `new X(...)` that fails dismantles the half-built object *and* the owned locals of the frame, exactly once. It is **very good** (it is what Java does badly and Kotlin makes awkward), and the consequence is visible: `Platform::new()?` in smalt, with the error carried by the signature instead of a half-built object to test.

**Verdict: keep, but document as a headline feature** — it is not mentioned once in the user tour.

### `readonly`, `static`, `const`, `let`, `mut`, `own`

Six words for three channels (mutability of the binding / mutability of the field / ownership of the parameter). The table of modifiers in `declarations.md` distinguishes the three correctly, but a developer who arrives sees six words and must learn which goes where. It is the price of an honest model; the table exists, and it is sufficient. **Verdict: keep, but the table must be in the user tour**, not only in the internal spec.

---

## The stdlib names

### What is coherent, and to preserve

- A **single placement rule**: *an operation on a value → method on the value; a state between two calls → class with a constructor; neither → free function of a module*. It is written, it is implemented, and a `class Math` with no field is explicitly forbidden. Few languages have a placement rule as clear.
- `toString`, `equals`, `hashCode`, `compareTo` — the Java/Swift vocabulary everyone knows, and it is **derived** by `@derive(Eq, Ord, Hashable, ToString, Clone)`.
- The "subject of the operation" forms: `s.toI32()` (the text is the subject of the parsing), `x.sqrt()`, `a.min(b)`. The rule "the subject decides" is applied everywhere, including where it contradicts habit (`parseI32(s)` **and** `s.toI32()` coexist, one as an alias of the other — see the reservation below).
- `ArrayList` / `HashMap` / `HashSet` — the expected names, monomorphised, without a fixed type matrix.

### The inconsistencies recorded

| # | Fact | Where | Cost |
|---|---|---|---|
| 1 | `string.length` and `arr.length` are **properties**, `ArrayList.size()` is a **method** | `primitive_methods` / `builtin_properties` vs `collections.md` | one writes `.length` on an array and `.size()` on a list: one must know the type of the receiver before knowing whether there are parentheses |
| 2 | `s.length` counts **code points**, `s.byteLength` counts **bytes** | `builtin_properties.rs` | the short word is the surprising one; `charCount` / `byteCount` would say the truth |
| 3 | `removeAt(index)` (list) vs `remove(arg)` (set/map) | `collections.md` | documented, but two verbs for "remove" across three neighbouring containers |
| 4 | `ArrayList.set(i, v)` returns `bool` (no throw, nothing written out of bounds) while `removeAt` **throws** `IndexOutOfBoundsException` | `collections.md` | reading and writing a list have two distinct failure modes; only `removeAt` requires a `!` per call |
| 5 | Four verbs to "release": `close()` (`Closeable`), `__release` (internal), `drop x`, `dispose()` (`StringBuilder`) | `resources-and-annotations.md`, `text.md` | `dispose` is even documented as "logical clear — the buffer is not released", so the word says the opposite of what it does elsewhere |
| 6 | `Random`, `Async`, `Float`, `Char`, `Console` are **classes with no user state** that carry only `static fn` | `surface-convention.md` | the doc claims it as an accepted exception; these are namespaces dressed as classes, and the call is three characters longer (`math::pi()` vs `Math::pi()`, which is the reverse) |
| 7 | `i64` has `toHex`/`toBin` but **not** `toOct` (where `i32` has all three) | `text/boxing.axle` | a hole in a family of three |
| 8 | `nextRangeI32` / `nextRangeI64` — the width is in the **name** | `numeric.md` | exactly what the convention claims to avoid (« one idea, one name »); but here there is no receiver to carry it, so it is the price |
| 9 | Three time units named: `ms`, `millis`, `milliseconds` (`timeout(ms)`, `waitForMillis`, `durationFromSeconds`) | `concurrent.md`, `time.md` | cosmetic, but a language that sells comfort can afford one unit |
| 10 | `sha`/`hash`: three worlds — `hash_key` (builtin), `hashString`/`hashI64` (`std::text::hashing`), `crc32`/`adler32` (`std::text::checksum`) | `text.md` | `checksum` and `hashing` are two modules for the same question |

**Point 4 deserves one more word**, because it touches the heart of the promise "less verbosity": total non-silence (no exemption, not even `RuntimeException`) is a good bet, but it is **paid at the call site for errors that are bugs**, not conditions. `xs.removeAt(i)` can throw `IndexOutOfBoundsException` — a bug of the programmer, not a case to handle. The language treats it as a condition, so `try { xs.removeAt(i); } catch e : IndexOutOfBoundsException { }` or a declaration `! IndexOutOfBoundsException` in the signature.

> **Proposal:** allow the families marked as *close to a bug* (`IndexOutOfBoundsException`, `ArithmeticException`, `NullPointerException`, `ClassCastException`) to **not** require a declaration, keeping the obligation for `IOException` / `ParseException` / `TimeoutException` / user exceptions. It is the Java checked/unchecked distinction, but placed on *the error type* and not on *the class of origin*.

### Module stutter

The module is already in the path, and each name repeats it:

| Today | The useful name |
|---|---|
| `json::jsonValidate` / `json::jsonQuoteString` | `json::validate` / `json::quote` |
| `csv::csvField` / `csv::csvFieldCount` / `csv::csvEncode` | `csv::field` / `csv::fieldCount` / `csv::encode` |
| `uuid::uuidV4` / `uuid::uuidIsValid` | `uuid::v4` / `uuid::isValid` |
| `version::versionCompare` / `version::versionMajor` | `version::compare` / `version::major` |
| `url::urlScheme` / `url::urlEncode` | `url::scheme` / `url::encode` |
| `hash*`: `hashString`, `hashI64`, `hashCombine` | `hashing::string` / `hashing::i64` |
| `text::text` (the module `std/text/text.axle`) | — |

The `module::` is what says where a name comes from (and it is the principle the convention states: *« the `module::` prefix documents the origin at every call site »*). Repeating the module **inside** the name documents nothing more and lengthens each call. It is the most visible naming defect of the stdlib, and the cheapest to fix (deprecation + alias, no change of mangling since the stem changes, so **yes** — careful: renaming the *stem* changes the symbols, so it is a true break, to be done in a batch with the aliases).

### The fake classes

`Float`, `Char`, `Random`, `Async`, `ProcessBuilder`, `Process`, `Console` — seven entries in `[builtin_classes]` (`prelude.toml`).

The *receiver gate* now admits `f32`, `char` and the four unsigned widths, so `x.sqrt()` works on an `f32`, `c.toI32()` on a `char`, and `n.abs()` on a `u32`. **`Float` and `Char` now survive only for the producers** (`Float::parse`, `Char::fromI32`) which have no receiver to dispatch on, and the doc says so. It is therefore no longer the cheapest fix in the section — it is a minimal and admitted residue.

`Console` is the other explicit admission: *« the one entry the convention does not justify, and it stays for a reason stated in `runtime/console.md` »*. It duplicates exactly `println` (`Console::println(…)` "calls the same builtin"), and the `axle new` scaffold writes the long form while `hello.md` recommends the short one. **Verdict: keep `Console` only if it gains its own members; otherwise two spellings for one word is a useless lesson.**

---

## Paths to shorten

The current rule is good: **import the symbol for a type, the module for its free functions**. What follows does not contradict it; these are the cases where the path is longer than the concept is worth.

### The worst case: `std::ffi::runtime::panicMsg`

The only way to hard-abort a program (a bug one does not want to surface) is:

```axle
std::ffi::runtime::panicMsg("invariant broken");
```

It is a raw `extern "C" fn`, in a module `ffi/`, described in the doc as *« for an unrecoverable bug you don't want to surface, hard-abort with `std::ffi::runtime::panicMsg` instead of `throw` »*. In other words: the official recommendation to say "I abort" goes through the module reserved for C bindings.

**Proposal:** a free function of `std::sys` — `abort(msg)` (an `abort()` without a message already exists in `std::sys::process`; `fail` / `panicMsg` / `die` are the other names to weigh) — and an `assert(cond, msg)` on top of it, which throws or aborts according to a build flag, would replace half of the `checks::requireTrue` of the stdlib.

### `std::numeric::math` and its eleven short aliases

Resolution by **last segment** is a good rule (no table to maintain), but it produces paths that look alike without being the same:

| Short | Canonical |
|---|---|
| `std::math` | `std/numeric/math` |
| `std::regex` | `std/text/regex` |
| `std::path` | `std/io/path` |
| `std::util` | `std/core/util` |
| `std::process` | `std/sys/process` |
| `std::log` | `std/system/log` |

`std::util` → `std/core/util` is the most costly: the word `util` says nothing, and the target says nothing either; it is the module that holds `Pair` and `Optional` — two types that each deserve their name.

**Proposal:** keep the rule, but **treat the length of the path as a signal**: if a module needs a short alias to be usable, its canonical path is badly placed. `math` is a very good case (the number of `math::` per file justifies it). `util` is the counter-example.

### The catch-all modules

| Module | Contains | Verdict |
|---|---|---|
| `std::text` | `regex`, `csv`, `json`, `encoding`, `escape`, `uuid`, `url`, `version`, `hashing`, `checksum`, `boxing`, `text` | **it is not a theme, it is a bag.** Nine unrelated subjects under a word that means "character string" |
| `std::core` | `ascii`, `bits`, `bytes`, `checks`, `util` | same; `core` is a name that says nothing |
| `std::collections` | `arraylist`, `hashmap`, `hashset`, + 5 traits reserved without an implementer | coherent, but the most used module of the language asks for 3 `use` for 3 types |

**Proposal (text):** move `csv`, `json`, `encoding`, `escape`, `uuid`, `url`, `version`, `hashing`, `checksum` out of `std::text` — they do not all manipulate `string`s. A `std::data` or a `std::format` would group them better than "text". But beware: **the mangling is keyed on the *stem*, not on the group**, so moving a module between groups breaks **no** symbol and can be done in small pieces. It is the best risk/gain ratio of the section.

### Names that are too long

| Today | Proposal |
|---|---|
| `math::f64PositiveInfinity()` | `f64::POSITIVE_INFINITY` (once the type constants are there — see just below) |
| `durationFromSeconds(s)` / `durationToSeconds(ms)` | `Duration::fromSeconds` / `d.toSeconds` |
| `instantPlusMillis(t, ms)` | `t.plusMillis(ms)` (once `Instant` is a class) |
| `buildEpochMillis(y, m, d, h, mi, s, ms)` | 7 positional arguments of the **same type** — exactly the use case of named arguments, and the name does not give them |
| `parseIso8601` / `formatIso8601` | keep |
| `localDateTime` | keep (the name is standard) |

### The absence of a constant associated with a type

It is **the** root cause of several names above, and the stdlib says so:
*« Axle has **no type-associated constant**. A type's bounds therefore cannot be written where they belong (`i32::MIN`), and they are not a value's method either. »*
Hence `math::i32Min()`.

**Verdict: partly delivered, the rest to fill.** The integer bounds are delivered as `i32.MIN` / `i32.MAX` for every integer type (CHANGELOG 0.24.0, line 67). `Type::CONSTANT` would still resolve at once the float constants `f64::NAN` / `INFINITY`. It is a name-resolution workstream, not a grammar one — `::` already reaches a static member.

### The precondition constants

`std::core::checks` provides `requireTrue`, `requireFalse`, `requirePositive`, `requireNonNegative`, `requireInRange`, `requireNonEmpty`, `checkState`, `fail` — eight functions, all with a mandatory `message` parameter, all in a module whose name (`checks`) does not say *when* to call them. **Verdict: rename the module** (`preconditions`, `assert`, `require`) and make `requireTrue(cond, msg)` the primitive that the other seven specialise — most of them are written in one line above it.

---

## The prelude

The prelude contains, in all: `print`, `println`, `eprint`, `eprintln`; `exit`, `sleep`, `now`, `nanoTime`, `argc`, `hasEnv`, `pid`, `parentPid`; the exception types, `Object`, `String`, `Console`, `Future`; and seven `builtin_classes`.

The two admission rules are good (a name **without ambiguity** in any program, and called often enough that the qualifier costs). But applied to the letter, they leave out four names whose qualifier is a pure cost:

| Name | Today | Why it should be in |
|---|---|---|
| `Thread` | `use std::concurrent::Thread;` | **`Future` is in the prelude.** Two halves of the same concurrency model, two rules. It is an inconsistency, not an arbitration |
| `ArrayList` | `use std::collections::ArrayList;` | it is the most used type of the language (`hello.md` builds one on the third line of the example). The name is unambiguous |
| `HashMap` / `HashSet` | idem | same; this is what distinguishes a usable stdlib from one imported ten times per file |
| `Path` | `use std::io::path::Path;` | three segments for the type of all file I/O |

**Counter-argument to weigh seriously**: the language has already decided that `sqrt`, `round`, `pow`, `seed`, `sin` stay out **because a program is entitled to define them**. The same argument applies to `Path` (frequent in game programs) and marginally to `ArrayList`. But not to `Thread`, not to `HashMap`, and not to `ArrayList` given the place it occupies in the doc.

**Verdict: at least `Thread`**, to align the two halves of concurrency. The rest is a bet of philosophy (prelude = vocabulary of the language, not index of the library) that the review does not ask to reverse — just to measure: in smalt, `use` appears at the top of almost every file, and hundreds of `pub(crate)` show that the file is the unit of work. A library written in Axle pays the import on *each* file.

---

## Summary of the proposals

| Priority | Proposal | Nature |
|---|---|---|
| 1 | `Thread` in the prelude (align with `Future`) | config |
| 2 | `std::sys::panic(msg)` + a runtime `assert`, outside the `ffi` module | stdlib |
| 3 | Constant associated with a type (integer bounds delivered as `i32.MIN`; float constants open) | name resolution |
| 4 | `destructor` instead of `drop()` | **breaking** — to put in a batch |
| 5 | Remove `const` at file level (keep `let`) | **breaking**, minor |
| 6 | `charCount` / `byteCount` instead of `length` / `byteLength` | **breaking**, minor |
| 7 | Move `csv`/`json`/`encoding`/`url`/… out of `std::text` | stdlib, without breaking (mangling by stem) |
| 8 | Unverified "close-to-bug" families (see point 4 above) | **design decision** |
| 9 | `Duration` / `Instant` as classes (the current free functions are the admission) | stdlib |

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| `destructor` instead of `drop()` | Not started | the `drop` keyword and the Drop token (`crates/1-frontend/axle_lexer/src/keywords.rs`) | §297 |
| `const` at file level: remove the duplicate | Not started | keyword table and the file-level declaration parser | §995 |
| `charCount` / `byteCount` for `length` / `byteLength` | Not started | builtin properties (`crates/0-base/axle_hir/src/tables/builtin_properties.rs`) | §994 |
| Module stutter, catch-all modules and short aliases (`std::text`, `std::core`, `std::util`) | Not started | stdlib module tree | §299 |
| Constants associated with a type: float constants open; integer bounds delivered as `i32.MIN` | Not finished | name resolution of primitive types under `::` | §292 |
| `Thread` in the prelude | Not started | `crates/5-stdlib/axle_stdlib/axle/prelude.toml` | §300 |
| Prelude admission of `ArrayList`, `HashMap`, `HashSet`, `Path` | Not started | `crates/5-stdlib/axle_stdlib/axle/prelude.toml` | §999 |
| `std::sys::panic` and `assert` outside `ffi/`, and the `checks` rename | Not started | stdlib `sys` and `core` | §497 |
| Fake classes `Random`, `Async`, `Float`, `Char`, `Console` | Not started | `prelude.toml` (`builtin_classes`), `boxing.axle` | §996 |
| `Console::println` duplicate | Not started | the `Console` declaration and the `axle new` scaffold | §992 |
| `i64` octal rendering | Not started | `crates/5-stdlib/axle_stdlib/axle/text/boxing.axle` | §997 |
| `length` property versus `size()`; `dispose()` meaning | Not started | collections and `text.axle` | §998 |
| Close-to-bug families without declaration | Not started | exception checking | §301 |
| Failure channels of an out-of-range index: `set` answers `bool`, `removeAt` throws | Not started | `crates/5-stdlib/axle_stdlib/axle/collections/arraylist.axle` | I-17 |
| Width carried in the name: `nextRangeI32` / `nextRangeI64` | Not started | `crates/5-stdlib/axle_stdlib/axle/numeric/random.axle` | needs ledger |
| Three spellings of a time unit (`ms`, `millis`, `milliseconds`) | Not started | `crates/5-stdlib/axle_stdlib/axle/concurrent/concurrent.axle` (`waitForMillis`), `axle/time/time.axle` | needs ledger |
| Two modules for one question: `std/text/hashing` and `std/text/checksum` | Not started | `crates/5-stdlib/axle_stdlib/axle/text/` | needs ledger |
| `Duration` and `Instant` as free functions over `i64` | Not started | a class in `crates/5-stdlib/axle_stdlib/axle/time/` | needs ledger |
