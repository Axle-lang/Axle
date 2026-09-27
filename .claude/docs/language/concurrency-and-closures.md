# Concurrency and closures

The two concurrency worlds (`spawn` -> `Task<T>`, `async` -> `Future<T>`) and the lambda surface, whose capture rules are what tie the two together.

## Concurrency

Two typed worlds; the execution stack is read in the verb:

```axle
// Thread world — spawn = task on a fresh OS thread
let t1 : Task<i32> = spawn computeFn(42);
let t2 : Task<i32> = spawn anotherFn(13);
if (t1.isAlive()) { /* non-consuming peek */ }
let r1 = t1.join();          // block + take the result (one-shot)
let r2 = t2.join();

// Async world — coroutine state machine
async fn fetch(x : i32) : i32 {
    let r : i32 = await partA(x);   // genuine suspension point
    return r + 1;
}
let f : Future<i32> = fetch(1);     // lazy — registers the machine
let v = await f;                    // pumps it on this thread
```

A `Task<T>` is **joined**, never awaited (`await t` → E0719 with a
`.join()` hint); a `Future<T>` is **awaited**, never joined. Both
handles are one-shot (E0510 covers `join` and `await`); `.isAlive()`
does not consume. See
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

Captures are restricted to **by-value scalars** (Stage 1) and `Shared<T>`
handles (Stage 2 — co-owned into the closure's environment, its refcount
balanced like any other alias). Each restriction below has its own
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
