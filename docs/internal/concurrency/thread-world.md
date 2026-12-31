# The stackful backing — `spawn` / `Future<T>`

**What.** `spawn`, the stackful backing of `Future<T>`: the call runs as a task on
a stack the runtime owns. A `spawn` whose body can be a state machine takes the
coroutine backing instead, which holds no stack ([`spawn-backing.md`](spawn-backing.md)).

**Why.** A body that calls blocking code, or recurses deeply, needs a real stack that
it can keep across a suspension.

**How.** The runtime reserves the stack. The task's row lives in the table of the
carrier that minted it, and a peer carrier may run the body.

Three launch forms share the one `HirExprKind::Spawn` node, and `spawn` has two
backings. The stamp on that node picks the runtime door, and the table shows
what each door creates:

| Source form | Stamp (`SpawnRuntime`) | Door | Creates | Handle consumed by |
|---|---|---|---|---|
| `spawn f(args)` | `Task` | `axle_task_spawn_releasing` | a stackful task on a carrier stack | `await t` |
| `spawn f(args)`, `f` a machine that never waits inside a segment | `Coroutine` | `axle_coro_launch` | a state machine with no stack ([`spawn-backing.md`](spawn-backing.md#step-2-the-launch-backing)) | `await t` |
| `Thread::run(f, args…)` | `OsThread` | `axle_thread_spawn` | an OS thread, started at once | `t.join()` |
| `Thread::create(f, args…)` | `OsThreadCreated` | `axle_thread_create` | an OS thread prepared, started by `t.run()` | `t.join()` |

The life of a `spawn` that has a stack, from the launch to the consume:

```text
 spawn f(args)
   │  codegen: axle_spawn_args_alloc, pack args, build the thunk
   ▼
 axle_task_spawn_releasing(thunk, args, result kind, result dtor, reclaim) ─► handle h
   │  TaskEntry::Stackful filed in the minting carrier's table (OnLoan while a peer runs it)
   ▼
 await h  ─► axle_await(h)
   │  on a task's stack : park that task on h, its carrier runs the others
   │  on main / a thread: drive the carrier until h settles
   ▼
 settled: the widened result is narrowed back to T, or a captured
          exception is re-stashed and the post-call poll raises it
```

**Task or thread.**

| | Stackful task | OS thread |
|---|---|---|
| Who owns the stack | the runtime | the platform; the runtime records the handle and waits for the end |
| Where the row lives | the minting carrier's task table (a peer may run the body) | the creating thread's table |
| Migration | at most once, before its first run | none |
| Consuming verb | `await t` (one-shot, E0510) | `t.join()` |
| Peek | `t.isAlive()` (`axle_task_is_alive`); the machine guard is `axle_coro_is_done` | `t.isAlive()` |

`.join()` on a `Future<T>` is E0719. A task keeps its stack while `await t`
suspends it. The peeks are detailed in [`handle-space.md`](handle-space.md).

**The stamp picks the door.** The launches share one `HirExprKind::Spawn` node and
differ only in `SpawnRuntime`. Codegen reads that stamp, never the callee's shape
(CONV-001); see
[`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md).

`axle_runtime::thread` backs `Thread::run` (`axle_thread_spawn`,
`TaskEntry::Thread`) and `Thread::create` (`axle_thread_create`). The stdlib's
`Thread.join` / `Thread.run` natives reach `axle_thread_await` /
`start_created_thread` as Rust calls. Nothing else reaches that module.

`Thread::run` / `Thread::create` are recognised by the class's identity — the
stdlib's synthesised `Thread` (`hir_builder::expr::dispatch::concurrency::is_stdlib_thread`, a
member of `HirProgram::stdlib_classes`) — never by its spelling, so a user class
named `Thread` is an ordinary class and its static `run` an ordinary call.

### Who releases a Thread entry's value

The worker releases it; nothing is transported. `join` yields nothing, so
nothing on the joining side could take ownership of what the entry returned.
The node's `HirSpawn::result` is `SpawnResult::Discarded`.

- **Shapes `SlotDropKind` names.** The analysis `thread_result_release` names
  the release the worker owes, only when the entry is proven to hand its
  caller ownership of the value (a fresh object, an owned `string`, a `Shared`
  strong count).
- **Shapes `SlotDropKind` cannot name.** A `T[]`, a destructor-bearing struct
  or a stdlib handle. `DiscardedRelease::Walked` names them instead, stamped by
  the escape pass. The worker walks the buffer, runs the destructor, or calls the
  handle class's native `__release` (an `i64` registry index, so not a `free` of
  the value).
- **An owned object returned at least partly by handing back an `own`
  parameter.** The entry's caller is the sole owner, but no fresh allocation
  backs every path, so `returns_fresh_alloc` is `false`. `Walked` names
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
- **E0729.** It does not apply to a `Thread` entry's result, which never rides
  the handle slot.

---

## Thunk ABI

The codegen cannot pass structured arguments across the `extern "C"`
boundary directly, so every `spawn fn(args)` emits a private thunk:

```text
1. axle_spawn_args_alloc(sizeof_ArgsStruct)   → heap block
2. store each argument into the block
3. emit __axle_spawn_thunk_N(ptr *mut u8) → i64:
     - unpack args from the block, then free the block (axle_spawn_args_free)
     - call the target fn
     - return widened result
4. axle_task_spawn_releasing(thunk_ptr, args_ptr, result_kind, result_dtor, reclaim) → i64 handle
```

The fifth argument of the door is the reclaim function: an internal
`__axle_spawn_reclaim_N` per argument shape (`spawn_reclaim_name` in
`axle_common::abi::symbol`), which unpacks, frees and releases the arguments.
A door that refuses the task calls it before it raises, so a refused launch
leaks no argument block.

**The thunk body depends on the target shape**, read off the spawned call in
`resolve_target` (`axle_codegen_lowering/src/concurrency/launch/spawn.rs`). This
is the one place a spawn's shape is unpacked; the door comes from the stamp.

| Target | The thunk does |
|---|---|
| `Function` | a plain call |
| `Constructor` | `ConstructorLaunch::emit`: malloc, memset, RTTI tag, ctor |
| `MachineOnAStack` | a machine that waits inside a segment: builds and registers its frame on the task's own stack, then `axle_coro_await`s it |

For `MachineOnAStack`, building on the task's stack means the carrier's task table
and reactor are the ones used.

**`HirSpawn::result` says what happens to the value:**

| Stamp | Used by | Effect |
|---|---|---|
| `SpawnResult::Handed` | every `spawn` | the value rides the slot |
| `SpawnResult::Discarded` | a `Thread` entry | released on the worker (`concurrency/launch/discard.rs`); the slot answers `0` |

**Widening to `i64`** (`widen_value_to_i64` in `thunk.rs`), narrowed back on
`await` (`narrow_i64_to_hir_type` in `await_op.rs`):

| Type | How it rides |
|---|---|
| `bool`, `char` | zero-extended |
| `i8`, `i16`, `i32` | sign-extended |
| floats | bitcast through `f64` |
| pointers | ptrtoint |
| tuple, struct, static array | boxed into a heap block, unboxed and freed on `await`; boxed only behind an exception poll, so a raising target's undefined value never is |
| stdlib handle class | unchanged: it already is the `i64` registry handle, bare or inside `HeapOwned` / `HeapShared` / `Borrow` / `ArenaRef` |

The `MachineOnAStack` kind skips the widen: `axle_coro_await` already hands back
the widened `i64`.

See [`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md)
for the LLVM IR shape.

**A throwing constructor frees its object.** For `spawn new Class(…)`,
`ConstructorLaunch::emit`
(`axle_codegen_lowering/src/concurrency/launch/constructor_launch.rs`):

1. mallocs the receiver `self_ptr`, stamps its RTTI tag and calls the ctor;
2. if the ctor may throw, polls for the exception, and the raised edge frees
   `self_ptr`.

Without that free nothing reaches the object: the `HeapOwned(User)` result rides
the slot as a plain pointer and the consumer's poll drops the handle unread.

---

## Runtime — `axle_runtime::thread`

| Symbol | Role |
|---|---|
| `axle_thread_spawn(fn, arg, reclaim) → i64` | launch an OS thread ([below](#thread-launch-and-join)) |
| `axle_thread_create(fn, arg, reclaim) → i64` | prepare a thread for `run()` ([below](#thread-launch-and-join)) |
| `axle_thread_await(handle) → i64` | the `Thread.join` native ([below](#thread-launch-and-join)) |
| `axle_task_is_alive(handle) → bool` | the non-consuming peek behind `t.isAlive()` ([below](#what-isalive-answers)) |
| `axle_spawn_args_alloc(size) → ptr` | allocate args block via `frame_pool` |
| `axle_spawn_args_free(ptr, size)` | return the block to `frame_pool` |

### Thread launch and join

- **`axle_thread_spawn`** registers `TaskEntry::Thread` in **this** thread's
  table (the `SpawnRuntime::OsThread` stamp). It latches `THREADS_SPAWNED` before
  the launch. A platform refusal raises `IllegalStateException`, answers `0`, and
  withdraws the latch when no thread was ever announced.
- **`axle_thread_create`** (the `OsThreadCreated` stamp) files the entry and its
  argument block under a fresh handle in the table's `unstarted_threads`, not as
  a `TaskEntry`: nothing advances or consumes an unstarted thread.
  - `run()` (`start_created_thread`) takes it out and launches it under the same
    handle.
  - A second `run()`, or a `join()` before `run()`, raises `IllegalStateException`.
  - A thread dropped unstarted gives its arguments back
    ([below](#a-thread-nobody-joins)).
- **`axle_thread_await`** is called as a Rust function (codegen emits no call to
  it). It joins the OS thread, consumes the entry and re-stashes any exception the
  worker captured.
  - The wait is a registered wait on the body's finish state: a task parks on it,
    a frame drives its loop on its inbox. The end wakes it (no polling) and
    nudges the filing thread's inbox.
  - The state is `ThreadHandle` in `thread_finish`: a body's first filer is
    counted on and a second is refused, so the end uncounts the one counted.

### What `isAlive` answers

`true` while the handle has not settled:

| Entry | Alive while |
|---|---|
| thread | `!jh.is_finished()` |
| stackful or coroutine | registered |
| timer | unexpired |
| IO, offload, handoff | pending |
| lent task | until its peer has posted the result to this thread's inbox (read there, since a peek runs no step to file it) |
| handle this table lacks | only if it names the task this carrier is running |

It records nothing. The machine's re-entry guard, `axle_coro_is_done`, does.

### The doors lowered code reaches

- `spawn` / `await` reach `axle_task_spawn_releasing`
  (`concurrency/carrier/spawn.rs`, which also takes the release of a result
  nobody consumes) and `axle_await` (`concurrency/carrier/drive.rs`).
- `Thread::run` reaches `axle_thread_spawn` through the same lowering and a
  different stamp.
- The worker closure calls `mark_worker_thread` first, so a pool booted from
  inside a `Thread::run` body reserves row 0 as retired.

`axle_task_spawn` (and `axle_task_spawn_releasing`, which shares its body)
raises `IllegalStateException` on four refusals, each its own `Refusal` variant (`concurrency/refusal.rs`): the
platform refusing the fault handler a task stack needs, refusing the stack, a
stack too small for the first frame, or a task table being destroyed. Codegen
polls the exception slot right after the call (`concurrency/launch/spawn.rs`), so the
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

Every block is aligned to `axle_common::limits::ALLOCATION_ALIGN`, the
guarantee of every allocating tier, so a frame member as wide as a SIMD vector
is not placed on a narrower boundary than codegen may assume.

`frame_pool` is also used for coroutine frames.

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
(`crates/3-codegen/axle_codegen_lowering/src/stmt/synchronized.rs`) with a
per-key **re-entrant** mutex owned by the running task. A contended entry parks
the task and hands its carrier to the next one; a plain frame drives its loop.

| Symbol | Role |
|---|---|
| `axle_mutex_lock(lock_ptr)` | acquire, keyed by treating `lock_ptr` as an opaque `usize` |
| `axle_mutex_unlock(lock_ptr)` | release; raises `IllegalStateException` on an unknown key (`UnknownLock`) or on a caller that does not hold the lock (`NotLockHolder`) |

**No single-thread elision on the registry.** A `synchronized` block whose
operand is a confined local is proved unobservable and lowers to its body alone
(`MonitorExclusion::Vacuous`, see
[`../codegen/runtime-interface/synchronized.md`](../codegen/runtime-interface/synchronized.md)).
Every other block registers a real per-key entry, so the mutex provides genuine
mutual exclusion there, single-threaded programs included. An
elision keyed on a global `threads_spawned()` snapshot is **not** sound: a
`spawn` inside the held block flips the flag mid-critical-section, so a peer
thread joining on the same key sees no registered entry and "acquires" a fresh
uncontended mutex — lost updates. An elision keyed on contention rather than
on that snapshot does not exist, so a non-vacuous single-threaded `synchronized`
pays the registry lookup.

### Sharded registry

The `HashMap<usize, Entry>` registry is split into `MUTEX_SHARD_COUNT`
(16) independent `Mutex<Shard>` shards, each holding a map of its keys, indexed by a
multiplicative (Fibonacci) hash of the key so two threads
registering/evicting *distinct* lock objects never serialise behind one
global registry lock. Each key lives in exactly one shard for its entire
lifetime, so the per-key semantics — re-entrance, `refs` liveness eviction —
are those of a single map.

---

## A thread nobody joins

`Thread` declares `__release`, so the compiler gives its handle back where the last name of
it dies, as for any handle class (`CloseStdlibHandle`). The runtime side is
`give_up_thread`
([`give_up.rs`](/crates/4-runtime/axle_runtime/src/concurrency/thread/give_up.rs)):

```text
 Thread::run    ─► row in the table ──┬─ join()  ─► result taken, row gone
                                      └─ give up ─► row gone, the thread runs on, detached
 Thread::create ─► unstarted thread ──┬─ run()   ─► a row, as above
                                      └─ give up ─► its arguments are released
```

| The handle names | Giving it up |
|---|---|
| a running thread | drops the platform handle, which detaches the thread |
| a thread never started | calls the launch's own reclaim: each argument is released, then the block is freed |
| a thread already joined, or one of another table | nothing |

The reclaim runs once the table's borrow is over: the destructor of an argument may enter
the runtime. `Thread::create(f, x);` written as a statement has no name, so
`own_arg_temps` gives it one in a block of its own and the handle is given up at once.

## See also

- [`handle-space.md`](handle-space.md) — `TaskEntry::Stackful` in the shared table
- [`spawn-backing.md`](spawn-backing.md) — which `spawn` takes the stack
- [`coroutine-lifecycle.md`](coroutine-lifecycle.md) — the frame path of a coroutine
- [`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md) — thunk IR
- [`../sema/checks/range-and-double-await.md`](../sema/checks/range-and-double-await.md) — E0510
- [`../codegen/runtime-interface/synchronized.md`](../codegen/runtime-interface/synchronized.md) — `synchronized` block lowering
- `crates/4-runtime/axle_runtime/src/concurrency/synchronized/` — `entries.rs` (`axle_mutex_lock`/`_unlock`) and `registry.rs` (the sharded registry)

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| The exception of a detached thread | the outcome of a thread that throws after its handle was given up stays with nobody, and the exception object leaks | the finish of `thread_finish`, once it knows nobody will join |


