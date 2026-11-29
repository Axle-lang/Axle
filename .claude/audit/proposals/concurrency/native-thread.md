# Native thread — what the `Thread` class still leaves open

> Last review: 2026-11-29

`Thread` is the concurrency unit that owns a **platform thread** rather than a
share of the carrier pool. Its launch, handle, entry contract, stack, arena and
lock-ownership are described by
[`thread-world.md`](../../../docs/concurrency/thread-world.md) and
[`concurrency.md`](../../../docs/runtime/modules/concurrency.md). This page keeps
the argument those pages do not carry: the one door that is open, one hole in the
refcount-atomicity seeds, and the limits a user should be told plainly.

---

## The abandon door

Dropping a `Thread` **detaches** in intent, and the class doc promises exactly
that: "dropping the handle detaches the thread — its work still happens, only
the ability to wait for it is gone". The mechanism is absent. A `Thread` binding
that dies without `join()` keeps its
`TaskEntry::Thread(ThreadHandle<ThreadOutcome>)` — hence the `ThreadHandle` and
its table row — for the life of the process, so a program that detaches in a loop
grows without bound.

`class Thread` is the one handle class that declares no `__release`. Writing one
is not enough, because a slot in the *handle registry* is not what has to be
given back here. The other handle classes' `__release` shims call the generic
`handles::release::<T>`, a `Box::from_raw`; on a task-table *key* that is
undefined behaviour rather than a release. Closing the gap needs **one new
runtime symbol** — an abandon counterpart to `axle_thread_await` that removes the
entry if it is present, dropping the `ThreadHandle` (whose drop detaches, as the
platform `JoinHandle`'s `Drop` does in
`crates/4-runtime/axle_runtime/src/concurrency/thread/os_thread.rs`), and is a
no-op when the key is absent. No member of the `axle_thread_*` family abandons.

The decision still open is an explicit abandon symbol, or the deliberate
acceptance that a detached thread's slot is the cost of a thread that is still
running. What is not defensible is the present state: the doc promises a detach,
the code leaks, and one of the two is lying. Until then a program that wants the
slot back must `join()`.

Dropping a `Thread` neither joins nor cancels. The alternative on a scope exit
would be an implicit blocking join at an arbitrary point, which is a hang the
author never wrote.

---

## The refcount seeds read signatures and field edges, not globals

A `Thread` launch lowers to the same `HirExprKind::Spawn` node as `spawn`, so
`hir_analyses::memory::thread_locality` reaches it with no new seed. Its seeds are the
launch sites, every body-less `extern "C"` signature (a channel it cannot see
through), and the class-field-graph closure.

The polarity is the whole risk: **over-seeding keeps a class atomic, which costs
refcount traffic and nothing else; under-seeding lets a count shared by two OS
threads be non-atomic, which tears, and a torn count is a double free or a leak
with no diagnostic.** The one hole the seeds leave is a class reachable from both
threads *only* through a **global**. The pooled-task world has the same hole: a
`spawn`ed task runs on a peer carrier, a second OS thread, so it can tear a count
exactly as a `Thread` can.

Two invariants keep the rest true:

- A `Thread` launch must lower to the node the seed walks. If the launch ever
  becomes its own HIR variant, the seed gains a site or the row is false.
- The seed may not be tightened to the OS-thread launches: a pooled task is
  published to a peer carrier, so it crosses a thread like a `Thread` does.
  Every `SpawnRuntime` variant is a seed.

The guard that would close the hole is a run sample in which a class is created
by one thread, stored in a global, and mutated through its refcount from a
second thread, red without a seed on the globals.

---

## Limits, stated plainly

- **No cancellation.** There is no stop door. A thread running an unbounded loop
  or blocked in a syscall cannot be interrupted; the only way out is to join it
  and wait. Safe cancellation of a native thread is the platform's problem and it
  has no answer that preserves the thread's own invariants.
- **No per-thread stack size, affinity or priority, and one name.** The platform seam
  takes a thread name and a fixed stack reservation (`STACK_BYTES`, `thread/os_thread.rs`);
  no caller chooses either. Every user thread carries the same name, `axle-worker`
  (`thread_names.rs`), so a debugger cannot tell one `Thread` from another. A `Thread`
  buys true parallelism, not pinning.
- **A stack overflow is a crash, not a diagnostic.** The named overflow abandon is
  armed per *task* by the carrier, and a native thread has no reservation in that
  registry, so a body that exhausts its stack takes the process down through the
  platform's guard page.
- **`Thread` produces no value.** `join()` returns `void`; a concurrent unit whose
  result you want is a `Future<T>`.
- **The latch is process-global.** The first `Thread` — or the first `spawn`,
  which boots the carrier pool — sets `THREADS_SPAWNED` (`thread/spawn_latch.rs`).
  From then on the paths that are sound only in a single-threaded process, such as
  `handles::with_mut`, take the locked path.
- **A `Thread` key does not travel.** A handle is a key into a *thread-local*
  table, so the thread that mints it is the thread that joins it. A task body
  cannot join a `Thread` minted by its caller; each miss is an absent key, refused
  rather than aliased.
