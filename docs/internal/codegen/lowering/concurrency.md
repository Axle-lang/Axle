# Concurrency lowering — the spawn thunk and the ownership of a launch

**What.** How a `spawn` of a function becomes a stackful task: the argument block, the thunk that unpacks and runs the target, and the release of each argument and of the result.

**Why.** A task outlives the frame that launched it, so the lowering must decide who owns each argument and each result, and must never let two owners release the same object. Each decision is stamped by sema and read here.

**How.** A launch builds an argument block and a thunk, then calls one runtime door. The thunk unpacks the block, frees it, runs the target and releases what the task was handed.

`axle_codegen_lowering/src/concurrency/` — lowering of `spawn fn(args)` → `Future<T>`, a stackful task. `Thread::run` and `Thread::create` share its argument block and thunk and differ only in the door they call ([`spawn-doors.md`](spawn-doors.md)). The coroutine frame of a machine, and the verbs that consume its handle, are in [`coroutine-await.md`](coroutine-await.md).

## In the code

Files are under `crates/3-codegen/axle_codegen_lowering/src/`.

| Step | File | Entry point |
|---|---|---|
| `spawn` | `concurrency/launch/spawn.rs` | `spawn_expr` |
| Thunk the runtime calls | `concurrency/launch/thunk.rs` | `build_thunk` |
| Pack a result into 64 bits | `concurrency/abi64_map.rs` | `abi64_encoding_of` |
| What each argument owes the worker | `concurrency/launch/handover.rs`, `handed_release.rs` | `raise_co_owned` |
| Release a discarded result | `concurrency/launch/discard.rs` | `release_discarded` |
| `await` | `concurrency/await_op.rs` | `await_expr` |

## Task world — `spawn` lowering

```axle
let t : Future<i32> = spawn computeFn(42, "hello");
```

1. **Allocate args struct**:
   ```llvm
   %args = call ptr @axle_spawn_args_alloc(i64 sizeof_ArgsStruct)
   store i32 42, ptr %args, align 4
   store ptr %hello_ptr, ptr (gep %args, 4), align 8
   ```

2. **Generate worker thunk** (`extern "C" fn(*mut u8) -> i64`):
   ```llvm
   define i64 @__axle_spawn_thunk_N(ptr %arg) {
     %a = load i32, ptr %arg
     %b = load ptr, ptr (gep %arg, 4)
     call void @axle_spawn_args_free(ptr %arg, i64 sizeof_ArgsStruct)
     %result = call i64 @computeFn(i32 %a, ptr %b)
     ; the releases the arguments' handovers name
     ret i64 %result
   }
   ```

3. **Spawn the thunk**, handing the runtime the release of a result nobody
   consumes (below):
   ```llvm
   %t = call i64 @axle_task_spawn_releasing(ptr @__axle_spawn_thunk_N, ptr %args,
                                            i64 %result_kind, ptr %result_dtor,
                                            ptr @__axle_spawn_reclaim_N)
   ```

### No fence before the launch

The argument block reaches another thread only through the runtime's own publication: a peer carrier takes a task from the injector's mutex-guarded queue (`axle_runtime::injector`), an OS thread starts after its block is written, and a task filed in this thread's own table runs on this thread.

Each orders the stores before it, and every launch door's `memory` summary is unbounded (`runtime_attrs/catalogue.rs`), so the compiler cannot sink a store past the call either. A fence of codegen's own would order nothing the publication does not.

```text
 parent stack                           │  the task's stack (thunk::build_thunk)
─────────────────────────────────────── │ ───────────────────────────────────
 evaluate args                          │
 raise each co-owned Shared<T>          │
 axle_spawn_args_alloc + arg stores     │
 axle_task_spawn_releasing(@thunk, ─────┼──▶ __axle_spawn_thunk_N(%arg):
   %args, kind, dtor, @reclaim)         │      unpack args, axle_spawn_args_free
                                         │      dispatch on SpawnKind:
                                         │        Function      → call, widen
                                         │        Constructor   → alloc+ctor, widen
                                         │        MachineOnAStack → start_coroutine
                                         │          HERE, then axle_coro_await
                                         │          to completion
                                         │      settle by HirSpawn::result:
                                         │        Handed    → widen into slot
                                         │        Discarded → release, slot 0
                                         │      release the handed arguments
                                         │      ret i64 <slot>
 await t ───────────────────────────────┼──▶ (see "Consumption — one door")
```

