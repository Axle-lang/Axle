# Concurrency and closures

The two concurrency backings (`spawn` → a stackful task, `async` → a coroutine state machine) behind one handle type, `Future<T>`; the `Thread` class for a unit of work that owns a platform thread; and the lambda surface, whose capture rules are what tie them together.

**What it is.** The surface for running work concurrently and for anonymous functions. **Why it matters.** Both backings return the same handle type, so one verb (`await`) consumes either, and the capture rules are what keep a closure from outliving the frame it reads. **How to use it.** Use `spawn` or `async fn` for work that can overlap, `Thread` for a unit of work that needs its own OS thread, and a lambda for a short function value.

## Concurrency

One handle type, two backings. The backing is a property of the handle, read at run time, and never a choice in the verb:

```text
                 Future<T>        one handle type, one consuming verb
                     │
        ┌────────────┴─────────────┐
   spawn f(x)                  async fn f(x)
   stackful task               coroutine state machine
   a stack from the carrier    a heap frame, driven by
   pool, switched into         the awaiting thread's loop
        │                          │
        └────────────┬─────────────┘
                 await t        consumes the handle (one-shot)
              t.isAlive()       peeks, consumes nothing
```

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
let v : i32 = await f;                // pumps it on this thread
```

Calling an `async fn` allocates the frame and returns at once; the body runs only when something awaits it. A `spawn`ed task is handed to a carrier immediately, whether or not anything awaits it.

| Handle | Consumed by | Peeked by |
|---|---|---|
| `Future<T>`, whichever backing minted it | `await t`, `t.timeout(ms)` | `.isAlive()` |
| `Thread` | `.join()` | `.isAlive()` |

- **Wrong verb.** A `Future<T>` has **no** `.join()`, and a `Thread` is not awaited. Pointing either verb at the other handle is **E0719** (`await_on_thread.axle` holds the `Thread` form). At run time the same mismatch raises `IllegalStateException`: `axle_coro_wait_for` does so for an OS-thread handle (`crates/4-runtime/axle_runtime/src/concurrency/carrier/drive.rs`).
- **One-shot.** E0510 covers a second consumption of a `Future<T>`, by `await f` or `f.timeout(ms)`. Both drain the handle. `.isAlive()` does not consume. Samples: `await_consumed_future.axle`, `timeout_consumed_future.axle`.
- **Timeout.** `f.timeout(ms)` waits on either backing. On expiry it raises `TimeoutException`. A coroutine is cancelled. A spawned task cannot be stopped from outside, so it runs on to its end and its outcome is released rather than handed to anyone.
- **What an `async fn` body refuses.** The same shapes are legal in an ordinary function, which is what `spawn` runs:

| Code | Refuses, inside an `async fn` body | Sample (under `tests/samples/compile_fail/concurrency/`) |
|---|---|---|
| E0721 | `await` in a loop. | `async_await_in_loop.axle` |
| E0722 | `await` under `defer`, `synchronized`, or a `try` with a `finally` (the three `ProtectedScope` variants). | `async_await_in_try_finally.axle` |
| E0723 | `async fn main`. | `async_main.axle` |
| E0725 | An arena allocation. No sample; the refusal is held by the unit test `test_async_check_arena_alloc_in_async_emits_e0725` in `crates/2-sema/axle_sema/src/hir_checks/concurrency/async_check/tests.rs`. | none |
| E0726 | A body with no suspension point. | `async_no_suspension.axle` |
| E0767 | Anything that would park the task driving the machine: entering `synchronized`, or a call that reaches a function that waits. | `async_fn_enters_synchronized_is_e0767.axle` |

### `Thread`

A `Thread` is launched by `Thread::run(f, args…)`, which starts it at once, or by `Thread::create(f, args…)`, which the handle's `run()` starts later. The entry is a named function or a static method, never a closure.

`join()` yields nothing, so what the entry returns is never transported:

- released on the worker when the entry hands over a value it made;
- left to its owner when the entry may return one it was handed.

So a synchronous entry's result type is unrestricted: E0729 does not apply. An `async fn` entry's result crosses its coroutine's own handle on the worker, so E0729 gates it as it does for `spawn`.

`Thread` here is the stdlib's class, recognised by its identity. A program's own class named `Thread` is an ordinary class. See [`codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md).

## Closures

`(params) => expr`, or `(params) => { stmts }`, is a first-class function value:

```axle
let add = (x : i32, y : i32) => x + y;   // non-capturing
let r : i32 = add(2, 3);                 // 5
```

Sema classifies each lambda by what it reads from its enclosing scope:

