# Error handling

Axle uses **checked exceptions** for the recoverable families — a
function that may throw a *checked* exception declares it in the
signature, and the compiler verifies callers either propagate or
catch every declared type. The `RuntimeException` and `Error`
families are **unchecked**: they need no `throws` clause and
propagate silently.

## The exception hierarchy

Everything thrown derives from `Throwable` (its sole field is
`message`). `Exception` and `Error` are its two branches.

```
Throwable
├── Exception
│   ├── RuntimeException              (unchecked)
│   │   ├── IllegalArgumentException
│   │   ├── IllegalStateException
│   │   ├── NullPointerException
│   │   ├── IndexOutOfBoundsException
│   │   ├── ArithmeticException
│   │   ├── ClassCastException
│   │   ├── UnsupportedOperationException
│   │   ├── NoSuchElementException
│   │   └── ConcurrentModificationException
│   ├── IOException                   (checked)
│   │   ├── FileNotFoundException
│   │   ├── EOFException
│   │   ├── SocketException
│   │   ├── ConnectException
│   │   └── HttpException
│   ├── InterruptedException          (checked)
│   ├── TimeoutException              (checked)
│   └── ParseException                (checked)
└── Error                             (unchecked)
```

Checked = the compiler forces `throws` / `catch` (`E0005`).
Unchecked = `RuntimeException` and `Error` subclasses, which fire
on programmer mistakes or fatal conditions and propagate freely.

All exception classes live in `std/lang` and are auto-imported —
no `use` required.

## Declaring an exception

Declare your own with the `exception` keyword. The body uses the **same
syntax as a class** — fields, a `constructor`, and methods — and it
implicitly derives `Exception`, so it is throwable and catchable like any
built-in:

```axle
exception NotFound {
    code: i32,
    path: string,
    constructor(message: string, code: i32, path: string) {
        super(message);          // forward to Exception (carries `message`)
        this.code = code;
        this.path = path;
    }
}
```

Add `extends` to subclass another exception. A derived constructor calls
the base constructor with a `super(...)` statement — the first statement
of the body — then sets its own fields:

```axle
exception AppError {
    constructor(message: string) {
        super(message);          // forward to Exception (carries `message`)
    }
}

exception ConfigError extends AppError {
    line: i32,
    constructor(line: i32, message: string) {
        super(message);          // forward to AppError's constructor
        this.line = line;        // then set our own field
    }
    fn isFatal() : bool { return this.line > 100; }
}
```

## Throwing

```axle
fn divide(a : i32, b : i32) : i32 throws ArithmeticException {
    if (b == 0) {
        throw ArithmeticException("division by zero");
    }
    return a / b;
}
```

The `throws` clause is **required** : the compiler rejects any
`throw` inside a body whose signature doesn't list a compatible
type.

There is no `new` in throw position — `throw X(args)` constructs and
throws the exception in one step.

## Propagating

```axle
fn safeDivide(a : i32, b : i32) : i32 throws ArithmeticException {
    return divide(a, b);                        // throws propagates
}
```

If the caller's signature already lists `ArithmeticException`, the
call needs no further annotation.

## Catching

```axle
fn safe(a : i32, b : i32) : i32 {
    try {
        return divide(a, b);
    } catch e : ArithmeticException {
        return 0;                               // sentinel for "could not"
    }
}
```

The binding is name-first — `catch e : Type`, mirroring `let x : T`;
the C-style `catch (Type e)` is not accepted.

A `try` block that catches every declared throw turns the calling
function into one that doesn't throw — the `throws` clause on
`safe` is gone.

## Multiple catch clauses

Order matters — **catch the most specific subtype first** :

```axle
fn loadAndParse(path : string) : Config {
    try {
        let text : string = readFile(path);
        return parseConfig(text);
    } catch e : FileNotFoundException {
        return Config.defaults();
    } catch e : IOException {                    // catches every IOException not yet caught
        logWarning("io error: " + e.message);
        return Config.defaults();
    } catch e : ParseException {
        logWarning("parse error: " + e.message);
        return Config.defaults();
    }
}
```

Putting `IOException` before `FileNotFoundException` would shadow
the more specific clause — the compiler accepts it but it's
useless code.

