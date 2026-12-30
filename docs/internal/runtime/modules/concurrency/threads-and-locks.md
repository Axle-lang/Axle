# Concurrency — OS threads, the synchronized registry, locks and teardown

**What.** What `Thread::run` and `Thread::create` launch and join, what the
`synchronized` registry and the runtime's platform locks are, the order a
thread's caches are released in, and why some process-wide structures are built
lazily and others are plain statics.

**Code.** `crates/4-runtime/axle_runtime/src/concurrency/thread/`,
`concurrency/synchronized/`, `concurrency/sync/`, `src/thread_teardown.rs`, and
the lazy statics in `concurrency/coro/offload/gate.rs` and
`concurrency/carrier/registry.rs`.

A `Thread` is an OS thread and is not a carrier: a `Thread::run` body is never
carrier 0, see [`carrier-registry.md`](carrier-registry.md).

## In the code

| Step or question | File (under `crates/4-runtime/axle_runtime/src/`) | Entry point |
|---|---|---|
| Launch and join an OS thread | `concurrency/thread/os_pair.rs` | `axle_thread_spawn`, `axle_thread_await` |
| The platform thread itself | `concurrency/thread/os_thread.rs` | `spawn_then` |
| What a body's end wakes | `concurrency/thread/finish.rs` | `ThreadHandle::wait_finished` |
| `synchronized` | `concurrency/synchronized/` | `axle_mutex_lock`, `axle_mutex_unlock` |
| Platform locks | `concurrency/sync/` | `Mutex`, `RwLock`, `Condvar`, `PublishOnce` |
| End of a thread | `thread_teardown.rs` | `run` |

## On this page

