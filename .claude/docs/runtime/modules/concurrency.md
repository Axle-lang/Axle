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

OS thread world (`Task<T>`): `axle_thread_spawn(thunk, args)` runs a thunk on a fresh OS thread — and **aborts with a diagnostic** when the OS refuses to create one, which is the third member of this module's unrecoverable set alongside `next_handle`'s handle exhaustion and `axle_spawn_args_alloc`'s allocator failure. The refusal has nowhere to go at this boundary: the signature answers a bare handle with no value meaning "no thread" (0 is the never-spawned sentinel and codegen uses the handle unconditionally), and the args block cannot be released here because `axle_spawn_args_free` needs the `size` only the never-run thunk holds, `axle_thread_await` joins it (the consumption verb behind `t.join()`), `axle_task_is_alive` is the non-consuming peek. `axle_spawn_args_alloc` / `axle_spawn_args_free` box the argument struct that crosses the boundary — both delegate to `frame_pool` (thread-local recycling, fallback to the global allocator) so a tight `spawn` / `join` loop avoids repeated `malloc`/`free`. Also the home of the **per-thread** task registry (`TASKS`, a `thread_local!` `RefCell<TaskTable>` reached through `with_tasks`), the process-global handle allocator `next_handle` (`NEXT_HANDLE: AtomicI64`, from 1, aborts on wrap), the `THREADS_SPAWNED` latch (`threads_spawned` / `mark_threads_spawned`) the stdlib's collection handles read to skip locking while the process is provably single-threaded, and `teardown_coro_frame` — the SSOT that frees a coroutine frame's owned string fields and returns the block to `frame_pool` on every exit path.

## `concurrency/task_table.rs` — the per-thread registry

Registry of the in-flight tasks **of one thread** (`TaskEntry`: `Thread` / `Coro` / `Done` / `Timer` / `Io` / `Offload`) — the instance lives in `thread.rs`'s `thread_local!` `TASKS`, so it is reached by a `RefCell` borrow, never a lock. Holds a `HashMap<i64, TaskEntry>` (FxHash-style hasher over the dense monotonic `i64` handle) plus three secondary indices (`runnable`, `timers`, `waiters`) that let the scheduler skip the full scan on each round — the `O(N)` → `O(active)` optimisation, over-complete by design (an index may hold a stale handle; the map lookup on consumption is the correctness check, never a precise-removal invariant). There is no IO index: "which fds fired" is answered by `io_poller`, and the reactor takes the entry by handle (`remove_io`). `insert_coro`, `insert_io`, `insert_timer`, `insert_plain` (a no-scheduling-index entry — `Thread` / `Offload`, driven by `is_finished` rather than a round) add entries; `insert_settled` / `insert_done` transition an entry to `Done`, waking its waiters.

## The async world (`Future<T>`)

Files: `concurrency/coro/`, `concurrency/coro_scheduler.rs`,
`concurrency/coro_round.rs`, `concurrency/io_poller.rs`.

Async world (`Future<T>`): one cooperative **event loop per thread**, split into focused sub-modules. `coro/types.rs` — `CoroTask` (resume fn + owned frame), `StashedException`, `ResultDrop` (payload-release classification for a resolved handle), `RESUMING`/`PARK_DEP` thread-locals, `THREAD_POLL_TICK`. `coro/io.rs` — `IoPollable` trait (`interest` / `try_complete`), `PollInterest`, `RawSocketHandle`, `register_io` / `register_io_eager` (stdlib entry points for non-blocking socket ops). `coro/offload.rs` — `OffloadOutcome`, `register_offload` (blocking work queued to a bounded pool of `OFFLOAD_POOL_SIZE` = 4 **persistent** workers draining a `Mutex<VecDeque<Job>>`, libuv-style; a worker is reused across jobs and drains its exception slot around each one). `coro/consume.rs` — `axle_coro_await` (drives this thread's event loop until `handle` resolves), `axle_future_wait_for` (deadline-bounded drive behind `.timeout`), `axle_future_cancel` (runs the handle's `ResultDrop`), plus `try_consume` / `try_consume_raw`. `coro/join.rs` — the `await all` collector over a set of child futures (`axle_join_begin` / `_step` / `_take_raw` / `_finish`; wait-for-ALL, raise-first-by-array-order). `coro/mod.rs` — `axle_coro_create(resume, frame, size, str_offsets, n, result_kind, result_dtor)` (registers a state machine, ownership of the frame transfers to the table), `axle_timer_create`, `axle_future_is_done` (non-driving peek for the re-entry guard; records a `PARK_DEP` when seen during a resume). `io_poller.rs` is the reactor: one thread-local persistent `Poller` from the `polling` crate (epoll / kqueue / event ports / IOCP behind one API) with `arm` / `rearm` / `disarm` / `wait_ready` over oneshot registrations keyed by the future's handle. `coro_scheduler.rs` owns the reactor step (`advance_io_round`, `settle_io`) and the park (`park_idle` / `park_idle_until`, capped by `MAX_PARK` = 50 ms); the coroutine resume engine (`run_one_round`) lives in `coro_round.rs`. A throwing machine's in-flight exception is captured into `Done { exception }` and re-stashed via `__axle_throw` when its awaiter consumes the handle.

## `concurrency/mutex.rs` — the re-entrant mutex registry

Re-entrant per-key mutex (`parking_lot::RawMutex` + owner-tid + reentries counter), **sharded**: the registry is `[Mutex<HashMap<usize, Entry>>; MUTEX_SHARD_COUNT]` (16 shards), the key routed to its shard by Fibonacci hashing (`shard_index` — multiply by the odd 64-bit golden-ratio constant, keep the top bits) rather than a bare mask, since heap-address keys cluster in their low bits under a fixed-stride allocator. Every `axle_mutex_lock` always registers a real per-key entry. `axle_mutex_lock` / `_unlock` / `_destroy`.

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
