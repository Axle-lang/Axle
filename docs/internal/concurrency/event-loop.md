# Event loop — how waiting machines are driven

**What.** The state-machine backing of a task: a frame on the heap that returns at
each wait and is resumed by the thread's event loop, with no stack of its own.

**Why.** A server handles many requests that each wait on IO. Each request as a
machine costs a heap frame, so thousands can wait at once.

**How.** Sema clones the spawned body and cuts the clone at its waits
([`machine-clone.md`](machine-clone.md)). Codegen builds the frame. The runtime's
loop resumes each machine until it next waits or ends.

A machine starts in one of two ways:

| Start | Runtime door | First segment |
|---|---|---|
| a `spawn` | `axle_coro_launch` | runs on whichever carrier takes the launch |
| an `await` of another machine, inside one | `axle_coro_create`, then `axle_coro_start` | runs at once, on the caller's stack |

A throw before the first wait is held in the handle and surfaces at the `await`
like any other. `await t` enters the event loop of the awaiting thread: every
machine registered there advances in turn, each to its next wait. Another OS
thread runs its own loop over its own table and reactor — see
[the execution model](README.md#execution-model-one-event-loop-per-thread).

## In the code

| Step | File | Entry point |
|---|---|---|
| Cut the body into states | `crates/2-sema/axle_sema_passes/src/hir_passes/concurrency/machine_lowering/` | `mod.rs` |
| Build and start a frame | `crates/3-codegen/axle_codegen_lowering/src/concurrency/frame/coro_create.rs` | `axle_coro_create` |
| Resume every machine once | `crates/4-runtime/axle_runtime/src/concurrency/coro/round.rs` | `run_one_round` |
| Wait on a handle | `crates/4-runtime/axle_runtime/src/concurrency/carrier/drive.rs` | `axle_await` |
| Block when nothing moves | `crates/4-runtime/axle_runtime/src/concurrency/coro/idle_park.rs` | `park_idle` |

## A suspension point can be any handle

The `__pend` slot holds whatever handle the `await` names, and the one
consuming door `axle_await` dispatches on the entry kind at run time:

| Handle | Driven by |
|---|---|
| `Coro` | the coroutine engine |
| `Stackful` | the carrier's task half |

So a machine may `spawn` a task and `await` it across a suspension
(`task_awaits_a_task.axle`):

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

## A `spawn` of a body that waits

Three questions, three pages:

| Question | Page |
|---|---|
| Does this `spawn` get a stack or a frame, and why? | [`spawn-backing.md`](spawn-backing.md) |
| How does a plain function become a machine, and `spawn sleep(ms)` a timer? | [`machine-clone.md`](machine-clone.md) |
| Who releases what the frame holds, on completion and raise? | [`frame-teardown.md`](frame-teardown.md) |

## A drive loop nested inside a resume

A drive loop can be reached from inside a coroutine resume: an `await` in a
`match` guard stays inline in the machine's body rather than becoming a state.
Two independent mechanisms keep the enclosing machine's park dependency intact across such a nested drive:

1. **The switch trades the running task's own `RESUMING` / `PARK_DEP`** with
   the thread's cells, so a task is entered under its own scheduler state —
   zero for one that never drove a resume, its own machine id for one resumed
   mid-resume — and not the enclosing machine's.
2. **`run_one_round` saves and restores `RESUMING` / `PARK_DEP` around each
   resume**, because a nested drive re-enters it from inside the outer resume,
   and the outer machine's id must be back once the inner one returns.

---

## State-machine lowering (sema)

`hir_passes::concurrency::machine_lowering` rewrites a clone's body into a flat
state machine before codegen sees it. The clone of

```axle
fn fetch(x : i32) : string {
    let r : string = partA(x);      // partA waits
    return r + "!";
}
```

becomes roughly:

```text
fn fetch$machine(__frame: *mut __MachineFrame$fetch$machine) : i64 {
    while (true) {
        if (__frame.__state == 0) {
            __frame.__pend_0 = partA$machine(__frame.x);     // register the inner future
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
  (`axle_hir_core::naming::MACHINE_STATE_FIELD_INDEX == 0`).
- Params and frame-resident locals follow at fields 1..N; one `__pend_k`
  per await site is appended as the segmenter discovers them.
- The state constants are `axle_common::abi::MACHINE_STATE_START == 0` and
  `MACHINE_STATE_DONE == -1`; suspension states are the arm indices between.
- Every yield the machine emits is a **bare `return;`**
  (`HirStmtKind::Return(None)`) — the suspend, the re-entry guard's early
  yield, the fall-off terminator and the dispatch fallback are the same
  node. The resume function's `effective_return_type` is `I64`, so codegen
  turns that bare return into the `0` the scheduler reads as "not done".
- A final `return <expr>` with `__state = DONE` signals completion; the
  value is widened to `i64` by the same convention the spawn thunk uses.

The sub-modules, one job each, are listed in
[`machine-lowering.md`](../sema/transforms/machine-lowering.md).

A segmenter / frame-builder drift is reported as a typed E0001
`lowering_invariant_broken` diagnostic:

- an unappendable pend slot;
- an await handle backed neither by a coroutine nor by a stack;
- an empty transition target.

The pass takes a well-formed degenerate path, so the program is rejected before
codegen rather than miscompiled.

See [`../sema/transforms/machine-lowering.md`](../sema/transforms/machine-lowering.md).

---

## Codegen — `axle_coro_create`

The resume function has `effective_return_type = I64` and a single `HeapOwned`
frame parameter. A machine that awaits it builds and starts it:

```llvm
%frame = call ptr @axle_spawn_args_alloc(i64 sizeof_frame)
store i64 0, ptr %frame          ; __state = MACHINE_STATE_START
store i32 %arg, ptr (gep %frame, 1)
%fut = call i64 @axle_coro_create(ptr @"fetch$machine", ptr %frame, i64 sizeof, …)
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
| `coro/types.rs` | `CoroTask`, `CoroFrame`, `CoroOrigin`, `SlotDrop`, `THREAD_POLL_TICK`; [re-exports](#what-corotypesrs-re-exports) |
| `concurrency/result_drop.rs` | `ResultDrop` — how a discarded value is released (a resolved handle's result, a join's element), decoded once from the ABI discriminant |
| `coro/io.rs` | `IoPollable`, `PollInterest`, `RawSocketHandle`, `register_io` / `register_io_eager` |
| `coro/offload/` | `OffloadOutcome` + its slot (`outcome.rs`), the worker pool (`pool.rs`), the first-call gate in front of the one production instance (`gate.rs`), and `register_offload` over the three (`mod.rs`) |
| `coro/round.rs` | one round: resume every runnable machine once, and the first segment of a called one |
| `coro/settlement.rs` | what a resume's outcome becomes: a parked row, a `Done` row, a result posted home, a frame torn down |
| `coro/consume.rs` | what a wait asks of a handle (`consume_or_raise`, `try_consume` / `try_consume_raw`), and `axle_coro_cancel` |
| `coro/join.rs` | the `Future::all` collector (`axle_join_begin` / `_step` / `_count` / `_results` / `_finish`) — see [`join-all.md`](join-all.md) |
| `coro/create.rs` | `axle_coro_create`, `axle_timer_create`, `axle_deadline`, `axle_coro_is_done`, `axle_coro_is_done_by` |
| `coro/scheduler.rs`, `coro/scheduler/` | IO advancement: `reactor_advance.rs`, `capture.rs`, `registration.rs`, `look_budget.rs`, `messages.rs` |
| `coro/idle_park.rs` | where a carrier blocks when a round made no progress |
| `coro/io_poller.rs`, `coro/io_abandon.rs` | the loop's view of the reactor; a socket closed under a pending future |
| `coro/primitive_wait.rs`, `coro/holder.rs` | a wait on a primitive held as a row; the identity a primitive records |
| `coro/future_word.rs` | a native's result as the word a `Future` settles with |

### What `coro/types.rs` re-exports

- `SlotDrop` says how a frame slot is released at teardown: a value (an array
  included) or a join's collector.
- `CoroOrigin` says whether the machine was called or launched by a `spawn`.
- `ResultDrop` is declared in `concurrency/result_drop.rs`, `StashedException`
  in `exception/stash.rs`.
- The `RESUMING` / `PARK_DEP` cells live in the leaf `concurrency/resume_cells.rs`.
  A switch parks them through `task/context_state.rs`, whose
  `ContextState::trade` is the one value both switch sites trade.

The machine's two readiness peeks, `axle_coro_is_done` and
`axle_coro_is_done_by`, are what the compiler's re-entry guard calls. The tests
of `create.rs` are `coro/tests.rs` and `coro/deadline_tests.rs`.

### The waits live with the carrier

The waits the engine exports, `axle_coro_await` and `axle_coro_wait_until`, are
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

**What a round calls progress.** A resume moved its machine on when the machine
finished, changed state, or yielded with nothing pending. The last is a loop: a
turn whose calls answer at once comes back to the state it left, and reading the
state word alone would send the thread to sleep beside a runnable machine. A
machine that yields on a dependency without changing state was woken for nothing.

**What bounds a round.** A round makes at most `PASSES_PER_ROUND` passes over the
runnable machines, then lets the step go on. A loop that never parks is runnable
after every pass, so without the bound the thread's tasks, inbox and timers would
wait for its end.

The reactor is `io_poller`, one persistent `Poller` from the `polling` crate per
thread (epoll / kqueue / event ports / IOCP behind one API); there is no
hand-rolled per-OS `poll(2)` / `WSAPoll` path. The queue itself lives in
`axle_reactor`, reached by C symbol so that `polling` — and through it `std` —
stays out of the runtime's dependency graph
([`io-reactor.md`](io-reactor.md)).

### Frame teardown

On completion or exception, `CoroFrame::teardown` releases every field
the frame still owns, then the frame block. Which fields those are, and why one
descriptor serves every path, is on [`frame-teardown.md`](frame-teardown.md).

---

## Suspension and re-entry

```text
 resume(frame) ─► switch on __state
   │
   ├─ MACHINE_STATE_START ─► __pend_k = inner;  __state = k;  return 0   (suspend)
   │
   ├─ state k (re-entry guard) ─► is_done(__pend_k)?
   │       no  ─► return 0                                             (suspend)
   │       yes ─► consume __pend_k, run the rest of the body
   │              return v;  __state = MACHINE_STATE_DONE                 (complete)
   │
   └─ MACHINE_STATE_DONE ─► nothing left to run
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

A wait with a deadline calls `axle_coro_is_done_by(handle, deadline)`. It answers
`true` once the deadline has passed as well, and until then owes the machine a
wake at it (`TaskTable::wake_at`) beside the dependency. A handle that settles
first takes that wake back, and a guard that answers `true` records no
`PARK_DEP`: the machine may be about to give the handle up.

A stackful task runs under its own `RESUMING` / `PARK_DEP`, traded with its
block at the switch (`carrier::run_step` over `TaskControlBlock::parked`). A
task that never drove a resume reads `RESUMING = 0`, so a peek taken inside its
body cannot record a park dependency for the machine that drove it.

`isAlive()` is the other question and the other entry — `axle_task_is_alive`,
a probe that records nothing.

---

## Exceptions across suspensions

A `throw` inside a machine lands in the thread's exception slot.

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

A `try`/`catch` around an `await` catches it in the resume that consumes it. See
[`../sema/transforms/machine-exceptions.md`](../sema/transforms/machine-exceptions.md).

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

## Timers

`spawn sleep(ms)`, and a `sleep(ms)` inside a machine, both call
`axle_timer_create(ms)`. The timer is a
`TaskEntry::Timer { deadline }` in the task table; the scheduler parks until
the nearest deadline when idle.

**Every deadline is monotonic.** A timer's, a bounded wait's and the park's own
cap are all an `os_time::Monotonic`, the runtime's own reading of the platform
monotonic clock. The wall clock jumps when the machine is re-synchronised, and
a deadline that moved backwards with it would fire late by however far the
correction went.

**A deadline saturates.** `saturating_deadline(ms)` is the single constructor,
and it clamps rather than wraps, so a delay past the clock's representable end
parks effectively forever instead of resolving at once.

### `await t.timeout(ms)`

The delay becomes an instant once, where the wait begins (`axle_deadline(ms)`).
It lowers to `axle_coro_wait_until(t, deadline)` + branch: if it returns `false`
(deadline hit), emit `axle_coro_cancel(t)` then `axle_raise_timeout`. Every
backing waits there:

- a frame with no task drives the carrier step — the coroutine round and the
  task half alike — until the handle is ready or the deadline passes;
- a task parks on the handle and on the deadline at once
  (`park_until` in `task/side.rs`, which registers a `TaskTable::wake_at` before the
  switch and takes it back when the handle came first);
- a machine was cut there: its guard returned until one of the two came, so the
  wait finds its answer at once.

On expiry, the cancel:

| Handle | `axle_coro_cancel` |
|---|---|
| a task, with a stack or without | abandons it (`TaskTable::abandon`): it runs on to its end and its outcome is released rather than filed, since it may hold a lock |
| a timer, a socket wait, a `Future::all` waiting for a child | drops the row: it runs no code of the program |

Only an OS-thread handle makes `axle_coro_wait_until` raise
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

- [`spawn-backing.md`](spawn-backing.md) — which `spawn` takes a stack and which takes a frame
- [`coroutine-lifecycle.md`](coroutine-lifecycle.md) — one machine from its launch to its teardown
- [`machine-clone.md`](machine-clone.md) — the second body of a spawned plain function, and a spawned native
- [`frame-teardown.md`](frame-teardown.md) — who releases what a frame holds
- [`handle-space.md`](handle-space.md) — `TaskEntry::Coro/Done/Timer/Io/Offload`
- [`io-reactor.md`](io-reactor.md) — non-blocking IO integration
- [`../sema/transforms/machine-lowering.md`](../sema/transforms/machine-lowering.md) — state-machine transform
- [`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md) — codegen half

## Limits / Uncabled

What has no entry in the frame's descriptor is listed on
[`frame-teardown.md`](frame-teardown.md#what-has-no-entry); the shapes that keep a
stack are on [`spawn-backing.md`](spawn-backing.md#why-a-frame-keeps-a-stack).
