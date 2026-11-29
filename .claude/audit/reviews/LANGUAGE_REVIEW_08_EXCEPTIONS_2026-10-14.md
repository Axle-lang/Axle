# 08 — Exceptions: from the runtime to the API

> Last review: 2026-11-29

Review of Axle's error model — what it does, what it costs, and what a developer thinks of it after writing it. **Everything marked "measured" was run**; the rest is read from the layers (runtime → codegen → sema → surface).

---

## 1. Verdict, on one page

**The core of the design is good, and better than that of the two languages it draws on.** Three things prove it:

1. **`!` in the return type is the right place.** `: Config ! IOException` reads as a sum, exactly as `: Config | null` reads as an option. Java puts the same fact in a `throws` clause *beside* the type; Axle puts it **in** the type, so that a call cannot be read without seeing it. It is a real gain over Java, and it is more readable than `Result<Config, IOException>` because the happy path is not wrapped.
2. **`catch` in expression position is the best piece.** Rust forces one to descend into a `match` to read an error; here the fallback path is written *where the value is consumed*, in one line. Nobody else has it.
3. **The coverage is polymorphic and aligned with the dispatch** (by `TypeId`, on the sema side as on the codegen side, with a sample that holds the stdlib seam). `catch e : Exception` catches everything, `catch e : IOException` catches `FileNotFoundException`, and **declaring a parent covers all its descendants** — including in the `!` of a signature.

**And four things cost dearly, in the order in which they bite:**

| # | The problem | Severity |
|---|---|---|
| 1 | **No chaining**: wrapping an error **loses the original** ("carry its message in the new one") | 🔴 the most costly in practice |
| 2 | **No conversion at propagation**: the `!` of an error "infects" upwards, and the only exit is a manual `try`/`catch` | 🔴 |
| 3 | **The tax on common operations**: `substring` and `removeAt` are **checked** errors | 🟠 |
| 4 | **Three behaviours for "out of bounds"** depending on the receiver | 🟡 |

**The paradox to name**, because it is what decides everything: non-silence is **total**, so *every* signature traversed by an error must list it. The valve exists — `! Exception` — and it **works** (measured), but it costs precisely the information the model exists to preserve. The language therefore pushes towards widening at the moment it should tighten. This is not a bug, it is the **structural tension** of the choice, and it is cured by chaining (proposal P1), not by loosening.

---

## 2. The mechanism, from the bottom up

### 2.1 Two transports, not unwinding

This is not unwinding — no `landingpad`, no MSVC SEH, **every function is `nounwind`**. But it is no longer a uniform polling either: the transport of a fault is decided **by signature**, and a function carries only one of the two.

- **In the value** — a function that a program compiles and that a direct call reaches receives a **fault record** (`ptr`, owned by the caller) and returns `{ i64 tag, T }` (the tag alone when it returns nothing). It writes `(payload, class_id)` into the record and returns a non-zero tag; its call site branches on that tag and reads the record. **The runtime slot is not touched on this path.**
- **In the runtime slot** — everything else: a foreign declaration, an exported body, the entry point, a coroutine machine, a constructor, a function reached through a value. Their call sites probe `axle_has_exception` as before.

Two consequences, both structural:

- **The payload never lives in a frame that dies**: it is materialised in the caller's storage, so there is no pointer to a returned frame, no ownership question at the boundary, and **no allocation on the throwing path** unless the program boxes the payload itself.
- **The caller branches on a value it already has**, so once the function is inlined the tag is the constant `0` on every path that does not throw, and the fault branch leaves the hot path by ordinary constant propagation. That is the point: not a cheaper guard, but a guard that ceases to exist.

A fault passes from one transport to the other at exactly two places (`exceptions/unwind.rs`, `post_call_check.rs`): an **untagged** frame re-arms the slot with what it read from a record, and a **tagged** frame that meets a fault raised by the slot (a constructor, an `await`, a native throw) takes it out of the slot into its own record. `FailureSource` says which of the two a site reads.

