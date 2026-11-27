# The stackful backing — `spawn` / `Future<T>`

**What.** `spawn`, the stackful backing of `Future<T>`: the call runs as a task on
a stack the runtime owns.

**Why.** A body that calls blocking code, or recurses deeply, needs a real stack that
it can keep across a suspension.

**How.** The runtime reserves the stack. The task's row lives in the table of the
carrier that minted it, and a peer carrier may run the body.

Three launch forms share the one `HirExprKind::Spawn` node. The stamp on that
node picks the runtime door, and the table shows what each door creates:

| Source form | Stamp (`SpawnRuntime`) | Door | Creates | Handle consumed by |
|---|---|---|---|---|
| `spawn f(args)` | `Task` | `axle_task_spawn_releasing` | a stackful task on a carrier stack | `await t` |
| `Thread::run(f, args…)` | `OsThread` | `axle_thread_spawn` | an OS thread, started at once | `t.join()` |
| `Thread::create(f, args…)` | `OsThreadCreated` | `axle_thread_create` | an OS thread prepared, started by `t.run()` | `t.join()` |

The life of a `spawn`, from the launch to the consume:

```text
 spawn f(args)
   │  codegen: axle_spawn_args_alloc, pack args, build the thunk
   ▼
 axle_task_spawn_releasing(thunk, args, result kind, result dtor) ─► handle h
   │  TaskEntry::Stackful filed in the minting carrier's table
   ▼
 await h  ─► axle_await(h)
   │  on a task's stack : park that task on h, its carrier runs the others
   │  on main / a thread: drive the carrier until h settles
   ▼
 settled: the widened result is narrowed back to T, or a captured
          exception is re-stashed and the post-call poll raises it
```

A stackful task runs on a stack the runtime owns, and a task migrates between
carriers at most once, before its first run. So `await t` can suspend the
awaiting task while the body still holds its stack. An OS thread
belongs to the platform: the runtime only records its handle and waits for its
end.

`spawn fn(args)` mints a **stackful task** and returns a `Future<T>`
handle. The task runs the call on a stack the runtime owns, and its row lives
in the task table of the carrier that minted it — a carrier a peer may run the
body on; `await t` suspends the awaiting task and returns the
result (one-shot; E0510 covers a double consume). `.join()` is a `Thread`
verb, not a `Future<T>` one — on a `Future<T>` it is E0719. `.isAlive()` is
the non-consuming liveness peek (`axle_task_is_alive`); the machine's re-entry
guard is the other peek, `axle_coro_is_done` — see
[`handle-space.md`](handle-space.md).

