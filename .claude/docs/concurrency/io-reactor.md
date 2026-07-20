# IO reactor — non-blocking IO and offload workers

The async runtime integrates two classes of IO futures that do not block
the event-loop thread:

| Class | Backed by | Registration |
|---|---|---|
| **Reactor IO** | non-blocking socket + `poll(2)` / `WSAPoll` | `register_io` / `register_io_eager` |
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

### Registration

- **`register_io(io)`** — insert as `TaskEntry::Io`; the scheduler attempts
  it on the next round.
- **`register_io_eager(io)`** — attempt once **inline** before inserting;
  an already-ready socket becomes `Done` immediately (zero scheduler rounds).
  Uses `coro_scheduler::settle_io` for the attempt + transition.

### Scheduler round

Each round, `coro_scheduler::advance_io_round`:
1. Drains `io_ids` from the table (one lock, then lock-free attempts).
2. Calls `try_complete` on each IO future outside the lock — **except** an fd
   the previous park's `poll(2)`/`WSAPoll` on this thread positively marked
   not-ready (see *Readiness correlation* below), which is skipped and left
   pending: the syscall would only return `WouldBlock` again.
3. Re-inserts the result via `table.insert_settled`:
   - `Some(result)` → `Done { result }` (wakes waiters).
   - `None` → re-registered as `Io` (back in `io_ids`).

### Readiness correlation

`poll_fds` no longer discards `poll(2)`'s `revents`: it correlates each fd's
readiness back to its handle (via `for_each_io`, which now yields the handle
alongside the entry) into a `HashMap<i64, bool>` and stashes it in a
thread-local `LAST_POLL_READY`. The next `advance_io_round` on the same
thread consumes that map (single-use) and skips the `try_complete` of any
handle the poll explicitly excluded. This is a strict skip of
*known-not-ready* work only — the fallback is always correct:

- **no fresh poll data** (`None`, e.g. the no-fd sleep path) → attempt every
  pending IO, exactly the pre-correlation behaviour;
- **handle absent from the map** (registered after the poll started) →
  always attempted;
- **exceptional fd** (`POLLERR`/`POLLHUP`/`POLLNVAL`) → marked ready and
  handed to `try_complete`, whose syscall is the authoritative error source.

Level-triggered semantics are preserved: a still-ready fd is re-signalled on
the next poll, and a partial recv re-signals until drained. The eager inline
attempt path (`register_io_eager`) is unchanged — it never consults the map.

### Park (idle)

When a full round makes no progress, `park_idle` / `park_idle_until` calls
`poll(2)` (Unix) or `WSAPoll` (Windows) on the union of all pending IO fds,
blocking until the nearest timer deadline or any fd becomes ready, and
records the resulting per-fd readiness into `LAST_POLL_READY` for the next
round. When no fd is pending (only offload / thread joins), it falls back to
`thread::sleep(timeout)`. The platform seam lives in
`crates/4-runtime/axle_runtime/src/concurrency/coro_scheduler.rs::poll_fds`.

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
