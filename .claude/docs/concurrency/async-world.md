# Async world — `async fn` / `Future<T>`

Calling an `async fn` runs nothing. It registers a coroutine state machine
in **this thread's** task table and returns a `Future<T>` handle. `await f`
enters the cooperative **event loop** of the awaiting thread: every machine
registered there advances round-robin, each running to its next suspension
point, so N coroutines interleave on that one thread. Another OS thread runs
its own independent loop over its own table and reactor — see
[`README.md`](README.md) §"Execution model".

A suspension point does not have to be another coroutine. The `__pend`
slot holds whatever handle the `await` names, and the `AwaitRuntime` stamp
on the re-entry `HirAwait` says how to consume it: `Future<T>` →
`axle_coro_await` (`AwaitRuntime::Coro`), `Task<T>` → `axle_thread_await`
(`AwaitRuntime::Thread`). So an `async fn` may `spawn` a thread and
`.join()` it across a suspension (`async_joins_task.axle`).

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
recursive/forward call as `Future<T>` up front — see
[`../sema/transforms/async-lowering.md`](../sema/transforms/async-lowering.md)
§"IO as futures").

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

```
async fn fetch(x: i32) : string {
    let r = await partA(x);
    return r + "!";
}
```

becomes roughly:

```
fn fetch(__frame: *mut __AsyncFrame$fetch) : i64 {
    while (true) {
        if (__frame.__state == 0) {
            __frame.__pend_0 = partA(__frame.x);     // register the inner future
            __frame.__state = 1;
            return;                                  // suspend
        } else if (__frame.__state == 1) {
            if (!isDone(__frame.__pend_0)) { return; }   // re-entry guard
            __frame.__aw0 = await __frame.__pend_0;
            __frame.__state = DONE;
            return __frame.__aw0 + "!";
        }
    }
}
```

Key invariants:
- `__state` lives at word 0 of the heap frame
  (`axle_hir::naming::ASYNC_STATE_FIELD_INDEX == 0`).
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

Five sub-modules plus `mod` (orchestrate): `normalize` (hoist every `await`
into its own `let __awN = await …;` statement — the segmenter's single
suspension shape), `frame` (synthesise the `__AsyncFrame$f` struct:
`__state` at field 0, params, hoisted locals, then one `__pend_k` per await
site), `rewrite` (`RefRewriter` — every `Local` / `Param` becomes a
frame-field access, every `Return` is prefixed with the `__state = DONE`
store; the same walk re-points the snapshotted cleanup statements a raising
node carries on its own unwind edge at the frame fields), `extract` (the
pure statement analysis that
recognises the suspension shape and mints the `return;` terminators),
`segments` (split the statement stream at the await sites and assemble the
`while(true) { if (__state == k) … }` dispatch machine, including the join
arms an `if` with awaits in its branches needs).

A segmenter / frame-builder drift (an unappendable pend slot, an await
handle that is neither `Future` nor `Task`, an empty transition target) is
reported as a typed E0001 `pass_schedule_invalid` diagnostic and takes a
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

The frame ownership transfers to the task table. The runtime calls
`resume(frame)` each round; the `__state` field drives the dispatch.