## Multi-catch

When several types share one handler, list them with `|` in a single
clause :

```axle
try {
    risky();
} catch e : FileNotFoundException | ParseException {
    return Config.defaults();          // one body, two caught types
}
```

The bound variable `e` is typed as the nearest common base
(`Exception`), so only members shared across the caught types are
accessible on it. Every member must derive from `Exception`.

## `finally`

A `finally` block runs on **every** way out of the `try` — normal
completion, a caught exception, an uncaught one on its way to an outer
handler, and an early `return` / `break` / `continue` from inside the
`try` or a `catch`. Use it for cleanup that must happen no matter how
the block exits :

```axle
fn process(path : string) : i32 {
    let handle : i32 = openResource(path);
    try {
        return doWork(handle);                  // the finally still runs first
    } catch e : IOException {
        return -1;
    } finally {
        closeResource(handle);                  // always runs
    }
}
```

A `try` may carry a `finally` with no `catch` (`try { … } finally { … }`).
A checked `throw` inside the `finally` itself is **not** caught by the
same `try`'s `catch` clauses — it must be handled further out. If the
`finally` exits abruptly (its own `return` / `throw`), that supersedes
whatever the `try` / `catch` was doing.

Guarantees you can rely on:

- A `return` inside the `try` computes its value **before** the
  `finally` runs — the `finally` cannot change the returned value.
- Nested `finally` blocks fire innermost-first (LIFO) when one exit
  leaves several constructs at once.
- When no `catch` matches, the `finally` still runs on the way out, and
  a `finally` that completes normally preserves the in-flight exception
  (message included) for the next handler up.
- `finally` is **per-construct** (it fires when its `try` exits);
  `defer` is **per-function** (it fires at function exit). On a shared
  exit path the `finally` blocks run first, then the function's
  deferred statements.

## Cleanup with `defer`

`defer` is the idiomatic way to release resources on every exit
path (normal return, throw, fall-through). It runs at **function
exit**, in LIFO order :

```axle
use std::io::File;

fn copyFile(src : string, dst : string) : void throws IOException {
    let input : File = new File(src);
    defer input.close();                        // closes even on throw

    let output : File = new File(dst);
    defer output.close();

    let data : string = input.readAll();
    output.writeAll(data);
}
```

If `output.writeAll(data)` throws an `IOException`, both `defer`s
still fire :
1. `output.close()` (LIFO — last registered, first to run)
2. `input.close()`

Only then does the exception propagate.

### Scope quirk : `defer` in a nested block

```axle
fn loop() : void throws IOException {
    let acc : i64 = 0;
    for (i of 0..10) {
        let f : File = new File("/tmp/" + i + ".txt");
        defer f.close();                        // <-- bug !
        acc = acc + f.length();
    }
    // f.close() runs HERE, at function exit — 10 files leak !
}
```

The `defer` is bound to the **enclosing function**, not the `for`
body. Each iteration registers a fresh `defer` that piles up until
the function returns. Fix : wrap the body in a helper :

```axle
fn loadOne(i : i32) : i64 throws IOException {
    let f : File = new File("/tmp/" + i + ".txt");
    defer f.close();                            // closes when loadOne returns
    return f.length();
}

fn loop() : void throws IOException {
    let acc : i64 = 0;
    for (i of 0..10) {
        acc = acc + loadOne(i);
    }
}
```

## Throwing your own exceptions

Declare one with `exception`, optionally subclassing any exception in
`std/lang` via `extends` :

```axle
exception ConfigParseException extends ParseException {
    line: i32,                       // own field
    constructor(line: i32, message: string) {
        super(message);              // `message` lives on Throwable (via Exception) — forward it
        this.line = line;
    }
}

fn parseConfig(text : string) : Config throws ConfigParseException {
    if (text.isEmpty()) {
        throw ConfigParseException(1, "config is empty");
    }
    // …
}
```

`message` is inherited from `Throwable` (via `Exception`), so it is forwarded with `super(message)`
(never assigned directly or re-declared); `line` is the exception's own field. A plain `class`
may **not** extend `Exception` — the `exception` form is how exceptions are
declared. When a base constructor takes arguments, forward to it with a
`super(…)` statement.

