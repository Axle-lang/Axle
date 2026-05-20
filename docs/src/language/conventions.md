# Conventions

Idiomatic Axle. Patterns the compiler, stdlib, and built-in tooling
all expect. Following them keeps your code consistent with the
stdlib examples and the `axle` tooling output.

## Naming

| Kind | Convention | Example |
|---|---|---|
| Types (classes, interfaces) | `PascalCase` | `ArrayList`, `IOException`, `Runnable` |
| Free functions, methods | `camelCase` | `parseInt`, `readLine`, `getName` |
| Variables, parameters, fields | `camelCase` | `userName`, `lineCount` |
| Boolean queries | `is…` / `has…` / `can…` | `isEmpty`, `hasNext`, `canRead` |
| Constants (module-level) | `SCREAMING_SNAKE` | `MAX_BUFFER_SIZE` |
| Type parameters | single uppercase letter | `T`, `K`, `V`, `E` |
| Modules / files | `lower_snake` | `text_json`, `core_util` |

Stdlib follows Java conventions deliberately — coming from Java, C#,
Kotlin or Swift, every name maps to its expected shape (`size()`
not `len`, `isEmpty()` not `is_empty`, `IOException` not `IoError`).

## File layout

A typical source file groups one logical concern :

```axle
// 1. Imports
use std::collections::ArrayList;
use std::io::File;

// 2. Top-level constants
const MAX_LINES : i32 = 1000;

// 3. Types (interfaces before classes that implement them)
interface Encoder {
    encode(s : string) : string;
}

class Base64 implements Encoder {
    // …
}

// 4. Free functions
fn loadConfig(path : string) : ArrayList<string> throws IOException {
    // …
}

// 5. Entry point (last)
fn main() : i32 {
    // …
}
```

## Ownership idioms

The default parameter mode is **borrowed** (no keyword). Reach for a
prefix only when the contract really differs :

```axle
// Read-only — the default. Use for 95% of params.
fn area(rect : Rectangle) : f64 { … }

// You will mutate fields of the param ; caller still owns it.
fn translate(mut rect : Rectangle, dx : f64, dy : f64) : void { … }

// You take ownership ; caller must not use it afterwards. Rare —
// reserve for explicit hand-off (e.g. into a queue / collection).
fn enqueue(own task : Task) : void { … }

// You take a refcounted handle. Cheap to copy (bumps the refcount),
// safe to keep across threads.
fn schedule(task : Shared<Task>) : void { … }
```

**When in doubt, borrow.** Promoting later (`borrow → mut`,
`borrow → own`) is mechanical ; demoting (`own → borrow`) breaks
callers.

## When to use which storage tier

Axle has four allocation tiers picked by sema's escape analysis :

| Tier | When the compiler picks it | When you write it explicitly |
|---|---|---|
| **Stack** | local that never escapes the fn | never — automatic |
| **Arena** | local that escapes the fn but not the request scope | rare — automatic in most code |
| **Heap** (`new T(…)`) | escape into a return value / long-lived store | `let x = new Foo(…)` |
| **Shared** (`new shared T(…)`) | needs to outlive a single owner or cross thread boundaries | `let x = new shared Foo(…)` |

The escape analysis is conservative — it never picks a more
restrictive tier than what the code requires. The two you choose
explicitly are heap (`new T(…)`) and shared (`new shared T(…)`).

```axle
// Sema picks stack — `pt` never leaves `area`.
fn area() : f64 {
    let pt : Point = new Point(1.0, 2.0);
    return pt.x * pt.y;
}

// Sema picks heap — escaped through the return.
fn makePoint() : Point {
    return new Point(1.0, 2.0);
}

// You pick shared — pt will be handed to multiple threads.
fn shared_point() : Shared<Point> {
    return new shared Point(1.0, 2.0);
}
```

See [Memory model](./memory.md) and
[`Shared<T>` reference counting](./shared.md) for the lifecycle
details.

## Error handling

Axle uses Java-style checked exceptions. A function that may throw
**must** declare it in the signature ; callers must either propagate
or catch :

```axle
// Declares what it throws — checked at compile time.
fn parseConfig(text : string) : Config throws ParseException {
    if (text.isEmpty()) {
        throw new ParseException("config is empty");
    }
    // …
}

// Caller propagates.
fn load() : Config throws ParseException, IOException {
    let text : string = readFile("/etc/app.conf");
    return parseConfig(text);
}

// Caller catches — must restore a meaningful state.
fn loadOrDefault() : Config {
    try {
        return load();
    } catch (ParseException e) {
        return Config.defaults();
    } catch (IOException e) {
        return Config.defaults();
    }
}
```

Rules :
- Exceptions are **exceptional** — don't use them for control flow on
  the happy path. `if (input == null)` is better than
  `try { use(input) } catch (NullPointerException) { … }`.
- Always catch the **most specific** subtype first.
- Use `defer` for cleanup — see below.
- Don't swallow exceptions silently. If you really mean "ignore", say
  so with a one-line comment.

