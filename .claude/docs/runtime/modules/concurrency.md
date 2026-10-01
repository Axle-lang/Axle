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

## `concurrency/thread/mod.rs` — the thread world (`Task<T>`)

OS thread world (`Task<T>`): `axle_thread_spawn(thunk, args)` runs a thunk on a fresh OS thread — and **raises `IllegalStateException`** when the platform refuses to create one, rather than filing a handle nothing will ever run: `axle_thread_await` would block on a body that does not exist. The `THREADS_SPAWNED` announcement made before the launch is withdrawn on that path when no thread had ever been announced (`retract_threads_spawned`, see `concurrency/thread-world.md`), so a program that backs off stays on the single-threaded fast paths. The args block is leaked on that path, because `axle_spawn_args_free` needs the `size` only the never-run thunk holds, and one leaked block on a failing path is the safe direction against a free of the wrong length. `axle_thread_await` joins it (the consumption verb behind `t.join()`), `axle_task_is_alive` is the non-consuming peek. Also the home of the **per-thread** task registry (`TASKS`, a `thread_local!` `LazySlot<TaskTable>` reached through `with_tasks`, which answers `Option<R>` — see "Locks and thread-locals" below — or through `file_into_tasks` for a caller that only writes), the process-global handle allocator `next_handle` (`NEXT_HANDLE: AtomicI64`, from 1, aborts on wrap), the `THREADS_SPAWNED` latch (`threads_spawned` / `mark_threads_spawned`) the stdlib's collection handles read to skip locking while the process is provably single-threaded.

## `concurrency/thread/spawn_args.rs` — the block that crosses the boundary

`axle_spawn_args_alloc` / `axle_spawn_args_free` box the argument struct a spawn passes and the frame an `async fn` runs on — both delegate to `frame_pool` (thread-local recycling, fallback to the global allocator), so a tight `spawn` / `join` loop avoids repeated `malloc`/`free`. `alloc` aborts rather than answering null on a positive size: codegen writes through the block immediately, so a null would be an unconditional segfault. `teardown_coro_frame` is the SSOT that releases a coroutine frame's drop slots — each entry's byte offset bounds-checked against the frame, each released by the `ResultDrop` classification its `kind` names — and returns the block on every exit path (completion, exception, cancel). It sits apart from `concurrency/thread/mod.rs` because a coroutine frame never involves a thread: that module decides *who runs*, this one owns only the memory the two sides pass through.

## `concurrency/task_table.rs` — the per-thread registry

Registry of the in-flight tasks **of one thread** (`TaskEntry`: `Thread` / `Coro` / `Done` / `Timer` / `Io` / `Offload`) — the instance lives in `concurrency/thread/mod.rs`'s `thread_local!` `TASKS`, so it is reached by a plain borrow, never a lock. Holds a `HashMap<i64, TaskEntry>` (the crate's seedless `hash::FxBuildHasher` over the dense monotonic `i64` handle) plus three secondary indices (`runnable`, `timers`, `waiters`) that let the scheduler skip the full scan on each round — the `O(N)` → `O(active)` optimisation, over-complete by design (an index may hold a stale handle; the map lookup on consumption is the correctness check, never a precise-removal invariant). There is no IO index: "which fds fired" is answered by `io_poller`, and the reactor takes the entry by handle (`remove_io`). `insert_coro`, `insert_io`, `insert_timer`, `insert_plain` (a no-scheduling-index entry — `Thread` / `Offload`, driven by `is_finished` rather than a round) add entries; `insert_settled` / `insert_done` transition an entry to `Done`, waking its waiters.

## The async world (`Future<T>`)

Files: `concurrency/coro/`, `concurrency/coro/scheduler.rs`,
`concurrency/coro/round.rs`, `concurrency/coro/io_poller.rs`.