## Reading exception fields

```axle
try {
    risky();
} catch e : Exception {
    let m : string = e.message;                 // user-supplied text
    log(m);
}
```

Every exception carries at least `message : string`. Subclasses
may add their own fields (e.g. the `code` and `path` fields on the
`NotFound` exception declared above).

## When **not** to use exceptions

Exceptions are for **exceptional** conditions, not happy-path
control flow. The compiler doesn't enforce this, but the runtime
cost adds up.

### Bad : exceptions as `if`

```axle
// BAD — every call to lookup() unwinds on miss.
fn pick(map : HashMap<string, i32>) : i32 {
    try {
        return map.get("alice");
    } catch e : NoSuchElementException {
        return 0;
    }
}
```

### Good : check first

```axle
fn pick(map : HashMap<string, i32>) : i32 throws NoSuchElementException {
    if (!map.containsKey("alice")) {
        return 0;
    }
    return map.get("alice");
}
```

The compiler can't elide the `throws` declaration (it sees the
`get` call statically), but at runtime the exception never fires.

## When **to** use exceptions

| Situation | Why |
|---|---|
| Unrecoverable I/O failure | The caller probably can't continue ; surface a typed error. |
| API contract violation by caller (`null` where non-null required) | Crash loud — `IllegalArgumentException`. |
| Parser hitting malformed input | Discrete failure mode the caller will handle. |
| Lock contention timeout | `TimeoutException` is the right signal. |
| External system down | `IOException` family — caller decides retry policy. |

For "could not find / could not match", a sentinel return is
usually cleaner — see the `HashMap` lookup pattern in
[`collections.md`](../recipes/collections.md).

## Re-throwing

To wrap or annotate an exception before re-throwing :

```axle
fn loadConfig(path : string) : Config throws ConfigParseException {
    try {
        let text : string = readFile(path);
        return parseConfig(text);
    } catch e : IOException {
        throw ConfigParseException(0, "io error: " + e.message);
    }
}
```

The original `IOException` is lost (no chaining today) — preserve
the message in the wrapper.

## Asserting invariants

`IllegalStateException` is the convention for "the world isn't in
the state I expected" :

```axle
class Pipeline {
    started : bool,
    constructor() { this.started = false; }

    fn start() : void throws IllegalStateException {
        if (this.started) {
            throw IllegalStateException("pipeline already started");
        }
        this.started = true;
    }
}
```

`IllegalArgumentException` is the analog for "caller passed bad
input" :

```axle
fn squareRoot(x : f64) : f64 throws IllegalArgumentException {
    if (x < 0.0) {
        throw IllegalArgumentException("squareRoot of negative");
    }
    return Math.sqrt(x);
}
```

Both are `RuntimeException` subclasses — they fire on programmer
mistakes, not external conditions.

## `try` as an expression

Today `try` is a statement only — it doesn't yield a value. Pattern
for getting the value out :

```axle
fn parsedConfig(path : string) : Config {
    let result : Config = Config.defaults();
    try {
        result = parseConfig(readFile(path));
    } catch e : IOException {
        // result stays at defaults
    } catch e : ParseException {
        // result stays at defaults
    }
    return result;
}
```

## Common pitfalls

### Swallowing without a comment

```axle
try { risky(); } catch e : Exception { }        // silent failure
```

If you really mean "ignore", say so :

```axle
try { sendOptionalTelemetry(); }
catch e : IOException {
    // Fire-and-forget — telemetry failure is not user-visible.
}
```

### Catching `Exception` for non-recovery

`catch e : Exception` is the catch-all root. It silences every
checked exception — including ones future code may add to the
inner call. Catch the **specific** type unless you're at a request
boundary that turns any failure into a 500 / error log.

## See also

- [Reading compiler errors](./errors.md) — diagnostic format
- [Exception dispatch](./exception-dispatch.md) — how `throw` / `catch` resolve underneath
- [`std/lang` reference](../stdlib/reference/lang.md) — exception class details
- [Conventions § Error handling](../language/conventions.md) — style guide
- [Concept index](../language/concept-index.md) — every exception concept cross-linked