**Practical consequence**: a `try` has no entry cost, and a function that does not throw — almost the whole hot path — pays **nothing**. It is much better than Java (exception tables) and comparable to Rust on the happy path.

> The codegen **shares** the unwinding epilogue: two sites that replay the same list of cleanups share a block (`guard_split_reusing`), so a frame that owns a resource and makes N throwing calls writes the release **once**.

### 2.2 Dispatch and registration

`try { … } catch e : X { … }` is lowered into **a chain of `i32 ==`** on the `class_id`, each compared to `catch_closure(expected)` — the set {expected class + all its transitive descendants}, cached on the `HirProgram` and read in O(1). A multi-type clause (`catch e : X | Y`) **unites** the closures. A `try` whose clauses cover everything that can reach it has **no** rethrow tail.

At the prologue of `main`, codegen lays out a `.rodata` table of `(name, class_id)` and registers it in **one** call (`axle_register_exception_classes`) — only for a program that sema has marked `uses_exceptions`.

The exception that goes up to `main` ends in `axle_unhandled_exception`: it prints the class and its message, frees the arena, and calls `exit(1)`.

### 2.3 Memory of the thrown object

The object is `malloc`'d **at the `throw` site**. Who owns it depends on the path:

| Path | Owner |
|---|---|
| local throw, `catch` that binds | the **catch binding** (sole owner) |
| exit of the handler — fall-through, `return`, `break`, `throw` | `axle_exception_free(e)` on **each** exit that abandons the binding |
| `throw e` (rethrow) | re-stashed, never freed (the binding « escapes ») |
| the binding is **stored** elsewhere (field, closure, `spawn`) | **deliberate leak** — a leak, never a dangling alias |
| thrown by a stdlib module | the runtime, via `axle_native_throw` (`lower_throw` in `hir_codegen/exceptions/throw.rs`, `abort_by_class_name`), on the `value_owned` verdict |

The choice « leak rather than free what another owner still holds » is the right one, and it is written down.

### 2.4 The seam with the stdlib: **two representations for one exception**

It is the least known detail and it deserves to be said: a `throw` whose class is a **stdlib exception** does not take the `class_id` path. It goes through `axle_native_throw(name, message)`, because the `TypeId` of a stdlib exception **differs between the stdlib bitcode module (where the throw is emitted) and the user program (where the `catch` matches)**. The runtime canonicalises by **name** → id, through the registry populated at the prologue of `main`.

Corollary: the downstream `catch` binds a **placeholder per thread**, not the object that the `throw` site built. What is lost today: nothing — the stdlib exception classes carry **zero fields** (`Exception` has only `message`, and the message does pass). What would be lost tomorrow: the day a stdlib exception carries a field, this path will not know how to transport it. To know before adding one.

### 2.5 The C frontier and concurrency

- **`extern "C"`**: « A panic must never unwind across the C-ABI boundary. » An unrecoverable failure reaching a C entry is written `abort_with_diag` (message on stderr, then `abort`) — never a `panic!`.
- **Implicit faults** (division by zero, `a[i]` out of bounds) go through `axle_panic_oob` / `axle_panic_msg`: printing + `exit(1)`, **without unwinding**. Measured:

  ```
  $ ./x3out
  axle: index 7 out of bounds for length 3
  rc=1
  ```

  with a `catch e : Exception { return 99; }` around it — **it catches nothing**.
- **Concurrency**: the `!` of a callee **travels with the handle** `Future<T>` and is loaded **at the verb that drains it** (`await`, `.timeout`, `await all`), not at launch. The runtime carries the raise from one context to another (`exception/stash.rs`, `StashedException`: machine→awaiter, task→carrier, worker→joiner). `Thread::run` is an exception: loaded at launch.
- **Documented residual hole**: a handle received, stored on the heap by the callee, then consumed by a **third** function after the caller has returned — no binding traces it. It is written in `.claude/docs/sema/checks/exception-and-return.md`, and it is the only place where the bookkeeping is lost.

---

## 3. The surface, and what each piece is worth

