# Concurrency lowering — spawn thunk, coroutine create, verb dispatch

**What.** How `spawn`, `async fn` calls and `Thread` launches become runtime calls, and how each consumption verb (`await`, `timeout`, `isAlive`) reaches the task table.

**Why.** A task outlives the frame that launched it, so the lowering must decide who owns each argument and each result, and must never let two owners release the same object. Each decision is stamped by sema and read here.

**How.** A launch builds an argument block and a thunk, then calls one runtime door. A consumption verb calls one runtime entry. Both sides agree on the value encoding through one projection.

`axle_codegen_lowering/src/concurrency/` — lowering of the two concurrency backings:
`spawn fn(args)` → `Future<T>` (stackful task) and `CoroCreate` →
a coroutine state machine, both under the one handle type `Future<T>`, plus
their consumption verb. Two more launches share the first one's lowering and
differ only in the runtime entry they call and in what becomes of the target's
value: `Thread::run(f, args…)` and `Thread::create(f, args…)` → `Thread`, on an
OS thread.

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

The argument block reaches another thread only through the runtime's own
publication: a peer carrier takes a task from the injector's mutex-guarded
queue (`axle_runtime::injector`), an OS thread starts after its block is
written, and a task filed in this thread's own table runs on this thread. Each
orders the stores before it, and every launch door's `memory` summary is
unbounded (`runtime_attrs/catalogue.rs`), so the compiler cannot sink a store
past the call either. A fence of codegen's own would order nothing the
publication does not.