Async world (`Future<T>`): one cooperative **event loop per thread**, split into focused sub-modules. `coro/types.rs` — `CoroTask` (resume fn + owned frame), `StashedException`, `ResultDrop` (payload-release classification for a resolved handle), `RESUMING`/`PARK_DEP` thread-locals, `THREAD_POLL_TICK`. `coro/io.rs` — `IoPollable` trait (`interest` / `try_complete`), `PollInterest`, `RawSocketHandle`, `register_io` / `register_io_eager` (stdlib entry points for non-blocking socket ops). `coro/offload/` — `outcome.rs` (`OffloadOutcome` and the write-once `OffloadSlot` a worker publishes into), `pool.rs` (the bounded pool of `OFFLOAD_POOL_SIZE` = 4 **persistent** workers draining a `Mutex<VecDeque<Job>>`, libuv-style; a worker is reused across jobs and drains its exception slot around each one — and it names no process-wide state, so a test drives its own instance), `gate.rs` (the first-call gate: `pool()` starts, `started_pool()` only peeks), `mod.rs` (`register_offload`, `has_pending`, `wait_for_completion`). `coro/consume.rs` — `axle_coro_await` (drives this thread's event loop until `handle` resolves), `axle_future_wait_for` (deadline-bounded drive behind `.timeout`), `axle_future_cancel` (runs the handle's `ResultDrop`), plus `try_consume` / `try_consume_raw`. `coro/join.rs` — the `await all` collector over a set of child futures (`axle_join_begin` / `_step` / `_take_raw` / `_finish`; wait-for-ALL, raise-first-by-array-order). `coro/mod.rs` — `axle_coro_create(resume, frame, size, frame_drops, frame_drop_count, result_kind, result_dtor)` (registers a state machine, ownership of the frame transfers to the table), `axle_timer_create`, `axle_future_is_done` (non-driving peek for the re-entry guard; records a `PARK_DEP` when seen during a resume). `io_poller.rs` declares the reactor rather than holding it: seven `extern "C"` entry points into [`axle_reactor`](../../../../crates/4-runtime/axle_reactor/README.md), which owns the thread-local persistent `Poller` from the `polling` crate (epoll / kqueue / event ports / IOCP behind one API) and answers `arm` / `rearm` / `disarm` / `wait_ready` over oneshot registrations keyed by the future's handle. The queue is a crate of its own because `polling` reaches `std`: across a C boundary it is invisible to this crate's dependency graph, and the archive weighs nothing in a program that names no `axle_reactor_*` symbol. `arm` and `rearm` answer `Armed::{Watching, Unwatched}` rather than nothing: readiness is the only thing that ever attempts a pending IO future again, so an fd no queue watches is a future no round can advance, and every caller settles it as a raise instead of parking on it. `concurrency/coro/scheduler.rs` owns the reactor step (`advance_io_round`, `settle_io`) and the park (`park_idle` / `park_idle_until`, capped by `MAX_PARK` = 50 ms); the coroutine resume engine (`run_one_round`) lives in `concurrency/coro/round.rs`. A throwing machine's in-flight exception is captured into `Done { exception }` and re-stashed via `__axle_throw` when its awaiter consumes the handle.

## `concurrency/synchronized.rs` — the re-entrant mutex registry

Re-entrant per-key mutex (`sync::RawMutex` + owner-tid + reentries counter), **sharded**. The owner-tid comes from `sync::current_tid` — the crate's one thread identity, shared with `sync::ReentrantMutex`, because two sources would be two answers to the same question and a lock keyed on one while released against the other is an exclusion silently lost. The shape: the registry is `[Mutex<ShardMap>; MUTEX_SHARD_COUNT]` (16 shards, each map on the crate's seedless `hash::FxBuildHasher`), the key routed to its shard by Fibonacci hashing (`shard_index` — multiply by the odd 64-bit golden-ratio constant, keep the top bits) rather than a bare mask, since heap-address keys cluster in their low bits under a fixed-stride allocator. Inside a shard the same clustering is what `hash::FxI64Hasher::finish` folds out: multiplying by an odd constant carries entropy *upwards* only, so an aligned address keeps its zero low bits all the way to the bucket index a table picks with them, and every monitor in a shard would probe from bucket 0. Every `axle_mutex_lock` always registers a real per-key entry. `axle_mutex_lock` / `_unlock` / `_destroy`.

## `concurrency/sync/` — the locks the runtime and the stdlib are built on

