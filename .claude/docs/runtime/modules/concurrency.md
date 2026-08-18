# Concurrency — threads, tasks, the event loop

The two concurrency worlds as the runtime implements them: OS threads behind
`Task<T>`, and a per-thread cooperative event loop behind `Future<T>`. They
share one `i64` handle space and one mutex registry.

```
spawn f()  ──▶ axle_thread_spawn ──▶ OS thread ──────┐
                                                      ├──▶ TASKS (thread_local TaskTable)
async fn   ──▶ axle_coro_create  ──▶ state machine ──┘         │
                                                                │
   await h ──▶ axle_coro_await ──▶ run_one_round ──┬─ resolved ─▶ take result
                                                    ├─ io wait ──▶ io_poller (epoll/kqueue/IOCP)
                                                    └─ idle ─────▶ park_idle (cap MAX_PARK = 50 ms)
```

## `concurrency/thread.rs` — the thread world (`Task<T>`)

OS thread world (`Task<T>`):

| Symbol | Role |
|---|---|
| `axle_thread_spawn` | Launch a thunk on a fresh OS thread |
| `axle_thread_await` | Join (blocking wait for completion) |
| `axle_task_is_alive` | Non-blocking peek (task still running) |
| `axle_spawn_args_alloc` / `_free` | Argument struct crossing the boundary; delegates to `frame_pool` for thread-local recycling |

Also home of:

- **Per-thread task registry**: `TASKS` (`thread_local!` `RefCell<TaskTable>`) reached via `with_tasks`
- **Process-global handle allocator**: `NEXT_HANDLE` (`AtomicI64`, from 1, aborts on wrap)
- **Single-threaded optimization latch**: `THREADS_SPAWNED` (`threads_spawned` / `mark_threads_spawned`) — stdlib collections read this to skip locking while provably single-threaded
- **Coroutine teardown**: `teardown_coro_frame` — SSOT freeing owned string fields and returning frame block to `frame_pool`

The argument pool allows tight `spawn` / `join` loops to avoid repeated `malloc`/`free`.

## `concurrency/task_table.rs` — the per-thread registry

Registry of in-flight tasks of one thread. Lives in `thread.rs`'s `thread_local!` `TASKS`, accessed via `RefCell` borrow (no lock).

**Data structure:**
- Primary: `HashMap<i64, TaskEntry>` with FxHash over dense monotonic handles
- Secondary indices: `runnable`, `timers`, `waiters` (over-complete by design — allow stale entries, correctness checked at consumption)
- No IO index: `io_poller` answers "which fds fired" directly

**Task entry types**: `Thread` / `Coro` / `Done` / `Timer` / `Io` / `Offload`

**Operations:**
- `insert_coro`, `insert_io`, `insert_timer`: add entries to scheduling indices
- `insert_plain`: add no-scheduling-index entry (`Thread` / `Offload`), driven by `is_finished`
- `insert_settled` / `insert_done`: transition to `Done`, wake waiters

The secondary indices optimize `O(N)` scans to `O(active)` by allowing the scheduler to skip full map traversal each round.

## The async world (`Future<T>`)

One cooperative event loop per thread, split into focused sub-modules:

| Module | Responsibility |
|---|---|
| `coro/types.rs` | `CoroTask` (resume fn + owned frame), `StashedException`, `ResultDrop` (payload-release classification), thread-locals `RESUMING`/`PARK_DEP`/`THREAD_POLL_TICK` |
| `coro/io.rs` | `IoPollable` trait, `PollInterest`, `RawSocketHandle`, `register_io` / `register_io_eager` |
| `coro/offload.rs` | Blocking work pool: `OFFLOAD_POOL_SIZE` = 4 persistent workers, `Mutex<VecDeque<Job>>`, worker reused across jobs |
| `coro/consume.rs` | `axle_coro_await` (drive loop until resolved), `axle_future_wait_for` (deadline), `axle_future_cancel` (run `ResultDrop`), `try_consume` / `try_consume_raw` |
| `coro/join.rs` | `await all` collector: `axle_join_begin` / `_step` / `_take_raw` / `_finish` (wait-for-ALL, raise-first) |
| `coro/mod.rs` | `axle_coro_create` (register machine, transfer frame ownership), `axle_timer_create`, `axle_future_is_done` (non-driving peek, records `PARK_DEP`) |
| `io_poller.rs` | Reactor: thread-local `Poller` (epoll/kqueue/event-ports/IOCP) with oneshot registration by handle |
| `coro_scheduler.rs` | Reactor step (`advance_io_round`, `settle_io`), park (`park_idle`, `MAX_PARK` = 50 ms) |
| `coro_round.rs` | Coroutine resume engine (`run_one_round`) |

A throwing coroutine captures its exception into `Done { exception }` and re-stashes it via `__axle_throw` when its awaiter consumes the handle.

## `concurrency/mutex.rs` — the re-entrant mutex registry

Re-entrant per-key mutex backed by `parking_lot::RawMutex` (owner-tid + reentry counter).

**Sharding strategy**: registry is `[Mutex<HashMap<usize, Entry>>; MUTEX_SHARD_COUNT]` with 16 shards. Keys are routed to shards by Fibonacci hashing (`shard_index` — multiply by the odd 64-bit golden-ratio constant, keep the top bits) rather than a bare mask, because heap-address keys cluster in their low bits under fixed-stride allocation.

| Symbol | Role |
|---|---|
| `axle_mutex_lock` | Acquire lock, register per-key entry |
| `axle_mutex_unlock` | Release lock, evict entry on final unlock |
| `axle_mutex_destroy` | Defensive removal (idempotent) |

## Limits

- **One event loop per thread.** A `Future` minted on one thread cannot be
  awaited on another; portability is checked at sema (E0729).
- **The offload pool is bounded at `OFFLOAD_POOL_SIZE` = 4 persistent workers.**
  Blocking work beyond that queues behind the `Mutex<VecDeque<Job>>`.
- **The scheduler's secondary indices are over-complete by design.** An index
  may hold a stale handle; the map lookup on consumption is the correctness
  check, never a precise-removal invariant.
- **There is no IO index in the task table.** "Which fds fired" is answered by
  `io_poller`, and the reactor takes the entry by handle (`remove_io`).

## See also

- [`../README.md`](../README.md) — the runtime index and linkage shape
- [`memory.md`](memory.md) — `frame_pool`, which backs spawn-args and coroutine frames
- [`ffi-and-exceptions.md`](ffi-and-exceptions.md) — how a throwing machine's exception is stashed and re-raised
- [`../../concurrency/`](../../concurrency/) — the two-worlds model these implement