```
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
                                         │        AsyncCoroutine → build_coro_frame_
                                         │          and_register HERE, then
                                         │          axle_coro_await to completion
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

A task outlives the statement that launched it, and may outlive the frame. An
argument the frame releases at its scope exit would be released under the
task, so every argument carries an `ArgHandover`, stamped on the `Spawn` node
by the escape pass (`crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/handover/fate.rs`) and read by two
consumers: `drop_insertion`, which withholds the frame's release of what the
task takes (`moved_out`), and codegen (`concurrency/handover.rs`), which
raises and releases. One stamp, so the frame and the worker cannot disagree
about who releases.

| Argument | Handover | Frame | Worker, once the target returns |
|---|---|---|---|
| a `Shared<T>` the frame names (`AliasIncDue` / `AliasIncImpossible`) | `CoOwned { count: Raised }` | raises the count before packing; keeps its own dec | drops the reference (atomic: a launched class is seeded escaping by `thread_locality`) |
| a fresh `Shared<T>` (`SoleOwner`: an allocation, a call) | `CoOwned { count: Handed }` | nothing — it held no reference | drops the reference |
| an owned value the frame obtained (an allocation, a call proven fresh, a `+` concatenation, an awaited result whose launch is proven to hand it over), declared in the launch's own block, never rebound, named by the launch once and never after it, and only borrowed in between — a `string` included | `Transferred(release)` | withholds its release | runs that release: an object's dtor + `free`, a `T[]`'s element walk + buffer free, a struct's destructor over a spilled copy, `axle_string_free` |
| a fresh owned rvalue (`spawn f(new Obj())`, a fresh call result, a `+` concatenation) | `Transferred(release)` | — | runs the release |
| either of the two rows above, when the target may return a value naming storage an argument owns (`fn child(h : Holder) : Node { return h.n; }` — a value result not proven to hand its caller ownership) | `Lent` | releases at its scope exit, after its own `await` | nothing — releasing the argument would release the field the task resolved to |
| an `own` parameter of the launching function whose only appearance in the body is this launch, outside a loop (a `Trait` one included) | `Transferred(release)` | withholds its release, as it does for any `own` parameter handed on | runs that release: an object's dtor + `free`, a `Trait` value's tag dispatch (`HandedRelease::Trait`, the same `trait_drop::release` door a scope exit calls) |
| an argument that is a chain of field reads (`j.ds`, `b.job.ds`) out of a local bound to a `new T()` that escaped, every owner on the chain a class or struct, the local named once, by this launch, with nothing between its declaration and the launch naming it, and the target neither keeping the argument nor returning a value that may name it | `RootTransferred { root, release }` | files nothing: an escaped allocation has no scope-exit release | runs the root's release (dtor + `free`, which takes the field with it) once the target returns |
| a stdlib handle the frame names | `Abandoned` | stops closing it | nothing |
| a value the target keeps (`own`, a parameter it stores, a constructor argument it parks), or anything else | `Lent` | unchanged | nothing |

One plan per launch fixes the block's slot order: the target's arguments first,
then each root the launch hands over, read in the same order by the thunk, the
reclaim of a refused launch and the handed release. The plan is built in
`concurrency/args_plan.rs` (`SpawnArgsPlan`, `RootSlot`), so the three cannot
disagree on a slot.

Which way each refusal runs:

- **`Lent` leaves the release with the frame, or with nobody.** A launch
  argument escapes (`escape/collector`). When the escape is the only one, the
  object is the bare initialiser of a local never reassigned, every launch on
  it is a pooled task whose future a `let` holds and that only borrows what it
  is given, and a plain `await` of each future settles it on every path to a
  normal exit with no launch repeated over a running task, the object is stamped
  `AllocEscape::EscapesToJoinedTasks` ([below](#the-frame-releases-after-it-awaits))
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
  index any number of tasks may name and nothing counts them, so no release
  point is provably the last.
- **A `string` local's scope-exit free is withheld whenever it is a launch
  argument**, handed or lent: that release is `ffi_string_ownership`'s, which
  runs after this stamp, so it refuses the free to every `string` a launch
  names rather than read the handover. A lent one leaks; a handed one is the
  worker's.
- **A path that leaves the block between the declaration and the launch**
  releases nothing for a transferred local — the frame's release is withheld
  for the whole function: a leak on that path, never a second release.

A `RootTransferred` argument is still a borrow when the target runs; what moves
is the object it was read out of. The argument block therefore carries one extra
slot per such argument after the target's own, holding the chain's root
(the local the stamp names, read by `HirSpawn::handed_roots`; sema derives it with
`HirExpr::field_chain`, codegen never walks the argument). The thunk calls the
target with the leading values only, and the one release body of
`handed_release.rs` — shared with the refused-launch reclaim — runs the root's
release from the trailing slot, so a refused launch gives it back too. The
slot's type and handover are part of the thunk's cache key.

The struct is the one release that needs an address: a destructor takes its
receiver by pointer, and the worker holds the struct as a value, so it is
spilled to a slot of the thunk's own entry block first.

### One thunk per launch shape

`thunk_cache.rs` keys each thunk on what its body is a function of: the
target, the result's fate, the argument block's field types, each argument's
type and each argument's handover. Two launch sites agreeing on all of them
share one body; two that differ in any — a lent argument and a handed one —
get two, since one body would release a lent value or leak a handed one.

The thunk is emitted under a per-function `EmitState` of its own
(`ProgramCodegen::emit_under_fresh_state` swaps it in and restores the
launching frame's after; the join-resume machine and the closure adapter ride
the same door — [`state-carriers.md`](../pipeline/state-carriers.md)): the
frame's arena cursor slot, load caches and lifetime slots belong to another
function, and a runtime call or an entry slot emitted against them would name
that function's values from inside this one.

### A task's value nobody consumes

#### Releasing a value nobody settles

**A `.timeout(ms)` that gave up on the handle.**

- The task keeps running, and the value it settles with later has no consumer.
- The task door is handed the release beside the thunk:
  `HirSpawn::unclaimed_release`, the `AsyncDropKind::of_value` of the task's
  result type, stamped by
  `crates/2-sema/axle_sema_passes/src/hir_analyses/memory/thread_result_release.rs`.
- It is kept only when the target is proven to hand its caller ownership of
  the value; a target returning a field of its argument leaves the value to
  its holder.
- It is passed as its `ASYNC_DROP_*` discriminant and the class `__dtor`
  (null when none). The runtime decodes it through `ResultDrop::of_task` and
  runs it when the abandoned outcome settles.
- An OS-thread launch never reaches a handle, so its door takes no pair
  (`DoorRelease::NotOwed`).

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

Under a thunk, `AsyncCoroutine`'s frame is built and registered on the **task's own stack**
deliberately: the coroutine's task table and reactor must be those of the
carrier the task runs on, not the spawning frame's.

### The three thunk bodies — `SpawnKind`

`thunk::build_thunk` unpacks the args struct the same way for all three,
diverges on the stamped `SpawnKind` for what the target produces
(`ThunkValue`: a native value, or a coroutine's already-widened `i64`), then
settles that value by the node's stamped `HirSpawn::result` (`ThunkResult`)
before the common `ret` tail. The argument block was already freed right after
unpacking, before the target runs:

| `SpawnKind` | Body |
|---|---|
| `Function(target)` | plain `call` |
| `Constructor(ConstructorLaunch)` | `ConstructorLaunch::emit` (malloc + memset + tag + ctor, then the failed-constructor release) |
| `AsyncCoroutine(MachineSite)` | `coro_create::start_coroutine` on the task's own stack, then `axle_coro_await` to completion; the value is already the widened `i64` |

The `AsyncCoroutine` value needs no second widening: the `await` that
consumes the task narrows it against the same `T` the coroutine widened.

| `SpawnResult` | What the thunk does with the value |
|---|---|
| `Handed` (every `spawn`) | a native value goes through `widen_call_result`; a coroutine's `i64` is the slot as it is |
| `Discarded(release)` (a `Thread` entry — `join` yields nothing) | `discard::release_discarded` releases it on the worker and the slot answers `i64 0`; see below |

Where `release` cannot name the shape (a `T[]`, a struct with a destructor, or
a stdlib handle):

- `HirSpawn::result_release` releases it through `release_one`, behind the
  `axle_has_exception()` flag, since a struct is a by-value aggregate with no
  pointer to replace by null when the target raised.
- A `T[]` and a struct get the code a transferred argument of that shape gets.
- A handle gets a call to the class's native `__release`, not a `free` of the
  `i64` index it is.
- The thunk cache key carries both.

`widen_call_result` boxes a result whose `Abi64Encoding` projection says it
needs a box — a `Tuple`, an `Array`, a non-handle `User` — through
`axle_spawn_args_alloc`, guarded by an `axle_has_exception()` poll
(`exceptions::post_call_check::poll_raised`, the one emission of that poll the
post-call check also rides): with a throw pending the runtime discards the
return value, so boxing would orphan the allocation — that path returns `i64 0`
instead. Every other encoding goes straight through `widen_value_to_i64`. Whether a box is
needed is the projection's answer, never the type's shape: a stdlib handle
class is a `User` type whose value already *is* the `i64` registry handle.

#### The discarded value's release — `concurrency/discard.rs`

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
(`crates/2-sema/axle_sema_passes/src/hir_analyses/memory/thread_result_release.rs`): the kind `AsyncDropKind::of_value`
reads off the entry's result type, kept only when the entry is proven to hand
its caller ownership of that value. Stamped `None` instead:

- an entry that may return an alias of an argument (`return p;`), because the
  launching frame still releases what it passed;
- a shape no release is stamped for — a tuple with owned fields.

A `Thread` entry's `T[]`, destructor-bearing struct or stdlib handle result is
released by the walk `HirSpawn::result_release` stamps (below), and so is an owned
object the entry took through `own` and handed back; a task's is not.
A handle's release is not a `free`: its value is an `i64` registry index, so the
walk carries a `HandedRelease::Handle` and the worker calls the class's native
`__release` — the same call `drop_insertion` stamps at a handle local's scope
exit — rather than freeing a number. A handle stays uncovered as a shape
`AsyncDropKind` names (`of_value` refuses a handle class), which is why it rides
`result_release` like a `T[]`.

Each leaks rather than frees storage another owner holds, or frees through the
wrong primitive.

### Four doors — `spawn` with and without a stack, `Thread::run`, `Thread::create`

`Thread::run(f, args…)` and `Thread::create(f, args…)` mint the **same**
`HirExprKind::Spawn` node, with `SpawnRuntime::OsThread` /
`SpawnRuntime::OsThreadCreated` stamped on it where `spawn` leaves
`SpawnRuntime::Task`. Steps 1–2 above are the same code on the same node: the
args are evaluated in the caller, packed, and the thunk built by
`thunk::build_thunk` for the identical `SpawnKind`. Only step 3's entry differs
— `axle_task_spawn_releasing`, `axle_thread_spawn`, `axle_thread_create` — and
`SpawnDoor::of` reads which one off the stamp, together with whether the door
takes a result's release pair (`DoorRelease`); the node's shape does not say,
and must not be asked (CONV-001). A `Thread` launch also carries
`SpawnResult::Discarded`, which `HirSpawn::launch` seeds for an OS-thread
runtime and sema's `thread_result_release` analysis refines with the release
the value is owed.

The fourth stamp, `SpawnRuntime::Coroutine`, is a `spawn` that needs no stack.
Its door, `axle_coro_launch`, runs no thunk (`DoorEntry::Machine`): see
[below](#a-spawn-without-a-stack--machine_launchrs).

This is the one place the stamp is load-bearing rather than descriptive. The
two thread entries are `(fn, arg, reclaim)` and the task entry adds the result
kind and destructor before the reclaim, so a site that reached the wrong one could compile, link
and run; a `Thread::run` launched onto
the pooled task carrier is a silent loss of a genuine OS thread. The match is
therefore exhaustive, and the symbol and the call-site label leave `SpawnDoor::of`
together so an IR dump can say which backing a handle came from.

Every door goes through `RuntimeCall` and is followed by the post-call unwind
poll. The two `spawn` doors and `Thread::run`'s can raise `IllegalStateException` on a platform refusal.
`Thread::create` asks the platform for nothing — it files the prepared entry
and its argument block — so it never raises, and its poll is never taken.

### A launch the door refuses

A door that refuses raises, answers `NO_TASK_HANDLE` and runs no worker. By
then the frame has raised each co-owned count, withheld its own release of each
transferred value and published the argument block, all for a worker that will
release them — and there is none. The runtime cannot give them back by itself:
only codegen knows the block's size and what each field owes.

So every door takes, as its last argument, a **reclaim function**
(`concurrency/refused_launch.rs`), `__axle_spawn_reclaim_N(ptr block)`: the
worker thunk with its target taken out. It unpacks the block, frees it, and
releases the arguments, so a refused launch releases exactly what a launch
whose target returned at once would have. The door calls it on every path
where it refuses, before it raises (`LaunchReclaim::refuse` in the runtime's
`concurrency/refusal.rs`, the one way a launch door refuses).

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
  `__axle_spawn_release_N(args…)` (`concurrency/handed_release.rs`): one
  parameter per argument, `release_handed` inside. Emitted in each caller, the
  element walk and destructor calls of a transferred value would sit in the
  module twice and could drift apart. It is `noinline` for the same reason —
  inlined into the thunk it would be duplicated again for the reclaim's copy —
  and the call it costs comes once per task. A shape that owes nothing (every
  argument lent or abandoned) has no such function, and neither caller emits
  a call.
- **Both are functions of the argument block's shape alone** (field types,
  argument types, handovers), so every launch of that shape shares one of each
  (`LaunchReclaims`, `HandedReleases`). The reclaim is `cold` and `noinline`,
  and both are emitted under a fresh state like the thunk: their releases are
  the detached ones, and the launching frame's arena cursor is not theirs to
  leave out of step.
- **The block has one type.** It is packed, unpacked and freed through
  `concurrency/args_block.rs`, so the launch site, the thunk and the reclaim
  cannot disagree on its layout or on the size its free names.

A thread prepared by `Thread::create` and never run is not covered: its entry
is dropped with the table at the end of the thread that filed it, and the
block and its arguments leak.

### A `spawn` without a stack — `machine_launch.rs`

The launch builds the machine's frame itself and hands it over:

```llvm
%frame = call ptr @axle_spawn_args_alloc(i64 sizeof_%__AsyncFrame$f)
; __state = START, params → fields 1..=N, owned slots nulled
%h = call i64 @axle_coro_launch(ptr @f, ptr %frame, i64 sizeof,
                                ptr %frame_drops, i64 %frame_drop_count,
                                i64 %result_kind, ptr %result_dtor,
                                ptr %handed_block, ptr %reclaim)
