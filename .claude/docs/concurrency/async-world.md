# Async world — `async fn` / `Future<T>`

Calling an `async fn` runs nothing. It registers a coroutine state machine
in the task table and returns a `Future<T>` handle. `await f` enters the
cooperative **event loop** on the calling thread: every registered machine
advances round-robin, each running to its next suspension point, so N
coroutines interleave on ONE thread.

---

## Accept-loop idiom: awaited recursion (and its frame cost)

`async_check`'s E0721 rejects `await` inside any structured loop, so the
literal canonical server shape —
`while (true) { let c = await listener.acceptAsync(); }` — does not
compile. The idiom the shipped samples use instead is **awaited
recursion**: an `async fn` that awaits one accept, handles it, then
awaits a recursive call to itself for the next connection (`preregister_signatures`
types the recursive/forward call as `Future<T>` up front — see
[`../sema/transforms/async-lowering.md`](../sema/transforms/async-lowering.md)
§"IO as futures" — so this is the documented "await-server-by-recursion"
pattern, not an incidental workaround).

This is the only accept-loop idiom available today. Each recursion level's
frame stays live until its own recursive call resolves, so an unbounded
server (no base case, ever-running, the real "forever" case) accumulates
one live frame per historical connection for the process lifetime — a real
resource-growth concern for a long-running service, not just a style
preference. It is unverified at scale: no long-running `compile_pass`
sample exists, only a bounded `n = 50` load test
(`tests/samples/compile_pass/concurrency/async_many_clients_one_thread.axle`).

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
            __frame.__pend_0 = partA(__frame.x);      // register the inner future
            __frame.__state = 1; return 0             // suspend
        } else if (__frame.__state == 1) {
            if !isDone(__frame.__pend_0) { return 0 } // re-entry guard
            let r = await __frame.__pend_0;
            __frame.__state = DONE; return widen(r + "!")
        }
    }
}
```

Key invariants:
- `__state` lives at word 0 of the heap frame (field index 0).
- Params and frame-resident locals follow at fields 1..N.
- A suspension `return 0` signals "not done yet" to the scheduler.
- A final `return widened_result` with `__state = DONE` signals completion.

Five sub-modules: `normalize` (hoist every `await` into its own
`let __awN = await …;` statement — the segmenter's single suspension
shape), `frame` (synthesise the `__AsyncFrame$f` struct: `__state` at
field 0, params, hoisted locals, then one `__pend_k` per await site),
`rewrite` (`RefRewriter` — every `Local` / `Param` becomes a
frame-field access, every `Return` is prefixed with the
`__state = DONE` store), `segments` (split the statement stream at the
await sites and assemble the `while(true)` dispatch machine), `mod`
(orchestrate).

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

## Runtime — event loop (`axle_runtime::concurrency::coro/`)

Split into six sub-modules:

| Module | Role |
|---|---|
| `coro/types.rs` | `CoroTask`, `StashedException`, `ResultDrop` (payload-release classification of a resolved handle), `RESUMING`/`PARK_DEP` thread-locals, `THREAD_POLL_TICK` |
| `coro/io.rs` | `IoPollable`, `PollInterest`, `RawSocketHandle`, `register_io` / `register_io_eager` |
| `coro/offload.rs` | `OffloadOutcome`, `register_offload` (blocking work on a 4-worker pool) |
| `coro/consume.rs` | `axle_coro_await`, `axle_future_wait_for`, `axle_future_cancel` |
| `coro/join.rs` | the `await all` collector (`axle_join_begin` / `_step` / `_take_raw` / `_finish`) — see [`join-all.md`](join-all.md) |
| `coro/mod.rs` | `axle_coro_create`, `axle_timer_create`, `axle_future_is_done` + tests |

The event loop is driven from `axle_coro_await` (`coro/consume.rs`), which
alternates two engines until the awaited handle resolves:
1. `coro_round::run_one_round` drains the runnable coroutines from the
   `TaskTable` and resumes each (the coroutine resume engine).
2. `coro_scheduler.rs` owns the IO reactor and park: it attempts all pending
   IO futures (non-blocking syscall round via `advance_io_round`) and, if
   nothing progressed, parks to the nearest timer deadline via `poll_fds` —
   `WSAPoll` (Windows) or `poll(2)` (Unix) — watching all pending IO fds.

### Frame teardown

On completion, exception or cancel, the scheduler calls
`thread::teardown_coro_frame` which frees owned `AxleString` fields first
(via the codegen-emitted offset descriptor), then releases the frame block
back to `frame_pool`. This is the SSOT for frame cleanup — it runs on every
exit path so a string built inside an `async fn` is never leaked.

A heap-owned class local live across a suspension is now freed correctly on
BOTH the nominal completion path and the throw/unwind path — closed by two
fixes: `drop_insertion::handle_decl::register_owned_object_cleanup` now
registers a scope-exit cleanup for a bare `new T()` that stayed `HeapAlloc`
inside an `is_async` body (escape's stack-promotion, whose absence that
shape would normally signal as "already escaped", never runs there at all —
see [`../../sema/transforms/async-lowering.md`](../../sema/transforms/async-lowering.md)),
and `async_lowering::rewrite::rewrite_unwind_cleanups` +
`segments::emit_suspension`'s re-key close the matching gap on the stamped
`call_site_unwind_cleanups` snapshot the throw path re-runs. Guards:
`tests/samples/compile_pass/memory/owned_local_freed_across_async_completion.axle`
and `owned_local_freed_on_async_internal_unwind.axle`.

**Known limitation — heap-owned frame local leaks on mid-suspend cancel.**
The frame teardown descriptor (`async_owned_string_fields`, stamped by
`async_lowering::frame`) enumerates only the frame's **FFI-string** fields.
A heap-owned class or array local hoisted onto the frame and live across an
`await` still leaks when the future is cancelled (`axle_future_cancel`, e.g.
after a `.timeout(ms)` deadline): the frame is a headerless `Struct` with no
synthesised destructor, and the state-machine arms' drop statements — the
mechanism the paragraph above fixed for completion and throw — never run at
all on a mid-suspend cancel (the machine never reaches them). Closing it
needs either a teardown list generalised to every heap-owned frame field
(codegen + runtime, `coro_create.rs` / `teardown_coro_frame`) or an
`async_check` gate rejecting such a local live across a suspension (which
needs a liveness-across-await analysis); tracked in
[`../../roadmap/remaining.md`](../../roadmap/remaining.md).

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
snapshotted (an owned copy of its message + class id) at capture time, so a
later throw in the same scheduler pass cannot overwrite the message a still-
pending capture would deliver. When the awaiter consumes the handle,
`axle_coro_await` re-stashes the exception (rebuilding the placeholder from
the snapshot for a native throw) so the post-call poll fires normally on the
awaiting thread. The `Await` / `AwaitTimeout` node ids carry the same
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
the nearest deadline when idle.

`f.timeout(ms)` lowers to `axle_future_wait_for(f, ms)` + branch: if it
returns `false` (deadline hit), emit `axle_future_cancel(f)` then
`axle_raise_timeout`.

---

## See also

- [`handle-space.md`](handle-space.md) — `TaskEntry::Coro/Done/Timer/Io/Offload`
- [`io-reactor.md`](io-reactor.md) — non-blocking IO integration
- [`../sema/transforms/async-lowering.md`](../sema/transforms/async-lowering.md) — state-machine transform
- [`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md) — codegen half