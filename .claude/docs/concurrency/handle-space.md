# Handle space — `TaskTable` and `TaskEntry`

Both concurrency worlds share a **single monotonic `i64` handle counter**
(`NEXT_HANDLE` in `thread.rs`) and a **single process-wide task registry**
(`TASKS: OnceLock<Mutex<TaskTable>>`). A handle is globally unambiguous: its
`TaskEntry` variant decides which consumption verb is legal.

---

## `TaskEntry`

Defined in `axle_runtime::task_table` (re-exported from `thread` for
backward-compatible imports):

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
plus secondary indices that keep the scheduler's per-round answers O(active)
rather than O(total):

| Index | Answers | Maintenance rule |
|---|---|---|
| `runnable: VecDeque<i64>` | which coroutines to resume this round | push on every `insert_coro` and `mark_runnable`; over-complete (stale ids skipped by `take_runnable_tasks`) |
| `io_ids: Vec<i64>` | which IO futures to attempt | push on every `insert_io`; over-complete (gone handles skipped by `drain_io`) |
| `timers: BTreeMap<Instant, Vec<i64>>` | nearest timer deadline | push on every `insert_timer`; stale keys pruned lazily by `nearest_timer` |
| `waiters: HashMap<i64, Vec<i64>>` | coroutines parked on a dependency | pushed by `park(coro, dep)`; drained by `wake_waiters` when the dep resolves or is removed |

**Safety model: over-complete, validated on use.** Indices may hold stale
handles; the consumer re-checks the map and skips misses. What they must
never do is **miss a live entry** — a runnable coro absent from `runnable`
would hang. Push on every live transition; never rely on precise removal.

---

## `park` and waiter wakeup

When a re-entry guard at a suspension point returns `PARK_DEP ≠ 0`:

1. `coro_round::run_one_round` calls `table.park(coro_id, dep_id)`.
2. If `dep` is a `Coro` or `Io` (active, no passive readiness signal),
   `coro_id` is pushed into `waiters[dep_id]` and `blocked_on = Some(dep)`.
3. When `dep` resolves (`insert_done` / `remove`), `wake_waiters(dep_id)`
   moves every waiter back to `runnable`.
4. If `dep` is a `Timer`, `Thread` or `Offload` (polled passively),
   the coro stays in `runnable` and re-checks each round.

---

## Handle counter

`next_handle()` in `thread.rs` is the single allocator for both worlds —
thread spawn and coro creation both call it, so handles never alias. The
counter starts at 1 (0 is the "never spawned" sentinel). It aborts on
wrap-around (after `i64::MAX` total tasks — unreachable in practice but the
silent-collision case is the dangerous one).

---

## See also

- [`thread-world.md`](thread-world.md) — `TaskEntry::Thread` path
- [`async-world.md`](async-world.md) — `TaskEntry::Coro/Done/Timer` path
- [`io-reactor.md`](io-reactor.md) — `TaskEntry::Io/Offload` path
- `crates/4-runtime/axle_runtime/src/concurrency/task_table.rs` — implementation
