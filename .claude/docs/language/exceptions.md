# Exceptions — `!` sets, throwing, catching, checked branches

Failure lives in the return type. How an error set is declared, how a throw propagates, what `catch` / `finally` do, and which branches `@checked` forces into signatures.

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
    ms : i64,
    constructor(message : string, ms : i64) {
        super(message);
        self.ms = ms;
    }
    fn seconds(self) : i64 {
        return self.ms / 1000;
    }
}
```

`exception X` **shares the body grammar of a class** — fields, a `constructor`,
methods — but is not one: it lowers to `HirTypeDef::Exception`, a circuit
separate from `HirTypeDef::Class`. With no `:` clause it roots at `Exception`;
with one, at the named exception. A derived constructor forwards to its base
with a `super(...)` statement.

The separation is enforced in both directions: a `base` edge never crosses
between the two circuits (`hir_checks::type_circuit`, **E0001**), so a plain
`class` cannot subclass `Exception` and an `exception` cannot subclass a plain
class. It is not a stylistic rule — the two lay their `__type_id` tag in
different slots (an exception's trails the fields, a class's leads them), so a
crossed edge would have the base's methods and the derived class addressing the
same field one slot apart.

An exception is also **non-generic**: `exception X<T>` is rejected outright
rather than silently dropped, which would leave its fields referencing an
unresolvable `TypeParam`.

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
- `finally` is **per-construct**; `defer` is **per-function**. On a shared
  exit path the `finally` blocks run first, then the function's deferred
  statements.
- A checked `throw` *inside* a `finally` sits outside the protected region:
  it must be listed in the enclosing `!` error set or caught by an
  enclosing handler (E0005 otherwise).

**Error sets (`!`), propagation (`?`), inline `catch`.** The failure component
of a function is part of its return type, written `: R ! E1, E2` — `! E` reads
"returns `R`, or fails with `E`". It is the sole spelling — `throws` is not
a keyword (it lexes as a plain identifier) — and feeds the exception machinery:

```axle
fn read(path : string) : string ! IOException { … }          // fails with IOException
fn parse(src : string) : Config ! IOException, ParseException { … }
```

A fallible call propagates with a postfix `?` — `expr?` returns early with the
same failure if `expr` fails. `?` binds as propagation only when it cannot be
the ternary `? … :` (it is followed by `;`, `)`, `]`, `}`, `,`, `.`, `?.`, or
end of input); chain it into an operator with parentheses (`(read()?) + 1`):

```axle
fn load(p : string) : Config ! IOException, ParseException {
    let raw : string = read(p)?;     // propagate IOException
    return parse(raw)?;              // propagate either error
}
```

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

`!`/`?`/`catch` are surface spellings over the existing polling-based exception
machinery (the binary is unchanged); `Option` is `T | null`, `Result` is `T ! E`.
**Non-silence is total**: every thrown or propagated exception — *any* family,
`RuntimeException` and `Error` included — must be declared in the enclosing `!`
set or caught, else E0005. There is no unchecked exemption in user code; a
constructor witnesses its throws with `constructor(...) ! E { … }` and a
failing `new X(...)` unwinds the half-built object and the frame's owned locals
exactly once before propagating `E`. (The stdlib is compiled on a lenient
variant — only the checked families need declaring — while its surface still
uses `!`; this is an internal transition seam, set in `pipeline::orchestrate`
via `HirProgram::strict_error_model`.) For an unrecoverable bug you don't want
to surface, hard-abort with `std::ffi::runtime::panicMsg` instead of `throw`.

Hierarchy: `Exception` is the root and derives nothing. `Exception` →
`RuntimeException` / `IOException` / `ParseException` / `InterruptedException` /
`TimeoutException`. The `RuntimeException` family is *conceptually* bugs
(panic-like) but, when thrown, is still witnessed in user code. See
[`../runtime/lang.md`](../runtime/lang.md) + [`../stdlib/lang.md`](../stdlib/lang.md) for
the full cascade, and [`../memory/ownership/keywords.md`](../memory/ownership/keywords.md)
for ownership rules around throw paths.

## Checked exceptions

An exception root declares its own contract:

```axle
@checked
exception IOException {}

exception FileNotFoundException : IOException {}   // checked, through its base
```

`@checked` says every function that may throw this exception must declare it in
its error set. Only **roots** carry the marker: a subclass is checked because an
ancestor is, which the base chain answers, so nothing restates it. An exception
without the marker anywhere in its ancestry propagates undeclared.

The rule binds the lenient path — the standard library's own compilation. User
code is strict regardless: every throwable is declared or caught.

## See also

- [`../language.md`](../language.md) — the language spec index
- [`declarations.md`](declarations.md) — Declarations
- [`types.md`](types.md) — Types
- [`classes-and-structs.md`](classes-and-structs.md) — Classes and structs
- [`traits-and-generics.md`](traits-and-generics.md) — Traits, `match type`, and `@derive`
