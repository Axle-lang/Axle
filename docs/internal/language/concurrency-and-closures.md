# Concurrency and closures

`spawn` and the handle it gives, `Future<T>`; the `Thread` class for a unit of work that owns a platform thread; and the lambda surface, whose capture rules are what tie them together.

**What it is.** The surface for running work concurrently and for anonymous functions. **Why it matters.** Any function may be launched as it stands, and the capture rules are what keep a closure from outliving the frame it reads. **How to use it.** Use `spawn` for work that can overlap, `Thread` for a unit of work that needs its own OS thread, and a lambda for a short function value.

## Concurrency

The caller chooses how a function runs, and the compiler chooses what backs a task:

```text
   f(x)                    the caller waits for the result
   spawn f(x)              a task ──► Future<T>
                             ├── every wait can be cut ──► a heap frame, no stack
                             └── otherwise ──────────────► a stack from the carrier pool
   Thread::run(f, x)       a platform thread ──► Thread
```

```axle
let t1 : Future<i32> = spawn computeFn(42);
let t2 : Future<i32> = spawn anotherFn(13);
if (t1.isAlive()) { /* non-consuming peek */ }
let r1 : i32 = await t1;     // consume the handle (one-shot)
let r2 : i32 = await t2;
```

The backing is no choice of the source, and it changes no result: see [`../concurrency/spawn-backing.md`](../concurrency/spawn-backing.md).

| Handle | Consumed by | Peeked by |
|---|---|---|
| `Future<T>`, whichever backing minted it | `await t`, `await t.timeout(ms)` | `.isAlive()` |
| `Thread` | `.join()` | `.isAlive()` |

- **Wrong verb.** A `Future<T>` has **no** `.join()`, and a `Thread` is not awaited. Pointing either verb at the other handle is **E0719** (`await_on_thread.axle` holds the `Thread` form). At run time the same mismatch raises `IllegalStateException`: `axle_coro_wait_until` does so for an OS-thread handle (`crates/4-runtime/axle_runtime/src/concurrency/carrier/drive.rs`).
- **One-shot.** E0510 covers a second consumption of a `Future<T>`, by `await f` or `await f.timeout(ms)`. Both drain the handle. `.isAlive()` does not consume. Samples: `await_consumed_future.axle`, `timeout_consumed_future.axle`.
- **Timeout.** `await f.timeout(ms)` waits on either backing. On expiry it raises `TimeoutException`. The work is not stopped from outside: it runs on to its end and its outcome is released rather than handed to anyone.
- **Where a wait may stand.** Anywhere. A wait in a `defer` or a `synchronized` block keeps the task's stack, and refuses nothing.

### `Thread`

A `Thread` is launched by `Thread::run(f, args…)`, which starts it at once, or by `Thread::create(f, args…)`, which the handle's `run()` starts later. The entry is a named function or a static method, never a closure.

`join()` yields nothing, so what the entry returns is never transported:

- released on the worker when the entry hands over a value it made;
- left to its owner when the entry may return one it was handed.

So an entry's result type is unrestricted: E0729 does not apply. For a `spawn`, E0729 refuses a result that cannot ride the handle slot, and a `Future<T>` handed into a launch; `await` of a value that is not a `Future<T>` is E0728.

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

Captures are restricted to **by-value scalars** and `Shared<T>` handles. A `Shared<T>` stays alive as long as the closure can read it, even after the captured variable takes another object. Each restriction has its own diagnostic:

| Rejected shape | Error | Sample (under `tests/samples/compile_fail/`) |
|---|---|---|
| Capturing an owning or non-scalar value by value | E0731 | `functions/closure_capture_owned.axle` |
| Writing to a captured binding. Captures are by value, so the write would not be visible outside the lambda. | E0733 | `functions/closure_capture_write.axle` |
| A capturing closure flowing into `spawn`, or held live across `await`, where its environment could outlive the creating frame | E0734 | `functions/closure_capture_spawn.axle`, `concurrency/closure_in_a_struct_field_crosses_spawn_is_e0734.axle` |
| An untyped parameter with no inferable type, because no expected function type supplies one | E0730 | none; the unit test `test_convert_fn_args_constructor_target_lambda_param_unresolved_errors` in `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/args/arg_slots.rs` |
| A lambda that references `self`, or a nested capturing closure | E0700 | none; the refusal is `reject_capture` in `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/ctrl/lambda_capture.rs` |

Lambdas that do compile have their own samples: `compile_pass/functions/closure_capture_local.axle`, `closure_capture_shared.axle`, `lambda_discard_params.axle` and `lambda_block_body.axle`.

## See also

- [`../language.md`](../language.md) — the language spec index
- [`declarations.md`](declarations.md) — Declarations
- [`types.md`](types.md) — Types
- [`classes-and-structs.md`](classes-and-structs.md) — Classes and structs
- [`traits-and-generics.md`](traits-and-generics.md) — Traits, `match type`, and `@derive`

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Captures by reference or by move | Not built. Only by-value scalars and `Shared<T>` are captured. | Would need an escape analysis for the environment; see the captures note in `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/ctrl/lambda.rs`. |
| `Thread.join()` on a valid handle | Not finished: the verb is seeded as may-throw for `IllegalStateException`, so a caller that neither catches nor declares it is refused with E0005, even on the happy path. A caller catches it or lists it in its own `!` set. | `crates/2-sema/axle_sema_passes/src/hir_analyses/effects/may_throw.rs` (module docs); `crates/5-stdlib/axle_stdlib/native/concurrent/thread.rs` (`__axle_stdlib_concurrent_Thread_join`) |