### 3.1 Declaring

```axle
exception NotFound {
    code : i32;
    path : string;
    constructor(message : string, code : i32, path : string) {
        super(message);          // message lives on Exception, the root
        self.code = code;
        self.path = path;
    }
}
```

`exception` is a **dedicated** keyword — a `class` cannot inherit from `Exception` (E0001, with a pointer to the right form), and an exception takes no type parameter, no trait, no `@derive`. **It is a strength, not a redundancy**: the word guarantees that a throwable thing is not an ordinary class.

**Cost**: one loses what a class has more — traits, hence `@derive`, hence a derived `toString`. An exception is an object with fields and methods, nothing more.

### 3.2 Throwing

`throw NotFound(path)` — **constructs and throws in one step**, without `new`; `throw new X()` is refused (E0001). Real concision, positional magic assumed: the same expression is a construction in a `let` and an abort in a `throw`.

`throw e` **re-throws** an existing value.

### 3.3 The error set `!`

```axle
fn load(p : string) : Config ! IOException, ParseException { … }
```

The set is **required**: a body that throws, or that calls something that throws, must list it or catch it. Measured, the messages (E0005) name the site, the callee, the class and the rule. **Excellent.**

### 3.4 Propagation — implicit, without a marker

The obligation is carried by the **signature**, not by the site: `exception_check` requires the error to be covered by a `catch` or listed in the current `!`. A call whose callee declares `! X` propagates **by itself** — there is **no** marker at the site, and the postfix `?` was removed precisely because it did nothing.

