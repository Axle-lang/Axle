# Exceptions — `!` sets, throwing, catching, checked branches

Failure lives in the return type. How an error set is declared, how a throw propagates, and what `catch` / `finally` do.

## Exceptions

Exception types are declared with the `exception` keyword, using the **same
grammar as a class** — fields, a `constructor`, and methods in the body. An
exception implicitly derives `Exception`, so it inherits `message : string`;
declare only the fields it adds. An optional `:` supertype targets another
exception type:

```axle
exception NotFound {
    path : string,                       // own field; `message` is inherited
    constructor(path : string) {
        super("not found: " + path);     // forward the message to Exception
        self.path = path;
    }
}
exception BadInput : RuntimeException {         // subclass another exception
    constructor(message : string) {
        super(message);
    }
}
exception Timeout {
    ms : i64;
    constructor(message : string, ms : i64) {
        super(message);
        self.ms = ms;
    }
    fn seconds(self) : i64 {
        return self.ms / 1000;
    }
}
```

`exception X` is its own declaration, deriving `Exception` (or the explicit
`:` supertype) — it shares a class's body grammar and nothing else: no type
parameters, no `when` groups, no `extern` layout. A plain `class` may **not**
subclass `Exception` or any of its subclasses — sema rejects it (E0001) and
points at the `exception` form. A
derived constructor forwards to its base with a `super(...)` statement.

**Throwing.** In throw position, a call on an exception type constructs and
throws it — there is no `new` (`throw new X()` is rejected, E0001):

```axle
fn lookup(path : string) : i32 ! NotFound {
    if (path == "") {
        throw NotFound(path);          // construct + throw, no `new`
    }
    return 0;
}
```

`throw e` also rethrows an existing exception value. A body that throws (or
calls something that throws) an exception must list it in the enclosing `!`
error set or catch it — **every** family, including `RuntimeException` /
`Error`, otherwise E0005. A constructor declares its error set the same way:
`constructor(...) ! E { … }`, and constructing it (`throw X(...)`) propagates
`E` to its caller like any call. For unrecoverable bugs you don't want to
declare, hard-abort with `std::ffi::runtime::panicMsg` (outside the `!`
contract — there is no `panic` keyword).

**Catching.** The binding is name-first (`catch e : Type`, like `let x : T`),
never the C-style `catch (Type e)`. A clause may union several types with `|`,
and a `finally` block runs on every exit path (normal, caught, rethrown, or an
early `return` / `break` / `continue`):

```axle
try {
    risky();
} catch e : FileNotFoundException {
    recover();
} catch e : IOException | ParseException {   // multi-catch — bound var typed as the common base
    log(e.message);
} finally {
    cleanup();                               // always runs
}
```

`catch e : Base` matches `Base` **and every transitive subclass** — so
`catch e : Exception` catches everything, and `catch e : IOException` catches
`FileNotFoundException` / `EOFException`. A throw inside a called function
propagates up and is caught by an enclosing `try` in the caller. Every member
of a multi-catch union must derive from `Exception` (E0001).

**`finally`.** The clause is optional and a `try { } finally { }` with no
`catch` is valid. Semantics pinned by the sample corpus
(`tests/samples/compile_pass/control_flow/`):

- A `return` inside the `try` computes its value **before** the `finally`
  runs; the `finally` cannot change the returned value.
- Nested `finally` blocks fire innermost-first (LIFO) on a shared exit.
- When a `catch` clause does not match, the `finally` still runs on the
  rethrow path, and a non-throwing `finally` preserves the in-flight
  exception (message included) for the next handler up.
- `finally` is **per-construct** (it fires when its `try` exits); `defer` is
  **per-block** (it fires when the block that registered it exits — at the top
  level of a function body, that is function exit). Leaving both at once runs
  the deferred bodies **first**: they are HIR statements `drop_insertion` placed
  ahead of the terminator, while the `finally` is a step of the exit chain the
  terminator begins. Pinned by
  `tests/samples/compile_pass/control_flow/defer_runs_before_a_finally_it_leaves.axle`.
- A checked `throw` *inside* a `finally` sits outside the protected region:
  it must be listed in the enclosing `!` error set or caught by an
  enclosing handler (E0005 otherwise).

**Error sets (`!`), propagation, inline `catch`.** The failure component
of a function is part of its return type, written `: R ! E1, E2` — `! E` reads
"returns `R`, or fails with `E`". It is the sole spelling — `throws` is not
a keyword (it lexes as a plain identifier) — and feeds the exception machinery:

```axle
fn read(path : string) : string ! IOException { … }          // fails with IOException
fn parse(src : string) : Config ! IOException, ParseException { … }
```

**A fallible call needs no marker.** The `!` set is the contract, so a call whose
failure the enclosing set already lists simply rides the post-call unwind path:

```axle
fn load(p : string) : Config ! IOException, ParseException {
    let raw : string = read(p);      // may fail with IOException
    return parse(raw);               // may fail with either
}
```

A postfix `?` in that position is **refused** (a parse error, with a named
message): `?` is the absence family's glyph — `?.` reads a member of a receiver
that is present, `??` supplies a value where one is absent — and a failure is
not a value that family can produce. It leaves the frame. Marking the site would
also be a second declaration of what the signature already says, which is why
the surface has none.

An inline `expr catch e { … }` handles a single fallible expression in value
position: it yields `expr`'s value on success, or binds the exception and runs
the handler, which supplies a value of the expected type or exits
(`return` / `throw`). `catch _ { … }` discards the binding. It desugars to a
block wrapping a `try`/`catch`, reusing the exception machinery unchanged:

```axle
let cfg : Config = load("app.toml") catch e {
    defaultConfig()                  // fallback value
};
```

`!`/`catch` are surface spellings over the existing polling-based exception
machinery (the binary is unchanged); `Option` is `T | null`, `Result` is `T ! E`.
**Non-silence is total**: every thrown or propagated exception — *any* family,
`RuntimeException` and `Error` included — must be declared in the enclosing `!`
set or caught, else E0005. There is no unchecked exemption in user code; a
constructor witnesses its throws with `constructor(...) ! E { … }` and a
failing `new X(...)` unwinds the half-built object and the frame's owned locals
exactly once before propagating `E`. The standard library is held to the same rule as
user code — there is no model toggle — so a stdlib function that can raise
says so. For an unrecoverable bug you don't want to surface,
hard-abort with `std::ffi::runtime::panicMsg` instead of `throw`.

Hierarchy: `Exception` is the root and derives nothing. `Exception` →
`RuntimeException` / `IOException` / `ParseException` / `InterruptedException` /
`TimeoutException`. The `RuntimeException` family is *conceptually* bugs
(panic-like) but, when thrown, is still witnessed in user code. See
[`../runtime/lang.md`](../runtime/lang.md) + [`../stdlib/lang.md`](../stdlib/lang.md) for
the full cascade, and [`../memory/ownership/keywords.md`](../memory/ownership/keywords.md)
for ownership rules around throw paths.

## See also

- [`../language.md`](../language.md) — the language spec index
- [`declarations.md`](declarations.md) — Declarations
- [`types.md`](types.md) — Types
- [`classes-and-structs.md`](classes-and-structs.md) — Classes and structs
- [`traits-and-generics.md`](traits-and-generics.md) — Traits, `match type`, and `@derive`