```

- **The frame is the one a direct call builds** (`BuiltCoroFrame` in
  `coro_create.rs`, shared by both). Only the entry differs: no
  `axle_coro_start` follows, so nothing of the body runs here.
- **The result pair is the task door's**, `HirSpawn::unclaimed_release`.
- **The last two are null unless an argument is owed a release.** When one is,
  the arguments are packed a second time in an argument block, and the runtime
  calls the launch's reclaim on it once the machine is over. It is the function
  a refused launch would call, because it owes the same releases.
- **A stamp on anything but a machine is refused** with a typed internal error.

### What a `Thread` launch's node is typed

The node is typed `User(Thread)`, never `Future<T>`. `Thread` is a stdlib **handle
class** — a native instance surface plus a `handle : i64` field — so a reference
to it lowers to the bare `i64` the runtime answered with, which is the same
value the class's `run` / `join` / `isAlive` shims take as their receiver.
Nothing narrows it and nothing boxes it. The handle is waited on with `join()`
— a stdlib native over `axle_thread_await`, which codegen never calls — and
`await` on one is E0719, the mirror of `.join()` on a `Future<T>`.

## Async world — `CoroCreate` lowering (`coro_create.rs`)

Calling an `async fn` starts its work. Sema's `async_lowering` transform
rewrote the call into `HirExprKind::CoroCreate { resume, frame_type,
args }`; codegen transcribes it:

```llvm
%frame = call ptr @axle_spawn_args_alloc(i64 sizeof_%__AsyncFrame$f)
store i64 0, ptr %frame                          ; __state = START (word 0)
store i32 %arg0, ptr (gep %frame, 1)             ; params → fields 1..=N
%fut = call i64 @axle_coro_create(ptr @f, ptr %frame, i64 sizeof,
                                  ptr %frame_drops, i64 %frame_drop_count,
                                  i64 %result_kind, ptr %result_dtor)