It is the strength of the model (the error is in the type, so the site has nothing to say) **and** its weakness: a body of ten lines does not say *which* of its lines can fail. The day `cause` exists, a marker at the site would become useful — but it is `!` that it would carry, not `?` (see [`01`](LANGUAGE_REVIEW_01_SYNTAXE_2026-10-14.md#the-operators)).

### 3.5 Catching — the masterpiece

```axle
// block
try { return divide(a, b); } catch e : ArithmeticException { return 0; }

// expression — the part nobody else has
let raw : string = readFile(p) catch e {
    log("read failed: " + e.message);
    return defaultConfig();          // …or leaves
};
return parseConfig(raw) catch _ { defaultConfig(); };   // …or supplies a value
```

The handler must **produce a value** (its last instruction, with its `;`) **or exit**. Measured, the refusal is clean:

```
E0001: the `catch` handler neither produces a value nor exits
Help: End the handler block with an expression of the guarded type (its value
      replaces the failed call), or exit with `return` / `throw`.
```

**Multi-catch**: `catch e : A | B` — `e` is typed as **the nearest common base**, so to discriminate one needs an `is`:

```axle
catch e : A | B {
    if (e is A) { return 1; }        // measured: ✓, the narrowing works
    return 2;
}
```

### 3.6 The constructor that throws

`constructor(...) ! E`, and `new X(...)` propagates `E` like any call. A `new` that fails dismantles the **half-built** object and the owners of the frame, **exactly once**. Measured: `let c : C = new C(v);` in a function that declares `! Bad` compiles and propagates.

It is better than Java (a partial object observable) and more readable than Kotlin.

### 3.7 The `finally`

**Specified and sampled** semantics, which is rare:

- a `return` in the `try` computes its value **before** the `finally` runs;
- nested `finally`s exit in **LIFO** order;
- a `finally` that does not throw **preserves the exception in flight** (message included);
- a `throw` in the `finally` is **outside the protected region** — E0005 if it is not covered higher up;
- `defer` (per block) and `finally` (per construction) are ordered: the `defer`s first.

### 3.8 Aborting

`std::ffi::runtime::panicMsg(msg)` — an `extern "C" fn` `: void`, in an `ffi/` module. And **`panicMsg` cannot hold a value position**: Axle has no `Never` type, so it cannot initialise a `let`. A call to it does end the path as the last statement of a value `catch` handler and as a `match` arm (`docs/src/errors/error-handling.md`, Limits); a user wrapper around it does not end the path (§987).

---

## 4. Compared with Rust, Java and TS

| | Rust | Java | TypeScript | **Axle** |
|---|---|---|---|---|
| Where the weakness lives | return type `Result<T,E>` | `throws` clause | nowhere (untyped `throw`) | **return type `T ! E`** |
| Is the happy path wrapped? | yes (`Ok`) | no | — | **no** |
| Checked by default | yes | only `Exception` | no | **yes, all families** |
| The propagation site is marked | `?` mandatory | no | no | **no marker (implicit)** |
| Conversion at propagation | `?` + `From` | no | no | **none** |
| Chaining | `source()` | `getCause()` | `cause` | **none** |
| Fallback path in expression | `match`/`unwrap_or` | no | `??`/`catch` (promises) | **`catch` in expression** |
| Cost of the happy path | 0 | exception tables | — | **branch on a tag, elided if proven non-throwing** |
| `unreachable` in a value | `!` / `panic!` | — | `never` | **refused** (`panicMsg : void`) |

Axle wins on four lines and loses on three. **The three lost are the same that Java loses** — and they are exactly those that make one not write typed errors in Java: no conversion, no chaining, no `never`.

---

## 5. The DX problems

### 5.1 🔴 No chaining — wrapping **loses** the cause

```axle
catch e : IOException {
    throw ConfigParseException(0, "io error: " + e.message);
}
```

`e` is dead at the end of the handler, and there is **no** path to recover the original: `Exception` has only `message`, and the doc says so (« Axle has no exception chaining, so the original `IOException` **is not reachable** from the wrapper — carry its message in the new one »). Verified: `cause` appears nowhere in the hierarchy or the runtime.

**Why it is number 1**: wrapping is the **second** use of errors after propagation, and it is the only means of tightening a `!` (see 5.2). One therefore pays the wrap at every module boundary — and discards the information at the very moment it is replaced. Debugging a three-layer stack becomes an archaeology of concatenated messages.

**What it would take**: a field `cause : Exception | null` on `Exception`, set by the constructor (`super(message, cause)`), **and** a rule that makes wrapping safe by default — for example, a diagnostic when a `catch` builds an exception **without** passing `e` in some way. Today, nothing distinguishes a wrap that carries the context from a wrap that destroys it.

> This is proposal **P1**, and it is the correction with the greatest effect of the whole review. *(Still not built: §257 is open.)*

### 5.2 🔴 No conversion: the `!` infects

In Rust, `?` converts through `From`: an `io::Error` becomes the caller's error with no code. In Axle there is **nothing** — propagation is a test of **membership in the set**:

```axle
fn read(p : string) : string ! Io { … }
fn f(p : string) : string ! App { return read(p); }
```

```
E0005: call to `read` may raise `Io`, which is neither caught nor declared in
       this function's `!` error set
```

Measured. So to go from a `! Io` to a `! App` one needs **an explicit `try`/`catch` per boundary**. The shortest form that exists is one line — and it is already good:

```axle
fn short(p : string) : string ! App {
    return read(p) catch e { throw App(1, "io: " + e.message); };
}
```

…but it converts nothing: it **replaces**, and loses the cause (5.1). The two holes compound: *converting* and *keeping* are two things that Axle asks one to write by hand, one after the other.

**Side effect, and it is the real tension**: since there is no conversion, the only way not to enumerate the errors all the way up is to **widen** the signature. And the valve works: `! Exception` (measured) and `! RuntimeException` (measured — covers the nine classes of the family under a single name). But `! Exception` **destroys exactly the information that the model exists to carry**. The language therefore rewards writing the wrong signature.

What it is worth all the same: the downstream `catch` **keeps the type** (`catch e : Io` works on a function declared `! Exception` — measured). The loss is in the signature, not in the dispatch.

### 5.3 🟠 The tax: `substring` is a checked error

Measured:

```axle
fn f(s : string) : i32 { return s.substring(0, 1).length; }
```
```
E0005: call to `substring` may raise `IndexOutOfBoundsException`, which is
       neither caught nor declared in this function's `!` error set
```

Cutting a string therefore requires a `! IndexOutOfBoundsException` or a `try`. Likewise `ArrayList.removeAt`, `argAt`, `absChecked`, and **everything** that declares `IndexOutOfBoundsException`.

This is not an accident: it is an **argued choice** — the stdlib is held to the same rule as user code, without a flag (`exception-and-return.md`: *« a standard library exempted from the rule hides what it raises where nobody looks »*), and the price is paid inside the stdlib itself, where `net/http.axle` « handle the IndexOutOfBoundsException their `substring` cuts can raise rather than letting it out of a `: i32` signature ».

**But the price is paid by the user, on each cut.** Three exits, in order of preference:

1. **Do not throw, where absence is representable.** An out-of-bounds `substring` has an obvious answer (`null`, or a clamp) — as `get` has against `removeAt`. The current consistency is lame: *why* does `get` return `T | null` and `substring` throw? The doc justifies the « read / write » asymmetry, but `substring` is a read.
2. **Make the « bug » family unchecked** (this is the proposal of the cross review) — that is, accept the Java distinction: `IndexOutOfBounds`, `Arithmetic`, `NullPointer`, `ClassCast` require no declaration. It breaks « no exemption », so it is a written decision, not an adjustment.
3. **Change nothing, but announce it**: the valve `! RuntimeException` works (measured) and is **documented nowhere** in the public pages. A single sentence in the tour would bring the tax down to one word per function.

### 5.4 🟠 Three behaviours for « out of bounds »

| What one writes | What happens | Verified |
|---|---|---|
| `xs.get(7)` on an `ArrayList` | returns `null` | ✓ (`i32?` — it is the compiler's message) |
| `xs.removeAt(7)` | **throws** `IndexOutOfBoundsException`, checked | ✓ |
| `a[7]` on an array | **kills the process** (`axle: index 7 out of bounds for length 3`, rc=1) — **uncatchable** | ✓ measured, with a `catch e : Exception` around it that catches nothing |

Three neighbouring operations, three opposite failure modes: one returns an absence, another an exception, the third death. The language argues each one separately (and the third is defensible: an index fault is a bug), but **nothing presents them together**, so nothing teaches the developer which one he has just written. It is the only place in the model where one same idea is paid three ways.

### 5.5 🟡 No `Never` — `panicMsg` is worth nothing in a value position

`panicMsg` is `: void`, and in a value position it is still refused:

```axle
// refused today
let v : i32 = panicMsg("can't happen");
```

A `catch` handler whose last statement is such a call is accepted, since the handler's path ends there (`docs/src/errors/error-handling.md`, Limits). A wrapper around the call does not end the path (§987). Corollary: a `match` that should have an « impossible » arm must fabricate a dummy value. A `Never` type (or `!` in type position, as in Rust) fixes the remaining cases and **unlocks the use of `throw` as a `match` arm**.

### 5.6 🟡 A masked `catch` clause is reported by nobody

The public doc writes it itself: putting `catch e : IOException` **before** `catch e : FileNotFoundException` « the compiler accepts it but it's **useless code** ». An unreachable `catch` is dead code, and the analysis exists already (the coverage is polymorphic and by `TypeId`) — the detection is a few lines. But no warning family is declared at all any more ([`§75`]), and the masked clause itself is tracked as [`§848`]. To do with it.

---

## 6. What I measured (and which sometimes contradicts what circulates)

| Probe | Result | What it establishes |
|---|---|---|
| `throw` of a `RuntimeException` outside `!` | `E0005` | **the « unchecked » family is checked** — `stdlib/lang.md` (« Sema does **not** require… ») was wrong; the spec and the public page are right |
| `throw` of a user exception outside `!` | `E0005` | same, with no exception |
| `ArrayList.removeAt` without `!` | `E0005` | the tax is real, on a banal operation |
| `s.substring(0,1)` without `!` | `E0005` | **a string cut is a checked error** |
| `! RuntimeException` on a body that calls `removeAt` | `✓` | **the family valve works** — one word covers the nine classes. Undocumented |
| `fn f() : i32 ! Exception { throw Io("io"); }` + `catch e : Io` | `✓` | widening the signature does not lose the type **at the catch** |
| `return read(p) catch e { throw App(1, "io: " + e.message); };` | `✓` | **the one-line wrap exists** (and loses the cause) |
| `catch e : A \| B` then `if (e is A)` | `✓` | narrowing in a handler works |
| `new C(v)` on a constructor `! Bad` | `✓` | the constructor's error contract works |
| a handler that only does `eprintln` | `E0001` + an exact `Help` | « log and continue » has **no** expression form |
| `a[7]` out of bounds under `catch e : Exception` | `axle: index 7 out of bounds…`, rc=1 | **the implicit fault kills the process, uncatchable** |
| `cause` in the hierarchy / the runtime | not found | **no chaining**, confirmed |

---

## 7. What I would change, in order

| # | Proposal | Cost | What it unlocks |
|---|---|---|---|
| **P1** | **`Exception.cause`** + a `super(message, cause)`, **and** a diagnostic when a `catch` builds an exception without passing `e` | a field + a sema rule | the wrap stops destroying the information. **It is the correction with the greatest effect of the review** |
| **P2** | **Document the two valves**: `! RuntimeException` covers the family of bugs; `! Exception` at a request boundary | a page | the tax of 5.3 falls to one word, without changing a line of the compiler |
| **P3** | Decide the fate of `substring` (nullable rather than throwing) — or accept it and write it down | a surface decision | consistency with `get`, and the cut stops being an error case |
| **P4** | **A `Never` type** (or `!` in type position) | a type + the coercion | `panicMsg` in a value position, `throw` as a `match` arm, no dummy value for an impossible case |
| **P5** | **Conversion at propagation** (`?` + something like `From`) — **after** the detection of overload ambiguity ([`§5.12`]) | a workstream | a `!` tightens without a `try`/`catch` per boundary |
| **P6** | A warning on a masked `catch` clause | with the family of warnings ([`§75`]) | dead code stops passing for a safety net |

P1 and P2 are independent of everything else and can be delivered alone. P3, P4 and P5 are **breaking changes** or workstreams: they belong to the batch, with the migration policy.

---

## 8. The final word

The model is **better than Rust's to read, and better than Java's to write** — `!` in the return type and `catch` in expression are two real good ideas, and the happy path pays nothing. It is not a compromise between the two: it is a third point, and it holds.

What is missing is not in the model; it is in **the two gestures that bring an error model to life day to day**: *converting* and *keeping*. Axle asks one to write both by hand, at each boundary, and one of the two irrevocably destroys what the other has just received. It is the only place where the language is frankly worse than Rust — and it is repairable in one field, one rule and a paragraph of doc. The rest (the tax of `substring`, the three failure modes) is debatable; it is not **repaired** in the same way, because they are choices.

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| P1: `Exception.cause` and `super(message, cause)`, plus the wrap diagnostic | Not started | the exception classes of `axle_stdlib/axle/lang`, a sema rule in `exception_check` | §257 |
| P2: documenting the two valves (`! RuntimeException`, `! Exception`) in the public tour | Not started | `docs/src/` (the exceptions pages) | §301 |
| P3: `substring` nullable rather than throwing (surface decision) | Not started | `axle_stdlib/axle/text/text.axle`, the family decision | §301 |
| P4: a `Never` type | Not started | the type system and the coercion to a value position | §497, §472 |
| P5: conversion at propagation, after overload ambiguity detection | Not started | `exception_check`, the `!` set | §257, §5.12 |
| P6: warning on a masked `catch` clause | Not started | sema catch analysis; no warning family is declared yet | §848, §75 |
| The residual hole: a handle consumed by a third function after the caller returned | Not finished | `hir_checks/concurrency/handle_origins.rs` (the known gap, documented in `.claude/docs/sema/checks/exception-and-return.md`) | needs ledger |