`axle_runtime::thread` backs the OS thread behind `Thread::run(f, args…)`
(`axle_thread_spawn`, `TaskEntry::Thread`) and `Thread::create(f, args…)`
(`axle_thread_create`); the stdlib's `Thread.join` / `Thread.run` natives reach
`axle_thread_await` / `start_created_thread` as Rust calls. Nothing else
reaches it: a `spawn` site carries `SpawnRuntime::Task` and goes to
`axle_task_spawn_releasing`. The three launches share one `HirExprKind::Spawn` node and
differ only in that stamp, which is what codegen reads to pick the door — never
the callee's shape (CONV-001). See
[`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md).

`Thread::run` / `Thread::create` are recognised by the class's identity — the
stdlib's synthesised `Thread` (`hir_builder::expr::dispatch::concurrency::is_stdlib_thread`, a
member of `HirProgram::stdlib_classes`) — never by its spelling, so a user class
named `Thread` is an ordinary class and its static `run` an ordinary call.

### Who releases a Thread entry's value

The worker releases it; nothing is transported. `join` yields nothing, so
nothing on the joining side could take ownership of what the entry returned.
The node's `HirSpawn::result` is `SpawnResult::Discarded`.

- **Shapes `AsyncDropKind` names.** The analysis `thread_result_release` names
  the release the worker owes, only when the entry is proven to hand its
  caller ownership of the value (a fresh object, an owned `string`, a `Shared`
  strong count).
- **Shapes `AsyncDropKind` cannot name.** A `T[]`, a destructor-bearing struct
  or a stdlib handle. `HirSpawn::result_release` names them instead, stamped by
  the escape pass. The worker walks the buffer, runs the destructor, or calls the
  handle class's native `__release` (an `i64` registry index, so not a `free` of
  the value).
- **An owned object returned at least partly by handing back an `own`
  parameter.** The entry's caller is the sole owner, but no fresh allocation
  backs every path, so `returns_fresh_alloc` is `false`. `result_release` names
  the release.
- **Arguments.** The worker releases an `own` parameter of the launching
  function that the launch is the only use of (`HandedRelease`: object,
  `Trait`, array, struct, handle); a `Shared<T>` is co-owned. An object the
  launcher only borrows cannot be handed to a launch at all (**E0509**,
  `sema/checks/ownership.md`).
- **Alias return.** An entry that may hand back an argument
  (`fn same(p : Payload) : Payload { return p; }`) is released by nobody on
  the worker. The launching frame still owns what it passed, and freeing it on
  the worker too would be a double free.
- **Thunk.** It releases what the stamp names and answers `0`.
- **E0729.** It does not apply to a synchronous `Thread` entry's result, which
  never rides the handle slot. An `async fn` entry's does: the coroutine
  widens its result into its own handle's slot before the worker reads it, so
  E0729 still refuses a non-portable one there.

---

## Thunk ABI

The codegen cannot pass structured arguments across the `extern "C"`
boundary directly, so every `spawn fn(args)` emits a private thunk:

```text
1. axle_spawn_args_alloc(sizeof_ArgsStruct)   → heap block
2. store each argument into the block
3. emit __axle_spawn_thunk_N(ptr *mut u8) → i64:
     - unpack args from the block
     - call the target fn
     - axle_spawn_args_free(block, size)
     - return widened result
4. axle_task_spawn_releasing(thunk_ptr, args_ptr, result_kind, result_dtor) → i64 handle
```

The thunk's body depends on the target shape, which codegen reads off the
spawned call in `resolve_target` (`hir_codegen/concurrency/spawn.rs`): a plain
`Function` call, a `Constructor` (`ConstructorLaunch::emit` — malloc +
memset + ctor), or an `AsyncCoroutine`. This is the one place a spawn's shape is
unpacked; the door itself comes from the stamp above, not from this shape. The last is `spawn` of an
`async fn`: the thunk builds and registers the coroutine frame **on the
task's own stack** (so the carrier's task table and reactor are the ones
created) and `axle_coro_await`s it there before returning.

What the thunk does with the target's value is the node's stamped
`HirSpawn::result`: a **handed** value (`SpawnResult::Handed`, every `spawn`)
rides the slot as below, and a **discarded** one (`SpawnResult::Discarded`, a
`Thread` entry) is released on the worker (`concurrency/discard.rs`) and the
slot answers `0`.

Handed values are widened to `i64` by the thunk
(`widen_value_to_i64` in `thunk.rs`: `bool`/`char` zext,
`i8`/`i16`/`i32` sext, floats bitcast through `f64`, pointers
ptrtoint; a composite result — tuple / struct / static array — is
boxed into a heap block whose pointer rides the `i64`) and narrowed
back on `await` (`narrow_i64_to_hir_type` in `await_op.rs`, which
unboxes and frees a composite box). A stdlib **handle class** is the one
type the pointer row does not describe: its value already *is* the `i64`
registry handle, so it rides the slot unchanged — inside a
`HeapOwned` / `HeapShared` / `Borrow` / `ArenaRef` wrapper as much as
bare, since the wrapper is not what decides the width. The
`AsyncCoroutine` kind skips the widen: `axle_coro_await` already hands
back the widened `i64`.

See [`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md)
for the LLVM IR shape.

**A throwing constructor frees its object.** When the spawn target is a
constructor (`spawn new Class(…)`), the thunk's `ConstructorLaunch::emit`
(`hir_codegen/concurrency/thunk.rs`) mallocs the receiver `self_ptr` and calls
the ctor. A ctor that may throw is followed by an exception poll whose raised
edge frees `self_ptr`: the `HeapOwned(User)` result rides the `i64` slot as a
plain pointer, the consumer's poll drops the handle unread, and nothing else
reaches the object.

---

## Runtime — `axle_runtime::thread`

