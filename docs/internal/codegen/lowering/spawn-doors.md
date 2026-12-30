# Spawn doors — which runtime entry a launch takes, and what a refused launch gives back

**What.** The runtime door a `spawn`, a `Thread::run` or a `Thread::create` calls, how the door is chosen from the node's stamp, and what the frame does when the door refuses.

**Why.** Two doors look alike at the call site and differ in what they park and what they release. A launch that reaches the wrong door compiles, links and runs, so the choice is read off the stamp and never off the node's shape.

**How.** `SpawnDoor::of` maps the stamped `SpawnRuntime` to one of three entries, or to the machine door for a spawn that needs no stack. Each door that can refuse a launch is followed by an unwind poll, and a refusal calls a reclaim function before it raises.

## In the code

Files are under `crates/3-codegen/axle_codegen_lowering/src/concurrency/`.

| Step | File | Entry point |
|---|---|---|
| Lower the `HirExprKind::Spawn` node | `launch/spawn.rs` | `spawn_expr`, `resolve_target` |
| Pick the door | `launch/spawn_door.rs` | `SpawnDoor::of` |
| Argument block | `launch/args_plan.rs`, `launch/args_block.rs` | `SpawnArgsPlan`, `ArgsBlock` |
| Worker thunk | `launch/thunk.rs` | `build_thunk` |
| Machine launch | `launch/machine_launch.rs` | `door_args` |
| Reclaim function | `launch/refused_launch.rs` | `reclaim_address` |

```text
 spawn_expr: resolve target ─► evaluate args ─► raise co-owned counts
      ─► SpawnDoor::of(spawn.runtime) ─► [thunk + args block | machine frame]
      ─► call the door ─► polled unwind check
```

| `SpawnRuntime` | Runtime symbol | Arguments | Result pair |
|---|---|---|---|
| `Task` | `axle_task_spawn_releasing` | thunk, block, kind, destructor, reclaim | yes |
| `OsThread` | `axle_thread_spawn` | thunk, block, reclaim | no |
| `OsThreadCreated` | `axle_thread_create` | thunk, block, reclaim | no |
| `Coroutine` | `axle_coro_launch` | machine frame (see below) | yes |

## Four doors — `spawn` with and without a stack, `Thread::run`, `Thread::create`

`Thread::run(f, args…)` and `Thread::create(f, args…)` mint the **same** `HirExprKind::Spawn` node, with `SpawnRuntime::OsThread` / `SpawnRuntime::OsThreadCreated` stamped on it where `spawn` leaves `SpawnRuntime::Task`.

