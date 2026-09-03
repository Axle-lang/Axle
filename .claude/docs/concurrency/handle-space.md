# Handle space — `TaskTable` and `TaskEntry`

Both concurrency worlds share **one process-global monotonic `i64` handle
counter** (`NEXT_HANDLE`, an `AtomicI64` in `thread.rs`) but **one task
registry per thread**: `TASKS` is a `thread_local!`
`LazySlot<TaskTable>`, reached through `with_tasks` — a plain borrow, no
lock, because nothing outside the owning thread can see it.

The counter is global so the per-thread tables can never mint the same
`i64`. A handle is therefore globally unambiguous *as an identity*, and
consuming it is only legal **on the thread that minted it**: on any other
thread the key is simply absent, which the consume verbs report as
`IllegalStateException` — never a data race, never an aliased entry. The
`TaskEntry` variant then decides which consumption verb is legal.

`with_tasks`'s closure must not re-enter `with_tasks`: a syscall, a native
callback, or a coroutine `resume` may touch the table, so every call site
releases the borrow before making such a call.

`with_tasks` answers `Option<R>`, and every caller names what it does with
`None` — see [`../runtime/modules/concurrency.md`](../runtime/modules/concurrency.md)
for why the miss is reported rather than asserted.

---

## `TaskEntry`

Defined in `axle_runtime::task_table` (re-exported as
`crate::thread::TaskEntry`, which is how the scheduler modules import it):

| Variant | Minted by | Consumed by |
|---|---|---|
| `Thread(JoinHandle<ThreadOutcome>)` | `axle_thread_spawn` | `axle_thread_await` (`.join()`) |
| `Coro(CoroTask)` | `axle_coro_create` | `axle_coro_await` (`await`) |
| `Done { result, exception, result_drop }` | scheduler on coro completion | `axle_coro_await` |
| `Timer { deadline }` | `axle_timer_create` | `axle_coro_await` once expired |
| `Io(Box<dyn IoPollable>)` | `register_io` / `register_io_eager` | `axle_coro_await` once ready |
| `Offload(Arc<OffloadSlot>)` | `register_offload` | `axle_coro_await` once finished |

Wrong-verb calls (`axle_coro_await` on a `Thread`, `axle_thread_await` on a
`Coro`) raise `IllegalStateException` and leave the entry intact so the
correct verb can still consume it — tested in `coro/mod.rs::tests`.

---

## `TaskTable`

`axle_runtime::task_table::TaskTable` holds the `HashMap<i64, TaskEntry>`
(reachable through `Deref`, so reads like `get` / `len` / `iter` are
unchanged) plus three secondary indices that keep the scheduler's per-round
answers O(active) rather than O(total):

| Index | Answers | Maintenance rule |
|---|---|---|
| `runnable: VecDeque<i64>` | which coroutines to resume this round | push on every `insert_coro`, `mark_runnable`, passive `park`, and `wake_waiters`; over-complete (stale / already-`running` ids skipped by `take_runnable_tasks`) |
| `timers: BTreeMap<Monotonic, Vec<i64>>` | nearest timer deadline | push on every `insert_timer`; consumed handles pruned lazily by `nearest_timer` |
| `waiters: HashMap<i64, Vec<i64>>` | coroutines parked on a dependency | pushed by `park(coro, dep)`; drained by `wake_waiters` when the dep resolves or is removed |

There is **no IO index**. "Which fds fired" is answered out of band by the
OS event queue in `io_poller`, not by a table index: a pending `Io` entry
just waits in the map until the reactor takes it by the handle the poller
reported ready (`remove_io`).

Adding an entry goes through a typed `insert_*` (`insert_coro`,
`insert_io`, `insert_timer`, `insert_plain`, `insert_settled`,
`insert_done`) so the indices stay complete; `get_mut` is for callers that
flip a flag on an entry that already exists.

**Safety model: over-complete, validated on use.** Indices may hold stale
handles; the consumer re-checks the map and skips misses. What they must
never do is **miss a live entry** — a runnable coro absent from `runnable`
would hang. Push on every live transition; never rely on precise removal.

---

## `park` and waiter wakeup

When a re-entry guard at a suspension point returns `PARK_DEP ≠ 0`:

1. `coro_round::run_one_round` calls `table.park(coro_id, dep_id)`.
2. If `dep` is a `Coro` or `Io` (active, no passive readiness signal),
   `coro_id` is pushed into `waiters[dep_id]` and `park` returns
   `Some(dep)` — the `blocked_on` the caller stamps on the `CoroTask`.
3. When `dep` resolves (`insert_done` / `insert_settled` / `remove`),
   `wake_waiters(dep_id)` moves every waiter back to `runnable`.
4. Otherwise — a `Timer`, `Thread` or `Offload` dep, or one already gone —
   `park` pushes the coro straight back onto `runnable` and returns `None`,
   so it re-checks its passively-ready dependency each round.

---

## Handle counter

`next_handle()` in `thread.rs` is the single allocator for both worlds —
thread spawn and coro creation both call it, so handles never alias across
threads. The counter starts at 1 (0 is the "never spawned" sentinel) and
`std::process::abort()`s if `fetch_add` ever returns a negative id (after
`i64::MAX` total tasks — unreachable in practice, but a silent id collision
is the dangerous failure, not an abort).

---

## See also

- [`thread-world.md`](thread-world.md) — `TaskEntry::Thread` path
- [`async-world.md`](async-world.md) — `TaskEntry::Coro/Done/Timer` path
- [`io-reactor.md`](io-reactor.md) — `TaskEntry::Io/Offload` path
- `crates/4-runtime/axle_runtime/src/concurrency/task_table.rs` — implementation