| Symbol | Role |
|---|---|
| `axle_thread_spawn(fn, arg, reclaim) → i64` | launch an OS thread, register `TaskEntry::Thread` in **this** thread's table; the entry the `Thread::run` node's `SpawnRuntime::OsThread` stamp selects. Latches `THREADS_SPAWNED` before the launch. A platform refusal raises `IllegalStateException`, answers `0`, and withdraws the latch when no thread was ever announced |
| `axle_thread_create(fn, arg, reclaim) → i64` | the `Thread::create` node's `SpawnRuntime::OsThreadCreated` entry: files the entry and its argument block under a fresh handle in the table's `unstarted_threads`, not as a `TaskEntry` — an unstarted thread is nothing a loop advances or a verb consumes. The handle's `run()` (`start_created_thread`) takes it out and launches it exactly as `axle_thread_spawn` does, under the same handle; a second `run()` finds nothing and raises `IllegalStateException`, and so does a `join()` before `run()`. A thread dropped unstarted leaks its argument block, whose size only the unrun thunk knows |
| `axle_thread_await(handle) → i64` | the stdlib's `Thread.join` native, called as a Rust function (codegen emits no call to it): join the OS thread, consume the entry, re-stash any exception the worker captured. The wait for the body's end is a registered wait on the body's finish state — a task parks on it, a frame drives its loop on its inbox — woken by the end, not polled; the filing thread's inbox is nudged by the end too. The state is `ThreadHandle` in `thread_finish`, which a body's first filer is counted on and a second is refused, so the end uncounts the one that was counted |
| `axle_task_is_alive(handle) → bool` | non-consuming liveness peek, the user verb `t.isAlive()`: `true` while the handle has not settled — `!jh.is_finished()` for a thread entry, `true` for a registered stackful or coroutine one, an unexpired timer, a pending IO / offload / handoff, a lent task until its peer has posted the result to this thread's inbox (read there, since a peek runs no step to file it) — and, for a handle this table does not hold, whether it names the task this carrier is running. It records nothing; the machine's re-entry guard is `axle_coro_is_done`, which does |
| `axle_spawn_args_alloc(size) → ptr` | allocate args block via `frame_pool` |
| `axle_spawn_args_free(ptr, size)` | return the block to `frame_pool` |

What the lowered `spawn` / `await` reach is `axle_task_spawn_releasing`
(`concurrency/carrier/spawn.rs`), which also takes the release of a result
nobody consumes, / `axle_await` (`concurrency/carrier/drive.rs`); `Thread::run`
reaches `axle_thread_spawn` instead, through the same lowering and a different
stamp.

`axle_task_spawn` (and `axle_task_spawn_releasing`, which shares its body)
raises `IllegalStateException` on four refusals — the platform refusing the
fault handler a task stack needs, refusing the stack, a stack too small for the
first frame, or a task table being destroyed. Codegen
polls the exception slot right after the call (`concurrency/spawn.rs`), so the
raise reaches the `catch` around the `spawn` and not the next polled call.

### A `join` re-raises what the body threw

`axle_thread_await` **re-stashes onto the joining thread whatever the body
threw**, so the poll right after a `join` is what carries the exception to the
`catch`.

The throw fact cannot ride the declaration: `join` declares only
`! IllegalStateException` — its own refusal of an unknown, spent or never-run
handle, which a joining function catches or declares (E0005) — while the
body's class is the body's choice, unknown to the joining site, exactly as an
`await`'s is. Instead:

- `Thread.join` is registered in `HirProgram::reraises_captured_exception`
  where the native is synthesised;
- `may_throw` seeds from that set, so the call site emits its
  `axle_has_exception()` poll for the same reason it does after an `await`;
- a helper that joins inherits the taint through the ordinary fixpoint.

Without the seed the poll is skipped and the exception dies with the worker.
See [`../sema/analyses/effects.md`](../sema/analyses/effects.md).

### `frame_pool`

`axle_spawn_args_alloc`/`free` delegate to `axle_runtime::frame_pool` — a
thread-local recycling pool keyed by exact size, and independent of the
`THREADS_SPAWNED` latch. The free-list is the *freeing* thread's: a block freed
on a thread other than the one that allocated it parks there, which is sound
because every block came from the one global allocator with the same layout,
so any thread may reuse or release it. Crossing costs reuse — a spawn-args
block freed by its worker refills the worker's pool, not the spawner's — and
that retention is bounded by `BUCKET_CAP` per size per thread and returned at
the thread's teardown. A carrier releasing the frames it minted keeps
recycling after the pool boots.

`frame_pool` is also used by the async world for coroutine frames.

---

## `THREADS_SPAWNED` flag