```text
  (params) => body
        │
        ├─ reads nothing from the enclosing scope ───► FnValue: a hoisted top-level fn
        │                                              no environment at all
        │
        ├─ reads by-value scalars or Shared<T> ─────► Closure: the hoisted fn plus { code, env }
        │       ├─ a non-scalar, owning value ──────► E0731
        │       ├─ writes a captured binding ───────► E0733
        │       └─ flows into spawn, or lives ──────► E0734
        │          across an await
        │
        └─ captures self, or nests a capturing ─────► E0700
           closure
```

A **non-capturing** lambda hoists to a plain top-level function. `add` above is a named `fn` in disguise, with no closure environment.

A lambda's parameter list follows the naming rule of a function's (**E0003** on a real duplicate, see [Declarations](declarations.md#function-declarations)). The discard name `_` may repeat freely, since neither occurrence binds a name the body could read. Any other name reused in the same list is a collision.

A lambda that reads an outer binding **captures** it, by value:

```axle
fn make_adder(n : i32) : (i32) => i32 {
    return (x : i32) => x + n;   // captures `n` by value
}
```

Captures are restricted to **by-value scalars** and `Shared<T>` handles. A `Shared<T>` is co-owned into the closure's environment, and its refcount is balanced like any other alias. Each restriction has its own diagnostic:

| Rejected shape | Error | Sample (under `tests/samples/compile_fail/`) |
|---|---|---|
| Capturing an owning or non-scalar value by value | E0731 | `functions/closure_capture_owned.axle` |
| Writing to a captured binding. Captures are by value, so the write would not be visible outside the lambda. | E0733 | `functions/closure_capture_write.axle` |
| A capturing closure flowing into `spawn`, or held live across `await`, where its environment could outlive the creating frame | E0734 | `functions/closure_capture_spawn.axle`, `concurrency/closure_in_a_struct_field_crosses_spawn_is_e0734.axle` |
| An untyped parameter with no inferable type, because no expected function type supplies one | E0730 | none; the unit test `test_convert_fn_args_constructor_target_lambda_param_unresolved_errors` in `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/args/arg_slots.rs` |
| A lambda that references `self`, or a nested capturing closure | E0700 | none; the refusal is `reject_capture` in `crates/2-sema/axle_sema/src/hir_builder/expr/ctrl/lambda_capture.rs` |

Lambdas that do compile have their own samples: `compile_pass/functions/closure_capture_local.axle`, `closure_capture_shared.axle`, `lambda_discard_params.axle` and `lambda_block_body.axle`.

The language tour and the north-star page also list `async (params) => body`
under E0700. That form is design-only: the parser sets `is_async: false` on
every lambda it builds, so it is unreachable. See [Limits](#limits--uncabled).

## See also

- [`../language.md`](../language.md) — the language spec index
- [`declarations.md`](declarations.md) — Declarations
- [`types.md`](types.md) — Types
- [`classes-and-structs.md`](classes-and-structs.md) — Classes and structs
- [`traits-and-generics.md`](traits-and-generics.md) — Traits, `match type`, and `@derive`

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `async (params) => body` lambda | Not produced by the parser. `expressions/lambda.rs` sets `is_async: false` on every lambda, so the form is unreachable and the E0700 row for it has no producer. | `crates/1-frontend/axle_parser/src/expressions/lambda.rs`, and the `lambda_not_implemented` diagnostic (E0700) in `crates/2-sema/axle_sema/src/error/msg/unsupported.rs`. |
| Captures by reference or by move | Not built. Only by-value scalars and `Shared<T>` are captured. | Would need an escape analysis for the environment; see the captures note in `crates/2-sema/axle_sema/src/hir_builder/expr/ctrl/lambda.rs`. |

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| E0730 has no sample, only a unit test | A sample holds it: `// EXPECT_ERROR: E0730` | stale | `tests/samples/compile_fail/unsupported/lambda_closure.axle` |
| The `async` lambda E0700 row "has no producer" | Sema has the arm (`ExpressionKind::Lambda { is_async: true }` answers E0700); only the parser never sets the flag, so the arm is unreachable, not absent | wrong | `crates/2-sema/axle_sema/src/hir_builder/expr/mod.rs` (`lambda_not_implemented`); `crates/1-frontend/axle_parser/src/expressions/lambda.rs` |
| E0729 is named for `Thread` and "as for `spawn`", and `await` is never gated on its operand | The page never states the gates: E0729 refuses a result that cannot ride the handle slot and a `Future<T>` handed into a launch; E0728 refuses `await` of a non-`Future` | missing | `crates/2-sema/axle_sema/src/error/msg/concurrency.rs` (`handle_type_not_portable`, `await_non_future`); `.claude/docs/errors/codes/concurrency.md` |