call void @axle_coro_start(i64 %fut)             ; first segment, on this stack
```

`axle_coro_create` registers the machine and runs nothing. `axle_coro_start`
then resumes it once, up to its first wait, and files the outcome under the
handle: a result, an exception held for the `await`, or a parked machine. The
join's `axle_coro_create` (`JoinCreate`) is not followed by a start: it only
collects.

| Argument | What it is |
|---|---|
| `resume` | the resume fn |
| `frame`, `frame_size` | the owned frame, and its byte size |
| `frame_drops`, `frame_drop_count` | the frame's **teardown descriptor** (below) |
| `result_kind`, `result_dtor` | how to release a resolved-but-cancelled `Future<T>`'s payload on teardown (below) |

### The teardown descriptor

`frame_drop_count` entries of `{ i64 byte_offset; i64 kind; ptr dtor }`, one per
field the coroutine is the last owner of. The runtime releases each still-live
slot on every teardown path — completion, exception, and cancel — which is the
only thing that frees a payload a frame cancelled mid-suspend still holds.

An argument is one such field when its parameter is `own`, or when the creation
says the frame takes its borrowed arguments over
(`HirCoroCreate::lent_arguments`). The same machine therefore has up to two
tables, one per answer. The rule is
[who releases a moved-in argument](../../sema/transforms/async-lowering.md#who-releases-a-moved-in-argument).

- **The layout is `axle_common::abi`'s `ASYNC_FRAME_DROP_*`**, stated there
  because both sides read the same bytes with no type between them.
- **One builder lays it out**, `concurrency/drop_table.rs`, for the coroutine
  and the join alike. Its `SlotRelease` is the one place an entry's kind is
  spelled: `Value(AsyncDropKind)` for a coroutine's fields, `Array(ArrayRelease)`
  for an owned `T[]`, `JoinCollector` for the join's slot. The runtime never
  re-derives a kind — see `axle_runtime::coro::types::SlotDrop`. The builder
  checks the entry type it lays out against `ASYNC_FRAME_DROP_STRIDE` and the
  three field offsets, and refuses to emit on a mismatch. It also refuses two
  entries on one field: `of_frame` concatenates the value list and the array
  list, and a slot claimed by both would be released twice on every teardown
  path.
- **An owned `T[]` is `ASYNC_DROP_ARRAY`, and its destructor word is a function
  codegen emits** (`concurrency/array_drop.rs`, named by
  `symbol::array_drop_thunk_name`). The runtime has no primitive for an array:
  the element walk and the buffer's header and allocator tier depend on the
  element type and on the evidence the body's release was chosen under. Sema
  records that release whole (`AsyncFrameArrayDrop`, from the body's `FreeArray` /
  `DropArray`), and the function is the same lowering the scope-exit statement
  gets (`lower_free_array_ptr` / `lower_drop_array_ptr`), opening with the same
  null guard. The runtime calls it on a non-null slot; an entry that names none
  leaks.
- **It is a constant global** named via `labels::ll_frame_drops(resume_fid, lent)`.
- **Codegen nulls every field it names at frame creation**: `frame_pool`
  recycles frames, so a stale pointer there would be released twice.
- **A drifted layout is refused.** The frame layout (word-0 `__state`, then
  params, locals, pend slots) is sema's contract — codegen GEPs the indices it
  is given. When an owned field index resolves to no byte offset in the LLVM
  frame struct — sema's and codegen's frame layouts have drifted — the lowering
  bails with a typed `internal_err(msg::CORO_FRAME_DROP_FIELD_OUT_OF_RANGE)`
  rather than emitting a bad table.

### The result pair

The kind is sema's: `HirFunction::async_result_drop`, an `AsyncDropKind` the
async lowering reads off the `async fn`'s logical return type
(`AsyncDropKind::of_value`), kept only when the function is proven to hand its
awaiter ownership of the value. It is the same vocabulary a descriptor entry's
kind is spelled in, passed as its `axle_common::abi::ASYNC_DROP_*`
discriminant and read back through the `ResultDrop::from_abi` value door:

| Kind | Release |
|---|---|
| `NONE` | nothing — a plain scalar, a shape with no runtime release, or a value that may alias storage another owner releases |
| `STRING` | `axle_string_free` |
| `SHARED` | `axle_refcount_decrement`, then on the last strong drop the class destructor and `axle_shared_free` |
| `OWNED` | the class destructor, then `libc::free` |

`result_dtor` is the class `__dtor` for the kind's class, null when there is
none.

A frame's descriptor names two further kinds the result pair never uses:
`JOIN_STATE`, the collector that owns the whole join, and `ARRAY`, an owned
`T[]`. Only the frame teardown decodes them (`SlotDrop::from_abi`, wrapping the
value door); a result or join-element kind carrying either decodes to `NONE`, so
a value is never treated as a collector or an array. See [`../../concurrency/join-all.md`](../../concurrency/join-all.md).

### The resume function

The resume function is the rewritten `async fn` itself:

- its `i64 (ptr)` LLVM signature falls out of `effective_return_type = I64` +
  the sole `HeapOwned` frame param;
- a suspension `return;` produces `ret i64 0` via the effective-type zero
  substitution in the exit chain;
- every valued `return` widens through the spawn thunk's shared
  `widen_value_to_i64` (`exit/clean.rs::async_resume_logical_ty`).

## Consumption — one door (`await_op.rs`)

`await t` lowers to a single `HirExprKind::Await`
(`HirAwait { future, unwind }`), which emits one runtime call:

| Node | Runtime entry | Source verb |
|---|---|---|
| `HirExprKind::Await` | `axle_await` (the one consuming door) | `await t` |
| `HirExprKind::AwaitTimeout` | `axle_coro_wait_for` then `axle_await` | `await t.timeout(ms)` |
| `HirExprKind::HandleIsDone` | `axle_coro_is_done` (non-consuming readiness peek) | the async machine's re-entry guard |
| `HirExprKind::HandleIsAlive` | `axle_task_is_alive` (non-consuming liveness peek) | `t.isAlive()` |

The two peeks are one question asked twice and are **not** each other's
negation: on a handle this thread's table does not hold they disagree, and
the guard's answer there is the one that keeps a pending dependency pending
(see [`../../concurrency/handle-space.md`](../../concurrency/handle-space.md#two-peeks-one-per-question)).

Both are emitted by `concurrency/await_op.rs`
through one `peek` helper — a label names which question the call asks
(`handle.is_done`, `handle.is_alive`; the consume is `handle.await`), so an IR
dump says which one it shows, and none names a backing, since nothing at the
call site knows one.

**The peeks are plain declared calls; every entry that can park goes through
`RuntimeCall`.**

- `axle_await`, `axle_coro_wait_for` and `axle_coro_cancel` switch contexts or
  run user code. A switch is where another task moves the arena chunk this
  frame cached and reallocates a buffer a cached load points into, so the
  runtime-call door flushes and refills the cursor and drops the local load
  cache around them.
- The two peeks touch only the task table — they never park and run no user
  code. Sending them through the door would flush the cursor and drop every
  cached load at each re-entry guard for a callee that touches neither; their
  catalogue row's `inaccessiblemem` summary is the claim that lets LLVM keep
  those loads. The summary is read-*write*: the answer is state a peer carrier
  moves, and a read summary let LICM lift `t.isAlive()` out of the loop polling
  it (see [`../optimization/runtime-attrs.md`](../optimization/runtime-attrs.md#a-read-summary-is-a-loop-invariance-claim)).

`axle_await` chooses its wait by the caller, not by the handle: a frame on a
task's stack parks the task on the handle, and a frame with no task to park
(`main`, an OS thread's body) runs the carrier's step — the coroutine round
and one stackful task — until the handle resolves.

The handle's backing is a
run-time row of the task table. Nothing in the HIR discriminates, so codegen
has no fact to re-derive (CONV-001);
`axle_coro_await` stays reachable behind the door and is called directly
only from a `spawn asyncFn()` thunk, which drives the coroutine it just
created on the task's own carrier.

`HirExprKind::AwaitTimeout` lowers to `axle_coro_wait_for` + branch:

- consume via `axle_await`;
- or, on the expiry edge, cancel via `axle_coro_cancel` + `axle_raise_timeout`
  — the single-channel `TimeoutException`.

Every backing a `Future<T>` can have waits there: a caller on a task's stack
parks on the handle and the deadline, a plain frame drives its loop, and
cancelling a spawned task stops waiting on it while it runs on.

Only an OS-thread handle is refused: `axle_coro_wait_for` raises and answers
`true`, and that raise is polled right after the wait, before either edge, so
it never reaches the consume.

`Async::sleep(ms)` is a `std/concurrent` native
(`__axle_stdlib_concurrent_Async_sleep`) that calls `axle_timer_create`, not a
codegen builtin.

Both consuming entries return the widened `i64`; `narrow_i64_to_hir_type`
converts back (trunc / bitcast / inttoptr / composite unbox).

### Poll before narrowing a composite result

A coroutine that finished **exceptionally** re-stashes its exception in
the thread-local slot and the consuming entry hands back `i64 0`. A
composite `narrow` on that raw `0` would `inttoptr(0)` and load from
null. So both `await_expr` and `await_timeout` (`await_op.rs`) emit the
post-call unwind check (`exceptions::emit_post_call_unwind_check`)
**before** `narrow_i64_to_hir_type` — the `axle_has_exception` poll
diverts the throwing path to the unwind landing pad before any box is
dereferenced.

On `await t.timeout(ms)` the expiry edge's raised
`TimeoutException` is routed through the same post-call check on the
merge path; the consume edge was already polled before its narrow, so it
reaches the merge exception-free.

## Uniform widen/narrow ABI

Handed thunk results, resume returns and both awaits share one convention:
scalars sext/zext, floats bitcast through f64, pointers
ptrtoint/inttoptr, composites boxed via `axle_spawn_args_alloc` and
unboxed+freed on the consumption side. On the thunk's composite-box
path a `None` result — the target returned void yet the HIR result type
is composite — bails with `internal_err(msg::SPAWN_COMPOSITE_RESULT_NONE)`
(sema's async return-type gate E0729 should already have rejected it). E0729
gates every value that crosses a slot: a handed result, and the result of an
`async fn` `Thread` entry, whose coroutine widens it into its own handle before
the worker reads it back. A synchronous `Thread` entry's discarded value never
rides a slot, so its type need not have an encoding.

**Which encoding a type gets is decided once**, in `abi64_map.rs`: the single
projection from `HirType` onto the kernel's `Abi64Encoding`, and
`FnBuilder::widen_to_abi64` / `narrow_from_abi64` are two readings of that one
value.

The pair must be exact inverses, and written as two independent matches
over `HirType` nothing holds them together — the failure is a value silently
corrupted across a thread boundary, surfacing far from the site that encoded
it. A variant added to `Abi64Encoding` breaks both directions inside the
kernel; one added to `HirType` breaks the projection here. `None` means the
slot cannot carry that type, which E0729 already refuses, so a `None` reaching
a caller is drift and both callers surface it as a typed internal error.

## The join — a synthesised suspending machine

`JoinCreate` (`Async::all`) is the third `SynthFn` site beside
the spawn thunk and a closure's code pointer, and it splits three ways:
`join_create.rs` lowers the entry and builds the `{ state, collector }`
frame, `join_resume.rs` emits the state machine the frame is registered with,
and `join_narrow.rs` converts its result.

The machine reads
`axle_join_step`'s status through `CondGuard` regions rather than blocks it
appends itself, and the narrowing is a `CountedLoop` over the collector's own
`i64[count]` results (`axle_join_results`, read in place and freed with the
collector, never by codegen) that reuses `await_op::narrow_i64_to_hir_type`
— so a joined child and an awaited one cannot disagree about what a 64-bit
slot held. The protocol,
the parking discipline and the raise-first order are
[`../../concurrency/join-all.md`](../../concurrency/join-all.md).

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

## See also

- [`../../sema/transforms/async-lowering.md`](../../sema/transforms/async-lowering.md) —
  the state-machine transform that mints `CoroCreate` and the resume
  body shape.
- [`exceptions.md`](exceptions.md) — a coroutine body's throw lands in
  the awaiting thread's pending slot; the awaiter's post-call poll
  dispatches it.
- [`../runtime-interface/runtime-calls.md`](../runtime-interface/runtime-calls.md)
- [`../../sema/checks/range-and-double-await.md`](../../sema/checks/range-and-double-await.md) — E0510

## Limits / Uncabled

None recorded on this page.

## The frame releases after it awaits

An object a task is launched on cannot be freed under the task, so the escape
walk marks it `Escapes` and no scope releases it. When the frame awaits every
such task, the verdict is refined to `AllocEscape::EscapesToJoinedTasks` and the
frame owes the release after the awaits.

The proof is the pending-obligations engine
(`axle_sema_kernel::dataflow::pending`), fed by
`escape/handover/joined_tasks`: each launch that is the whole initialiser of a
`let f = spawn …` opens an obligation, and a plain `await f` that is evaluated on
every path through its statement settles it. The object qualifies when no
normal exit finds any of its obligations open and none was opened again while
open.

| Not a join | Why |
|---|---|
| `await f.timeout(ms)` | the deadline may fire with the task still running |
| `f.isAlive()`, `f.isDone()` | they observe, they wait for nothing |
| an `await` under a conditional value, a short-circuit's right operand, a closure | it may not run |
| an `await` of a rebound future | it may name another launch |

| Refused outright | Why |
|---|---|
| a body with `try`/`catch` | the handler's state is not in the graph |
| a launch that is not a `let`'s whole initialiser, or an OS thread | nothing to await by name |
| a launch whose task keeps the argument that carries the value, or whose result may name one | someone else releases it |
| a launch through an alias of the object | its task is not among the obligations |

The release is filed as `CleanupEntry::ReleaseAfterTasks`, which a normal exit
runs and an unwind edge or a `throw` does not (`Walker::raise_of` is the one
place every raise reads its entries from). A throw between the launch and the
join therefore leaks the object and frees it under no running task — memory-safe,
unbalanced.

### A value a reassignment displaces

A reassigned local is not an allocation candidate, so the same proof is asked of
the local: when every launch that reads it is joined at every normal exit,
`joined_tasks` stamps `HirLocal::launch_joins` as `AwaitedAtEveryNormalExit`.
Which stores displace a value the local alone holds is the reclaim proof's
question (`reclaim::local_reclaim::eligible_after_tasks`): it is the floor with
the launch reads counted as holds rather than escapes, and a read still keeps the
local from being taken over by another name.

At such a store `reclaim::joined_displaced` binds the displaced value to a temp
ahead of the store and files `ReleaseAfterTasks` for the temp, under the plan the
local holds, in the block that declares the local. The release therefore runs
behind the awaits, at normal exits only.

| Served | Why |
|---|---|
| a statement of the declaring block, storing a fresh allocation or a handing-over call | no path reaches the exit around the snapshot |

| Left as a leak | Why |
|---|---|
| a store in a nested block or a loop | an exit may be reached around the snapshot |
| `s = c` from another name | the value is shared, not the local's alone |
| a body with `try`/`catch`, a raise before the await | no proof, or an unwind edge that skips the entry |