`spawn_latch::mark_threads_spawned` (`thread/spawn_latch.rs`) flips a
process-wide `AtomicBool` to `true` (an `AcqRel` swap, whose `Release` half
publishes the creator's writes) **before** a thread is created:
`axle_thread_spawn` calls it before it launches, and the offload pool latches
the same way before it starts its workers. The stdlib collection handles read
it (`handles::with_mut`) to skip `Mutex` locking in single-threaded programs,
and `process_env` to allow an environment write — each is safe because no
second thread can race until the flag is set.

**A `spawn` that reaches the pool latches, because booting it creates
threads.** `carrier_registry::boot` creates its peers — each an OS thread
running user code — and announces them to `THREADS_SPAWNED` before the first
one exists, so the stdlib's collection handles take the locked path from that
moment on. A spawn that finds no peer files locally and latches nothing: a
program that only ever does that is still a program with one thread, and its
fast paths hold.

### The latch is withdrawn when a creation was announced and did not happen

`mark_threads_spawned` answers what the latch held (`LatchBefore::Clear` /
`Set`). The two doors that announce before creating hand that answer to
`retract_threads_spawned`, which clears the latch only on `Clear`:

- a `Thread` the platform refuses (`axle_thread_spawn`);
- a carrier pool that ended with no peer (`carrier_registry::boot`).

**Why clearing is sound** — the announce-before-create rule itself:

- a latch that was clear says no thread has ever been created, so the
  announcing thread is alone and nothing else could have read the `true` it
  stored;
- the refused creation created nothing that could read it later;
- so clearing restores the state the process was in. On `Set`, another thread
  exists or existed and the store stays.

A program that catches the `IllegalStateException` and stays single-threaded
therefore keeps the fast paths it never left, instead of paying the locked path
for the rest of the process for a thread that never ran.

---

## Runtime mutex — `synchronized (lock) { ... }`

`axle_runtime::mutex` backs `synchronized (lock) { … }`
(`crates/3-codegen/axle_codegen/src/hir_codegen/runtime/synchronized.rs`) with a
per-key **re-entrant** mutex owned by the running task. A contended entry parks
the task and hands its carrier to the next one; a plain frame drives its loop.

| Symbol | Role |
|---|---|
| `axle_mutex_lock(lock_ptr)` | acquire, keyed by treating `lock_ptr` as an opaque `usize` |
| `axle_mutex_unlock(lock_ptr)` | release |
| `axle_mutex_destroy(lock_ptr)` | the registry-entry removal `HirStmtKind::MutexDestroy` lowers to — a statement no sema pass synthesises, so it is never emitted at scope exit (the registry self-evicts on the final unlock). It removes an entry only when no acquisition is outstanding, so it can never strip a held lock |

**No single-thread elision.** Every `axle_mutex_lock` registers (and every
`axle_mutex_unlock` resolves) a real per-key entry, so the mutex always
provides genuine mutual exclusion, single-threaded programs included. An
elision keyed on a global `threads_spawned()` snapshot is **not** sound: a
`spawn` inside the held block flips the flag mid-critical-section, so a peer
thread joining on the same key sees no registered entry and "acquires" a fresh
uncontended mutex — lost updates. An elision keyed on contention rather than
on that snapshot does not exist, so a single-threaded `synchronized` pays the
registry lookup.

### Sharded registry

The `HashMap<usize, Entry>` registry is split into `MUTEX_SHARD_COUNT`
(16) independent `Mutex<Shard>` shards, each holding a map of its keys, indexed by a
multiplicative (Fibonacci) hash of the key so two threads
registering/evicting *distinct* lock objects never serialise behind one
global registry lock. Each key lives in exactly one shard for its entire
lifetime, so the per-key semantics — re-entrance, `refs` liveness eviction —
are those of a single map.

---

## See also

- [`handle-space.md`](handle-space.md) — `TaskEntry::Stackful` in the shared table
- [`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md) — thunk IR
- [`../sema/checks/range-and-double-await.md`](../sema/checks/range-and-double-await.md) — E0510
- [`../codegen/runtime-interface/synchronized.md`](../codegen/runtime-interface/synchronized.md) — `synchronized` block lowering
- `crates/4-runtime/axle_runtime/src/concurrency/synchronized/` — `entries.rs` (`axle_mutex_lock`/`_unlock`/`_destroy`) and `registry.rs` (the sharded registry)

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Dropping an unstarted `Thread::create` handle | `UnstartedThread` holds the argument block as a bare address and has no release, so the block leaks. Only the unrun thunk knows its size. | A release reachable from the table's drop of unstarted rows, paired with the size the thunk records. |
| `axle_mutex_destroy` emitted from a sema pass | `HirStmtKind::MutexDestroy` exists in HIR, but no pass that synthesises it was traced; the registry instead self-evicts on the final unlock. | A sema stamp that asks for destruction at scope exit, lowered by `hir_codegen/runtime/synchronized.rs`. |

`axle_task_spawn` raises four refusals, each its own `Refusal` variant raised from `concurrency/carrier/spawn.rs`: the fault handler, the stack, a stack too small, and a destroyed task table.

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| Thunk ABI step 4: `axle_task_spawn_releasing(thunk_ptr, args_ptr, result_kind, result_dtor)` | The door takes five arguments; the fifth is the reclaim function every launch door receives | stale | `crates/4-runtime/axle_runtime/src/concurrency/carrier/spawn.rs`, `axle_task_spawn_releasing` |
| Thunk ABI step 3: call the target, then `axle_spawn_args_free(block, size)` | The block is unpacked and freed before the target runs | wrong | `crates/3-codegen/axle_codegen/src/hir_codegen/concurrency/thunk.rs`, `emit_thunk`; `crates/3-codegen/axle_codegen/src/hir_codegen/concurrency/args_block.rs`, `free_detached` |
| Thunk ABI has no reclaim function | Each argument shape gets an internal `__axle_spawn_reclaim_N` that unpacks, frees and releases the arguments; a refusing door calls it before it raises | missing | `crates/3-codegen/axle_codegen/src/hir_codegen/concurrency/refused_launch.rs`, `LaunchReclaims`; `crates/0-base/axle_common/src/abi/symbol.rs`, `SPAWN_RECLAIM_PREFIX` |
| `ConstructorLaunch::emit` is "malloc + memset + ctor" | The sequence also stamps the RTTI tag (`stamp_tag`) before the constructor call; the raised-edge free is already described below | missing | `crates/3-codegen/axle_codegen/src/hir_codegen/concurrency/thunk.rs`, `ConstructorLaunch::emit` |
| Handed composite results are boxed into the slot | Boxing is guarded by an exception poll, so a raising target's undefined value is never boxed | missing | `crates/3-codegen/axle_codegen/src/hir_codegen/exceptions/post_call_check.rs`, `poll_raised` |
| Transferred argument releases: "object, trait-typed value, array, struct, handle" | `HandedRelease` also has a `String` variant, released by `axle_string_free` | missing | `crates/0-base/axle_hir/src/expr/payloads/concurrency.rs`, `HandedRelease` |
| `is_stdlib_thread` is recognised "by identity, never by its spelling" | The check is membership in `stdlib_classes` and also compares the class name to `Thread`, so it is identity plus name | wrong | `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/concurrency.rs`, `is_stdlib_thread` |
| A `Thread::run` body is not described as special for the carrier pool | Its first statement calls `mark_worker_thread`; a pool booted from a worker reserves row 0 as retired | missing | `crates/4-runtime/axle_runtime/src/concurrency/carrier/registry.rs`, `mark_worker_thread` |
| Diagram: `TaskEntry::Stackful` is filed in the minting carrier's table | When a peer takes the task, the minting table keeps an `OnLoan` marker and the block crosses through the injector | missing | `crates/4-runtime/axle_runtime/src/concurrency/distribute/loan.rs`, `lend`; `crates/4-runtime/axle_runtime/src/concurrency/task/table_write.rs`, `mark_on_loan` |
| Mutex section: "No single-thread elision", every `synchronized` takes the lock | The runtime entries are unconditional, but codegen emits the body alone, with no lock and no cleanup, when sema stamps `MonitorExclusion::Vacuous` (a confined, `Direct` local operand); the page never mentions this elision | missing | `crates/3-codegen/axle_codegen/src/hir_codegen/runtime/synchronized.rs`, `lower_synchronized`; `crates/0-base/axle_hir/src/verdict/monitor.rs`, `MonitorExclusion` |
| "a single-threaded `synchronized` pays the registry lookup" | Only an `Observable` block pays the lookup; a `Vacuous` block pays nothing | contradiction | `.claude/docs/codegen/runtime-interface/synchronized.md`, section "The exclusion may be vacuous" |
| Mutex section lists lock, unlock and destroy, with no refusals | `axle_mutex_unlock` raises `IllegalStateException` on an unknown key (`UnknownLock`) and on a non-holder (`NotLockHolder`) | missing | `crates/4-runtime/axle_runtime/src/concurrency/synchronized/entries.rs`, `axle_mutex_unlock`; `crates/4-runtime/axle_runtime/src/concurrency/refusal.rs`, `Refusal` |
| Thunk ABI shows only the `axle_spawn_args_free` in the thunk | `runtime/modules/memory.md` says the only codegen emission of `axle_spawn_args_free` is the composite unbox; the thunk and the reclaim function also emit it | contradiction | `.claude/docs/runtime/modules/memory.md`, section `concurrency/frame_pool.rs`; `crates/3-codegen/axle_codegen/src/hir_codegen/concurrency/args_block.rs`, `free_detached` |
| `codegen/lowering/concurrency.md` puts `axle_spawn_args_free` in the common tail after the target | The thunk frees the block right after unpacking, before the target runs | contradiction | `.claude/docs/codegen/lowering/concurrency.md`, section `The three thunk bodies`; `crates/3-codegen/axle_codegen/src/hir_codegen/concurrency/thunk.rs`, `emit_thunk` |
