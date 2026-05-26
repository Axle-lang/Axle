# Error handling

Axle uses **Java-style checked exceptions** — a function that may
throw declares the exception types in its signature, and the
compiler verifies callers either propagate or catch every declared
type.

## The exception hierarchy

```
Exception
├── RuntimeException
│   ├── IllegalArgumentException
│   ├── IllegalStateException
│   ├── NullPointerException
│   ├── IndexOutOfBoundsException
│   ├── ArithmeticException
│   ├── ClassCastException
│   ├── UnsupportedOperationException
│   ├── NoSuchElementException
│   └── ConcurrentModificationException
├── IOException
│   ├── FileNotFoundException
│   ├── EOFException
│   ├── SocketException
│   ├── ConnectException
│   └── HttpException
├── InterruptedException
├── TimeoutException
└── ParseException
```

All exception classes live in `std/lang` and are auto-imported —
no `use` required.

## Throwing

```axle
fn divide(a : i32, b : i32) : i32 throws ArithmeticException {
    if (b == 0) {
        throw new ArithmeticException("division by zero");
    }
    return a / b;
}
```

The `throws` clause is **required** : the compiler rejects any
`throw` inside a body whose signature doesn't list a compatible
type.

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
    } catch (ArithmeticException e) {
        return 0;                               // sentinel for "could not"
    }
}
```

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
    } catch (FileNotFoundException e) {
        return Config.defaults();
    } catch (IOException e) {                    // catches every IOException not yet caught
        logWarning("io error: " + e.message);
        return Config.defaults();
    } catch (ParseException e) {
        logWarning("parse error: " + e.message);
        return Config.defaults();
    }
}
```

Putting `IOException` before `FileNotFoundException` would shadow
the more specific clause — the compiler accepts it but it's
useless code.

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
    output.write(data);
}
```

If `output.write(data)` throws an `IOException`, both `defer`s
still fire :
1. `output.close()` (LIFO — last registered, first to run)
2. `input.close()`

Only then does the exception propagate.

### Scope quirk : `defer` in a nested block

```axle
fn loop() : void throws IOException {
    let acc : i32 = 0;
    for (i of 0..10) {
        let f : File = new File("/tmp/" + i + ".txt");
        defer f.close();                        // <-- bug !
        acc = acc + f.size();
    }
    // f.close() runs HERE, at function exit — 10 files leak !
}
```

The `defer` is bound to the **enclosing function**, not the `for`
body. Each iteration registers a fresh `defer` that piles up until
the function returns. Fix : wrap the body in a helper :

```axle
fn loadOne(i : i32) : i32 throws IOException {
    let f : File = new File("/tmp/" + i + ".txt");
    defer f.close();                            // closes per-iteration now
    return f.size();
}

fn loop() : void throws IOException {
    let acc : i32 = 0;
    for (i of 0..10) {
        acc = acc + loadOne(i);
    }
}
```

## Throwing your own exceptions

User code can subclass any exception in `std/lang` :

```axle
class ConfigParseException extends ParseException {
    constructor(line : i32, what : string) {
        super("config line " + line + ": " + what);
    }
}

fn parseConfig(text : string) : Config throws ConfigParseException {
    if (text.isEmpty()) {
        throw new ConfigParseException(1, "config is empty");
    }
    // …
}
```

The subclass passes its message to the base constructor via
`super(…)`. The base class stores it in a `message` field
accessible on any caught exception.

## Reading exception fields

```axle
try {
    risky();
} catch (Exception e) {
    let m : string = e.message;                 // user-supplied text
    log(m);
}
```

Every exception carries at least `message : string`. Subclasses
may add their own fields (e.g. `HttpException.statusCode`).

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
    } catch (NoSuchElementException e) {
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
[`collections.md`](./collections.md).

## Re-throwing

To wrap or annotate an exception before re-throwing :

```axle
fn loadConfig(path : string) : Config throws ConfigParseException {
    try {
        let text : string = readFile(path);
        return parseConfig(text);
    } catch (IOException e) {
        throw new ConfigParseException(0, "io error: " + e.message);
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
    started : boolean,
    constructor() { this.started = false; }

    fn start() : void throws IllegalStateException {
        if (this.started) {
            throw new IllegalStateException("pipeline already started");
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
        throw new IllegalArgumentException("squareRoot of negative");
    }
    return std::numeric::math::sqrt(x);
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
    } catch (IOException e) {
        // result stays at defaults
    } catch (ParseException e) {
        // result stays at defaults
    }
    return result;
}
```

## Common pitfalls

### Swallowing without a comment

```axle
try { risky(); } catch (Exception e) { }        // silent failure
```

If you really mean "ignore", say so :

```axle
try { sendOptionalTelemetry(); }
catch (IOException e) {
    // Fire-and-forget — telemetry failure is not user-visible.
}
```

### Catching `Exception` for non-recovery

`catch (Exception e)` is the catch-all root. It silences every
checked exception — including ones future code may add to the
inner call. Catch the **specific** type unless you're at a request
boundary that turns any failure into a 500 / error log.

## See also

- [Reading compiler errors](../language/errors.md) — diagnostic format
- [`std/lang` reference](../stdlib/reference/lang.md) — exception class details
- [Conventions § Error handling](../language/conventions.md) — style guide
- [Concept index](../concept-index.md) — every exception concept cross-linked
