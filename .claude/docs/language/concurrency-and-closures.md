# Concurrency and closures

The two concurrency backings (`spawn` → a stackful task, `async` → a coroutine state machine) behind one handle type, `Future<T>`; the `Thread` class for a unit of work that owns a platform thread; and the lambda surface, whose capture rules are what tie them together.

## Concurrency

One handle type, two backings; the backing is read at run time, never in the verb:

```axle
// Stackful backing — spawn = a task on a stack out of the carrier's pool
let t1 : Future<i32> = spawn computeFn(42);
let t2 : Future<i32> = spawn anotherFn(13);
if (t1.isAlive()) { /* non-consuming peek */ }
let r1 : i32 = await t1;     // consume the handle (one-shot)
let r2 : i32 = await t2;

// Coroutine backing — a state machine pumped by this thread's event loop
async fn fetch(x : i32) : i32 {
    let r : i32 = await partA(x);   // genuine suspension point
    return r + 1;
}
let f : Future<i32> = fetch(1);       // lazy — registers the machine
let v : i32 = await f;              // pumps it on this thread
```

| Handle | Consumed by | Peeked by |
|---|---|---|
| `Future<T>`, whichever backing minted it | `await t`, `t.timeout(ms)` | `.isAlive()` |
| `Thread` | `.join()` | `.isAlive()` |

- **Wrong verb.** A `Future<T>` has **no** `.join()`. Pointing either verb at
  the other handle is **E0719**, and the runtime raises `IllegalStateException`
  behind it.
- **One-shot.** E0510 covers a second consumption of a `Future<T>`, by
  `await f` or `f.timeout(ms)`, both of which drain it; `.isAlive()` does not
  consume.
- **Timeout.** `f.timeout(ms)` waits on either backing; on expiry it raises
  `TimeoutException`, and a spawned task, which nothing can stop from outside,
  runs on to its end with its outcome released rather than handed to anyone.
- **What an `async fn` body refuses.** `await` in a loop (E0721) or under
  `defer` / `synchronized` / a `try` with `finally` or resources (E0722);
  `async fn main` (E0723); an arena allocation (E0725); no suspension point at
  all (E0726); and anything that would park the task driving the machine — a
  `synchronized` block, or a call reaching a function that waits (E0767). The
  same shapes are legal in an ordinary function, which is what `spawn` runs.

### `Thread`

A `Thread` is launched by `Thread::run(f, args…)` (started at once) or
`Thread::create(f, args…)` (started by the handle's `run()`).

`join()` yields nothing, so what the entry returns is never transported:

- released on the worker when the entry hands over a value it made;
- left to its owner when the entry may return one it was handed.

So a synchronous entry's result type is unrestricted (E0729 does not apply).
An `async fn` entry's result crosses its coroutine's own handle on the worker,
so E0729 gates it as for `spawn`.

`Thread` here is the stdlib's class, recognised by its identity — a program's
own class named `Thread` is an ordinary class. See
[`codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md).

## Closures

`(params) => expr` (or `(params) => { stmts }`) is a first-class function
value:

```axle
let add = (x : i32, y : i32) => x + y;   // non-capturing
let r : i32 = add(2, 3);                 // 5
```

A **non-capturing** lambda (reads nothing from its enclosing scope) hoists
to a plain top-level function — `add` above is exactly a named `fn` in
disguise, with no closure environment at all.

A lambda's parameter list follows the same naming rule as a function's
(**E0003** on a real duplicate — [§Declarations](declarations.md#function-declarations)):
`_` may repeat freely, since neither occurrence binds a name the body could
read, but any other name reused in the same list is a collision.

A lambda that reads an outer binding **captures** it, by value:

```axle
fn make_adder(n : i32) : (i32) => i32 {
    return (x : i32) => x + n;   // captures `n` by value
}
```

Captures are restricted to **by-value scalars** and `Shared<T>` handles
(co-owned into the closure's environment, their refcount balanced like any
other alias). Each restriction below has its own
diagnostic:

| Rejected shape | Error |
|---|---|
| Capturing an owning / non-scalar value by value | E0731 |
| Writing to a captured binding (captures are by value; the write would not be visible outside the lambda) | E0733 |
| A capturing closure flowing into `spawn`, or held live across `await` (its environment could outlive the creating frame) | E0734 |
| An untyped parameter with no inferable type (no expected function-type context) | E0730 |
| `async (params) => body`, a lambda referencing `self`, or a nested capturing closure | E0700 |

## See also

- [`../language.md`](../language.md) — the language spec index
- [`declarations.md`](declarations.md) — Declarations
- [`types.md`](types.md) — Types
- [`classes-and-structs.md`](classes-and-structs.md) — Classes and structs
- [`traits-and-generics.md`](traits-and-generics.md) — Traits, `match type`, and `@derive`
