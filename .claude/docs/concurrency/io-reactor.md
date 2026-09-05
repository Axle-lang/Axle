# IO reactor — non-blocking IO and offload workers

The async runtime integrates two classes of IO futures that do not block
the event-loop thread:

| Class | Backed by | Registration |
|---|---|---|
| **Reactor IO** | non-blocking socket + OS event queue (epoll / kqueue / IOCP) | `register_io` / `register_io_eager` |
| **Offload workers** | blocking syscall on a dedicated thread | `register_offload` |

Both produce an awaitable `Future<T>` handle and raise errors on the
consuming thread at the `await` — `try { await op } catch` behaves
identically to the sync verb.

---

## Reactor IO (`IoPollable`)

```rust
pub trait IoPollable: Send {
    fn interest(&self) -> PollInterest;          // fd + direction (read/write)
    fn try_complete(&mut self) -> Option<i64>;   // non-blocking attempt
}
```

### The persistent poller (`io_poller` → `axle_reactor`)

Readiness comes from the OS event queue via the `polling` crate (epoll on
Linux, kqueue on BSD/macOS, event ports on illumos, IOCP on Windows — one
API, no per-OS reactor code) — and it lives in a **crate of its own**,
[`axle_reactor`](../../../crates/4-runtime/axle_reactor/README.md), which
`axle_runtime` reaches by C symbol rather than by a Rust dependency. `polling`
reaches `std`, and the runtime is being taken to `#![no_std]` so a compiled
Axle program carries no Rust standard library; across a C boundary the queue is
invisible to the runtime's dependency graph, and the archive weighs nothing in a
program that names no `axle_reactor_*` symbol. The same seam makes the queue
swappable: a hand-written epoll / kqueue / IOCP would change that crate and not
one line of the runtime.

`io_poller` is therefore a declaration file — seven `extern "C"` entry points,
the `Armed` verdict, and the handle widening — while the state it used to hold
(the persistent `Poller`, the count of live registrations, the reusable event
buffer) sits behind the boundary, still `thread_local!` and still one reactor
per event-loop thread, matching the per-thread `TaskTable`
([`handle-space.md`](handle-space.md)). An IO future's fd is registered
**oneshot**, keyed by the future's `i64` handle:

- **`arm(id, interest)`** — `poller.add(fd, {read|write}(id))` when the op
  first parks (a fd already registered degrades to `rearm`, never an error).
- **`rearm(id, interest)`** — `poller.modify(...)` after a oneshot fired on
  an op that did not complete (`WouldBlock`), so it fires again.
- **`disarm(socket)`** — `poller.delete(fd)` once the op settles (`Done`) or
  is cancelled (`axle_future_cancel`).
- **`wait_ready(timeout, out)`** — `poller.wait` → appends only the handles
  the OS reports **ready**. O(ready), never a rescan of every pending fd.

Each is a thin widening over the matching `axle_reactor_*` entry point; the
`poller.*` call named beside it is what that entry point runs on the far side.
Handles cross the boundary as `i64` on both platforms — a reinterpretation, not
a value conversion — so the declarations need no `cfg` and the reactor casts
straight back to the platform's own type.

### Registration

- **`register_io(io)`** — insert as `TaskEntry::Io` and `arm` its fd; the
  reactor attempts it once the poller reports it ready.
- **`register_io_eager(io)`** — attempt once **inline** before registering;
  an already-ready socket becomes `Done` immediately (zero scheduler rounds,
  no poller registration). Only a `WouldBlock` falls back to an armed `Io`.

### Scheduler round

Each round, `coro_scheduler::advance_io_round` drains the thread-local `READY`
set the last park filled (empty ⇒ no-op, the common case during a progress
burst) and, for each ready handle:
1. `remove_io(id)` from the table (one `with_tasks` borrow; a stale id —
   settled/cancelled since the park — is skipped).
2. `settle_io` → `try_complete` **outside** the table borrow, since the
   completion syscall and the `epoll_ctl` re-arm must not serialise behind
   it. Then:
   - `Some(result)` → `disarm(fd)`, settle to `Done` (wakes waiters);
   - `None` (spurious / partial) → `rearm(fd)`, reinsert as `Io`.
3. A second `with_tasks` borrow reinserts every outcome at once.

`settle_io` is the single attempt→entry transition, shared with
`register_io_eager`'s fast path, and it wraps `try_complete` in
`catch_unwind`: a stray panic in stdlib-native poll code becomes a settled
`IllegalStateException` instead of unwinding across the `extern "C"`
boundary.

