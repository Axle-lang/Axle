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

Return values are widened to `i64` by the thunk
(`widen_value_to_i64` in `thunk.rs`: `bool`/`char` zext,
`i8`/`i16`/`i32` sext, floats bitcast through `f64`, pointers
ptrtoint; a composite result — tuple / struct / static array — is
boxed into a heap block whose pointer rides the `i64`) and narrowed
back on `.join()` (`narrow_i64_to_hir_type` in `await_op.rs`, which
unboxes and frees a composite box).

See [`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md)
for the LLVM IR shape.

**Known limitation — `spawn new Class()` ctor-throw leaks `self_ptr`.**
When the spawn target is a constructor (`spawn new Class(…)`), the thunk's
`emit_ctor_alloc_call` (`codegen/concurrency/thunk.rs`) mallocs the receiver
`self_ptr` and calls the ctor. If that ctor **throws**, the `HeapOwned(User)`
result rides `widen_value_to_i64` (`build_ptr_to_int`) with no exception
poll on that path, so the malloc'd `self_ptr` leaks. A correct fix gates a
`FREE` on `axle_has_exception()` right after the ctor call — a CFG-diamond
change with double-free risk that must be validated against the integration
corpus; deferred and tracked in
[`../../roadmap/remaining.md`](../../roadmap/remaining.md).

---

## Runtime — `axle_runtime::thread`

| Symbol | Role |
|---|---|
| `axle_thread_spawn(fn, arg) → i64` | launch OS thread, register `TaskEntry::Thread` in the task table |
| `axle_thread_await(handle) → i64` | join the OS thread, consume the entry |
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

---

## Runtime mutex — `synchronized (lock) { ... }`

`axle_runtime::mutex` backs `synchronized (lock) { … }`
(`crates/axle_codegen/src/hir_codegen/runtime/synchronized.rs`) with a
per-key **re-entrant** blocking mutex: `axle_mutex_lock(lock_ptr)` /
`axle_mutex_unlock(lock_ptr)`, keyed by treating `lock_ptr` as an opaque
`usize`.

### Mono-thread short-circuit

`axle_mutex_lock` reads [`threads_spawned`](thread-world.md) exactly like
the stdlib collection handles: while it is still `false`, no second
thread can possibly exist to contend `lock_ptr`, so the call returns
immediately without touching the registry — a full no-op, not just a
cheaper path.

The pairing (not the single call) is the subtlety: a `synchronized`
block's own body may `spawn`, flipping the flag *between* that block's
`lock` and its `unlock`. Re-reading the flag independently at `unlock`
would then take the registry path for a key that was never registered
(the `lock` elided) and misreport an "unknown mutex key" double-unlock
on a well-formed program. To stay correct regardless of what happens in
between, the elision **decision** is made once at `lock` time and
threaded to the matching `unlock` through a thread-local stack
(`ELIDED_STACK`): `synchronized` blocks nest lexically, so lock/unlock
calls on one thread are always LIFO, and popping the stack at `unlock`
recovers exactly the decision its matching `lock` made — never the
(possibly different) current flag value.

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
- `crates/axle_runtime/src/concurrency/mutex.rs` — `axle_mutex_lock`/`_unlock`, the mono-thread short-circuit, the sharded registry