`Mutex<T>`, `RwLock<T>` and `Condvar`, taken straight from the operating
system, plus three things built on them: `ReentrantMutex` (`reentrant.rs`), an
MPMC `channel` (`channel.rs`), and the one thread identity both re-entrant
locks ask for (`thread_id.rs`). Every one of the primitives is
**`const`-constructible**, which is the property the rest of this page turns
on: a registry that must outlive any one call is a plain `static` with no
first-use gate.

The module is `pub`, and that is not a convenience — `axle_stdlib`'s natives
take these too. A second lock implementation in the archive set is a second
crate reaching `std`, which is the whole of what this seam exists to prevent.

- **`reentrant.rs`** — what the language's `ReentrantLock` is built on: a raw
  lock over nothing rather than a guard over a value, because the stdlib
  exposes `lock` / `tryLock` / `unlock` as separate FFI calls and a guard
  cannot survive the return from the call that took it. `unlock` answers
  whether the caller owned the lock and **refuses** a non-owner: obeying would
  release a lock this thread never took and hand a contender a hold the real
  owner still believes it has.
- **`channel.rs`** — the MPMC queue behind the language's channels: a
  `Mutex<VecDeque<T>>` with two `Condvar`s, capacity-bounded or unbounded, and
  disconnect answered rather than raised. `Sender<T>` and `Receiver<T>` cross
  threads, and that obligation is discharged at type-check by a private trait
  they are both required to implement, never called and never named again.
- **`thread_id.rs`** — a counter minted per thread, stable for its life and
  **never zero**, since callers spend `0` on "no owner". Not
  `std::thread::ThreadId` (opaque, no stable integer extractor) and not a raw
  `pthread_t` (not an integer on every target).

Why the runtime owns them rather than borrowing a locking crate: a general one
builds its own parking lot, that parking lot needs a first-use gate, the gate
is a `Once`, and `Once` is an undefined `std` symbol in the object carrying
this crate's `extern "C"` entry points — an edge the linker follows into `std`
in every program the compiler produces
(`.claude/roadmap/perf.md` §6.9). Locks built on the platform's own primitives
need no gate: their initialised state is a constant.

- **Total.** No poisoning, no `Result` on lock. The primitives are not
  re-entrant and are released by the thread that took them — `MutexGuard` /
  the two `RwLock` guards are `!Send` for exactly that reason. Re-entrance is
  layered above them, by `ReentrantMutex` for the language's `ReentrantLock`
  and by `mutex.rs` for `synchronized`.
- **`try_lock` on all three shapes**, so a caller that must not block can ask
  instead of arranging its own flag beside the lock — the flag being a second
  piece of state the lock does not serialise.
- **A waiting writer stops the next reader.** `RwLock` counts writers waiting,
  and a reader arriving while one is queued parks behind it rather than
  joining the readers already inside. Without that, a steady stream of readers
  is a writer that never runs, and the failure is invisible: nothing errors,
  one thread simply stops making progress.

  **A futex park names one word, and it must be the word the condition is
  on.** That reader waits for `writers_waiting` to fall, so it parks on
  `writers_waiting` with the value it just read — never on `state`. Parking on
  the other word is not a slower wait but a permanent one: a writer that takes
  and releases the lock between the two loads leaves both words at zero and
  sends its wake to `state`, which arrives before the reader is parked. The
  reader then sleeps on a value that already holds, with the lock entirely
  free and nothing left that will ever touch that word. Passing the observed
  value is the other half — a change landing between the load and the wait
  makes the futex return instead of parking, so the wake cannot be missed.
  The obligation that follows: whoever brings `writers_waiting` back to zero
  wakes it, because `unlock_exclusive`'s wake goes to `state` and no reader is
  listening there.
- **Two `sys` seams, and the platform lives nowhere else** — the shape
  `os_thread` and `os_time` already follow, so `check_platform_cross.sh` can
  hold the line. Windows: `SRWLOCK` + `CONDITION_VARIABLE` from `kernel32`,
  whose zero value is the initialised state. Unix: a `futex(2)`-parked mutex,
  reader/writer lock and notification counter, four bytes each. A unix without
  `futex` gets the same primitive with a bounded nap in place of the park —
  correct, because every waiter re-checks its own condition in a loop, at the
  cost of periodic polling. That fallback is the only `cfg` inside the seam.