Steps 1–2 of [the spawn lowering](concurrency.md#task-world--spawn-lowering) are the same code on the same node: the args are evaluated in the caller, packed, and the thunk built by `thunk::build_thunk` for the identical `SpawnKind`.

Only that section's step 3 entry differs — `axle_task_spawn_releasing`, `axle_thread_spawn`, `axle_thread_create` — and `SpawnDoor::of` reads which one off the stamp, together with whether the door takes a result's release pair (`WorkerResult`); the node's shape does not say, and must not be asked (CONV-001).

A `Thread` launch also carries `SpawnResult::Discarded`, which `HirSpawn::launch` seeds for an OS-thread runtime and sema's `thread_result_release` analysis refines with the release the value is owed.

The fourth stamp, `SpawnRuntime::Coroutine`, is a `spawn` that needs no stack.
Its door, `axle_coro_launch`, runs no thunk (`DoorEntry::Machine`): see
[below](#a-spawn-without-a-stack--machine_launchrs).

This is the one place the stamp is load-bearing rather than descriptive.

The two thread entries are `(fn, arg, reclaim)` and the task entry adds the result kind and destructor before the reclaim, so a site that reached the wrong one could compile, link and run; a `Thread::run` launched onto the pooled task carrier is a silent loss of a genuine OS thread.

The match is therefore exhaustive, and the symbol and the call-site label leave `SpawnDoor::of` together so an IR dump can say which backing a handle came from.

Every door goes through `RuntimeCall` and is followed by the post-call unwind
poll. The two `spawn` doors and `Thread::run`'s can raise `IllegalStateException` on a platform refusal.
`Thread::create` asks the platform for nothing — it files the prepared entry
and its argument block — so it never raises, and its poll is never taken.

## A launch the door refuses

A door that refuses raises, answers `NO_TASK_HANDLE` and runs no worker. By
then the frame has raised each co-owned count, withheld its own release of each
transferred value and published the argument block, all for a worker that will
release them — and there is none. The runtime cannot give them back by itself:
only codegen knows the block's size and what each field owes.

So every door takes, as its last argument, a **reclaim function** (`concurrency/launch/refused_launch.rs`), `__axle_spawn_reclaim_N(ptr block)`: the worker thunk with its target taken out.

It unpacks the block, frees it, and releases the arguments, so a refused launch releases exactly what a launch whose target returned at once would have. The door calls it on every path where it refuses, before it raises (`LaunchReclaim::refuse` in the runtime's `concurrency/refusal.rs`, the one way a launch door refuses).

- **Handed to the door, not called by the frame.** A test of the handle after
  each launch would put a compare and a branch on the path of every launch
  that succeeds. The reclaim is one constant argument instead, and the only
  code that runs for it is on the refusing path, inside the runtime.
- **A prepared thread keeps it.** `Thread::create` asks nothing of the
  platform and cannot refuse; the refusal comes at `run()`, in another frame.
  The runtime files the reclaim beside the thunk and the block
  (`UnstartedThread`), so that later refusal gives the block back too.
- **A launch that packs nothing passes null.** It handed nothing over.
- **One body releases the arguments.** The thunk and the reclaim both call
  `__axle_spawn_release_N(args…)` (`concurrency/launch/handed_release.rs`): one
  parameter per argument, `release_handed` inside. Emitted in each caller, the
  element walk and destructor calls of a transferred value would sit in the
  module twice and could drift apart. It is `noinline` for the same reason —
  inlined into the thunk it would be duplicated again for the reclaim's copy —
  and the call it costs comes once per task. A shape that owes nothing (every
  argument lent or abandoned) has no such function, and neither caller emits
  a call.
- **Both are functions of the argument block's shape alone** (field types,
  argument types, handovers), so every launch of that shape shares one of each
  (`SharedFunctions`, the table every function emitted once per key goes through). The reclaim is `cold` and `noinline`,
  and both are emitted under a fresh state like the thunk: their releases are
  the detached ones, and the launching frame's arena cursor is not theirs to
  leave out of step.
- **The block has one type.** It is packed, unpacked and freed through
  `concurrency/launch/args_block.rs`, so the launch site, the thunk and the reclaim
  cannot disagree on its layout or on the size its free names.

A thread prepared by `Thread::create` and never run is not covered: its entry
is dropped with the table at the end of the thread that filed it, and the
block and its arguments leak.

## A `spawn` without a stack — `machine_launch.rs`

The launch builds the machine's frame itself and hands it over:

```llvm
%frame = call ptr @axle_spawn_args_alloc(i64 sizeof_%__MachineFrame$f)
; __state = START, params → fields 1..=N, owned slots nulled
%h = call i64 @axle_coro_launch(ptr @f, ptr %frame, i64 sizeof,
                                ptr %frame_drops, i64 %frame_drop_count,
                                i64 %result_kind, ptr %result_dtor,
                                ptr %handed_block, ptr %reclaim)
```

- **The frame is the one a direct call builds** (`BuiltCoroFrame` in
  `coro_create.rs`, shared by both). Only the entry differs: no
  `axle_coro_start` follows, so nothing of the body runs here.
- **The result pair is the task door's**, read through `SpawnResult::unclaimed`.
- **The last two are null unless an argument is owed a release.** When one is,
  the arguments are packed a second time in an argument block, and the runtime
  calls the launch's reclaim on it once the machine is over. It is the function
  a refused launch would call, because it owes the same releases.
- **A stamp on anything but a machine is refused** with a typed internal error.
- **A refused launch runs none of the body.** `axle_coro_launch` tears the
  frame down (which releases the arguments moved into it and the handed
  block), raises `IllegalStateException` and answers `0`. The poll after the
  call then lands on the `catch` around the `spawn`.

## What a `Thread` launch's node is typed

The node is typed `User(Thread)`, never `Future<T>`. `Thread` is a stdlib **handle class** — a native instance surface plus a `handle : i64` field — so a reference to it lowers to the bare `i64` the runtime answered with, which is the same value the class's `run` / `join` / `isAlive` shims take as their receiver.

Nothing narrows it and nothing boxes it. The handle is waited on with `join()` — a stdlib native over `axle_thread_await`, which codegen never calls — and `await` on one is E0719, the mirror of `.join()` on a `Future<T>`.

Guard: `crates/3-codegen/axle_codegen_lowering/src/concurrency/contract_tests.rs` (door and label per runtime), `launch/handover_tests.rs` and `crates/6-tools/axle_cli/tests/integration/launch_argument_ir.rs`.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A thread prepared by `Thread::create` and never run | its block and arguments leak | the drop of the runtime's thread table entry |

## See also

- [`concurrency.md`](concurrency.md) — the argument block, the thunk and the ownership rules that every door shares.
- [`coroutine-await.md`](coroutine-await.md) — the coroutine frame a machine launch builds, and the result pair a launch hands its door.
- [`../../concurrency/spawn-backing.md`](../../concurrency/spawn-backing.md) — which backing a `spawn` gets, and the runtime side of each door.
