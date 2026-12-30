# Exceptions — `!` sets, throwing, catching, checked branches

Failure lives in the return type. How an error set is declared, how a throw propagates, and what `catch` / `finally` do.

**What it is.** The exception model: a `!` set in the signature lists every failure a function may raise, and `try` / `catch` / `finally` handle them. **Why it matters.** Every failure is visible in a signature, so a caller cannot silently ignore one. **How to use it.** Declare a failure with `! E`, let a fallible call propagate for free, and catch only where you can recover.

## Exceptions

Exception types are declared with the `exception` keyword, using the **same
grammar as a class** — fields, constructors named after the exception, and methods in the body. An
exception implicitly derives `Exception`, so it inherits `message : string`;
declare only the fields it adds. An optional `extends` names another exception
type as the base, and a `: Trait` clause after it declares traits:

```axle
exception NotFound {
    path : string,                       // own field; `message` is inherited
    NotFound(path : string) {
        super("not found: " + path);     // forward the message to Exception
        self.path = path;
    }
}
exception BadInput extends RuntimeException {         // subclass another exception
    BadInput(message : string) {
        super(message);
    }
}
exception Timeout {
    ms : i64;
    Timeout(message : string, ms : i64) {
        super(message);
        self.ms = ms;
    }
    fn seconds(self) : i64 {
        return self.ms / 1000;
    }
}
```

`exception X` is its own declaration, deriving `Exception` (or the explicit
`extends` base). It shares a class's body grammar and nothing else: no type
parameters (`exception Box<T>` is **E0001**), no `when` groups, no `extern` layout.

A plain `class` may **not** subclass `Exception` or any of its subclasses.
Sema rejects it (E0001) and points at the `exception` form. A derived
constructor forwards to its base with a `super(...)` statement.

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

`throw e` also rethrows an existing exception value. A body that throws (or calls something that
throws) an exception must list it in the enclosing `!` error set or catch it — **every** family,
including `RuntimeException`, otherwise E0005.

A constructor declares its error set the same way: `Name(...) ! E { … }`, `Name` being the
exception, and constructing it (`throw X(...)`) propagates `E` to its caller like any call.

For unrecoverable bugs you don't want to declare, hard-abort with `std::ffi::panic::panicMsg`
(outside the `!` contract — there is no `panic` keyword).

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
- `finally` is **per-construct** (it fires when its `try` exits); `defer` is **per-block** (it fires
  when the block that registered it exits — at the top level of a function body, that is function
  exit).
  - One exit that leaves several blocks finishes the **innermost first**: a `defer` written inside
    the `try`, then the `finally`, then a `defer` written around the `try`.
  - A normal end, a `return`, a jump and an exception all follow it. Pinned by
    `tests/samples/compile_pass/control_flow/finally_runs_before_the_defer_around_it.axle`.
- A `finally` or a `defer` that leaves by itself (`return`, `break`, `throw`)
  **replaces** the exit it was running for, and what that exit held is
  released: the exception in flight, or the object the `return` had made.
  Pinned by
  `tests/samples/compile_pass/exceptions/cleanup_that_leaves_replaces_the_exit_it_interrupts.axle`.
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

An inline `expr catch e { … }` handles a single fallible expression in value position: it yields
`expr`'s value on success, or binds the exception and runs the handler, which supplies a value of
the expected type or exits on every path (`return` / `throw`, a never-returning call, or any
statement `HirBlock::terminates` accepts: an `if` / `else` returning on both sides, `while (true)`,
a `try` / `finally` that exits).

`catch _ { … }` discards the binding. It desugars to a block wrapping a `try`/`catch`, reusing the
exception machinery unchanged:

```axle
let cfg : Config = load("app.toml") catch e {
    defaultConfig()                  // fallback value
};
```

`!` and `catch` are surface spellings over the polling-based exception
machinery. `Option` is `T | null`, `Result` is `T ! E`.

**Non-silence is total.** Every thrown or propagated exception, *any* family
and `RuntimeException` included, must be declared in the enclosing `!` set or
caught, else E0005. There is no unchecked exemption in user code.

A constructor witnesses its throws with `Name(...) ! E { … }`. A failing
`new X(...)` frees the half-built object's memory (its destructor does not run) and the
frame's owned locals exactly once before propagating `E`.

