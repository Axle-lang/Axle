# `concurrency/` — tasks, native threads, channels

> Last review: 2026-11-29

| File | Subject | Status |
|---|---|---|
| [`axle-concurrence-spec.md`](axle-concurrence-spec.md) | stackful tasks, one `Task<T>`, one `await`, `Chan<T>` closed by counting senders, `async fn` removed | **partly built, under other names**: stackful tasks, the verb `await`, the full CAS and `swap` of atomics, `synchronized` with a mandatory key exist; the handle is called `Future<T>`, `async fn` remains, the timeout is `.timeout`. `Chan<T>` with counted senders, `TaskGroup`, `Task::any`, cooperative cancellation, carrier supervisor, `Thread` with priority/pinning: not built |
| [`native-thread.md`](native-thread.md) | what the `Thread` class leaves open: the abandon door, the hole in the `thread_locality` seeds on globals, the stated limits | the class, its runtime entries and its samples are in place; remaining: `Thread` is the only handle class without `__release` (`§130`) |

**Read the spec with the decisions registry beside it**: [`../../decisions/README.md`](../../decisions/README.md)
says **the code is authoritative** on the three points where the spec diverges from what is built.

## What links them to `resource-audit/`

A task has a stack (1 MiB reserved), a coroutine frame and argument blocks: these are the three doors the staticlib had not counted. The concurrent peak of a program is the **sum** of the live tasks, and the static analysis bounds it that way. The detail is in
[`../resource-audit/02-mesure-dynamique.md`](../resource-audit/02-mesure-dynamique.md) (M1) and
[`../resource-audit/03-analyse-statique.md`](../resource-audit/03-analyse-statique.md) (rules `spawn` / `await`).
