# Async world — `async fn` / the coroutine backing

**What.** The coroutine backing of `async fn`: a state machine that suspends at
each `await` and resumes on the thread's event loop, with no stack of its own.

**Why.** A server handles many requests that each wait on IO. Each request as a
coroutine costs a heap frame and no stack, so thousands can wait at once.

**How.** Sema turns the `async fn` body into a state machine. Codegen allocates
its frame through `axle_coro_create`. The runtime's event loop resumes each
machine until it next suspends or ends.

Calling an `async fn` registers a coroutine state machine in **this thread's**
task table, runs its first segment at once on the caller's stack
(`axle_coro_start`, up to the first wait), and returns a `Future<T>` handle.
A body that never waits has finished when the call returns, and a throw before
the first wait is held in the handle, surfacing at the `await` like any other.
`await t`
enters the cooperative **event loop** of the awaiting thread: every machine
registered there advances round-robin, each running to its next suspension
point, so N coroutines interleave on that one thread. Another OS thread runs
its own independent loop over its own table and reactor — see
[the execution model](README.md#execution-model-one-event-loop-per-thread).

## A suspension point can be any handle

The `__pend` slot holds whatever handle the `await` names, and the one
consuming door `axle_await` dispatches on the entry kind at run time:

| Handle | Driven by |
|---|---|
| `Coro` | the coroutine engine |
| `Stackful` | the carrier's task half |

So an `async fn` may `spawn` a task and `await` it across a suspension
(`async_awaits_future.axle`):

- the re-entry's readiness guard keeps the machine parked on the `Future<T>`
  handle until the task settles;
- the carrier's round advances both halves it owns — the coroutine round and
  the local tasks of its own table;
- a task the frame lent to a peer reports its result back through this
  carrier's inbox.

## A plain frame waits the same way, from the other side

A wait on a runtime primitive from `main` or a `Thread::run` body has no stack
to park. The frame registers its thread's inbox on the primitive's waiter list
and drives this thread's loop between two looks, parking on that inbox.

The release nudges the inbox, and a thread parked in the reactor's event queue
is ended through the queue's notifier, so the frame sees the release as it
happens rather than at the next park ceiling. A `t.join()` on a `Thread` body
is the same wait, over the body's own finish state, for a frame and for a task
alike.

## Which frame can wait as a machine

A plain function whose own frame waits is a candidate for a state machine. The
suspension fact (`axle_sema_facts::call::suspending`) answers its
`FrameForm` on the natural body, over the same caller edges it already walks.

| `FrameForm` | when |
|---|---|
| `RunsToCompletion` | nothing on the frame waits |
| `Machine` | every wait has a machine form: an `await`, a call by name to a free function that is a machine, or a call to a parking native with a twin |
| `NeedsStack(reason)` | the first reason below, found on the frame or climbed from a callee |

| `StackReason` | the frame |
|---|---|
| `ParksWithoutASuspendForm` | is declared `@wait(parks)`, or learned to park from a module the build does not see, and the suspend-form table holds no form for it: a channel's `receive`, a lock's `lock` ([`concurrent.md`](../stdlib/concurrent.md)); `sleep` has one, its `Async.sleep` twin |
| `UntransformableShape` | waits inside a loop, under a `defer`, a `synchronized` or a `try` with a `finally`, or enters `synchronized`; a call the machine would await counts as a wait |
| `ReachesAnUnnameableCall` | reaches a call through a function value or into an imported body |
| `CallsABodyThatNeedsAStack(callee)` | calls a body that needs one; the callee is named |
| `WaitsThroughAnUnawaitableCall(call)` | reaches a wait through a method, a trait slot, a constructor or a teardown, none of which has a machine to await |

The fixpoint is least and runs the safe way. Wrongly keeping a stack costs its
memory; wrongly cutting a machine puts a native frame under a resume that
cannot park. So every undecided case answers `NeedsStack`.

The shapes come from one walk, `suspending::shape::untransformable_waits`. The
`async fn` rules read the same walk: E0721 for a loop, E0722 for a protected
scope, E0767 for a monitor's entry. The frame form reads it through
`untransformable_waits_through`, which also counts each call a machine would
turn into an `await`: `sleep(1)` in a loop is as uncuttable as an `await` there.

Which call a machine awaits is one classification, `SuspendingFrames::call_wait`
(`crates/2-sema/axle_sema_facts/src/call/suspending/call_wait.rs`): an `await` of the callee's own machine for a free
function called by name, an `await` of the twin for a parking native, nothing
for a call whose reach does not wait. The frame form and the machine clone both
read it, so a body is never judged cuttable by one and cut otherwise by the
other. An `async fn` is a machine by construction
and stays outside the fixpoint.

`async_check` files each verdict in the decision journal under the subject
`frame form`. The machine clone below reads the fact; no lowering does.

## The machine clone: a second body for a spawned plain function

A plain function a `spawn` runs, whose frame form is `Machine`, gets a second
body: an `async fn` the compiler writes, named `f$machine`
(`naming::machine_clone_name`). The pass is
`hir_passes::machine_clone`, and it opens the pre-check table, ahead of every
check and every other transform but `native_launch`, only when code is emitted.

```
 natural body f                     clone f$machine (is_async)
 ┌──────────────────────┐           ┌──────────────────────────────┐
 │ sleep(ms);           │  ──cut──► │ await Async::sleep(ms);      │
 │ let a = g(x);        │           │ let a = await g$machine(x);  │
 │ return a + 1;        │           │ return a + 1;                │
 └──────────────────────┘           └──────────────────────────────┘
 called on a stack                  run by `spawn f(...)`
```

1. **Plan.** The roots are the functions a pooled `spawn` names by id. A root
   pulls in every free function its clone would await. A candidate whose
   awaited callee has no clone is struck, until none is struck (a greatest
   fixpoint).
2. **Cut.** The natural body is copied with fresh node ids. Each call that
   `call_wait` reads as awaitable becomes an `await`: of the callee's clone,
   typed `Future<T>`, or of the parking native's twin. A spawn's own call is
   left as it is.
3. **Retarget.** Each pooled `spawn` of a cloned function names the clone.
   The launch keeps its node and its runtime.

The clone is an ordinary `async fn` from then on: drop insertion, the async
checks and `async_lowering` treat it as they treat one written in the source.
The natural body is untouched, and a direct call keeps it. A `spawn` of the
clone is lowered as a `spawn` of any `async fn` is, on the backing the next
section picks.

What the plan declines keeps its stack, which costs memory and never
correctness:

| Declined | Why |
|---|---|
| a method, a native, `main`, an `async fn` | no slot for a second body, no body to copy, or already a machine |
| a body with a lambda, an `async { }` block or an arena allocation | an `async fn` rule a plain body never had to meet |
| every function, when a destructor may let another task run | the teardowns are inserted after this stage, so the frame form cannot see them yet |
| every function, when the suspension fact cannot be built | nothing to read the frame form from |

A diagnostic names a clone by its natural function
(`naming::natural_function_name`). A fault of the shared body found in both is
reported once.

## A spawned native is its suspend form

`spawn sleep(ms)` has no body to run. `hir_passes::native_launch` replaces the
launch by a call of the native's twin (`axle_common::abi::suspend_form`), which
returns the `Future` the source asked for: a timer row, with neither a stack nor
a machine. It runs before the clones are cut, only when code is emitted. A
native with no twin is E0710, asked of the same table.

## A spawned machine runs without a stack

A machine waits by returning from its resume, so a `spawn` of one needs no
stack: its frame is all it keeps while it waits. The end of `async_lowering`
stamps such a launch `SpawnRuntime::Coroutine`, and codegen launches the frame
through `axle_coro_launch`.

**One thing takes the stack back: a wait inside a segment.** An `await` the
segmenter leaves inline (a ternary arm, the right of a `&&`) and every
`.timeout(ms)` wait where they stand. On a task's stack that parks the task. On
a carrier's stack it would drive the loop from inside a resume, which takes the
next launch, which waits in turn: the nesting would grow with the number of
launches.

| The spawned machine… | Backing |
|---|---|
| waits only where it was cut | `Coroutine`: its frame |
| holds a wait inside a segment | `Task`: a stack, whose thunk drives it |
| calls, at any depth, a machine that holds one | `Task`: the callee's first segment runs on the caller's stack, and the same round resumes it |
| only *spawns* such a machine | `Coroutine`: the launch has a stack of its own |

The verdict is `launch_backing` in the lowering's folder. It reads the call
graph under `EdgeSemantics::CallerStack` before the call sites become
`CoroCreate`. A graph that cannot be built leaves every launch a `Task`.

A launched machine differs from a called `async fn` in three ways:

- **None of its body runs at the launch.** A call runs the first segment on the
  caller's stack; a `spawn` hands the machine to whichever carrier takes it.
- **It is abandoned, never cancelled.** Its handle may be given up, and the
  machine runs on to its end, as a task with a stack does.
- **It releases what the launch handed it.** With no thunk to do it after the
  target returned, the frame's teardown calls the launch's reclaim last.

## A drive loop nested inside a resume

A drive loop can be reached from inside a coroutine resume: an unsegmented
`await f.timeout(ms)` or a ternary `await` stays inline in the machine's body rather
than becoming a state. Two independent mechanisms keep the enclosing machine's
park dependency intact across such a nested drive:

1. **The switch trades the running task's own `RESUMING` / `PARK_DEP`** with
   the thread's cells, so a task is entered under its own scheduler state —
   zero for one that never drove a resume, its own machine id for one resumed
   mid-resume — and not the enclosing machine's.
2. **`run_one_round` saves and restores `RESUMING` / `PARK_DEP` around each
   resume**, because a nested drive re-enters it from inside the outer resume,
   and the outer machine's id must be back once the inner one returns.

---

## Accept-loop idiom: awaited recursion (and its frame cost)

`async_check`'s E0721 rejects `await` inside a structured loop **in an
`async fn` body** (the gate is scoped by `in_async_body: f.is_async`), so
the literal canonical server shape —
`while (true) { let c = await listener.acceptAsync(); }` — does not compile
inside an `async fn`. In an ordinary function it does: `main` may loop over
an array of futures and `await` each one, as `async_four_worlds.axle` does
twice.

The idiom the shipped async servers use is **awaited recursion**: an
`async fn` that awaits one accept, handles it, then awaits a recursive call
to itself for the next connection (`preregister_signatures` types the
recursive/forward call as a `Future<T>` up front — see
[IO as futures](../sema/transforms/async-lowering.md#io-as-futures)).

Each recursion level's frame stays live until its own recursive call
resolves, so an unbounded server (no base case, ever-running, the real
"forever" case) accumulates one live frame per connection it has served,
for the process lifetime — a real resource-growth concern for a long-running
service, not just a style preference. It is unverified at scale: no
long-running `compile_pass` sample exists, only a bounded `n = 50` load
test (`tests/samples/compile_pass/concurrency/async_many_clients_one_thread.axle`).

---

## State-machine lowering (sema)

`hir_passes::async_lowering` rewrites an `async fn` body into a flat
state machine before codegen sees it:

```axle
async fn fetch(x: i32) : string {
    let r = await partA(x);
    return r + "!";
}
```

becomes roughly:

```text
fn fetch(__frame: *mut __AsyncFrame$fetch) : i64 {
    while (true) {
        if (__frame.__state == 0) {
            __frame.__pend_0 = partA(__frame.x);     // register the inner future
            __frame.__state = 1;
            return;                                  // suspend
        } else if (__frame.__state == 1) {
            if (!__frame.__pend_0.isDone()) { return; }   // re-entry guard
            __frame.__aw0 = await __frame.__pend_0;
            __frame.__state = DONE;
            return __frame.__aw0 + "!";
        }
    }
}
```

Key invariants:
- `__state` lives at word 0 of the heap frame
  (`axle_hir_core::naming::ASYNC_STATE_FIELD_INDEX == 0`).
- Params and frame-resident locals follow at fields 1..N; one `__pend_k`
  per await site is appended as the segmenter discovers them.
- The state constants are `axle_common::abi::ASYNC_STATE_START == 0` and
  `ASYNC_STATE_DONE == -1`; suspension states are the arm indices between.
- Every yield the machine emits is a **bare `return;`**
  (`HirStmtKind::Return(None)`) — the suspend, the re-entry guard's early
  yield, the fall-off terminator and the dispatch fallback are the same
  node. The resume function's `effective_return_type` is `I64`, so codegen
  turns that bare return into the `0` the scheduler reads as "not done".
- A final `return <expr>` with `__state = DONE` signals completion; the
  value is widened to `i64` by the same convention the spawn thunk uses.

Nine sub-modules plus `mod`, which orchestrates them:

- `normalize` — hoists every `await` into its own `let __awN = await …;`
  statement, the segmenter's single suspension shape.
- `frame` — synthesises the `__AsyncFrame$f` struct: `__state` at field 0,
  then the params, the hoisted locals, and one `__pend_k` per await site.
- `rewrite` — `RefRewriter` turns every `Local` / `Param` into a frame-field
  access, the reads a raising node's own unwind edge holds included, and
  prefixes every `Return` with the `__state = DONE` store.
- `release_nulling` — after the rewrite, names the frame fields the coroutine
  owns (the descriptor a teardown walks) and splices a null store after each
  of their releases.
- `frame_release` — which release each frame field takes at teardown
  (`FieldRelease::preferred`).
- `flag_classes` — which frame fields a drop flag guards the release of, and
  which fields one payload may sit in at once.
- `departure_hoist` — clears a departing value's slots at the statement it
  leaves at, so a raise inside that statement finds them already clear.
- `extract` — the pure statement analysis that recognises the suspension shape
  and mints the `return;` terminators.
- `segments` — splits the statement stream at the await sites and assembles
  the `while(true) { if (__state == k) … }` dispatch machine, including the
  join arms an `if` with awaits in its branches needs.

A segmenter / frame-builder drift (an unappendable pend slot, an await
handle that is neither a coroutine-backed nor a stackful-backed one, an empty
transition target) is
reported as a typed E0001 `lowering_invariant_broken` diagnostic and takes a
well-formed degenerate path, so the program is rejected before codegen
rather than miscompiled.

See [`../sema/transforms/async-lowering.md`](../sema/transforms/async-lowering.md).

---

## Codegen — `axle_coro_create`

The rewritten `async fn` has `effective_return_type = I64` and a single
`HeapOwned` frame parameter. Calling it in the Axle source compiles to:

```llvm
%frame = call ptr @axle_spawn_args_alloc(i64 sizeof_frame)
store i64 0, ptr %frame          ; __state = ASYNC_STATE_START
store i32 %arg, ptr (gep %frame, 1)
%fut = call i64 @axle_coro_create(ptr @fetch, ptr %frame, i64 sizeof, …)
```

The frame ownership transfers to the task table. `axle_coro_start(%fut)` then
calls `resume(frame)` once, on the caller's stack; the runtime calls it again
each round, and the `__state` field drives the dispatch.

See [`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md).

---

## Runtime — event loop (`axle_runtime::coro`, files under `src/concurrency/coro/`)

Split by what each file answers:

| Module | Role |
|---|---|
| `coro/types.rs` | `CoroTask`, its `CoroFrame` and `CoroOrigin` (called, or launched by a `spawn`), and `SlotDrop` (how a frame slot is released at teardown: a value, an array, or a join's collector), `THREAD_POLL_TICK`; re-exports `ResultDrop` (declared in `concurrency/result_drop.rs`), `StashedException` (declared in `exception/stash.rs`) and the `RESUMING` / `PARK_DEP` cells (declared in the leaf `concurrency/resume_cells.rs`; a switch parks them with a context through `task/context_state.rs`, whose `ContextState::trade` is the one value both switch sites trade) |
| `concurrency/result_drop.rs` | `ResultDrop` — how a discarded value is released (a resolved handle's result, a join's element), decoded once from the ABI discriminant |
| `coro/io.rs` | `IoPollable`, `PollInterest`, `RawSocketHandle`, `register_io` / `register_io_eager` |
| `coro/offload/` | `OffloadOutcome` + its slot (`outcome.rs`), the worker pool (`pool.rs`), the first-call gate in front of the one production instance (`gate.rs`), and `register_offload` over the three (`mod.rs`) |
| `coro/round.rs` | one round: resume every runnable machine once, and the first segment of a called one |
| `coro/settlement.rs` | what a resume's outcome becomes: a parked row, a `Done` row, a result posted home, a frame torn down |
| `coro/consume.rs` | what a wait asks of a handle (`consume_or_raise`, `try_consume` / `try_consume_raw`), and `axle_coro_cancel` |
| `coro/join.rs` | the `Async::all` collector (`axle_join_begin` / `_step` / `_count` / `_results` / `_finish`) — see [`join-all.md`](join-all.md) |
| `coro/create.rs` | `axle_coro_create`, `axle_timer_create`, `axle_coro_is_done` (the machine's readiness peek, and the compiler's re-entry guard); its tests are `coro/tests.rs` |

### The waits live with the carrier

The waits the engine exports, `axle_coro_await` and `axle_coro_wait_for`, are
not in this folder. Choosing between parking a task and driving the loop is the
carrier's, so they live in `carrier/drive.rs` beside `axle_await`, and neither
the engine nor the task side names the other.

`axle_coro_await` goes through `carrier::drive::wait_consumed`, the wait every
consuming verb shares:

| Called from | Does |
|---|---|
| a task's stack | parks the task on the handle and lets the carrier frame below drive — no loop ever runs on a task's stack, since it would run the carrier's other tasks above the waiting one, and the wait could not return before every one of them had |
| a frame with no task — `main`, an OS thread's body, a carrier | drives the event loop itself, alternating the two engines below until the awaited handle resolves |

1. `carrier::run_step` — one coroutine round
   (`coro_round::run_one_round`) and one stackful task. The task half is what
   releases a `__pend` slot holding a `Future<T>` handle; the switch trades
   `RESUMING` / `PARK_DEP` with the task's block, so the task runs under its own
   scheduler state — zero until it drives a resume of its own — and cannot
   record a park dependency for the machine that drove it.
2. `coro/scheduler/reactor_advance.rs` owns the IO reactor step, and its
   sibling `coro/idle_park.rs` the park: `advance_io_round` settles the handles the OS
   event queue already reported ready, and when a whole round makes no
   progress `park_idle` / `park_idle_until` block — on `io_poller::wait_ready`
   when any fd is armed; otherwise on the thread's inbox when something owed
   to it is under way (a handoff, a lent task, a carried wake, a waiting frame,
   a filed OS thread); otherwise on the offload completion notify; otherwise,
   on a carrier of the pool, on its inbox again, which a publish nudges; and
   only on a thread nothing can notify, `os_sleep::sleep_at_least` — capped by
   the nearest timer deadline and by `MAX_PARK` (50 ms).

The reactor is `io_poller`, one persistent `Poller` from the `polling` crate per
thread (epoll / kqueue / event ports / IOCP behind one API); there is no
hand-rolled per-OS `poll(2)` / `WSAPoll` path. The queue itself lives in
`axle_reactor`, reached by C symbol so that `polling` — and through it `std` —
stays out of the runtime's dependency graph
([`io-reactor.md`](io-reactor.md)).

### Frame teardown

On completion, exception or cancel, the scheduler calls `CoroFrame::teardown`,
which goes through `spawn_args::teardown_coro_frame`. It releases every owned
field the codegen-emitted descriptor names (each slot by the `SlotDrop` its
`kind` names), then returns the frame block to `frame_pool`. A launched
machine's handed arguments are released after that. This is the SSOT for
frame cleanup: it runs on every exit path, so an owned value built inside an
`async fn` is never leaked.

#### A heap-owned local live across a suspension

It is freed on both the nominal completion path and the throw/unwind path, by
two mechanisms:

- **The completion path.** `drop_insertion::walk::decl::register_owned_object_cleanup`
  registers a scope-exit cleanup for a bare `new T()` that stayed `HeapAlloc`
  inside an `is_async` body. Escape's stack-promotion, whose absence that shape
  would normally signal as "already escaped", never runs there at all — see
  [`../sema/transforms/async-lowering.md`](../sema/transforms/async-lowering.md).
- **The unwind path.** `async_lowering::rewrite` redirects the reads a raising
  node's own unwind edge holds onto the frame, and `segments::emit_suspension`
  carries that edge onto the freshly-minted re-entry `Await` — so the node's
  stamped unwind snapshot, which the throw path re-runs, frees it too.

Guards: `tests/samples/compile_pass/memory/owned_local_freed_across_async_completion.axle`
and `owned_local_freed_on_async_internal_unwind.axle`.

#### A frame's owned fields are released on every teardown path, cancel included

`HirFunction::async_frame_drops` names each field the coroutine is the last
owner of, and the release it needs. Codegen turns it into the
`{offset, kind, dtor}` descriptor `axle_coro_create` hands the runtime, and
`teardown_coro_frame` walks it on completion, on an exception, and on
`axle_coro_cancel` (a `.timeout(ms)` deadline, say).

A frame torn down mid-suspend never reaches the drop statements in its
state-machine arms — the machine simply stops — so that walk is the only thing
that can free what it still holds.

**Three disjoint facts make a field an entry:**

| Source | How it is found |
|---|---|
| a release in the body — `drop_insertion`'s verdict that this scope is the last owner: a string, an owned object, a `Shared<T>` or an owned `T[]` (`FreeArray` / `DropArray`) | `async_lowering::release_nulling`, which **nulls the slot at each release**, in the body and in the unwind edge a raising node carries alike |
| an `owns_ffi_string` local — no release in the body at all, the frame being its sole releaser | the layout records it directly |
| an owned object received as an argument | `FrameLayout::moved_in_param_drops`; a borrowed one counts only where the creation gives it up ([who releases a moved-in argument](../sema/transforms/async-lowering.md#who-releases-a-moved-in-argument)) |

**The null is what lets one descriptor serve every path.** A completed
coroutine reaches the teardown with its released slots null, a cancelled one
with its payloads in place, and every release primitive is null-safe. The
unwind cleanups need it as much as the body: without it, a throw past a live
owned local frees it and leaves the pointer for the teardown to free again.

**A field handed on is kept off the descriptor.** A release is evidence for the
paths that run it. A field the body also reads as a whole value — `return p` on
one path, `drop` on the other — leaves the frame on a path with no release and
no null, and an entry would have the teardown release what the caller now
holds. `release_nulling::handed_on_fields` names every field read that way
outside its releases (a projection `p.a` does not count), and those stay off
the descriptor: a leak on cancel, never a double free. For a `T[]` field the
projections are `buf[i]` and `buf.length`; a `for … of buf` or passing `buf` on
reads it whole.

**A copy between two frame fields widens the payload's component.** `q = p`
puts one payload in two slots; a store of one frame field into another is not a
hand-on, it links the two (`flag_classes::CopyComponents`, closed over chains,
flow-insensitive). The descriptor then holds at most one entry per payload:

| The component | What is filed |
|---|---|
| a member is read whole outside a placed departure | nothing of the component |
| two released members share a guard (both unguarded, or one flag), one of them a member that can be an entry | nothing of the component |
| two released members share a guard, both kept off by their flag (below) | each other released member: neither of the two reaches the descriptor (`FlagClasses::share_a_guard_among_entries`) |
| one released member, or several under distinct flags | each released member; the others (a moved-in parameter the binding copied) stay off |

A flag belongs to one value at a time, so releases under two distinct flags free
two values. Two members under a `LocalRole::DropFlag` (a parted member's slot and
the snapshot a store into it takes) hold that flag's value, never the value
another member is released for under a flag of its own.

A value's release must sit in one slot for its whole life, since the descriptor is
fixed. `drop_insertion` therefore prefers parting to the split in an `async fn`: a
member stored into after `let b = a;` parts from the value, which hands the
value's release to a hidden name at the declaration, before any suspension
([`drop-flags.md`](../sema/transforms/drop-insertion/drop-flags.md)). The snapshot a
split takes at the store is a second slot the value moves to mid-life, so a member
parting refuses (one that is dropped, for instance) keeps the split, and its value
stays off the descriptor: a leak on cancel.

**A departure clears the slots where the value leaves.** A flagged release
(`if (!flag) { release frame.x }`) is filed only if each path that skips it also
empties the slot. A flag `drop_insertion` stamped `LocalRole::DepartureFlag` is
set right before the statement the value leaves at, so `departure_hoist` clears
there: each slot of the value's component the statement reads is lifted into a
temporary, every released slot the flag guards is nulled, and the statement
runs on the temporaries, so a raise inside it finds the slots clear.

| The flag | What is filed |
|---|---|
| a departure flag guarding one slot, its set followed by a statement reading the value whole | the release it guards |
| a departure flag guarding several slots (an unwind edge before a store names the old slot) | nothing it guards |
| a departure set followed by no read of the value (an `await` normalised in between) | nothing it guards |
| a `LocalRole::DropFlag` (a set leaves a value the name does not own, or is chosen at run time, as where a parted member leaves) | nothing it guards |

Every refusal is a leak on cancel, never a double free.

**An owned `T[]` field is released by a function codegen emits for it.** The
runtime has no primitive for an array (the element walk and the buffer's
header and allocator tier are the compiler's), so the entry is
`AsyncFrameArrayDrop` (the function's `async_array_drops`), carrying the body's own `FreeArray` / `DropArray`, and
the descriptor's destructor word points at the emitted function
(`ASYNC_DROP_ARRAY`). A result or a join element of array type stays
unclassified: no statement in a frame says how its release was chosen.
A field two statements release differently (a hand `drop` on one path, the scope's
slot walk on another) is filed once, as the slot walk, when the hand `drop` is one
the walk repeats: a buffer with a header and a tier that tracks no size. The walk
then frees the same buffer from the same pointer and also releases what the slots
own (`frame_release::FieldRelease::preferred`).

- A headerless or size-tracked buffer is not covered by the walk, so neither
  release is filed: a leak on cancel, never a buffer freed from the wrong pointer.
- Two different kinds of value release on one field are not reconciled either:
  neither is filed, and a third entry does not revive the field.
- Entries are gathered layout first, body second, then the own-parameter drops.
Guards: `tests/samples/compile_pass/concurrency/async_cancel_releases_array_frame_field.axle`,
`tests/samples/compile_pass/concurrency/async_frame_array_released_by_hand_on_one_path.axle`.

**A field handed to a `throw` is the exception's, and its slot is cleared —
not omitted.** `throw E(field)` is the one hand-off the frame survives: the
teardown still runs, so dropping the entry would leak the buffer on the path
that returns instead. `release_nulling::ThrownFields::null_in` hoists the
read into a temp and nulls the field after the exception is built — the throw
reads the temp, so the exception stays whole — and the descriptor keeps its
entry for the paths that do not throw and for a cancel. The FFI-string
analysis keeps an `async` body's candidate flagged for the same reason: the
frame owns the release, not a function-exit free.
Guard: `tests/samples/compile_pass/concurrency/async_frame_string_thrown_other_path_released.axle`.

**What still leaks on cancel.** A field gets an entry only when its release has
a runtime counterpart. Two shapes do not: a `Trait` field, whose
`DropTraitObject` release has no `AsyncDropKind` variant, and a buffer whose two
releases disagree, which is neither filed (see above).

Guards:
`tests/samples/compile_pass/memory/owned_local_freed_across_async_completion.axle`,
`owned_local_freed_on_async_internal_unwind.axle`,
`concurrency/async_cancel_releases_owned_frame_field.axle`,
`concurrency/async_frame_field_returned_on_one_path_is_released_once.axle`,
`axle_cli`'s `coro_frame_drop_hir`, and the `teardown_coro_frame` unit tests.

---

## Suspension and re-entry

```text
 resume(frame) ─► switch on __state
   │
   ├─ ASYNC_STATE_START ─► __pend_k = inner;  __state = k;  return 0   (suspend)
   │
   ├─ state k (re-entry guard) ─► is_done(__pend_k)?
   │       no  ─► return 0                                             (suspend)
   │       yes ─► consume __pend_k, run the rest of the body
   │              return v;  __state = ASYNC_STATE_DONE                 (complete)
   │
   └─ ASYNC_STATE_DONE ─► nothing left to run
```

At every `await inner` suspension point, codegen emits:

```llvm
%done = call i1 @axle_coro_is_done(%inner_handle)
br i1 %done, %resume_block, %suspend_block
; suspend_block: ret i64 0
```

`axle_coro_is_done` answers `true` only once consuming the handle would not
block, which is the guard's "already". It also records `PARK_DEP` when called
during a resume (`RESUMING ≠ 0`), so the scheduler can park the machine on its
dependency rather than re-checking every round.

A stackful task runs under its own `RESUMING` / `PARK_DEP`, traded with its
block at the switch (`carrier::run_step` over `TaskControlBlock::parked`). A
task that never drove a resume reads `RESUMING = 0`, so a peek taken inside its
body cannot record a park dependency for the machine that drove it.

`isAlive()` is the other question and the other entry — `axle_task_is_alive`,
a probe that records nothing.

---

## Exceptions across suspensions

A `throw` inside an `async fn` body lands in the thread's exception slot.

**Capture.** The scheduler captures it into the `Done { exception }` entry as an
*owned* value:

| Throw | Captured as |
|---|---|
| a user heap exception | its independently-owned pointer |
| a native throw, whose pointer aliases the single per-thread placeholder | a `NativeCapture`: an owned copy of its message *and* of the class name the throw was resolved to (`None` when the registry could not place it), taken at capture time |

Copying both cells is what keeps a later throw in the same scheduler pass from
overwriting what a still-pending capture would deliver. A capture that copied
only the message would re-read the name from the stash and report the later
throw's class against the earlier one's text.

**Re-raise.** When the awaiter consumes the handle — through `axle_await` or
`axle_coro_await`, the one consume both share — the consume re-stashes the
exception (rebuilding the placeholder and the name stash from the capture
for a native throw), so the post-call poll fires normally on the awaiting
thread.

**Cleanup on the unwind edge.** The `Await` / `AwaitTimeout` node ids carry the
same owned-local cleanup stamp a throwing call gets (drop_insertion's
`CallIdCollector` includes them), so the unwind edge after the consume frees
the locals live across the await instead of leaking them (codegen polls via
`emit_polled_unwind_check` in `exceptions/post_call_check.rs`, called from
`await_op.rs`).

A bare `try`/`catch` around an `await` catches it inline (E0722 narrowed). See
[`../sema/transforms/async-exceptions.md`](../sema/transforms/async-exceptions.md).

---

## Double-await check (E0510)

A `Future<T>` handle is a one-shot consumable, drained on its
first consumption — `await f` or `await f.timeout(ms)`, the two forms that reach
the runtime's `axle_await` door. `hir_checks::double_await` walks each
function with branch- and loop-aware state: `if` arms are joined by
intersecting their exit sets, and a loop **replays its body** once over the
same `awaited` state, so a handle consumed on iteration 1 is re-observed as
already-consumed on iteration 2 and reports **E0510**.

The replay covers every clause of a C-style `for` loop, not just the body:
`init` is walked once (it runs before the loop), while `condition`, `body`
and `update` replay **twice** together. A double-await introduced by the
`update` clause (e.g. `for (…; …; await t)`) is therefore caught, matching
the two-iteration execution. A `(code, span)` dedup keeps a genuine
single-iteration double-await from being double-reported by the replay.

## `Async::sleep` and timers

`Async::sleep(ms)` is `std/concurrent`'s `__axle_stdlib_concurrent_Async_sleep`
native, which calls `axle_timer_create(ms)`. The timer is a
`TaskEntry::Timer { deadline }` in the task table; the scheduler parks until
the nearest deadline when idle.

**Every deadline is monotonic.** A timer's, a `wait_for`'s and the park's own
cap are all an `os_time::Monotonic`, the runtime's own reading of the platform
monotonic clock. The wall clock jumps when the machine is re-synchronised, and
a deadline that moved backwards with it would fire late by however far the
correction went.

**A deadline saturates.** `saturating_deadline(ms)` is the single constructor,
and it clamps rather than wraps, so a delay past the clock's representable end
parks effectively forever instead of resolving at once.

### `await t.timeout(ms)`

It lowers to `axle_coro_wait_for(t, ms)` + branch: if it returns `false`
(deadline hit), emit `axle_coro_cancel(t)` then `axle_raise_timeout`. Every
backing waits there:

- a frame with no task drives the carrier step — the coroutine round and the
  task half alike — until the handle is ready or the deadline passes;
- a task parks on the handle and on the deadline at once
  (`park_until` in `task/side.rs`, which registers a `TaskTable::wake_at` before the
  switch).

On expiry, the cancel:

| Handle | `axle_coro_cancel` |
|---|---|
| a coroutine an `async fn` call created | removes it and tears its frame down |
| a coroutine a `spawn` launched | abandons it, as a stackful task |
| stackful task | abandons it (`TaskTable::abandon`): the task runs on to its end and its outcome is released rather than filed, since nothing can stop a task that owns a stack and may hold a lock |

Only an OS-thread handle makes `axle_coro_wait_for` raise
`IllegalStateException`. It answers `true` then, so the raise rides the
consume edge rather than being overwritten by a `TimeoutException`.

**The lowering materialises `TimeoutException`** — the one exception the
compiler raises on its own behalf, declared by no Axle signature. `main`'s
prologue registers the classes the program *holds*, and a class it does not
hold is a name `axle_native_throw` resolves to no id. A throw with no id
matches no `catch`, `catch e : Exception` included, and aborts as unhandled.

A source that names the class anywhere pulls it in by itself, which is why the
guard (`compile_pass/concurrency/timeout_exception_is_catchable_as_exception.axle`)
deliberately never spells it.

---

## See also

- [`handle-space.md`](handle-space.md) — `TaskEntry::Coro/Done/Timer/Io/Offload`
- [`io-reactor.md`](io-reactor.md) — non-blocking IO integration
- [`../sema/transforms/async-lowering.md`](../sema/transforms/async-lowering.md) — state-machine transform
- [`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md) — codegen half

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Release of a headerless or size-tracked `T[]` buffer in a coroutine frame when the coroutine is cancelled | Not released. Two statements release the field differently, so neither is filed, and the buffer leaks on cancel. The frame's array entry (`AsyncFrameArrayDrop`) covers the other buffers. | Reconcile the two release kinds for one field, selected in `release_nulling`. |
| Release of a `Trait` field in a coroutine frame when the coroutine is cancelled | Not released. `DropTraitObject` has no `AsyncDropKind` counterpart: the runtime has no primitive that dispatches on `__type_id`, so the field leaks on cancel (completion and exception release it through the body's own statement). | An `AsyncDropKind` variant carrying the trait, and a runtime dispatch — an ABI change in `SlotDrop::from_abi`. |
| Frame fields handed on by a return on one path and dropped on another | Kept off the teardown descriptor, so they leak on cancel. The compiler never frees a value the caller now holds. | A handover that moves the field out before the frame is torn down, in `release_nulling`. |