A field the constructor had already written as a statement of its own body is
released by the constructor on the way out, without the author's `drop()`. One
written inside a branch, a loop or a `try` is left to leak.

The standard library is held to the same rule as user code, with no model
toggle, so a stdlib function that can raise says so. For an unrecoverable bug
you don't want to surface, hard-abort with `std::ffi::panic::panicMsg`
instead of `throw`.

Hierarchy: `Exception` is the root and derives nothing. `Exception` → `RuntimeException` /
`IOException` / `ParseException` / `InterruptedException` / `TimeoutException`.

The `RuntimeException` family is *conceptually* bugs (panic-like) but, when thrown, is still
witnessed in user code.

See [`../runtime/lang.md`](../runtime/lang.md) + [`../stdlib/lang.md`](../stdlib/lang.md) for the
full cascade, and [`../memory/ownership/keywords.md`](../memory/ownership/keywords.md) for ownership
rules around throw paths.

## Diagnostics at a glance

| Form | Meaning | Diagnostic | Sample (under `tests/samples/`) |
|---|---|---|---|
| `class C : Exception { }` | a throwable is declared with `exception` | E0001 | `compile_fail/classes/class_extends_exception_forbidden.axle` |
| `throw new X()` | `new` is redundant in throw position | E0001 (`throw_new_redundant`) | `compile_fail/exceptions/throw_new_rejected.axle` |
| `catch e : Object` | the catch type does not derive `Exception` | E0001 (`catch_non_throwable`) | none |
| `A \| B` with a member outside `Exception` | a multi-catch member is not throwable | E0001 | `compile_fail/exceptions/multi_catch_non_throwable.axle` |
| `read()?` | `?` does not propagate a failure | parse error (`ERR_POSTFIX_QUESTION_UNSUPPORTED`) | `compile_fail/exceptions/question_in_a_statement.axle` |
| `read()!` | postfix `!` is reserved, not built | parse error (`ERR_POSTFIX_BANG_CAPTURE_UNSUPPORTED`) | none; unit test `postfix_bang_on_identifier_is_rejected_as_capture` in `crates/1-frontend/axle_parser/src/expressions/tests.rs` |
| a throw or call that escapes its `!` set and is not caught | unwitnessed failure | E0005 | `compile_fail/exceptions/unhandled_checked_exception.axle`, `compile_fail/exceptions/finally_throws_unhandled.axle` |

## See also

- [`../language.md`](../language.md) — the language spec index
- [`declarations.md`](declarations.md) — Declarations
- [`types.md`](types.md) — Types
- [`classes-and-structs.md`](classes-and-structs.md) — Classes and structs
- [`traits-and-generics.md`](traits-and-generics.md) — Traits, `match type`, and `@derive`

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Capturing a fallible expression's outcome with a postfix `!` | Not built: the parser reserves the form and refuses it by name. | The postfix branch in `crates/1-frontend/axle_parser/src/expressions/`, with a `Result`-like carrier in the language. |
| Exception chaining | Not provided: an exception carries its `message`, and the failure it wraps is not reachable from it. | An extra field on the `Exception` root in `crates/4-runtime/axle_runtime/axle/lang.axle`. |
| `panicMsg` as an operand or initialiser | Not provided: it is typed `void`, and Axle has no diverging type, so `let x : i32 = panicMsg("m");` and `1 + exit(2)` are type errors. Accepted: a statement call (it ends its path), a call standing as a value `match` arm, and a value `catch` handler's tail (`let s : string = match n { 0 => panicMsg("m"), _ => "a" };`, `let v : i32 = f() catch _ { exit(2); };`): the arm is typed by its siblings and codegen caps its block with `unreachable`. Call lowering stamps `CallReturn::NeverReturns` from the callee's reserved declaration (a native binding to a catalogued symbol, wherever it is declared), and `HirStmt::terminates` / `HirExpr::diverges` read it. | A `Never` type in sema, which would let the call stand anywhere a value is expected. |
| A user wrapper around a never-returning call (`fn die(m) { panicMsg(m); }`) | Not inferred: the wrapper's body is unknown while its callers are lowered, so a call to it falls through. | An interprocedural `never_returns` summary computed before the callers are lowered. |
| Catching an integer division by zero or an out-of-bounds index | Not provided: those abort the process with a diagnostic and are outside the `!` contract. | No plug point: this is by design, and only a change to the failure model would alter it. |
