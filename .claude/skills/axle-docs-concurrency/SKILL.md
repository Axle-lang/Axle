---
name: axle-docs-concurrency
description: "Axle's concurrency — the stackful tasks behind `spawn` and the coroutines behind `async fn`, both minting the one handle type `Future<T>`; the `Thread` class and its `.join()`; the shared `i64` handle space and per-thread `TaskTable`; the carrier pool and the per-thread cooperative event loop; which waits park a task (`@wait(parks)`, E0767); the IO reactor and its offload workers; and `await all` / `Async::all` joining a set of futures into one storable handle. Load for any question about spawn vs async vs Thread, await/join semantics, handle portability, one-shot consumption, or the async runtime."
---

# Axle — concurrency

One handle type, `Future<T>`, over two execution backings — a stackful task
for `spawn`, a coroutine for an `async fn` — in one `i64` handle space; beside
it the `Thread` class, a platform thread with its own verb, `.join()`. Which
backing minted a `Future<T>` is recorded on the runtime `TaskEntry`, so sema
stamps no runtime discriminant and codegen emits one consuming call,
`axle_await`, that dispatches on the entry kind.

## Read first

- @docs/internal/concurrency/README.md — the one-handle, two-backings table, why each thread owns an independent lock-free event loop, the process-globals the design keeps, the carrier pool a `spawn` lands on, which waits leave the carrier, and the async diagnostics (E0721–E0726, E0767).
- @docs/internal/concurrency/thread-world.md — `spawn fn(args)` → `Future<T>`: a stackful task on a pooled stack, what `await` / `.isAlive()` / `.timeout(ms)` do; and the OS thread behind `Thread::run` / `Thread::create`, whose entry's value the worker releases.
- @docs/internal/concurrency/async-world.md — calling an `async fn` runs nothing: coroutine registration, `await t`, `t.timeout(ms)`, and where the state machine lives.
- @docs/internal/concurrency/handle-space.md — `TaskTable` and `TaskEntry`: one global monotonic counter, one table per thread, and what a handle used on the wrong thread means.
- @docs/internal/concurrency/io-reactor.md — the two classes of IO operation that do not block the event-loop thread, and the offload workers.
- @docs/internal/concurrency/join-all.md — `await all` / `Async::all`: joining a set of futures into one storable `Future<T[]>`.

## Related

- @docs/internal/sema/transforms/async-lowering.md — the sema transform that makes the async world real.
- @docs/internal/sema/transforms/async-exceptions.md — the single exception channel across a suspension point.
- @docs/internal/sema/checks/range-and-double-await.md — one-shot handle consumption and iterable shape (E0510, E0517/E0518).
- @docs/internal/codegen/lowering/concurrency.md — the codegen half: spawn thunk, coroutine create, verb dispatch.
- @docs/internal/runtime/modules/concurrency.md — how the runtime actually implements threads, tasks and the event loop.
- @docs/internal/language/concurrency-and-closures.md — the user-facing syntax and the capture rules.