See [Reading compiler errors](./errors.md) for diagnostic format
and [recipes/error-handling.md](../recipes/error-handling.md) for
patterns.

## Cleanup with `defer`

Pair every acquisition with a `defer` for the release, immediately
after acquisition :

```axle
fn copyFile(src : string, dst : string) : void throws IOException {
    let input : File = new File(src);
    defer input.close();                    // releases on every exit path

    let output : File = new File(dst);
    defer output.close();

    let bytes : string = input.readAll();
    output.write(bytes);
}
```

`defer` runs at **function exit**, not block exit — regardless of
whether the exit is a `return`, an uncaught throw, or fall-through.
Defers fire in LIFO order, so `defer input.close()` followed by
`defer output.close()` closes `output` first, then `input`.

A `defer` written inside a nested `if` / `for` / `{ … }` block still
fires at function exit, not at the block's end. If you need
block-local cleanup, wrap the block in a helper fn.

## Concurrency idioms

`Shared<T>` for lifetime, `synchronized` for access. The combination
is the safe baseline ; reach for atomics only when the access is a
single primitive operation :

```axle
// Lifetime + mutation — the standard pattern.
class Counter {
    value : i32,
    constructor() { this.value = 0; }
    fn bump() : void { this.value = this.value + 1; }
    fn read() : i32 { return this.value; }
}

fn main() : i32 throws InterruptedException {
    let c    : Shared<Counter> = new shared Counter();
    let lock : Shared<Counter> = c;             // any object works as a lock

    let f1 : Future<i32> = spawn (() : i32 => {
        synchronized (lock) { c.bump(); }
        return 0;
    })();

    let f2 : Future<i32> = spawn (() : i32 => {
        synchronized (lock) { c.bump(); }
        return 0;
    })();

    await f1;
    await f2;
    return c.read();                            // 2
}
```

The lock is just an object — its **identity** keys the per-pointer
reentrant mutex inside the runtime. A common pattern is to lock on
the same `Shared<T>` you're mutating, so the lock travels with the
data.

For single-primitive shared state, an atomic class is one
instruction instead of a lock dance :

```axle
use std::concurrent::AtomicInteger;
let counter : AtomicInteger = new AtomicInteger(0);
counter.increment();         // thread-safe, lock-free
```

See [recipes/multithreading.md](../recipes/multithreading.md) for
the full set of patterns.

## Strings

Strings are **immutable UTF-8**. `string` is a value type — passing
one to a fn copies a handle, not the bytes.

```axle
// Concatenation — left-to-right
let greeting : string = "Hello, " + name + "!";

// Building large strings — use StringBuilder, not iterative concat.
use std::text::StringBuilder;
let sb : StringBuilder = new StringBuilder();
for (i of 0..100) {
    sb.append("line ");
    sb.appendInt(i);
    sb.append("\n");
}
let result : string = sb.toString();
```

Iterative `+=` on strings allocates a new string each time
(O(n²) over n iterations). `StringBuilder` is O(n).

## Classes — order of declarations

Inside a class :

```axle
class User {
    // 1. Fields (immutable refs / data first, mutable state after)
    id   : i64,
    name : string,
    role : Role,

    // 2. Constructor(s)
    constructor(id : i64, name : string, role : Role) {
        this.id = id;
        this.name = name;
        this.role = role;
    }

    // 3. Query methods (no side effects)
    fn isAdmin() : boolean {
        return this.role == Role.ADMIN;
    }

    // 4. Mutators
    fn rename(newName : string) : void {
        this.name = newName;
    }
}
```

Keep classes **focused** — one responsibility. If a class has more
than 5–7 fields or 10–15 methods, split it.

## Modules and `use`

```axle
// Group `use` declarations at the top, one per line.
use std::collections::ArrayList;
use std::collections::HashMap;
use std::io::File;
use std::lang::IOException;

// Prefer a focused import to the module-wildcard form.
//   use std::collections;      // pulls in every public symbol — avoid
//   use std::collections::*;   // same — avoid
```

Inside a single `use std::collections`, both `ArrayList` and
`HashMap` become visible — but they pollute the local namespace.
Listing the specific names makes greps for callers faster and
documents intent.

## Test files

Live alongside production code in `tests/samples/compile_pass/`
(end-to-end compile + run). Each file is one fn `main` with an
`EXPECTED_EXIT` comment :

```axle
// EXPECTED_EXIT: 42
// Short description of what's being tested.
fn main() : i32 {
    let x : i32 = 40;
    return x + 2;
}
```

Conventions :
- The test focuses on one behaviour.
- `EXPECTED_EXIT: 0` for "passed" — non-zero returns signal failure.
- A one-line `//` description at the top says what's being exercised.

## See also

- [Language tour](./tour.md) — the syntax reference
- [Memory model](./memory.md) — escape analysis + tiers
- [`Shared<T>` reference counting](./shared.md) — refcount lifecycle
- [Reading compiler errors](./errors.md) — diagnostic format
- [Recipes](../recipes/README.md) — task-oriented examples