- [`concurrency/thread/` — the OS-thread pair and the registry](#concurrencythread--the-os-thread-pair-and-the-registry)
  - [`axle_thread_spawn` / `axle_thread_await`](#axle_thread_spawn--axle_thread_await)
  - [`thread/os_thread.rs` — the platform thread seam is a leaf](#threados_threadrs--the-platform-thread-seam-is-a-leaf)
  - [Also here](#also-here)
  - [Handle ownership](#handle-ownership)
- [`concurrency/thread/spawn_args.rs` — the block that crosses the boundary](#concurrencythreadspawn_argsrs--the-block-that-crosses-the-boundary)
- [`concurrency/synchronized.rs` — the `synchronized` registry](#concurrencysynchronizedrs--the-synchronized-registry)
- [`concurrency/sync/` — the locks the runtime and the stdlib are built on](#concurrencysync--the-locks-the-runtime-and-the-stdlib-are-built-on)
  - [Why the runtime owns them rather than borrowing a locking crate](#why-the-runtime-owns-them-rather-than-borrowing-a-locking-crate)
  - [The four properties](#the-four-properties)
- [Thread teardown: what can still run user code goes first](#thread-teardown-what-can-still-run-user-code-goes-first)
- [Lazy statics: only where the initialisation costs something](#lazy-statics-only-where-the-initialisation-costs-something)
  - [Only a submission starts the pool](#only-a-submission-starts-the-pool)
- [Locks and thread-locals: `with_tasks` and `with_poller` answer `Option`](#locks-and-thread-locals-with_tasks-and-with_poller-answer-option)
  - [The absence that matters is an unwatched fd, and it is not silent](#the-absence-that-matters-is-an-unwatched-fd-and-it-is-not-silent)

## `concurrency/thread/` — the OS-thread pair and the registry

### `axle_thread_spawn` / `axle_thread_await`

`axle_thread_spawn(f, arg, reclaim)` runs `f` on a fresh OS thread — and **raises
`IllegalStateException`** when the platform refuses to create one, rather than
filing a handle nothing will ever run: `axle_thread_await` would block on a body
that does not exist.

- The `THREADS_SPAWNED` announcement made before the launch is withdrawn on that
  path when no thread had ever been announced (`retract_threads_spawned`, see
  [`../../../concurrency/thread-world.md`](../../../concurrency/thread-world.md)), so
  a program that backs off stays on the
  single-threaded fast paths.
- The args block goes back to the launching site's **reclaim** on that path:
  `axle_spawn_args_free` needs the `size` only that site holds, so every
  launch door takes the function that frees the block and releases what was
  handed over, and calls it before it raises (`LaunchReclaim::refuse`; see
  [`../../../codegen/lowering/spawn-doors.md`](../../../codegen/lowering/spawn-doors.md#a-launch-the-door-refuses)).
  `axle_thread_create` files it with the prepared thread, so a refusal at
  `run()` gives the block back as well.

`axle_thread_await` joins it once the thread has finished. Until then it waits
on the body's finish state (`ThreadHandle::wait_finished`, a `wait::wait_until`
over `FinishState { waiters, filer }`, both in `thread/finish.rs`):

- a task registers its handle and parks;
- a plain frame registers its inbox and drives its loop;
- the body's end wakes every waiter, so neither holds the carrier the joined
  body may be waiting on;
- a task no carrier owns (`HandleOwner::Unbound`) is reached the same way: the
  waiter names the inbox of the thread that parked it, and that inbox counts the
  wait, so the thread's idle park listens where the end's wake is posted.

"The body has ended" is **one fact**: the join handle's own `done` flag, published
by `os_thread` after the outcome and *before* the end hook takes the finish lock.
A waiter tests it under that lock, so one that looked earlier is on the list the
hook drains and one that looks later reads the flag — the finish state holds no
second copy of it to disagree.

The thread that *filed* the body is owed a wake too, since its loop polls the
entry. `launch` counts the body on the filing thread's inbox (`threads_running`,
part of `has_outstanding`), and the body's end uncounts it and nudges the
inbox. The park then waits on the inbox rather than on the poll tick, and a
finished body nobody joined does not pin it there — the count follows the body,
not the table row.

`axle_task_is_alive` is the non-consuming peek, over every backing. The four
`extern "C"` entries and `start_created_thread` live in `os_pair.rs`.

### `thread/os_thread.rs` — the platform thread seam is a leaf

`os_thread` (`concurrency/thread/os_thread.rs`, with `os_sys_windows.rs` and `os_sys_unix.rs` holding the platform calls) runs a closure on a new OS thread, publishes its value, and runs a caller's hook once the end is published (`spawn_then`; `spawn` is the same with no hook).

**Invariant: it imports nothing from `crate::{wait, blocker, inbox, carrier*, task*, handle_bind}`.** The runtime's own waiting rests on the threads made here, so an edge back into it is a cycle (`os_thread → wait → carrier → carrier_registry → os_thread`).

What a body's end owes — a wake for a waiter, a nudge for the thread that filed it — is the hook, and `thread/finish.rs` (`ThreadHandle`, wrapping `JoinHandle` and owning the finish lock) is the one caller that supplies it. The hook also runs after a body that panicked, so a waiter is never left for a thread that is gone.

The Windows seams take the kernel32 calls and constants they name in common
from one module, `ffi/win32.rs`: `os_sys_windows.rs` and the sleep's
high-resolution timer in `ffi/os_sleep.rs` take `WaitForSingleObject`,
`CloseHandle` and `INFINITE`, `sync/platform/windows.rs` takes `INFINITE`, the
file shims take `CloseHandle`, and the abort path's unbuffered write
(`win32::write_stderr_unbuffered`) lives there too.

**No `spawn` site lowers to the pair**: the language's `spawn` reaches `axle_task_spawn`.

What lowers to it is `Thread::run` (`axle_thread_spawn`) and `Thread::create` (`axle_thread_create`, which files the prepared entry and its argument block without asking the platform for anything, so it never raises; the stdlib's `Thread.run` native starts it through `start_created_thread`, which refuses a second start).

`Thread.join` is the stdlib native calling `axle_thread_await` as a Rust function: codegen emits no call to it.

### Also here

- in `tasks.rs`, the **per-thread** task registry (`TASKS`, a `thread_local!`
  `LazySlot<TaskTable>` reached through `with_tasks`, which answers `Option<R>` —
  see "Locks and thread-locals" below — or through `file_into_tasks` for a caller
  that only writes);
- the `THREADS_SPAWNED` latch (`threads_spawned` / `mark_threads_spawned`) the
  stdlib's collection handles read to skip locking while the process is provably
  single-threaded.

### Handle ownership

A handle is consumed on the thread that minted it: its row lives in that thread's
table.

- A task lent to a peer carrier keeps a marker row there while the peer runs its
  block (`TaskEntry::OnLoan`), and the peer holds the block rather than the row —
  a borrowed task is never settled in the borrower's table, which is what keeps
  "the owner's `await` finds it" true across carriers.
- A handle reaching a table that holds no row for it is still a clean throw,
  never a data race: the global monotonic sequence in `task/handle_bind.rs`
  guarantees no two threads mint the same id.


## `concurrency/thread/spawn_args.rs` — the block that crosses the boundary

`axle_spawn_args_alloc` / `axle_spawn_args_free` box the argument struct a spawn
passes and the frame a machine runs on. Both delegate to `frame_pool`, a
thread-local recycler that serves a same-size block from the freeing thread's
list whether or not the process has spawned, so a loop of awaited machines avoids
repeated `malloc`/`free`.

- `alloc` **aborts** rather than answering null on a positive size: codegen
  writes through the block immediately, so a null would be an unconditional
  segfault.
- Releasing a coroutine frame's drop slots is the work of `teardown_coro_frame`
  in `concurrency/thread/spawn_args.rs`. It walks the codegen descriptor and
  skips any entry whose offset falls outside the frame or off the word grid, so a
  drifted entry cannot free an arbitrary address or touch a misaligned slot. Each live slot is released by the `SlotDrop` kind its
  entry names, then nulled. An array slot (`SLOT_DROP_ARRAY`) is released by
  calling the function the entry's destructor word names — codegen emitted it,
  the runtime knows neither the element walk nor the buffer's tier.
- The coroutine round calls it from its teardown paths (`concurrency/coro/round.rs`).

Its file sits in the `thread/` folder, but it is a crate module of its own
(`crate::spawn_args`), apart from `crate::thread`, because a coroutine frame
never involves a thread: that module decides *who runs*, this one owns only the
memory the two sides pass through.


## `concurrency/synchronized.rs` — the `synchronized` registry

One `Arc<TaskLock>` per key (the object's address), **sharded**, so
`synchronized` is re-entrant for the task that entered it and excludes every
other task — on this carrier or another.

The shape:

- the registry is `[Mutex<Shard>; MUTEX_SHARD_COUNT]` (16 shards; each `Shard`
  holds a map on the crate's seedless `hash::FxBuildHasher` and a list of spare locks);
- the key is routed to its shard by Fibonacci hashing (`shard::index` — multiply
  by the odd 64-bit golden-ratio constant, keep the top bits — shared with the
  loan home table, so two process-wide maps cannot be indexed by two
  different spreads) rather than a bare mask, since heap-address keys cluster in
  their low bits under a fixed-stride allocator.

Inside a shard the same clustering is what `hash::FxI64Hasher::finish` folds out:
multiplying by an odd constant carries entropy *upwards* only, so an aligned
address keeps its zero low bits all the way to the bucket index a table picks
with them, and every monitor in a shard would probe from bucket 0.

The shard lock is held to find or insert the key's `Arc` and to try the lock; only a contended entry leaves with a share and waits, on the `TaskLock`, outside it. An unlock releases the `TaskLock` and moves the key's liveness count in one section of the shard lock — the order the acquire takes the two in — and wakes the waiter it owes after leaving it.

An evicted lock that is free and unshared goes to the shard's few spares (`SPARE_LOCKS_PER_SHARD`), which the next new key takes, so an uncontended `synchronized` neither allocates on entry nor frees on exit, while the registry stays bounded by the locks held concurrently.

The C entries are `axle_mutex_lock`, `axle_mutex_unlock` and `axle_mutex_destroy`.
They live in `synchronized/entries.rs`; the shards, spares and debug counters in
`synchronized/registry.rs`; `synchronized.rs` is the `//!` and the wiring.

**`axle_mutex_destroy` never removes an acquired entry.** An entry is evicted by
its last unlock, so one still present has an outstanding acquisition; removing
it would make the holder's unlock raise `UnknownLock` and let the next acquirer
of a reused address walk past the exclusion. Destroy removes an entry only at a
zero count and is otherwise a no-op, which no codegen path reaches (no sema
pass synthesises `MutexDestroy`).

## `concurrency/sync/` — the locks the runtime and the stdlib are built on

`Mutex<T>`, `RwLock<T>` and `Condvar`, taken straight from the operating system,
plus three things built on them: a one-shot (`sync/primitives/oneshot.rs`), the
first-use gate every lazily built process-wide value sits behind
(`sync/primitives/publish_once.rs`, below), and the one thread identity a plain
frame's `coro::Holder` is keyed on (`sync/platform/thread_id.rs`).

They guard the runtime's own state for the few instructions a critical section
of it lasts. A wait a program makes is `concurrency/wait/`'s, never one of
these.

Every one of the primitives is **`const`-constructible**, which is the property
the rest of this page turns on: a registry that must outlive any one call is a
plain `static` with no first-use gate.

**The module is `pub`, and that is not a convenience** — `axle_stdlib`'s natives
take these too. A second lock implementation in the archive set is a second crate
reaching `std`, which is the whole of what this seam exists to prevent.

| Module | What it is |
|---|---|
| `sync/primitives/oneshot.rs` | one value handed from one thread to another, once: what a worker answers a blocking call's caller with where a timeout needs the answer or its absence |
| `sync/primitives/publish_once.rs` | `PublishOnce<T>`: a `&'static T` built on first demand under a lock and read through a published pointer, without it, ever after — the carrier registry's and the offload pool's gate |
| `sync/platform/thread_id.rs` | a counter minted per thread, stable for its life and **never zero**, since callers spend `0` on "no owner". Not `std::thread::ThreadId` (opaque, no stable integer extractor) and not a raw `pthread_t` (not an integer on every target). |

### Why the runtime owns them rather than borrowing a locking crate

A general one builds its own parking lot, that parking lot needs a first-use
gate, the gate is a `Once`, and `Once` is an undefined `std` symbol in the object
carrying this crate's `extern "C"` entry points — an edge the linker follows into
`std` in every program the compiler produces.
Locks built on the platform's own primitives need no gate: their initialised
state is a constant.

### The four properties

- **Total.** No poisoning, no `Result` on lock. The primitives are not re-entrant
  and are released by the thread that took them — `MutexGuard` / the two `RwLock`
  guards are `!Send` for exactly that reason. Re-entrance is layered above them,
  by `wait::TaskLock` for the language's `ReentrantLock` and `synchronized`.
- **`try_lock` on the mutex**, so a caller that must not block can ask instead
  of arranging its own flag beside the lock — the flag being a second piece of
  state the lock does not serialise. The reader/writer lock carries none: its
  only callers guard runtime state for a few instructions, and a program's
  `tryReadLock` / `tryWriteLock` are `wait::TaskRwLock`'s.
- **A waiting writer stops the next reader.** `RwLock` counts writers waiting,
  and a reader arriving while one is queued parks behind it rather than joining
  the readers already inside. Without that, a steady stream of readers is a
  writer that never runs, and the failure is invisible: nothing errors, one
  thread simply stops making progress.
- **Two `sys` seams, and the platform lives nowhere else** — the shape `os_thread`
  and `os_time` already follow, so `check_platform_cross.sh` can hold the line.
  Windows: `SRWLOCK` + `CONDITION_VARIABLE` from `kernel32`, whose zero value is
  the initialised state. Unix: a `futex(2)`-parked mutex, reader/writer lock and
  notification counter, four bytes each. A unix without `futex` gets the same
  primitive with a bounded nap in place of the park — correct, because every
  waiter re-checks its own condition in a loop, at the cost of periodic polling.
  That fallback is the only `cfg` inside the seam.

**A futex park names one word, and it must be the word the condition is on.**
The reader that stops behind a waiting writer waits for `writers_waiting` to
fall, so it parks on `writers_waiting` with the value it just read — never on
`state`.

Parking on the other word is not a slower wait but a permanent one. A writer
that takes and releases the lock between the two loads leaves both words at
zero and sends its wake to `state`, which arrives before the reader is parked.
The reader then sleeps on a value that already holds, with the lock entirely
free and nothing left that will ever touch that word.

Passing the observed value is the other half: a change landing between the
load and the wait makes the futex return instead of parking, so the wake cannot
be missed.

The obligation that follows: whoever brings `writers_waiting` back to zero
wakes it, because `unlock_exclusive`'s wake goes to `state` and no reader is
listening there.

**`SRWLOCK` rather than a futex on `WaitOnAddress`**: the address wait lives in an
API-set DLL whose import library a `windows-gnu` toolchain does not always carry.

## Thread teardown: what can still run user code goes first

Every per-thread cache here sits behind a `LazySlot` holding a raw pointer, so
nothing is released by a destructor, and `thread_teardown::run` collects the
releases at the end of every thread the runtime spawns. The order runs one way:
whatever can still run user code goes first, and a participant that releases
*into* another's cache goes before that cache.

```text
thread_teardown::run
  carrier_registry::retire      no peer defers, lends or posts here
  thread::teardown              parked blocks drop: user code may run
  arena finalizers              user code may run
  exception, scheduler, reactor, posted loans, stacks, inbox,
  fault stack, sleep object, arena, frame pool
  shared_cache, string_cache    last: earlier steps release into them
```

1. **The carrier row** (`carrier_registry::retire`), so no peer defers to the
   thread, leaves it a task or posts it a result while its table is destroyed.
   On a thread that is no carrier it does nothing.
2. **The task registry** (`thread::teardown`). A parked task's block releases
   its arena as it drops, which runs the destructors registered there — user
   code that may throw, drop a socket or allocate into the recyclers — so every
   cache below must still be live.
3. **The live arena's finalizers** (`arena::axle_arena_run_finalizers_to(0)`),
   user code for the same reason, before the reactor, the handoff inbox and the
   sleep object they may reach; the arena's memory goes later.
4. The exception payload, the scheduler's ready set and the reactor queue; the
   results peers already posted to this thread (`loan::discard_unsettled`, read
   off the inbox, so before it); the carrier's idle stacks
   (`stack::pool::teardown` — mappings, which a slot that only forgot its
   pointer would leave reserved to the process); the inbox, the fault stack,
   the sleep object, the arena, the frame pool — and **the two block recyclers
   last**, since the exception message buffer releases into the string
   recycler.

The main thread never calls it: process exit reclaims the same memory, and
nothing runs afterwards that could observe the difference.

## Lazy statics: only where the initialisation costs something

Four process-wide structures could each sit behind a `OnceLock`, which names
`std::sys::sync::once::futex::Once::call`, the same `std` edge as above. So the
question is whether each one needs a first-call gate at all.

| Static | Gate? | Why |
|---|---|---|
| the `KEYS` static of `synchronized` | **no** | a `HashMap` built with `HashMap::with_hasher` is a `const fn` and an empty map allocates nothing, so it is a plain `static` built at compile time: the shard array of empty maps. There is no first-call branch left to take. |
| `exception::registry::EXCEPTION_REGISTRY` | **no** | same argument — the class table behind a const-constructed `sync::RwLock`. |
| `coro::offload::gate::POOL` | **yes** | starting it spawns `OFFLOAD_POOL_SIZE` OS threads, which a program that never offloads must not pay for. |
| `carrier_registry::REGISTRY` | **yes** | booting the pool creates OS threads, which a program that never spawns a task must not pay for — and it latches `spawn_latch::mark_threads_spawned` for the same reason the offload pool does. |

**Both gates are one type.** `sync::PublishOnce<T>` is a const-constructed `sync::Mutex<()>` beside an `AtomicPtr<T>`.

`get_or_build` reads the published pointer first and returns it without the lock; only while nothing is published does it take the lock, read the pointer again under it, and build — the lock held **across** the construction is what makes two racing first callers start one pool instead of two, where a loser discarding its own would leave workers parked on a queue nobody can reach.

`get` is the lock-free peek that never builds. The readers are hot — every spawn asks for the registry, every idle park probes the offload pool — and a lock taken on each of those asks would serialise the threads they run on.

- The cell's racing and lock-free properties are pinned beside it
  (`sync/primitives/publish_once.rs`) on a value cheap enough to build more
  than once: by the time any test looks, the real pool is already started.
- Only `lend_target` reaches `boot`, so the first frame-level spawn is what boots
  it and a `peek_carrier` never does.
- Both the pool and the registry are leaked: the cell publishes a `'static`
  reference and is never dropped, so neither is what it holds.

### Only a submission starts the pool

`register_offload` and `submit_handoff` (the second door, which
`blocker::handoff::submit` reaches) are the callers of `pool()`.

Every *probe* goes through `started_pool()`, which reads the slot without
building. The probes are `has_pending`, which the idle park runs on each round,
and `wait_for_completion`. `inbox::has_outstanding` keeps the same rule on the other
side: it reads this thread's inbox only if one already exists, so a carrier that
has submitted nothing never builds one.

**The distinction is the whole point of the gate**: a probe that started the
pool would give a program with no offload in it `OFFLOAD_POOL_SIZE` OS
threads and would latch `spawn_latch::mark_threads_spawned`, taking every collection handle in
the process off its single-threaded path for the rest of the run — and nothing
about the program's behaviour would say so.
`crates/4-runtime/axle_runtime/tests/offload_pool_laziness.rs` holds it, in its
own process because the property is about the state before anything offloads.

## Locks and thread-locals: `with_tasks` and `with_poller` answer `Option`

`TASKS`, `POLLER` and `EVENTS` are `const`-built `thread_local!`s carrying no
destructor, so their storage always answers and "this thread has none" does not
arise.

The answer is nonetheless an `Option`, kept so each caller states, at the call
site, the answer it would give with no table and the direction that answer
runs. It is not a link-size measure: on a `const`, drop-free key the
accessor cannot refuse, and in the shipped archives (built with
`-Cpanic=immediate-abort` by `tools/scripts/build-libs.sh`) a refusal would be an abort,
never `std`'s panic reporter — so the runtime uses `LocalKey::with` on such
thread-locals freely elsewhere.

So `with_tasks<R>` (and the reactor's own `with_poller<R>`, in `axle_reactor`)
answer `Option<R>`, and each caller names the answer it gives with none — chosen
so the loss is **loud** rather than silent:

| Caller | Answer with none |
|---|---|
| a registration that cannot be filed | leaves its handle absent, and every consuming verb answers an absent key by raising `IllegalStateException` rather than parking forever. That reasoning is carried once by `thread::file_into_tasks`, which is what the write-only callers use. |
| a readiness peek | "not ready" |
| a cancel | removes nothing (a leak, never a double free) |
| a scheduler round | advances nothing and reports no progress |

**`with_poller` carries a second absence the others do not**: `Poller::new` can
be refused by the OS (descriptor exhaustion), and the slot holds an `Option` so a
refusal is the same `None` as missing storage. It is **not** a panic — an
`expect` here would abort a program across its `extern "C"` boundary, and the
whole reason this module hand-rolls its own primitives is to keep std's panic
machinery out of every binary.

### The absence that matters is an unwatched fd, and it is not silent

Nothing but readiness ever attempts a pending IO operation again — a round
touches what the event queue names and nothing else — so an operation whose fd no
queue watches is one no round can advance, and leaving it pending would park the
loop to its cap for the rest of the program with nothing to show.

`io_poller::arm` and `rearm` therefore answer `Armed::{Watching, Unwatched}`, and
every caller settles an `Unwatched` operation as a raise its awaiter receives:
`coro::register_io` / `register_io_eager` at registration, `advance_io_round`
when a re-arm is refused. A `bool` would not have carried the obligation; the
enum is what makes the failure a caller's problem rather than a diagnostic.



## See also

- [`carrier-registry.md`](carrier-registry.md): why a `Thread::run` body is never carrier 0.
- [`waits-and-parking.md`](waits-and-parking.md): the waits a task takes, which the locks here sit beneath.
- [`limits.md`](limits.md): the carrier count and the offload pool sizing.
- [`../../../memory/tiers/arena.md`](../../../memory/tiers/arena.md): the arena a parked task releases at teardown.
- [`../concurrency.md`](../concurrency.md): the index.
