# Native thread — `Thread`, the OS-thread class

Status: **built, except the abandon door** (re-checked against the tree after
the stackful-task work landed). The launch stamp, the class, the runtime entries
and the samples are all in the tree — see *What ships today* below. The one
piece of this design that is still only a design is the release of an un-joined
handle: `class Thread` declares no `__release` and there is no symbol for it to
call, which is the ledger's `§130` (`.claude/roadmap/features.md`). The surface
also grew a second launch, `Thread::create(f, args…)` then `t.run()`
(`SpawnRuntime::OsThreadCreated`, `axle_thread_create`), which this page does
not discuss. Everything else on this page describes code, not a plan.

`Thread` is the concurrency unit that owns a **platform thread** rather than a
share of the carrier pool. A `spawn`ed task runs on whichever carrier of the
pool takes it, and an `async fn`'s future on the carrier that drives it; neither
has a thread of its own, so a program that needs a core no other work shares —
or a blocking call that must not stall a carrier — reaches for a `Thread`.

## What ships today

| Half | Where | State |
|---|---|---|
| The launch runtime stamp | `SpawnRuntime` + `HirSpawn.runtime` (`crates/0-base/axle_hir/src/expr/payloads.rs:648`, `:716`) | built |
| Its single writer | `hir_builder` expression dispatch, at construction (`HirSpawn::launch`) | built |
| Its reader | `hir_codegen::concurrency::spawn.rs:133` — `spawn_door`, an exhaustive `match` on the enum picking the runtime symbol | built |
| The class | `class Thread` in `std/concurrent` (`crates/5-stdlib/axle_stdlib/axle/concurrent/concurrent.axle:54`) | built |
| The runtime entries | `axle_thread_spawn` (`crates/4-runtime/axle_runtime/src/concurrency/thread/os_pair.rs:44`), `axle_thread_create` (`:64`), `axle_thread_await` (`:175`, reached by the stdlib's `Thread.join` native), `axle_task_is_alive` | built |
| The platform seam | `crates/4-runtime/axle_runtime/src/concurrency/thread/os_thread.rs`, with `os_sys_unix.rs` / `os_sys_windows.rs` | built |
| The corpus | `thread_run_two_bodies_rendezvous`, `thread_is_alive_peek`, `thread_join_twice_throws`, `thread_throw_reraised_at_join`, `atomic_across_threads`, `synchronized_shared_counter_threads`, `torture_threads_and_shared_state` under `tests/samples/compile_pass/concurrency/`; `await_on_thread` holds the refusal | built |
| **The abandon door** | no `__release` on the class, no symbol behind one | **not built — `§130`** |

The two `compile_fail` samples this page once said the change must delete are
gone: `os_thread_class_is_gone.axle` no longer exists.
`thread_pool_executor_is_gone.axle` does, and still holds — the executor was a
*different* removal, and `Thread::run` did not bring it back.

## The two handles

The delivered model is **two handles**, not three. `spawn f(args)` and a call to
an `async fn` both mint the one language-side handle, `Future<T>`, whose one
consumption verb is `await`; the backing behind it (a pooled stackful task or a
coroutine on the event loop) is a *runtime* fact the compiler does not carry.
`Thread` is the second handle and is reached only by `Thread::run(entry, args…)`.

| Handle | Mint | Consume | Backing | Runs on |
|---|---|---|---|---|
| `Future<T>` | `spawn f(args)`, or calling an `async fn` | `await f`, `f.timeout(ms)` | `TaskEntry::Stackful` or `TaskEntry::Coro` — decided at the runtime door | the minting carrier, or a peer |
| **`Thread`** | **`Thread::run(f, args…)`** | **`t.join()`, `t.isAlive()`** | **`TaskEntry::Thread`** | **an OS thread the runtime creates (`axle_thread_*`)** |

An earlier revision of this page drew three rows and gave `spawn` a
`Task<T>` handle with `t.join()`. That handle does not exist: `join` belongs to
`Thread`, and a `Future<T>` is consumed by `await`. A `spawn`ed future and an
awaited coroutine are indistinguishable to the type system, which is exactly
what lets one `axle_await` door serve both.

What makes `Thread` a different tool is not its API — `join` and `isAlive` read
like a consumption and a peek — but three decisions the two handles do *not*
share: the **stack** is the platform's own, the **entry contract** is a named
function rather than a closure, and the thread is **not reusable and not
cancellable**. Those are the decisions this page pins down.

---

## The fact table

One row per fact the launch introduces. A row with no writer is incomplete; a
row with two writers is a bug.

| Fact | Carrier | Single writer | Window | Freeze | Readers |
|---|---|---|---|---|---|
| Which runtime a launch reaches (`Task` or `OsThread`) | `SpawnRuntime`, a field of the `HirSpawn` payload that `HirExprKind::Spawn` carries | `hir_builder` expression dispatch, at construction | HIR construction, per launch node | travels with the node | codegen `hir_codegen::concurrency::spawn_expr` — picks the runtime symbol |
| A class reachable from a launch is shared across OS threads, so its refcount is atomic | the per-node refcount-atomicity stamp + the program-level thread-local class set | `hir_analyses::thread_locality`, **unchanged** — it must merely be reached | the analysis pass, before codegen | the pass output | codegen `alloc::refcount` |
| The `Thread` value is an `i64` *task-table key* holding a `TaskEntry::Thread`, not a slot in the stdlib handle registry | the runtime's per-thread task table | the runtime, inside `axle_thread_spawn` | the launch call | runtime, not compile time | `axle_thread_await`, `axle_task_is_alive` |
| ~~The abandon door — release detaches an un-joined thread~~ | ~~the `THREAD_ABANDON` symbol, reached by the class's `__release` shim~~ | **no writer: the row is unbuilt (`§130`)** | — | — | — |
| The launch's argument block crosses to the worker and is freed there | none on the HIR — the thunk ABI carries it | codegen allocates at the launch, the synthesised thunk frees | thunk synthesis and the call | — | the runtime |
| The stack belongs to the platform, not to the carrier's pool | none on the HIR | `os_thread::spawn_then` | — | — | none |
| A new thread's arena is that thread's own | the thread-local arena globals (`ARENA_CURSOR`, `ARENA_CHUNK_BASE`, `ARENA_CHUNK_END`, …) | the runtime, lazily, per OS thread | the thread's first arena allocation | — | codegen `alloc::arena_inline` |

---

## Placement: on the node, never in an id-keyed side table

The one fact that is genuinely new is the **launch runtime**, and it travels
**on the node** — a field of the named `HirSpawn` payload
(`crates/0-base/axle_hir/src/expr/payloads.rs:716`), read by an exhaustive
`match` in codegen (`spawn.rs:133-148`), so a fourth runtime breaks compilation
until it is handled (CONV-003).

The reason is the one that decides every such call: `inline_trivial` splices a
callee body into a call site and generic instantiation copies a template body,
and both **renumber what they copy**. A payload field is copied with its node; a
`HirNodeId`-keyed entry is not. A lost entry here would read as "this launch is
a task" on a launch that should have been an OS thread — the node would then
start its work on the carrier, which compiles, runs, and silently answers
"no parallelism". The field's own doc states the same argument
(`payloads.rs:638-646`), which is why it is a field and not a side table.

`SpawnRuntime` is a total enum, so the codegen reader is exhaustive. The
default — what a node built without the stamp, or deserialised from a stdlib
blob that predates the field, reads as — is `Task`: the shape `spawn` builds,
and the shape the stdlib's own spawns must keep. It needs `#[serde(default)]`
for exactly that reason.

### The await node carries no runtime, and cannot

An earlier revision of this page designed a matching `AwaitRuntime` on the await
node, in the shape `HirAwait` was said to already have one. **That field does
not exist and is not buildable here.** `HirAwait`
(`crates/0-base/axle_hir/src/expr/payloads.rs:854`) carries `future` and
`unwind`, nothing else, and its doc states the reason: both execution backings
share the single `Future<T>` handle *type*, so sema cannot know which one minted
the entry. The backing is decided at the runtime door, which reads the entry's
own kind (`TaskEntry`), and the single `axle_await` call dispatches on that.

A static `AwaitRuntime` would therefore be a second writer for a fact the
runtime already owns — the drift this table exists to prevent, in the direction
that costs the most: a wrongly-stamped await on a task handle. The one-handle
model is what makes the door the right owner, and it is the design's own
correction rather than a shortcut.

Two further facts are deliberately **not** duplicated onto the node, because a
carrier for them already exists and a second one would be the same drift:

- **Thread locality** stays in `thread_locality`'s output, keyed by `TypeId`.
  A class id is stable across the subtree copies that break an id-keyed map, so
  this carrier has none of the hazard above, and the analysis already reads
  every `Spawn` node (`crates/2-sema/axle_sema/src/hir_analyses/memory/thread_locality/seed.rs:124`).
- **The release of the handle** would ride `stdlib_handle_teardowns`, keyed by
  the class `TypeId` and frozen by synthesis. `drop_insertion` already stamps
  exactly one `__release` call at the owning scope exit for every class in that
  table, so a class gets its teardown stamped by declaring the shape, not by a
  new mechanism. **`Thread` is the one handle class that declares no
  `__release`**, and the consequence is `§130`.

---

## Mutation map

| Stage | Owner | What it does |
|---|---|---|
| HIR construction | `hir_builder` (`&mut HirProgram`) | Builds `HirSpawn::launch(call, SpawnRuntime::OsThread)` when the call names `Thread::run` (`OsThreadCreated` for `Thread::create`), `HirSpawn::task(call)` otherwise. Writes the field once, at the node's creation. |
| Stdlib synthesis | the stdlib-class circuit | Reads a declared `handle : i64` + `__release` and adds the class to `stdlib_handle_classes`, its release to `stdlib_handle_teardowns` (`crates/2-sema/axle_sema/src/hir_builder/stdlib_class/synthesize.rs:331`). `Thread` reaches the first half and not the second. |
| Analyses | `hir_analyses::thread_locality` | Borrows the program immutably, walks the launch nodes it already walks, writes its own output. Its `Optimise` verdict holds: the un-run default is atomic, so a missing run costs speed and never correctness. |
| `drop_insertion` | the pass, over frozen tables | Reads `stdlib_handle_teardowns` and stamps one `__release` at the owning scope exit; removes the release when the handle is moved out, returned, or stored — the existing handle-class rules, unchanged. |
| Codegen | `hir_codegen`, `&HirProgram` immutably | `spawn_expr` reads `runtime` and declares either runtime symbol. It derives nothing. |
| Runtime | the four staticlibs | Mints the key, files the entry, joins or detaches, captures and re-stashes an exception, frees the worker's per-thread scratch. |

`ModuleCg::freeze` and the id tables are not on this path: the launch declares a
*runtime function*, which is a declaration in the LLVM module, not an id-indexed
table entry. Nothing is pushed into `HirProgram`'s function or type vectors by
this change, so the append-only door (CONV-027) is not exercised.

---

## The launch: a named function, plus an argument block

### The entry contract, and where the closure wall is

`Thread::run(f, args…)` takes a **named function or static method** `f`, not a
value. The runtime's own signature is
`axle_thread_spawn(f: extern "C" fn(*mut u8) -> i64, arg: *mut u8) -> i64`
(`crates/4-runtime/axle_runtime/src/concurrency/thread/os_pair.rs:44`): one word of
code and one word of context. That is the whole contract, and it settles what
may cross.

The wall an Axle closure meets is real and it is at the ABI, then restated in
sema:

- An Axle function value is the fat `{ code, env }` pair; a C callback is one
  word invoked with exactly the declared parameters. A capture has an
  environment and there is nowhere to put it, so naming a function *value*
  rather than a function is refused by **E0748**
  (`crates/2-sema/axle_sema/src/error/code.rs:542`).
- A closure literal written inline at the launch is refused earlier, by the
  launch-shape check that admits only a free function, a method, or a
  constructor — **E0713** (`crates/2-sema/axle_sema/src/error/code.rs:380`).
- A *capturing* closure flowing into the launch is **E0734**
  (`crates/2-sema/axle_sema/src/error/code.rs:460`).

The precise reading: capture is the irreducible ABI part; the refusal of a
*non-capturing* lambda — which could be one word — is sema's policy, kept so
the rule is stated once in terms of a property (does this value carry an
environment?) rather than in terms of a spelling. A **non-capturing named
function**, and a **static method reached by name**, cross with no diagnostic.
That is what `Thread::run` offers, and it is enough for the shape a thread
actually wants: an entry plus the values it should see.

The context pointer is therefore **not** a closure environment. It is the
argument block, and capture is expressed the ordinary way — by putting the
values in the launch's arguments.

### Who owns the block

Codegen allocates the block at the launch (`axle_spawn_args_alloc`,
`crates/0-base/axle_common/src/abi/symbol.rs:491`), packs the widened arguments
into it, and hands the pointer as the context. The synthesised thunk unpacks
the arguments, calls the target, frees the block
(`axle_spawn_args_free`, `crates/0-base/axle_common/src/abi/symbol.rs:494`),
and widens the result to the `i64` the runtime carries. The block is allocated
on the minting thread and freed on the worker. The recycling pool behind it
(`frame_pool`) is keyed by the freeing thread, so a block that crosses parks in
the worker's pool — one allocator and one layout behind every pool make that
sound — and returns to the allocator at the worker's teardown.
Ownership is single: minted once, freed once, and no other holder exists between
the two points.

**On the one failing path the block leaks, deliberately.** When the platform
refuses the thread, `axle_thread_spawn` raises and returns 0
(`crates/4-runtime/axle_runtime/src/concurrency/thread/os_pair.rs:34` documents
the arm; the code is at `:113-122`). It cannot free the block, because the block's
*size* lives in the thunk that never ran, and `axle_spawn_args_free` needs it:
the choice is a leak of one block on a path the process is already failing on,
against a free of the wrong length. The leak is the conservative direction. Two
things carry over from the task world unchanged: the `THREADS_SPAWNED` latch is
withdrawn before the raise, so a program that catches and stays single-threaded
does not pay the locked path for a thread that never ran; and codegen's
post-call unwind check
(`crates/3-codegen/axle_codegen/src/hir_codegen/concurrency/spawn.rs:124`)
delivers the raise to the enclosing `catch`.

---

## The stack

A `Thread` gets the **platform's** stack, not a slot in the carrier's pool.
The platform seam requests a fixed reservation the OS grows on demand
(`STACK_BYTES`, `crates/4-runtime/axle_runtime/src/concurrency/thread/os_thread.rs:228`),
and on Windows passes `STACK_SIZE_PARAM_IS_A_RESERVATION` so the figure is a
reservation rather than a commit
(`crates/4-runtime/axle_runtime/src/concurrency/thread/os_sys_windows.rs:30`).

This is the decision that keeps the two handles distinct, and it is worth
stating as a negative: a `Thread` does **not** take a block out of the carrier's
`StackPool`, does not register in it, does not become a `TaskControlBlock`, and
does not arm the task fault resolver. It is an OS thread with an OS stack, and
the carrier's loop never learns it exists. The cost is that a thread is
expensive where a task is cheap; the purchase is that a deep call chain and a
blocking syscall are both things a thread can afford and a pooled task cannot.

The stack is not tunable from Axle. There is no `stack` parameter on the seam,
and every thread carries the same name — `WORKER_THREAD_NAME`, one name for all
of them (`crates/4-runtime/axle_runtime/src/concurrency/thread/os_pair.rs:21`) — so
a debugger or a profiler cannot tell one `Thread` from another. A name and a
stack size are surface parameters that do not exist on the seam; their absence
takes no decision away from the mechanism.

---

## The handle

`Thread` is a stdlib handle class in `std/concurrent`, in the shape every other
one there has: a single `handle : i64` and `pub extern "C" fn` methods
(`crates/5-stdlib/axle_stdlib/axle/concurrent/concurrent.axle:54`). The class
value *is* that one word — and that word is a **task-table key**, not a slot in
the stdlib handle registry the other classes hand back.

| Moment | What happens | Where |
|---|---|---|
| Mint | `axle_thread_spawn` takes a fresh key from the process-global counter, announces multi-threading, starts the thread, files `TaskEntry::Thread` | `thread/os_pair.rs:44` |
| Wait | `join()` removes the entry, waits for the body's end (a task parks), and joins; the joiner re-stashes any exception the worker captured | `axle_thread_await`, `thread/os_pair.rs:175` |
| Peek | `isAlive()` reads the published flag — a load, never a syscall, and never consuming | `axle_task_is_alive` |
| Abandon | — | **not built: `§130`** |

`Thread` is **one-shot**. The entry is removed by its first consumption, and a
second `join`, or a join from a thread that did not mint it, finds an absent key
and is refused with `IllegalStateException` — the loud arm, never a fabricated
0 (`crates/4-runtime/axle_runtime/src/concurrency/thread/os_pair.rs:217`). The
linear-use analysis behind **E0510** is *not* extended to the class, and the
reason is a property of the fact rather than a shortcut: E0510's writer keys on
the built-in handle *types*, and a class handle is a user `TypeId`; extending it
would need a new per-class fact whose only consumer would be this single class.
The refusal lives at the runtime, where the entry's absence already is the fact
— one carrier, one writer, no second mechanism for one consumer. Should a
second one-shot handle class ever land, that per-class fact earns its place and
E0510 takes it.

### The abandon door, and why it is still open

Dropping a `Thread` **detaches** in intent, and the class doc promises exactly
that: "dropping the handle detaches the thread — its work still happens, only
the ability to wait for it is gone". The word is right and the mechanism is
absent. What the drop *does* today is nothing at all: a `Thread` binding that
dies without `join()` keeps its `TaskEntry::Thread(ThreadHandle<ThreadOutcome>)`
— hence the `ThreadHandle` and its table row — for the life of the process,
so a program that detaches in a loop grows without bound.

The reason is that a slot in the *handle registry* is not what has to be given
back here. The other handle classes' `__release` shims call the generic
`handles::release::<T>`, which is a `Box::from_raw`; on a task-table *key* that
is undefined behaviour rather than a release. Closing the gap therefore needs
**one new runtime symbol** — an abandon counterpart to `AWAIT` that removes the
entry if it is here, dropping the `ThreadHandle` (whose drop detaches, as the
platform `JoinHandle`'s `Drop` does,
`crates/4-runtime/axle_runtime/src/concurrency/thread/os_thread.rs:95`), and is a
no-op when the key is absent. The catalogued `axle_thread_*` family is
`THREAD_SPAWN` (`crates/0-base/axle_common/src/abi/symbol.rs:381`) and
`THREAD_CREATE` (`:385`), beside `TASK_IS_ALIVE` (`:394`); `axle_thread_await`
is not a codegen symbol at all — the stdlib's `Thread.join` native calls it as
a Rust function. None of them abandons.

That work is the ledger's `§130`, which carries the decision still open — an
explicit `THREAD_ABANDON`, or the deliberate acceptance that a detached
thread's slot is the cost of a thread that is still running. What is not
defensible is the present state: the doc promises a detach, the code leaks, and
one of the two is lying. Until then, a program that wants the slot back must
`join()`.

Dropping a `Thread` therefore neither joins nor cancels. A thread whose handle
is gone is still running and its work still happens; what is gone is the ability
to wait for it. That is a deliberate choice, and the honest one: the alternative
on a scope exit would be an implicit blocking join at an arbitrary point, which
is a hang the author never wrote.

---

## What may be shared, and how sema learns it

The answer is unchanged from `spawn`, and that is the point: a `Thread` launch
lowers to the same `HirExprKind::Spawn` node, so the analysis
[`hir_analyses::thread_locality`](../../../../crates/2-sema/axle_sema/src/hir_analyses/memory/thread_locality/mod.rs)
reaches it with **no new seed**. Its seeds are the launch sites, every
body-less `extern "C"` signature (a channel it cannot see through), and the
class-field-graph closure
(`crates/2-sema/axle_sema/src/hir_analyses/memory/thread_locality/seed.rs`). A
class seeded escaping keeps an **atomic** refcount; one that is not may take the
non-atomic count.

State the polarity, because it is the whole risk: **over-seeding keeps a class
atomic, which costs refcount traffic and nothing else; under-seeding lets a
count shared by two OS threads be non-atomic, which tears, and a torn count is a
double free or a leak with no diagnostic.** The un-run default is the safe side.
The one hole the seeds leave is a class reachable from both threads *only*
through a **global** — the seeds read signatures and field edges, not globals —
and it is the same hole the pooled-task world has. It matters as much there:
a `spawn`ed task runs on a peer carrier, a second OS thread, so it can tear a
count exactly as a `Thread` can.

Two invariants must hold for this row to stay true:

- A `Thread` launch **must** lower to the node the seed walks. If the launch
  ever becomes its own HIR variant, the seed gains a site or the row is false.
- The seed may **not** be tightened to the OS-thread launches: a pooled task is
  published to a peer carrier, so it crosses a thread like a `Thread` does.
  Every `SpawnRuntime` variant is a seed.

---

## Composition

**With `Future<T>`.** A handle is a key into a *thread-local* table, and the key
counter is global only so two tables cannot mint the same value. A `Thread`'s
key therefore does not travel: the thread that mints it is the thread that joins
it. A `Thread` cannot consume a `Future<T>` minted elsewhere, and a task body
cannot join a `Thread` minted by its caller — the handles are in different
tables, and each miss is an absent key, refused rather than aliased. This is the
same non-migration property the task world has, seen from the other side, and it
is a limit rather than a defect: the composition that works is one thread
fanning out to threads and joining them where it stands. The pairing is what
`thread_run_two_bodies_rendezvous.axle` exercises — two `Thread`s that cannot
finish unless both are running at once, which is also the only sample that can
tell real parallelism from a launch that quietly fell back onto the pool.

**With `synchronized` / `ReentrantLock`.** Both runtime locks key their owner on
`wait::Holder` (`crates/4-runtime/axle_runtime/src/concurrency/wait/holder.rs`):
the running task's handle inside a task, and outside one the thread's frame,
by `current_tid()`
(`crates/4-runtime/axle_runtime/src/concurrency/sync/platform/thread_id.rs:34`).
A `Thread` body that is not inside a task is a `Frame` holder, so a native
`Thread` is a first-class lock owner: two `Thread`s contend on `lock()` exactly
as the mutual exclusion promises, and re-entry is per thread, which is the
semantics the class announces. Two tasks of one carrier are two `Task` holders,
so they exclude each other too — the question
[`blocking-wait.md`](blocking-wait.md) argued, now built.

**With the arena.** The arena's state is five thread-local globals
(`crates/3-codegen/axle_codegen/src/hir_codegen/alloc/arena_inline.rs:12`), so
a freshly created OS thread starts with its own arena and needs no swap. A
stackful task carries its own arena slot and trades it at every switch
(`crate::arena::slot`); a `Thread` body is not a task, so the thread's own TLS
*is* its arena.
An arena allocation inside the thread's body is paid by that thread and reset at
its own frame exits. The rule that an arena value must not outlive the frame
that allocated it is unchanged and applies with more force, not less: the
far-side arena dies with the thread, and nothing on the joining thread may hold
a pointer into it.

---

## Diagnostics

The launch reuses the codes that name the *shapes* it shares with `spawn`,
because a not-a-named-function, a capture, and a non-portable payload are the
same shapes regardless of which runtime the node reaches. No new `E0xxx` is
taken: the range has room, but a new code here would be a second name for a
diagnosis that already has one, and the id is the one thing a code cannot share.

| Misuse | Code | Kind |
|---|---|---|
| The entry is not a named function / method / constructor | E0713 | static |
| The entry is a capturing closure | E0734 | static |
| The entry is a function *value* (carries an environment) | E0748 | static |
| The launch arguments are not a shape the thunk can pack | E0710 / E0711 / E0712 | static |
| The entry's result cannot ride the `i64` handle ABI | E0729 | static |
| The consumption verb belongs to the other world | E0719 | static |
| A second `join`, or a join on a foreign key | — | runtime raise (`IllegalStateException`) |
| The platform refuses to create the thread | — | runtime raise, latch withdrawn, block leaked |

A `throw` inside the thread body is not a diagnostic at all: it is **data**. The
worker captures the armed exception at the last point the slot is readable,
returns it through the runtime, and the joiner re-stashes it, so the `catch`
around `join()` fires as if the body had thrown there. A Rust panic inside the
worker is likewise translated rather than fatal: the platform entry point is
wrapped so the unwind cannot cross it
(`crates/4-runtime/axle_runtime/src/concurrency/thread/os_thread.rs:198`), the outcome
is never published, and `join()` raises instead of handing back a value that was
never computed.

---

## Limits, stated plainly

- **No cancellation.** There is no stop door. A thread running an unbounded loop
  or blocked in a syscall cannot be interrupted; the only way out is to join it
  and wait. This is the honest state of the primitive rather than an unfinished
  one — safe cancellation of a native thread is the platform's problem and it
  has no answer that preserves the thread's own invariants.
- **No affinity and no priority.** The seam exposes neither a name nor a stack
  size, and nothing else. A `Thread` buys true parallelism — a second core
  executing at the same instant — and *not* pinning or scheduling priority,
  which a program that wants to keep cache-local work on a core would also want.
- **A stack overflow is a crash, not a diagnostic.** The named overflow
  abandon is armed per *task* by the carrier, and a native thread has no
  reservation in that registry, so a body that exhausts its stack takes the
  process down through the platform's own guard page. The depth a thread can
  afford is the platform's limit, not a number this compiler chooses.
- **`Thread` produces no value.** `join()` returns `void`: the launch is the
  Runnable shape, and a concurrent unit whose result you want is a `Future<T>`.
  An entry may still return a value; it is discarded on the worker
  (`SpawnResult::Discarded`), released there when the entry made it
  (`hir_analyses::thread_result_release`). The runtime carries an `i64` through
  the join, so a scalar entry would transport, but a `Thread` that returned one
  would blur the boundary the two handles draw.
- **The latch is process-global.** The first `Thread` — or the first `spawn`,
  which boots the carrier pool — flips `THREADS_SPAWNED`,
  and from then on every collection-handle access in every thread takes the
  locked path. A program that opens one thread at startup pays that for the rest
  of the process, including the parts that never touch it.
- **A dropped thread detaches in intent and leaks in fact.** Drop gives up the
  ability to wait; the slot is not given back — `§130`.

---

## See also

- [`concurrency.md`](../../../docs/runtime/modules/concurrency.md) — the
  runtime's own account of the carriers, the task table, and the four archives
- [`blocking-wait.md`](blocking-wait.md) — what a wait does to the carrier, and
  what owns a lock
- [`../../rules/CONVENTIONS.md`](../../../rules/CONVENTIONS.md) — CONV-001 (the
  stamp is read, never re-derived) and CONV-003 (an exhaustive dispatcher)
- [`../../../roadmap/features.md`](../../../roadmap/features.md) — `§130`, the
  open abandon door