No drain-all, no per-round rescan: the round touches only the fds that fired.

### Park (idle)

When a full round makes no progress, `park_idle` / `park_idle_until` computes
the timeout (nearest timer, capped by `MAX_PARK`) and, when `io_poller::
has_armed()`, calls `io_poller::wait_ready` — one `epoll_pwait`/`kevent`/
`GetQueuedCompletionStatus` that returns only the ready handles into `READY`.
When no fd is armed (only offload / thread joins), it blocks on the offload
completion notify or `os_time::sleep_at_least(timeout)` — which rounds a
sub-millisecond wait up, since the platform sleep is millisecond-granular and
rounding down would turn this park into a busy loop. The timeout itself is the
distance between two `os_time::Monotonic` readings. The reactor logic is
OS-agnostic; the only per-OS code is one line in `axle_reactor`'s `platform.rs`
— the raw handle borrowed as a source the queue accepts, `#[cfg(unix)]` vs
`#[cfg(windows)]`. The runtime's own side of the seam has none: the
`RawSocketHandle` alias (a Unix `RawFd`, a Windows `SOCKET` as `u64`,
`coro/io.rs`) widens to the boundary's `i64` and no `cfg` reaches
`io_poller.rs`.

### Where the platform is

Not in the connect. `connect.rs` (`native/net/`) starts a non-blocking connect
and registers **one** IO future on every platform, watched for writability;
the verdict is then the socket's own `SO_ERROR`, because a refused connection
reports through the same readiness a successful one does. Starting the connect
and reading the verdict are both the stdlib's socket seam
(`native/net/sys/sys_unix/`, `native/net/sys/sys_windows/`), which is where
the per-OS spelling lives and the only place it does.

A **hostname** `connectAsync` still resolves and connects on an offload
worker, above that seam and platform-neutral, because a name lookup blocks for
as long as a resolver takes and must not run on the event-loop thread. What
distinguishes the two is a numeric-only lookup, which refuses a name outright
and so cannot reach the network — the literal test and the address it needs
are one call rather than a parser beside a resolver.

---

## Offload workers (`OffloadOutcome`)

```rust
pub fn register_offload(work: impl FnOnce() -> OffloadOutcome + Send + 'static) -> i64
```

Dispatches the job to a bounded pool of `OFFLOAD_POOL_SIZE` (4) persistent
worker threads draining a shared job queue, and registers
`TaskEntry::Offload(Arc<OffloadSlot>)` — the slot the assigned worker
publishes the job's `OffloadOutcome` into. The scheduler polls
`slot.is_finished()` each round (passive readiness, no fd). On completion,
`try_consume` takes the outcome from the slot and raises the error outcome on
the consuming thread if `error.is_some()`.

Used for: DNS resolution (`net/dns.rs`), `HttpClient` async get/post
(`net/http_async.rs`), a **hostname** `Socket.connectAsync` (the
`getaddrinfo` + connect run on the worker so the lookup never blocks the
loop, `net/async_io.rs`), and the blocking-fallback socket write
(`net/async_io.rs`) — any operation where no readiness fd is available.

### Error propagation

`OffloadOutcome::err(class, message)` carries the exception class + message
string because the offload thread's own exception slot dies with its TLS.
The consuming `await` calls `crate::marshal::raise(&class, &message)` so the
error surfaces normally on the event-loop thread.

---

## `string` ownership across futures

An `AxleString` returned from an offload worker crosses the thread boundary
as an `i64` (via `AxleString::into_raw_i64`). The string is heap-allocated
by the worker thread and owned by the `i64` payload; the awaiting thread
receives it as a normal `string` value and frees it at scope exit.

---

## See also

- [`async-world.md`](async-world.md) — event loop and scheduler
- [`handle-space.md`](handle-space.md) — `TaskEntry::Io` and `TaskEntry::Offload`
- `crates/4-runtime/axle_runtime/src/concurrency/coro/io.rs` — `IoPollable`, `register_io*`
- `crates/4-runtime/axle_runtime/src/concurrency/coro/offload/` — `OffloadOutcome`, `register_offload`
- `crates/5-stdlib/axle_stdlib/native/net/sys/mod.rs` — the socket seam
- `crates/5-stdlib/axle_stdlib/native/net/connect.rs` — the pending `connectAsync`
- `crates/5-stdlib/axle_stdlib/native/net/async_io.rs` — `Socket.readAsync/writeAsync`