The block is freed as soon as the arguments are loaded: every argument is a
value from then on, so the block would only stay pinned for the task's life.

### The task owns its arguments for its whole run

A task outlives the statement that launched it, and may outlive the frame.

An argument the frame releases at its scope exit would be released under the task, so every argument carries an `ArgHandover`, stamped on the `Spawn` node by the escape pass (`crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/handover/fate.rs`) and read by two consumers: `drop_insertion`, which withholds the frame's release of what the task takes (`moved_out`), and codegen (`concurrency/launch/handover.rs`), which raises and releases.

One stamp, so the frame and the worker cannot disagree about who releases.

| Argument | Handover | Frame | Worker, once the target returns |
|---|---|---|---|
| a `Shared<T>` the frame names (`AliasIncDue` / `AliasIncImpossible`) | `CoOwned { count: Raised }` | raises the count before packing; keeps its own dec | drops the reference (atomic: a launched class is seeded escaping by `thread_locality`) |
| the object of a `Shared<T>` as the receiver (`spawn s.m()`) | as the handle: `HirSpawn::launch` packs `s` itself, not the view a direct call takes, which would hide the count | as the row above | as the row above |
| a fresh `Shared<T>` (`SoleOwner`: an allocation, a call) | `CoOwned { count: Handed }` | nothing — it held no reference | drops the reference |
| an owned value the frame obtained (an allocation, a call proven fresh, a `+` concatenation, an awaited result whose launch is proven to hand it over), declared in the launch's own block, never rebound, named by the launch once and never after it, and only borrowed in between — a `string` included | `Transferred(release)` | withholds its release | runs that release: an object's dtor + `free`, a `T[]`'s element walk + buffer free, a struct's destructor over a spilled copy, `axle_string_free` |
| a fresh owned rvalue (`spawn f(new Obj())`, a fresh call result, a `+` concatenation) | `Transferred(release)` | — | runs the release |
| either of the two rows above, when the target may return a value naming storage an argument owns (`fn child(h : Holder) : Node { return h.n; }` — a value result not proven to hand its caller ownership) | `Lent` | releases at its scope exit, after its own `await` | nothing — releasing the argument would release the field the task resolved to |
| an `own` parameter of the launching function whose only appearance in the body is this launch, outside a loop (a `Trait` one included) | `Transferred(release)` | withholds its release, as it does for any `own` parameter handed on | runs that release: an object's dtor + `free`, a `Trait` value's tag dispatch (`HandedRelease::Trait`, the same `trait_drop::release` door a scope exit calls) |
| an argument that is a chain of field reads (`j.ds`, `b.job.ds`) out of a local bound to a `new T()` that escaped, every owner on the chain a class or struct, the local named once, by this launch, with nothing between its declaration and the launch naming it, and the target neither keeping the argument nor returning a value that may name it | `RootTransferred { root, release }` | files nothing: an escaped allocation has no scope-exit release | runs the root's release (dtor + `free`, which takes the field with it) once the target returns |
| a stdlib handle the frame names, every task it is lent to awaited | `Lent` | closes it after the awaits, at normal exits ([the proof](coroutine-await.md#a-stdlib-handle)) | nothing |
| any other stdlib handle the frame names | `Abandoned` | stops closing it | nothing |
| a value the target keeps (`own`, a parameter it stores, a constructor argument it parks), or anything else | `Lent` | unchanged | nothing |

A launch whose target returns a `string` takes the object over when that
result is fresh. The `returns_owned_string` row precedes `escape_analyse`, which
requires it, so the freshness verdict is in place when the handover is stamped.
Without the verdict, no `string` result is believed fresh and the launch keeps
the object as `Lent`.

One plan per launch fixes the block's slot order: the target's arguments first,
then each root the launch hands over, read in the same order by the thunk, the
reclaim of a refused launch and the handed release. The plan is built in
`concurrency/launch/args_plan.rs` (`SpawnArgsPlan`, `RootSlot`), so the three cannot
disagree on a slot.

Which way each refusal runs:

- **`Lent` leaves the release with the frame, or with nobody.** A launch
  argument escapes (`escape/collector`). When the escape is the only one, the
  object is the bare initialiser of a local never reassigned, every launch on
  it is a pooled task whose future a `let` holds and that only borrows what it
  is given, and a plain `await` of each future settles it on every path to a
  normal exit with no launch repeated over a running task, the object is stamped
  `AllocEscape::EscapesToJoinedTasks` ([in `coroutine-await.md`](coroutine-await.md#the-frame-releases-after-it-awaits))
  and the frame releases it. Anything else — a local named after the launch
  that fails one of those, a launch through an alias, a reassigned local — is
  released by nobody: a leak, never a second release. A projection whose root
  fails any condition of the `RootTransferred` row (`spawn work(j.ds)` with `j`
  read afterwards) lends `j`, and this bullet decides who releases `j`.
- **An `own` parameter used anywhere else in the body leaks.** The frame
  withholds an `own` parameter handed to any launch, so a launch that is not its
  only appearance (or sits in a loop) leaves the release with nobody: a leak,
  never a second release. A parameter the function only borrows never reaches
  the stamp, since the launch is refused (**E0509**,
  `hir_checks/ownership/launch_borrow.rs`).
- **`Abandoned` leaks** the handle's registry entry. A handle is an `i64`
  index any number of tasks may name and nothing counts them, so without the
  awaits no release point is provably the last.
- **A `string` local's scope-exit free is withheld whenever it is a launch
  argument**, handed or lent: that release is `ffi_string_ownership`'s, which
  runs after this stamp, so it refuses the free to every `string` a launch
  names rather than read the handover. A lent one leaks; a handed one is the
  worker's.
- **A path that leaves the block between the declaration and the launch**
  releases nothing for a transferred local — the frame's release is withheld
  for the whole function: a leak on that path, never a second release.

A `RootTransferred` argument is still a borrow when the target runs; what moves is the object it was read out of.

The argument block therefore carries one extra slot per such argument after the target's own, holding the chain's root (the local the stamp names, read by `HirSpawn::handed_roots`; sema derives it with `HirExpr::field_chain`, codegen never walks the argument).

The thunk calls the target with the leading values only, and the one release body of `handed_release.rs` — shared with the refused-launch reclaim — runs the root's release from the trailing slot, so a refused launch gives it back too. The slot's type and handover are part of the thunk's cache key.

The struct is the one release that needs an address: a destructor takes its
receiver by pointer, and the worker holds the struct as a value, so it is
spilled to a slot of the thunk's own entry block first.

### One thunk per launch shape

`launch/thunk_key.rs` keys each thunk on what its body is a function of: the
target, the result's fate, the argument block's field types, each argument's
type and each argument's handover. Two launch sites agreeing on all of them
share one body; two that differ in any — a lent argument and a handed one —
get two, since one body would release a lent value or leak a handed one.

`ProgramCodegen::shared_function` finds the body for the key or emits it, and the releases, the reclaims and the array drops of a frame go through the same door.

It emits under a per-function `EmitState` of its own (`ProgramCodegen::emit_under_fresh_state` swaps it in and restores the launching frame's after; the join-resume machine and the closure adapter ride the same door — [`state-carriers.md`](../pipeline/state-carriers.md)): the frame's arena cursor slot, load caches and lifetime slots belong to another function, and a runtime call or an entry slot emitted against them would name that function's values from inside this one.

### A task's value nobody consumes

#### Releasing a value nobody settles

**A `.timeout(ms)` that gave up on the handle.**

- The task keeps running, and the value it settles with later has no consumer.
- The task door is handed the release beside the thunk:
  the `unclaimed` half of `SpawnResult::Handed`, a `ValueRelease`, stamped by
  `crates/2-sema/axle_sema_passes/src/hir_analyses/memory/thread_result_release/mod.rs`.
- It is kept only when the target is proven to hand its caller ownership of
  the value; a target returning a field of its argument leaves the value to
  its holder.
- It is passed as its `SLOT_DROP_*` discriminant and a function word: the class
  `__dtor` (null when none), or for a `T[]` the function emitted for its shape
  (`ReleaseWords::of`). The runtime decodes it through `ResultDrop::of_task` and
  runs it when the abandoned outcome settles.
- An OS-thread launch never reaches a handle, so its door takes no pair
  (`WorkerResult::StaysInTheWorker`).

**A handle that dies with its frame.**

- A `Future<T>` local that **every** path reads out of the body leaves unread
  is released by the other site: drop-insertion stamps
  `HirStmtKind::CancelFutureHandle` on the binding, and `stmt/cleanup.rs`
  emits `axle_coro_cancel(handle)`, the same verb the timeout's expiry edge
  uses.
- The polarity is must, not may: the cancel is emitted once at an exit every
  reaching path shares. A handle read on any one path (awaited, stored into a
  surviving place, returned) is not stamped at all, rather than a cancel that
  would release a row that path's owner still holds.
- The runtime skips a handle whose row is already gone (a `.timeout` that gave
  up first), so the release runs at most once.

Under a thunk, `MachineOnAStack`'s frame is built and registered on the **task's own stack**
deliberately: the coroutine's task table and reactor must be those of the
carrier the task runs on, not the spawning frame's.

### The three thunk bodies — `SpawnKind`

`thunk::build_thunk` unpacks the args struct the same way for all three, diverges on the launch's `SpawnKind` (`Function`, `Constructor`, `Machine`; the thunk's own `ThunkTarget` names the last one `MachineOnAStack`) for what the target produces (`ThunkValue`: a native value, or a coroutine's already-widened `i64`), then settles that value by the node's stamped `HirSpawn::result` (`ResultFate`) before the common `ret` tail.

The argument block was already freed right after unpacking, before the target runs:

| `SpawnKind` | Body |
|---|---|
| `Function(target)` | plain `call` |
| `Constructor(ConstructorLaunch)` | `ConstructorLaunch::emit` (malloc + memset + tag + ctor, then the failed-constructor release) |
| `Machine(MachineSite)` | `coro_create::start_coroutine` on the task's own stack, then `axle_coro_await` to completion; the value is already the widened `i64` |

The `MachineOnAStack` value needs no second widening: the `await` that
consumes the task narrows it against the same `T` the coroutine widened.

| `SpawnResult` | What the thunk does with the value |
|---|---|
| `Handed` (every `spawn`) | a native value goes through `widen_value_to_i64`; a coroutine's `i64` is the slot as it is |
| `Discarded(release)` (a `Thread` entry — `join` yields nothing) | `discard::release_discarded` releases it on the worker and the slot answers `i64 0`; see below |

The release is a `DiscardedRelease`: `Slot(kind)` for a runtime primitive, below,
or `Walked(release)` for a shape no primitive names (a `T[]`, a struct with a
destructor, a stdlib handle). A walk:

- goes through `release_one`, behind the `axle_has_exception()` flag, since a
  struct is a by-value aggregate with no pointer to replace by null when the
  target raised.
- A `T[]` and a struct get the code a transferred argument of that shape gets.
- A handle gets a call to the class's native `__release`, not a `free` of the
  `i64` index it is.
- The thunk cache key carries the release and the type that sizes it.

`widen_value_to_i64` boxes a result whose `Abi64Encoding` projection says it needs a box — a `Tuple`, an `Array`, a non-handle `User` — through `axle_spawn_args_alloc`.

A target sema stamped as able to raise is widened by `widen_behind_a_raise_check`, which guards the box by an `axle_has_exception()` poll (`exceptions::post_call_check::poll_raised`, the one emission of that poll the post-call check also rides): with a throw pending the runtime discards the return value, so boxing would orphan the allocation — that path returns `i64 0` instead.

Every other encoding goes straight through `widen_value_to_i64`. Whether a box is needed is the projection's answer, never the type's shape: a stdlib handle class is a `User` type whose value already *is* the `i64` registry handle.

#### The discarded value's release — `concurrency/launch/discard.rs`

It emits the release directly, with the three primitives the runtime's
discarded-coroutine-result release reaches:

| Value | Release |
|---|---|
| `String` | `axle_string_free` |
| `Owned` object | a null guard, then `array_free::emit_dtor_then_free` through `FreeDoor::Detached` (the class destructor, then libc `free`) |
| `Shared` reference | `axle_refcount_decrement`, then on the last-drop edge the destructor and `axle_shared_free` |

- **A raise nulls the pointer first.** A target that raised returned an
  undefined value, so the pointer is `select`ed to null when
  `axle_has_exception` is set, and every release skips a null.
- **Plain declared calls, not `RuntimeCall`s.** The thunk is a function of its
  own, and the arena cursor `RuntimeCall` syncs around a call belongs to the
  frame that holds the launch. The exception poll is the one call through the
  door: its row writes nothing, so the door syncs no arena around it.
- **A runtime value is read through `axle_codegen_lowering::runtime::returned`.** Every call whose
  value the lowering reads (`axle_refcount_decrement`, the join and coroutine
  entries, `axle_spawn_args_alloc`) narrows it there, so a void or wrong-kind
  return is refused with a message naming the `axle_common::abi` symbol rather
  than a per-site text.

**Whether there is a release at all comes from sema**
(`crates/2-sema/axle_sema_passes/src/hir_analyses/memory/thread_result_release/mod.rs`), kept only when the entry is
proven to hand its caller ownership of the value. Stamped `None` instead:

- an entry that may return an alias of an argument (`return p;`), because the
  launching frame still releases what it passed.

A tuple that owns a part is a struct by then
([`owning-tuples.md`](../../sema/transforms/owning-tuples.md)) and takes the struct's release.

A `Thread` entry's `T[]`, destructor-bearing struct or stdlib handle result is released by the walk `DiscardedRelease::Walked` names, and so is an owned object the entry took through `own` and handed back. Of these, a task's value is released only when it is a `T[]`.

A handle's release is not a `free`: its value is an `i64` registry index, so the walk carries a `HandedRelease::Handle` and the worker calls the class's native `__release` — the same call `drop_insertion` stamps at a handle local's scope exit — rather than freeing a number.

A handle stays uncovered as a shape `SlotDropKind` names (`of_value` refuses a handle class), which is why it rides `Walked` like a `T[]`.

Each leaks rather than frees storage another owner holds, or frees through the
wrong primitive.

## `spawn new Class()` with a throwing ctor

The spawn result is `HeapOwned(User(id))`, which encodes as a plain pointer:
no box, no poll on the result path, so the handle reaches the consumer with the
exception armed and the consumer's poll drops it unread. Nothing else holds the
object, so `ConstructorLaunch::emit` frees it in the thunk. In order:

1. Allocate the class struct, zero it and stamp the RTTI tag, so `self is T`
   inside the constructor reads the real class.
2. Call the constructor with `self` and the unpacked arguments.
3. Only when the constructor `may_throw` **and** the site's unwind edge carries
   `AbandonedBlockRelease::HeapFree` (stamped by `hir_analyses::abandoned_release`
   from the constructor's `HirFunction::unwind_owner`, the verdict the plain `new`
   path reads), `poll_raised` the exception flag and open a
   `CondGuard` whose work block is `thunk.ctor.failed`. A constructor that
   parked `self` somewhere leaves the block to leak rather than dangle. A
   `SharedRelease` stamp is refused as an internal error: the thunk's block is
   a plain heap one, so the stamp and the node drifted.
4. On that raised edge alone, run `emit_dtor_then_free(None, self, Detached)`:
   no destructor, since the constructor did not finish, then the free. The
   handle is dead there.
5. Return `self` for the caller to widen into the handle.

A non-throwing constructor keeps the thunk free of the poll. A discarded result
(`Thread`) already selects null on the raised path, so it never frees the same
object twice.

Guard: `crates/3-codegen/axle_codegen_lowering/src/concurrency/contract_tests.rs`, `launch/handover_tests.rs`, `launch/discard_tests.rs` and `crates/6-tools/axle_cli/tests/integration/launch_argument_ir.rs`.

## See also

- [`../../concurrency/spawn-backing.md`](../../concurrency/spawn-backing.md) — which
  backing a `spawn` gets, and the runtime door that launches it.
- [`../../concurrency/coroutine-lifecycle.md`](../../concurrency/coroutine-lifecycle.md) —
  one coroutine from its frame to its teardown, the codegen steps in order.
- [`../../sema/transforms/machine-lowering.md`](../../sema/transforms/machine-lowering.md) —
  the state-machine transform that mints `CoroCreate` and the resume
  body shape.
- [`exceptions.md`](exceptions.md) — a coroutine body's throw lands in
  the awaiting thread's pending slot; the awaiter's post-call poll
  dispatches it.
- [`../runtime-interface/runtime-calls.md`](../runtime-interface/runtime-calls.md)
- [`../../sema/checks/range-and-double-await.md`](../../sema/checks/range-and-double-await.md) — E0510
- [`spawn-doors.md`](spawn-doors.md) — the runtime door a launch takes, and what a refused launch gives back.
- [`coroutine-await.md`](coroutine-await.md) — the coroutine frame of a machine and the consuming verbs, the other backing of `Future<T>`.

## Limits / Uncabled

Each item is a leak, never a second release.

| Item | State | Where it would plug in |
|---|---|---|
| An `own` parameter whose launch is not its only appearance, or sits in a loop | released by nobody | the handover stamp, `escape/handover/` |
| A `Lent` `string` launch argument | its scope-exit free is withheld | `ffi_string_ownership` reading the handover |
| An `Abandoned` stdlib handle | its registry entry stays | a proof of which task is last |
