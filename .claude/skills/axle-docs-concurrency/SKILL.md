---
name: axle-docs-concurrency
description: "Axle's concurrency — `spawn` runs a stackful task or a coroutine frame, the compiler's choice, and calling an `async fn` runs its coroutine; all mint the one handle type `Future<T>`; the `Thread` class and its `.join()`; the shared `i64` handle space and per-thread `TaskTable`; the carrier pool and the per-thread cooperative event loop; which waits park a task (`@wait(parks)`, E0767); the IO reactor and its offload workers; and `Future::all` joining a set of futures into one storable handle. Load for any question about spawn vs async vs Thread, await/join semantics, handle portability, one-shot consumption, or the async runtime."
---

# Axle — concurrency

One handle type, `Future<T>`, over two execution backings in one `i64` handle
space: a coroutine frame for an `async fn`, and for a `spawn` either that frame
or a task with a stack, the compiler's choice; beside
it the `Thread` class, a platform thread with its own verb, `.join()`. Which
backing minted a `Future<T>` is recorded on the runtime `TaskEntry`, so sema
stamps no runtime discriminant and codegen emits one consuming call,
`axle_await`, that dispatches on the entry kind.

## Start from the question

| You ask | Open |
|---|---|
| What happens from the call of an `async fn` to its end? | @docs/internal/concurrency/coroutine-lifecycle.md |
| Does this `spawn` get a stack or a frame, and why? | @docs/internal/concurrency/spawn-backing.md |
| Where does the `f$machine` in this IR come from? | @docs/internal/concurrency/machine-clone.md |
| A value leaked, or was freed twice, around an `await` or a cancel? | @docs/internal/concurrency/frame-teardown.md, then @docs/internal/memory/runtime/task-and-thread-results.md |
| Why does this wait never return? | @docs/internal/runtime/modules/concurrency/waits-and-parking.md, then @docs/internal/runtime/modules/concurrency/carrier-loop.md |
| An exception is lost or changes class across an `await`? | @docs/internal/sema/transforms/async-exceptions.md, then @docs/internal/concurrency/async-world.md |
| Why was this `await` refused? | @docs/internal/errors/codes/concurrency.md, then @docs/internal/sema/transforms/async-gates.md |
| A handle used on another thread? | @docs/internal/concurrency/handle-space.md |

## Read first

- @docs/internal/concurrency/README.md — the one-handle, two-backings table, why each thread owns an independent lock-free event loop, the process-globals the design keeps, the carrier pool a `spawn` lands on, which waits leave the carrier, and the async diagnostics (E0721–E0726, E0767).
- @docs/internal/concurrency/thread-world.md — `spawn fn(args)` → `Future<T>`: a task on a pooled stack, or a coroutine frame when the body can be a state machine (see spawn-backing), what `await` / `.isAlive()` / `.timeout(ms)` do; and the OS thread behind `Thread::run` / `Thread::create`, whose entry's value the worker releases.
- @docs/internal/concurrency/async-world.md — calling an `async fn` runs its body at once, up to the first wait that has to wait, then returns the handle: coroutine registration, `await t`, `t.timeout(ms)`, and where the state machine lives.
- @docs/internal/concurrency/coroutine-lifecycle.md — one coroutine from its `async fn` call to its teardown: the frame, the round, the await, and who frees what on each path.
- @docs/internal/concurrency/spawn-backing.md — how a `spawn` gets a stack or a heap frame: the decision tree, the reasons a frame keeps a stack, and how to read the verdict on a program.
- @docs/internal/concurrency/machine-clone.md — the second body of a spawned plain function, and a spawned `sleep` as a timer.
- @docs/internal/concurrency/frame-teardown.md — which fields a frame releases, why one descriptor serves every path, and what leaks on a cancel.
- @docs/internal/concurrency/handle-space.md — `TaskTable` and `TaskEntry`: one global monotonic counter, one table per thread, and what a handle used on the wrong thread means.
- @docs/internal/concurrency/io-reactor.md — the two classes of IO operation that do not block the event-loop thread, and the offload workers.
- @docs/internal/concurrency/join-all.md — `Future::all`: joining a set of futures into one storable `Future<T[]>`.

## Related

- @docs/internal/sema/transforms/async-lowering.md — the sema transform that makes the async world real.
- @docs/internal/sema/transforms/async-frame-arguments.md, @docs/internal/sema/transforms/async-gates.md — who releases a frame's arguments; what is refused before the machine is built.
- @docs/internal/sema/transforms/async-exceptions.md — the single exception channel across a suspension point.
- @docs/internal/sema/checks/range-and-double-await.md — one-shot handle consumption and iterable shape (E0510, E0517/E0518).
- @docs/internal/codegen/lowering/concurrency.md — the codegen half: the spawn thunk and the ownership of a launch.
- @docs/internal/codegen/lowering/spawn-doors.md, @docs/internal/codegen/lowering/coroutine-await.md — the runtime entry each launch takes; the coroutine frame and `await`.
- @docs/internal/runtime/modules/concurrency.md — how the runtime actually implements threads, tasks and the event loop.
- @docs/internal/language/concurrency-and-closures.md — the user-facing syntax and the capture rules.