- **`SRWLOCK` rather than a futex on `WaitOnAddress`**: the address wait lives
  in an API-set DLL whose import library a `windows-gnu` toolchain does not
  always carry.

## Lazy statics: only where the initialisation costs something

Three process-wide structures used to sit behind a `OnceLock`, which names
`std::sys::sync::once::futex::Once::call` — the same `std` edge as above. So
the question is whether each one needs a first-call gate at all.

- **`mutex::KEYS` and `exception::registry`** do not. A `HashMap` built with
  `HashMap::with_hasher` is a `const fn` and an empty map allocates nothing, so
  both are plain `static`s built at compile time: the shard array of empty maps,
  and the class table behind a const-constructed `sync::RwLock`. There is no
  first-call branch left to take.
- **`offload::gate::POOL` does.** Starting it spawns `OFFLOAD_POOL_SIZE` OS
  threads, which a program that never offloads must not pay for. Its gate is
  `start_once`, over a const-constructed `sync::Mutex<Option<&'static T>>`, and
  the lock is held **across** the construction — that is what makes two racing
  callers start one pool instead of two, where a loser discarding its own would
  leave four workers parked on a queue nobody can reach. `start_once` is
  generic over what it builds so a test can race it on something cheap: by the
  time any test looks, the real pool is already started, so racing *it* would
  only exercise the already-built arm. The pool is leaked, as the `OnceLock` it
  replaces also never dropped its contents.

  **Only a submission starts it.** `register_offload` is the one caller of
  `pool()`; every *probe* — `has_pending`, which the idle park runs on each
  round, and `wait_for_completion` — goes through `started()`, which reads the
  slot without building. The distinction is the whole point of the gate: a
  probe that reached `start_once` would give an async program with no offload
  in it four OS threads and would latch `thread::mark_threads_spawned`, taking
  every collection handle in the process off its single-threaded path for the
  rest of the run — and nothing about the program's behaviour would say so.
  `crates/4-runtime/axle_runtime/tests/offload_pool_laziness.rs` holds it, in its own process because the
  property is about the state before anything offloads.

## Locks and thread-locals: `with_tasks` and `with_poller` answer `Option`

`TASKS`, `POLLER` and `EVENTS` are `const`-built `thread_local!`s carrying no
destructor, so their storage always answers and "this thread has none" does not
arise. It is nonetheless **reported** rather than asserted, because the
assertion is `LocalKey::with`'s own and that is a `std` entry point: whenever
the closure's return type carries a niche the optimiser cannot discharge — an
enum, an `io::Result`, a pointer — the unreachable arm survives as a call to
`std::thread::local::panic_access_error`, and the linker follows it into `std`
in every program. `try_with` moves that arm into this crate.

So `with_tasks<R>` and `with_poller<R>` answer `Option<R>`, and each caller
names the answer it gives with none — chosen so the loss is **loud** rather
than silent. A registration that cannot be filed leaves its handle absent, and
every consuming verb answers an absent key by raising `IllegalStateException`
rather than parking forever; that reasoning is carried once by
`thread::file_into_tasks`, which is what the write-only callers use. A
readiness peek answers "not ready", a cancel removes nothing (a leak, never a
double free), and a scheduler round advances nothing and reports no progress.

`with_poller` carries a second absence the others do not: `Poller::new` can be
refused by the OS (descriptor exhaustion), and the slot holds an `Option` so a
refusal is the same `None` as missing storage. It is **not** a panic — an
`expect` here would abort a program across its `extern "C"` boundary, and the
whole reason this module hand-rolls its own primitives is to keep std's panic
machinery out of every binary.

The absence that matters is an **unwatched fd**, and it is not silent. Nothing
but readiness ever attempts a pending IO future again — a round touches what
the event queue names and nothing else — so a future whose fd no queue watches
is one no round can advance, and leaving it pending would park the loop to its
cap for the rest of the program with nothing to show. `io_poller::arm` and
`rearm` therefore answer `Armed::{Watching, Unwatched}`, and every caller
settles an `Unwatched` future as a raise its awaiter receives:
`coro::register_io` / `register_io_eager` at registration, `advance_io_round`
when a re-arm is refused. A `bool` would not have carried the obligation; the
enum is what makes the failure a caller's problem rather than a diagnostic.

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