See [`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md).

---

## Runtime — event loop (`axle_runtime::coro`, files under `src/concurrency/coro/`)

Split into six sub-modules:

| Module | Role |
|---|---|
| `coro/types.rs` | `CoroTask`, `StashedException`, `ResultDrop` (payload-release classification of a resolved handle), `RESUMING`/`PARK_DEP` thread-locals, `THREAD_POLL_TICK` |
| `coro/io.rs` | `IoPollable`, `PollInterest`, `RawSocketHandle`, `register_io` / `register_io_eager` |
| `coro/offload/` | `OffloadOutcome` + its slot (`outcome.rs`), the worker pool (`pool.rs`), the first-call gate in front of the one production instance (`gate.rs`), and `register_offload` over the three (`mod.rs`) |
| `coro/consume.rs` | `axle_coro_await`, `axle_future_wait_for`, `axle_future_cancel` |
| `coro/join.rs` | the `await all` collector (`axle_join_begin` / `_step` / `_take_raw` / `_finish`) — see [`join-all.md`](join-all.md) |
| `coro/mod.rs` | `axle_coro_create`, `axle_timer_create`, `axle_future_is_done` + tests |

The event loop is driven from `axle_coro_await` (`coro/consume.rs`), which
alternates two engines until the awaited handle resolves:
1. `coro_round::run_one_round` drains the runnable coroutines from this
   thread's `TaskTable` and resumes each (the coroutine resume engine).
2. `coro/scheduler.rs` owns the IO reactor step and the park:
   `advance_io_round` settles the handles the OS event queue already
   reported ready, and when a whole round makes no progress `park_idle` /
   `park_idle_until` block — on `io_poller::wait_ready` when any fd is
   armed, otherwise on the offload completion notify or
   `os_time::sleep_at_least` — capped by the nearest timer deadline and by
   `MAX_PARK` (50 ms).

The reactor is `io_poller`, one persistent `Poller` from the `polling` crate per
thread (epoll / kqueue / event ports / IOCP behind one API); there is no
hand-rolled per-OS `poll(2)` / `WSAPoll` path. The queue itself lives in
`axle_reactor`, reached by C symbol so that `polling` — and through it `std` —
stays out of the runtime's dependency graph
([`io-reactor.md`](io-reactor.md)).

### Frame teardown

On completion, exception or cancel, the scheduler calls
`spawn_args::teardown_coro_frame` which frees owned `AxleString` fields first
(via the codegen-emitted offset descriptor), then releases the frame block
back to `frame_pool`. This is the SSOT for frame cleanup — it runs on every
exit path so a string built inside an `async fn` is never leaked.

A heap-owned class local live across a suspension is freed on
BOTH the nominal completion path and the throw/unwind path — closed by two
fixes: `drop_insertion::handle_decl::register_owned_object_cleanup`
registers a scope-exit cleanup for a bare `new T()` that stayed `HeapAlloc`
inside an `is_async` body (escape's stack-promotion, whose absence that
shape would normally signal as "already escaped", never runs there at all —
see [`../sema/transforms/async-lowering.md`](../sema/transforms/async-lowering.md)),
and `async_lowering::rewrite` (redirecting the reads a raising node's own
unwind edge holds onto the frame) plus `segments::emit_suspension` (carrying
that edge onto the freshly-minted re-entry `Await`) close the matching gap on
the node's stamped unwind snapshot the throw path re-runs. Guards:
`tests/samples/compile_pass/memory/owned_local_freed_across_async_completion.axle`
and `owned_local_freed_on_async_internal_unwind.axle`.

**A frame's owned fields are released on every teardown path, cancel
included.** `HirFunction::async_frame_drops` names each field the coroutine is
the last owner of and the release it needs; codegen turns it into the
`{offset, kind, dtor}` descriptor `axle_coro_create` hands the runtime, and
`teardown_coro_frame` walks it on completion, on an exception, and on
`axle_future_cancel` (a `.timeout(ms)` deadline, say). A frame torn down
mid-suspend never reaches the drop statements in its state-machine arms — the
machine simply stops — so that walk is the only thing that can free what it
still holds.

Two facts make a field an entry, and they are disjoint. A release in the body
is `drop_insertion`'s verdict that this scope is the last owner; those are
found by `async_lowering::release_nulling`, which **nulls the slot at each
release** — in the body and in the unwind edge a raising node carries alike.
An `owns_ffi_string` local has no release in the body at all, the frame being
its sole releaser, so the layout records it directly.

The null is what lets one descriptor serve every path: a completed coroutine
reaches the teardown with its released slots null, a cancelled one with its
payloads in place, and every release primitive is null-safe. The unwind
cleanups need it as much as the body: without it a throw past a live owned
local frees it and leaves the pointer for the teardown to free again.

A release is evidence for the paths that run it. A field the body also reads
as a whole value — `return p` on one path, `drop` on the other — leaves the
frame on a path with no release and no null, and an entry would have the
teardown release what the caller now holds. `release_nulling::handed_on_fields`
names every field read that way outside its releases (a projection `p.a` does
not count), and those stay off the descriptor: a leak on cancel, never a
double free.

The kind is read off the release statement, so what still leaks on cancel is
a release with no runtime counterpart: a `T[]` field, whose buffer carries a
`[capacity|length]` header none of the three primitives accounts for. Guards:
`tests/samples/compile_pass/memory/owned_local_freed_across_async_completion.axle`,
`owned_local_freed_on_async_internal_unwind.axle`,
`concurrency/async_cancel_releases_owned_frame_field.axle`,
`concurrency/async_frame_field_returned_on_one_path_is_released_once.axle`,
`axle_cli`'s `coro_frame_drop_hir`, and the `teardown_coro_frame` unit tests.

---

## Suspension and re-entry

At every `await inner` suspension point, codegen emits:

```llvm
%done = call i1 @axle_future_is_done(%inner_handle)
br i1 %done, %resume_block, %suspend_block
; suspend_block: ret i64 0
```

`axle_future_is_done` also records `PARK_DEP` when called during a resume
(`RESUMING ≠ 0`), so the scheduler can park the machine on its dependency
rather than re-checking every round.

---

## Exceptions across suspensions

A `throw` inside an `async fn` body lands in the thread's exception slot.
The scheduler captures it into the `Done { exception }` entry as an *owned*
value: a user heap exception keeps its independently-owned pointer, while a
native throw — whose pointer aliases the single per-thread placeholder — is
captured (a `NativeCapture`: an owned copy of its message *and* of the class
name the throw was resolved to, `None` when the registry could not place it)
at capture time, so a later throw in the same scheduler pass cannot overwrite
either cell a still-pending capture would deliver. A capture that copied only
the message would re-read the name from the stash and report the later
throw's class against the earlier one's text. When the awaiter consumes the
handle, `axle_coro_await` re-stashes the exception (rebuilding the placeholder
and the name stash from the capture for a native throw) so the post-call poll
fires normally on the awaiting thread. The `Await` / `AwaitTimeout` node ids carry the same
owned-local cleanup stamp a throwing call gets (drop_insertion's
`CallIdCollector` includes them), so the unwind edge after the consume
frees the locals live across the await instead of leaking them (codegen
polls via `emit_post_call_unwind_check` in `await_op.rs`). A bare
`try`/`catch` around an `await` catches it inline (E0722 narrowed). See [`../sema/transforms/async-exceptions.md`](../sema/transforms/async-exceptions.md).

---

## Double-await check (E0510)

A `Task<T>` / `Future<T>` handle is a one-shot consumable, drained on its
first `await` (or `.join()`). `hir_checks::double_await` walks each function
with branch- and loop-aware state: `if` arms are joined by intersecting
their exit sets, and a loop **replays its body** once over the same
`awaited` state, so a handle awaited on iteration 1 is re-observed as
already-consumed on iteration 2 and reports **E0510**.

The replay covers every clause of a C-style `for` loop, not just the body:
`init` is walked once (it runs before the loop), while `condition`, `body`
and `update` replay **twice** together. A double-await introduced by the
`update` clause (e.g. `for (…; …; t.join())`) is therefore caught, matching
the two-iteration execution. A `(code, span)` dedup keeps a genuine
single-iteration double-await from being double-reported by the replay.

## `Async::sleep` and timers

`Async::sleep(ms)` is `std/concurrent`'s `__axle_stdlib_concurrent_Async_sleep`
native, which calls `axle_timer_create(ms)`. The timer is a
`TaskEntry::Timer { deadline }` in the task table; the scheduler parks until
the nearest deadline when idle. Every deadline — a timer's, a `wait_for`'s, the
park's own cap — is an `os_time::Monotonic`, the runtime's own reading of the
platform monotonic clock: the wall clock jumps when the machine is
re-synchronised, and a deadline that moved backwards with it would fire late by
however far the correction went. `saturating_deadline(ms)` is the single
constructor, and it clamps rather than wraps, so a delay past the clock's
representable end parks effectively forever instead of resolving at once.

`f.timeout(ms)` lowers to `axle_future_wait_for(f, ms)` + branch: if it
returns `false` (deadline hit), emit `axle_future_cancel(f)` then
`axle_raise_timeout`.

Its sema lowering also **materialises `TimeoutException`** — the one exception
the compiler raises on its own behalf, declared by no Axle signature. `main`'s
prologue registers the classes the program *holds*, and a class it does not
hold is a name `axle_native_throw` resolves to no id; a throw with no id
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