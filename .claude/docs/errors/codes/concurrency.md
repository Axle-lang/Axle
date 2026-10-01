# Concurrency — dispatch, verbs, and async gates

What may be spawned, which verb consumes which handle, handle portability, and the structural gates an `async fn` body must satisfy.

## Concurrency dispatch (E0710-E0713)

Sema-time rejections on `spawn` call shapes whose ABI codegen cannot lower into a spawn thunk.

| Code | Trigger |
|---|---|
| E0710 | `spawn fn(...)` argument ABI does not match the spawn thunk's unpack contract |
| E0711 | `spawn obj.method(...)` on a stdlib handle class — the receiver is an `i32` registry handle, not a pointer |
| E0712 | `spawn new HandleClass(...)` — constructor ABI on an `i32`-handle class doesn't match the spawn thunk |
| E0713 | `spawn target` where `target` is not `Free`, `Method`, or `new ClassName(...)` (constructor / builtin / lambda / import callees are not lowered) |

## Concurrency verbs (E0719, E0728, E0729)

| Code | Trigger |
|---|---|
| E0719 | Wrong consumption verb across the two concurrency worlds: `await` on a `Task<T>` (a thread is **joined** — hint points at `.join()`) or `.join()` on a `Future<T>` (an async machine is **awaited**). |
| E0728 | `await` on a non-`Future` operand — `await` peels `Future<T>` only, so awaiting an already-resolved value (e.g. the result of `fut.timeout(ms)`) or any non-awaitable would resume a coroutine over a value with no future handle. Both E0719 and E0728 are minted by `error::msg::concurrency`. |
| E0729 | `spawn` / `await` of a value whose result type cannot ride the uniform `i64` task/future handle ABI. The spawn thunk widens the result to an `i64` and `await` narrows it back, so only integer / float scalars, heap / borrow / arena pointers, strings, stdlib handles, and boxable composites (tuple / user struct / fixed-size array) round-trip; a raw `ptr`, SIMD vector, function value, range, nullable, or nested `Task` / `Future` has no defined transport. Gated in `hir_checks::async_check` so codegen's `thunk::widen_value_to_i64` / `await_op::narrow_i64_to_hir_type` never reject the type with an internal error (CONV-001). Hint: box the value behind a heap pointer and spawn / await that. |

## Async structural gates (E0721-E0723, E0725-E0726)

`hir_checks/concurrency/async_check` — the shapes the flat coroutine state
machine cannot express, rejected before the `async_lowering`
transform rewrites the body. Each of these fires **only inside an
`async fn` body** (`AsyncRules` is built with
`in_async_body: f.is_async`): the same `await`-in-a-loop shape is legal
in an ordinary function. See
[`../../sema/transforms/async-lowering.md`](../../sema/transforms/async-lowering.md).

| Code | Trigger |
|---|---|
| E0721 | `await` (or `.timeout(ms)`) inside a `while` / `do-while` / `for` / `for-of` loop in an `async fn` body — the loop+dispatch machine cannot re-enter a structured loop |
| E0722 | `await` (or `.timeout(ms)`) inside `defer` / `synchronized` / a `try` carrying a `finally` / try-with-resources in an `async fn` body — the per-invocation cleanup scopes would fire at every suspension. A bare `try`/`catch` is allowed. |
| E0723 | `async fn main` — the entry point cannot be a lazily-pumped coroutine |
| E0725 | Arena allocation in an `async fn` body — the arena resets at every exit and a suspension is an exit |
| E0726 | `async fn` without a suspension point (`await` / `.join()` / `.timeout`) — a one-state machine is a plain function paying coroutine overhead |

**E0724 is retired.** The slot stays allocated in
`error::code::ErrorCode` (wire stability), but nothing emits it:
`spawn` of an `async fn` is supported — the worker thread drives that
coroutine on its own thread-local task table and reactor, and the spawn
thunk emits `axle_coro_create` + `axle_coro_await`. `async_check`'s own
`test_async_check_spawn_async_fn_is_allowed` asserts the code does not
fire; the runtime contract is
`tests/samples/compile_pass/concurrency/spawn_async_worker.axle`.

## See also

- [`../catalogue.md`](../catalogue.md) — the master index of every code
- [`types-and-members.md`](types-and-members.md) — Types, members, and declarations
- [`ownership-and-bounds.md`](ownership-and-bounds.md) — Ownership, bounds, and iteration
- [`unimplemented.md`](unimplemented.md) — Unimplemented language features and the unsafe gate
- [`closures-and-arrays.md`](closures-and-arrays.md) — Closures, array spread, and join
- [`simd.md`](simd.md) — SIMD — vector method dispatch and loop hints
- [`internal-and-codegen.md`](internal-and-codegen.md) — Internal invariants and codegen errors
