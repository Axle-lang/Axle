# Thread world — `spawn` / `Task<T>`

`spawn fn(args)` runs the call on a fresh OS thread and returns a
`Task<T>` handle. The worker runs in **true parallel**; `.join()` blocks
the calling thread until it finishes and returns the result (one-shot;
E0510 covers double-join). `.isAlive()` is the non-consuming liveness peek
(`axle_task_is_alive`).

---

## Thunk ABI

The codegen cannot pass structured arguments across the `extern "C"`
boundary directly, so every `spawn fn(args)` emits a private thunk:

```
1. axle_spawn_args_alloc(sizeof_ArgsStruct)   → heap block
2. store each argument into the block
3. emit __axle_spawn_thunk_N(ptr *mut u8) → i64:
     - unpack args from the block
     - call the target fn
     - axle_spawn_args_free(block, size)
     - return widened result
4. axle_thread_spawn(thunk_ptr, args_ptr)      → i64 handle
```

The thunk's body depends on the stamped `SpawnKind`: a plain
`Function` call, a `Constructor` (`emit_ctor_alloc_call` — malloc +
memset + ctor), or an `AsyncCoroutine`. The last is `spawn` of an
`async fn`: the thunk builds and registers the coroutine frame **on the
worker thread** (so that thread's own task table and reactor are the ones
created) and `axle_coro_await`s it there before returning.

Return values are widened to `i64` by the thunk
(`widen_value_to_i64` in `thunk.rs`: `bool`/`char` zext,
`i8`/`i16`/`i32` sext, floats bitcast through `f64`, pointers
ptrtoint; a composite result — tuple / struct / static array — is
boxed into a heap block whose pointer rides the `i64`) and narrowed
back on `.join()` (`narrow_i64_to_hir_type` in `await_op.rs`, which
unboxes and frees a composite box). The `AsyncCoroutine` kind skips the
widen: `axle_coro_await` already hands back the widened `i64`.

See [`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md)
for the LLVM IR shape.

**Known limitation — `spawn new Class()` ctor-throw leaks `self_ptr`.**
When the spawn target is a constructor (`spawn new Class(…)`), the thunk's
`emit_ctor_alloc_call` (`hir_codegen/concurrency/thunk.rs`) mallocs the receiver
`self_ptr` and calls the ctor. If that ctor **throws**, the `HeapOwned(User)`
result rides `widen_value_to_i64` (`build_ptr_to_int`) with no exception
poll on that path, so the malloc'd `self_ptr` leaks. A correct fix gates a
`FREE` on `axle_has_exception()` right after the ctor call — a CFG-diamond
change with double-free risk that must be validated against the integration
corpus; deferred and tracked in
[`../../roadmap/README.md`](../../roadmap/README.md).

---

## Runtime — `axle_runtime::thread`

| Symbol | Role |
|---|---|
| `axle_thread_spawn(fn, arg) → i64` | launch OS thread, register `TaskEntry::Thread` in **this** thread's table; latches `THREADS_SPAWNED` before the launch. A platform refusal raises `IllegalStateException`, answers `0`, and withdraws the latch when no thread was ever announced; codegen polls the exception slot right after the call (`concurrency/spawn.rs`), so the raise reaches the `catch` around the `spawn` and not the next polled call |
| `axle_thread_await(handle) → i64` | join the OS thread, consume the entry, re-stash any exception the worker captured |
| `axle_task_is_alive(handle) → bool` | non-consuming peek: `!jh.is_finished()` |
| `axle_spawn_args_alloc(size) → ptr` | allocate args block via `frame_pool` |
| `axle_spawn_args_free(ptr, size)` | return the block to `frame_pool` |

### `frame_pool`

`axle_spawn_args_alloc`/`free` delegate to `axle_runtime::frame_pool` — a
thread-local recycling pool keyed by size. A tight `spawn`/`join` loop on
same-size structs never hits the global allocator after the first call.
Blocks that cross threads (the worker frees its own args struct) are
reclaimed on the consuming thread via the pool or `std::alloc::dealloc`.

`frame_pool` is also used by the async world for coroutine frames.

---

## `THREADS_SPAWNED` flag

`thread.rs` flips a process-wide `AtomicBool` to `true` (with `Release`
ordering) **before** the first `thread::spawn`. The stdlib collection
handles read it (`handles::with`) to skip `Mutex` locking in single-threaded
programs — the fast path is safe because no second thread can race until the
flag is set.

The latch is cleared in exactly one case. `mark_threads_spawned` answers
what the latch held (`LatchBefore::Clear` / `Set`), and a spawn the platform
refuses hands that answer to `retract_threads_spawned`, which clears the
latch only on `Clear`. The argument is the announce-before-create rule
itself: a latch that was clear says no thread has ever been created, so the
announcing thread is alone, nothing else could have read the `true` it
stored, and the refused spawn created nothing that could read it later —
clearing restores the state the process was in. On `Set` another thread
exists or existed and the store stays. A program that catches the
`IllegalStateException` and stays single-threaded therefore keeps the fast
paths it never left, instead of paying the locked path for the rest of the
process for a thread that never ran.

---

## Runtime mutex — `synchronized (lock) { ... }`

`axle_runtime::mutex` backs `synchronized (lock) { … }`
(`crates/3-codegen/axle_codegen/src/hir_codegen/runtime/synchronized.rs`) with a
per-key **re-entrant** blocking mutex: `axle_mutex_lock(lock_ptr)` /
`axle_mutex_unlock(lock_ptr)`, keyed by treating `lock_ptr` as an opaque
`usize`. `axle_mutex_destroy(lock_ptr)` is the third symbol — the
idempotent registry-entry removal drop-insertion emits as a `MutexDestroy`
cleanup.

Every `axle_mutex_lock` registers (and every `axle_mutex_unlock`
resolves) a real per-key entry — the mutex always provides genuine
mutual exclusion, single-threaded programs included. A mono-thread
elision keyed on a global `threads_spawned()` snapshot is **not** sound
(a `spawn` inside the held block flips the flag mid-critical-section, so
a peer thread joining on the same key sees no registered entry and
"acquires" a fresh uncontended mutex → lost updates); a correctly
contention-keyed elision is a deferred follow-up (see
[`../../roadmap/README.md`](../../roadmap/README.md)).

### Sharded registry

The `HashMap<usize, Entry>` registry is split into `MUTEX_SHARD_COUNT`
(16) independent `Mutex<HashMap<_, _>>` shards, indexed by a
multiplicative (Fibonacci) hash of the key so two threads
registering/evicting *distinct* lock objects never serialise behind one
global registry lock. Per-key semantics (re-entrance, `refs` liveness
eviction) are unchanged — each key lives in exactly one shard for its
entire lifetime.

---

## See also

- [`handle-space.md`](handle-space.md) — `TaskEntry::Thread` in the shared table
- [`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md) — thunk IR
- [`../sema/checks/range-and-double-await.md`](../sema/checks/range-and-double-await.md) — E0510
- [`../codegen/runtime-interface/synchronized.md`](../codegen/runtime-interface/synchronized.md) — `synchronized` block lowering
- `crates/4-runtime/axle_runtime/src/concurrency/synchronized.rs` — `axle_mutex_lock`/`_unlock`, the sharded registry
