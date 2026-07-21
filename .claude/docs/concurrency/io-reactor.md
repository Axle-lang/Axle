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

### The persistent poller (`io_poller`)

Readiness comes from the OS event queue via the `polling` crate (epoll on
Linux, kqueue on BSD/macOS, event ports on illumos, IOCP on Windows — one
API, no per-OS reactor code). `io_poller` holds one persistent `Poller` and
an `ARMED` count of live registrations. An IO future's fd is registered
**oneshot**, keyed by the future's `i64` handle:

- **`arm(id, interest)`** — `poller.add(fd, {read|write}(id))` when the op
  first parks (a fd already registered degrades to `rearm`, never an error).
- **`rearm(id, interest)`** — `poller.modify(...)` after a oneshot fired on
  an op that did not complete (`WouldBlock`), so it fires again.
- **`disarm(socket)`** — `poller.delete(fd)` once the op settles (`Done`) or
  is cancelled (`axle_future_cancel`).
- **`wait_ready(timeout, out)`** — `poller.wait` → appends only the handles
  the OS reports **ready**. O(ready), never a rescan of every pending fd.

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
1. `remove_io(id)` from the table (one lock; a stale id — settled/cancelled
   since the park — is skipped).
2. `try_complete` lock-free, then:
   - `Some(result)` → `disarm(fd)`, settle to `Done` (wakes waiters);
   - `None` (spurious / partial) → `rearm(fd)`, reinsert as `Io`.

No drain-all, no per-round rescan: the round touches only the fds that fired.

### Park (idle)

When a full round makes no progress, `park_idle` / `park_idle_until` computes
the timeout (nearest timer, capped by `MAX_PARK`) and, when `io_poller::
has_armed()`, calls `io_poller::wait_ready` — one `epoll_pwait`/`kevent`/
`GetQueuedCompletionStatus` that returns only the ready handles into `READY`.
When no fd is armed (only offload / thread joins), it blocks on the offload
completion notify or `thread::sleep(timeout)`. The reactor logic is
OS-agnostic; the only per-OS line is the raw-handle borrow in
`concurrency/io_poller.rs` (a Unix `RawFd` vs a Windows `RawSocket`).

### Platform seam

`async_io_sys.rs` in the stdlib (`native/net/`) wraps the platform-specific
socket setup:
- **Unix**: `O_NONBLOCK` + `SOCK_NONBLOCK`; connect raises `EINPROGRESS` →
  IO future watching for writability.
- **Windows**: blocking connect on a worker offload (identical `Future`
  semantics, no `WSA_IO_PENDING` complexity needed at this layer).

This seam covers the IP-literal connect bootstrap; a hostname
`connectAsync` resolves + connects on an offload worker above the seam
(platform-neutral), so a slow `getaddrinfo` never blocks the event loop.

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
loop, `net/async_io_sys.rs`), and the blocking-fallback socket write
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
- `crates/4-runtime/axle_runtime/src/concurrency/coro/offload.rs` — `OffloadOutcome`, `register_offload`
- `crates/5-stdlib/axle_stdlib/native/net/async_io_sys.rs` — platform seam
- `crates/5-stdlib/axle_stdlib/native/net/async_io.rs` — `Socket.readAsync/writeAsync`
