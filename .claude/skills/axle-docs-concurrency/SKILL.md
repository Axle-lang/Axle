---
name: axle-docs-concurrency
description: "Axle's two concurrency worlds — OS threads behind `spawn` / `Task<T>` and coroutines behind `async fn` / `Future<T>`, the shared `i64` handle space and per-thread `TaskTable`, the per-thread cooperative event loop, the IO reactor and its offload workers, and `await all` / `Async::all` joining a set of futures into one storable handle. Load for any question about spawn vs async, await/join semantics, handle portability, one-shot consumption, or the async runtime."
---

# Axle — concurrency

Two typed worlds sharing one `i64` handle space, distinguished by execution
model and consumption verb. The execution stack is decided by sema and stamped
as an `AwaitRuntime` on the `HirAwait` node — codegen reads it, never re-derives.

## Read first

- @.claude/docs/concurrency/README.md — the two-worlds table, why each thread owns an independent lock-free event loop, and the one process-global the design keeps.
- @.claude/docs/concurrency/thread-world.md — `spawn fn(args)` → `Task<T>`: true parallel execution, what `.join()` / `.isAlive()` do.
- @.claude/docs/concurrency/async-world.md — calling an `async fn` runs nothing: coroutine registration, `await f`, `f.timeout(ms)`, and where the state machine lives.
- @.claude/docs/concurrency/handle-space.md — `TaskTable` and `TaskEntry`: one global monotonic counter, one table per thread, and what a handle used on the wrong thread means.
- @.claude/docs/concurrency/io-reactor.md — the two classes of IO future that do not block the event-loop thread, and the offload workers.
- @.claude/docs/concurrency/join-all.md — `await all` / `Async::all`: joining a set of futures into one storable `Future<T[]>`.

## Related

- @.claude/docs/sema/transforms/async-lowering.md — the sema transform that makes the async world real.
- @.claude/docs/sema/transforms/async-exceptions.md — the single exception channel across a suspension point.
- @.claude/docs/sema/checks/range-and-double-await.md — one-shot handle consumption and iterable shape (E0510, E0517/E0518).
- @.claude/docs/codegen/lowering/concurrency.md — the codegen half: spawn thunk, coroutine create, verb dispatch.
- @.claude/docs/runtime/modules/concurrency.md — how the runtime actually implements threads, tasks and the event loop.
- @.claude/docs/language/concurrency-and-closures.md — the user-facing syntax and the capture rules.
