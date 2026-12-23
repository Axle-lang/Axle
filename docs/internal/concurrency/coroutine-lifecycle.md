# Coroutine lifecycle — one `async fn` call, from source to teardown

**What.** This page follows one coroutine through every stage the compiler and the runtime give it, from the `async fn` in the source to the frame being released.

**Why.** The mechanism crosses five layers: sema rewrites the body, codegen emits the frame and the calls, the runtime resumes the frame, and the await consumes the result. A reader who knows one layer cannot see where a frame is freed. This page names the entry, the exit and the guard of each stage.

**How.** Each stage is a short section: its entry, its exit, its source file and the test that holds it. The stages run in the order of the diagram below. The spawn-side choice of backing is on [`spawn-backing.md`](spawn-backing.md).

## The whole path

```text
 source            async fn nap(ms : i32) : i32 { await Async::sleep(ms); return ms; }
   │               let f : Future<i32> = nap(1);      await f;
   ▼
 pre-check rows    native_launch · machine_clone · lent_arguments
   │
   ▼
 checks            async_check (E0721 E0722 E0723 E0725 E0726 E0767 E0769)
   │               double_await (E0510) · exception_check (E0005)
   ▼
 async_lowering    normalize → frame → rewrite → segments
   │               every call of nap becomes CoroCreate
   ▼
 backing verdict   launch_backing (only for a spawn)
   │
   ▼
 codegen           coro_create::start_coroutine
   │               axle_coro_create(…)  then  axle_coro_start(h)
   ▼
 runtime           first segment on the caller's stack
   │               round: resume · Done or Yielded · settle
   ▼
 await             axle_await(h) → consume the row → value, or raise
   │
   ▼
 teardown          frame freed on completion, raise, cancel, or abandon
```

## 1. Source

**Entry.** An `async fn` declaration, and a call of it written in a body.

**Exit.** A call expression whose callee is the `async fn`. Sema has not yet rewritten it.

**Source.** `crates/2-sema/axle_sema_lowering/src/hir_builder/` (the call names the function, its type is `Future<T>`).

```axle
use std::concurrent::{ Async };

async fn nap(ms : i32) : i32 {
    await Async::sleep(ms);
    return ms;
}

fn main() : i32 {
    let f : Future<i32> = nap(1);
    return await f;
}
```

The call `nap(1)` is the `CoroCreate` of the stages below. The snippet checks as written.

**Guard.** `tests/samples/compile_pass/concurrency/async_awaits_future.axle`, the sample the codegen IR tests call directly.

## 2. Pre-check rows

Three rewrites run before any check. They decide what the checks and the machine will see.

| Row | Source | What it does | Guard |
|---|---|---|---|
| `native_launch` | `crates/2-sema/axle_sema_passes/src/hir_passes/concurrency/native_launch.rs` | `spawn sleep(ms)` becomes a call of the timer's suspend form. No machine is built. | `test_native_launch_spawned_sleep_is_its_timer` |
| `machine_clone` | `…/concurrency/machine_clone/mod.rs` | A plain function that a `spawn` runs and whose frame form is `Machine` gets an `async` clone named `f$machine`. The natural body stays plain. | `test_machine_clone_spawned_sleeper_runs_its_async_clone` |
| `lent_arguments` | `…/concurrency/lent_arguments.rs` | Settles who releases a borrowed argument: `CallerKeeps` for an `await` or a `spawn`, `FrameTakesOver` otherwise. | `test_lent_arguments_awaited_in_place_stay_with_the_caller` in the same file |

The clone is an `async fn` the compiler wrote, so every later stage reads it as a source `async fn`.

## 3. The checks

**Entry.** The built HIR with the pre-check rows applied.

**Exit.** Diagnostics, or a clean program. The checks change nothing.

| Check | Judges | Code |
|---|---|---|
| `async_check` | a wait in a loop, in a `try … finally`, `defer` or `synchronized` | E0721, E0722 |
| `async_check` | `async fn main`, an arena allocation, a body with no `await` | E0723, E0725, E0726 |
| `async_check` | a call from an async body to a plain frame that waits | E0767 |
| `async_check` | a launch whose handle outlives a value its task borrows | E0769 |
| `double_await` | a handle consumed twice | E0510 |
| `exception_check` | a dropped handle whose callee may raise | E0005 |

Guard: the `async_check` tests in `crates/2-sema/axle_sema_passes/src/hir_checks/concurrency/async_check/tests.rs`, for example `test_async_check_await_inside_a_loop_is_e0721`.

## 4. async_lowering: the body becomes a state machine

**Entry.** An `async fn` body that every check accepted.

**Exit.** A resume function over a heap frame, and every call of the `async fn` rewritten as `CoroCreate`.

The pass runs four steps per `async fn`. Full detail is in [`async-lowering.md`](../sema/transforms/async-lowering.md).

| Step | Does | Source |
|---|---|---|
| `normalize` | Hoists each `await` into its own `__pend_k` slot, except where evaluation order forbids (a ternary arm, the right of `&&`). | `…/async_lowering/normalize.rs` |
| `frame` | Lays out the frame struct. | `…/async_lowering/frame.rs` |
| `rewrite` | Rewrites every local and parameter into the frame. | `…/async_lowering/` |
| `segments` | Cuts the body at each suspension point. Each re-entry opens with a guard. | `…/async_lowering/segments/mod.rs` |

### The frame layout

The frame is one struct, and its word 0 is read by the runtime without knowing the rest:

```text
 field 0              __state : i64          ASYNC_STATE_START = 0, DONE stored before the final return
 fields 1..=P         the parameters, moved in by CoroCreate
 fields P+1..=P+L     every body local
 fields P+L+1..       __pend_k, one per await site
```

Suspension states are `1..=N`, one per await site. The runtime pump reads only word 0.

### The re-entry guard

A resume that reaches an await opens with a guard:

```text
 resume(frame):
   if (!is_done(frame.__pend_j)) { return; }     ← axle_coro_is_done, a non-driving peek
   <slot> = await frame.__pend_j; …continuation…
```

A machine whose dependency is still pending yields at once to the event loop. The guard is what keeps a machine from re-entering the loop from inside its own resume.

### CoroCreate

Each call of the `async fn` becomes `CoroCreate`. Codegen builds and starts its frame, described in stage 6.

Guard: `test_lower_stmts_reentry_arm_opens_on_the_pending_guard` in `…/async_lowering/segments/mod.rs`.

## 5. The backing verdict (spawn only)

A call of an `async fn` takes no backing choice. Only a `spawn` of a machine does. `launch_backing` reads the finished machine and stamps `SpawnRuntime::Coroutine` or leaves `SpawnRuntime::Task`. The rule is on [`spawn-backing.md`](spawn-backing.md).

Guard: `test_spawn_of_a_machine_that_waits_between_segments_has_no_stack` in `crates/2-sema/axle_sema_passes/src/hir_passes/concurrency/async_lowering/launch_backing.rs`.

## 6. Codegen: the frame and the calls

**Entry.** A `CoroCreate` node, or a `spawn` stamped `Coroutine`.

**Exit.** IR that builds the frame, registers it and starts it. Or IR that hands the frame to a launch door.

| Piece | Source | Does |
|---|---|---|
| `coro_create` | `crates/3-codegen/axle_codegen_lowering/src/concurrency/coro_create.rs` | Evaluates the arguments, allocates the frame, moves the arguments in. |
| `start_coroutine` | same file | Calls `axle_coro_create`, then `axle_coro_start`. Returns the `i64` handle. |
| drop table | `…/concurrency/drop_table.rs` | Builds the teardown descriptor. It keeps only the slots this creation owes. |
| `spawn_door` | `…/concurrency/spawn_door.rs` | Maps `Coroutine` to `axle_coro_launch` with no thunk. |

Two runtime calls build a coroutine:

| Call | Used by | Takes |
|---|---|---|
| `axle_coro_create(resume, frame, size, drops, n, result_kind, result_dtor)` | an `async fn` call | the frame, registers it, returns `i64` |
| `axle_coro_launch` | a `spawn` stamped `Coroutine` | the frame and a reclaim, with no stack |

The drop table is chosen by `lent_arguments`. A borrowed argument is in the table only under `FrameTakesOver`:

```text
 CallerKeeps      →  axle.frame.drops.<resume>              the borrowed arguments are left out
 FrameTakesOver   →  axle.frame.drops.<resume>.taken_over   the borrowed arguments are listed
```

The two globals are distinct, so the caller and the frame never both release one argument. Guard: `test_of_frame_leaves_out_an_argument_the_caller_keeps` in `drop_table.rs`, and `test_the_owned_frame_field_reaches_the_teardown_descriptor` in `crates/6-tools/axle_cli/tests/integration/coro_frame_drop_hir.rs`.

## 7. The runtime: row, first segment, round

**Entry.** `axle_coro_create` registers a row in this thread's task table.

**Exit.** The row is `Done`, or it is removed by a consume or a cancel.

### 7.1 The row

`axle_coro_create` puts a `TaskEntry::Coro` row in the task table of the thread that calls it. The frame is owned by the table from that moment. The row holds the frame, the result release and the running flag. See [`handle-space.md`](handle-space.md) for the table itself.

### 7.2 The first segment

`axle_coro_start` runs the first segment at once, on the caller's stack, up to its first wait. A body that never waits is `Done` when the call returns. The guard is `test_coro_start_runs_the_first_segment_before_any_await` in `crates/4-runtime/axle_runtime/src/concurrency/coro/tests.rs`.

### 7.3 The round

Every step of a carrier runs one round of the resumable rows. `resume_one` does this for each machine:

1. Sets the running flag and the dependency to none.
2. Calls the resume function on the frame.
3. Reads word 0. If it is `ASYNC_STATE_DONE`, or an exception was raised, it tears the frame down at once and returns `Done`. Otherwise it returns `Yielded`.

Source: `crates/4-runtime/axle_runtime/src/concurrency/coro/round.rs`.

### 7.4 Park and wake

A `Yielded` machine waits on something. Either a handle it depends on (a dependency), or a primitive's wait list. A wake clears the wait and makes the row runnable again. A park is a permission to look, not a transfer: a woken machine that finds its handle still pending parks again. See [`waits-and-parking.md`](../runtime/modules/concurrency/waits-and-parking.md).

### 7.5 The row's states

```text
             axle_coro_create
                   │
                   ▼
            ┌─────────────┐   the round resumes it   ┌─────────┐
            │  Runnable   │ ───────────────────────► │ Running │
            └──────▲──────┘                          └────┬────┘
                   │                                      │
                   │ dependency settles,                  │ resume returns
                   │ or a wake arrives                    │
            ┌──────┴──────┐                               │
            │   Parked    │ ◄─────────────────────────────┤ Yielded:
            └─────────────┘                               │ on a handle or on a list
                                                          │
                                                          │ state DONE, or a raise
                                                          ▼
                                                 ┌─────────────────┐
                                                 │      Done       │
                                                 │ frame freed     │
                                                 └────────┬────────┘
                                                          │ await takes the result,
                                                          │ or cancel releases it
                                                          ▼
                                                      (removed)
```

Two arrows are not drawn in the box above, and they matter:

- A cancel that arrives while the row is `Running` sets a flag. The round honours it when it settles the row. It does not tear the frame down under a resume.
- A cancel of a machine a `spawn` launched, of one parked on a list, or of one that holds a lock, abandons the row instead of tearing it down. See stage 10.

Guard: `test_a_coroutine_that_finishes_holding_a_lock_leaves_no_count` and `test_cancel_abandons_a_coroutine_that_holds_a_lock` in `crates/4-runtime/axle_runtime/src/concurrency/wait/park_tests.rs`.

### 7.6 Settlement

After a round's resumes, `settle_pass` files each outcome under one table borrow:

| Outcome | What is filed |
|---|---|
| `Done { result, exception, result_drop }` | `TaskEntry::Done`, held until an await takes it |
| `Yielded { park_dep, state }` | the dependency is recorded, the row stays |
| `Cancelled` | nothing: the row was removed before the round reached it |

Source: `crates/4-runtime/axle_runtime/src/concurrency/coro/settlement.rs`.

## 8. The await that consumes

**Entry.** An `await f` on a `Future<T>`, or a `spawn` handle awaited.

**Exit.** The widened result, or a raised exception at the awaiting site.

Codegen emits one consuming call, `axle_await(h)` (`…/concurrency/await_op.rs`). The one exception is a spawn thunk that drives the coroutine it just created, which calls `axle_coro_await` directly. The runtime chooses how to wait by who asks:

| Asked from | What happens |
|---|---|
| a frame on a task's stack | the task parks on the handle |
| a frame with no task (`main`, a thread body) | the carrier runs one step (the round and one stackful task) until the handle resolves |

The consume itself (`crates/4-runtime/axle_runtime/src/concurrency/coro/consume.rs`) takes the row out of the table, so a second consume raises `IllegalStateException`. A `Done` row with an exception re-raises it at the awaiting site. Inside a machine, the re-entry guard runs first (stage 4).

`await f.timeout(ms)` lowers to `axle_coro_wait_for`. On expiry the codegen calls `axle_coro_cancel` and then `axle_raise_timeout`.

Guard: `test_an_await_inside_a_coroutine_is_guarded_by_a_readiness_peek` in `crates/6-tools/axle_cli/tests/integration/launch_door_ir.rs`.

## 9. Teardown on completion

Completion and raise free the frame in `resume_one`, before the outcome is settled:

1. The slots the frame still owns are released, by the descriptor walk.
2. The frame block is freed.
3. The launch's handed block, if any, is reclaimed.

The result is not freed here. It moves into the `Done` row, and the awaiter takes it.

## 10. Teardown on cancel and abandon

`axle_coro_cancel` (in `consume.rs`) has three cases:

| Case | What happens |
|---|---|
| the row is a called coroutine, not running, with no lock held and on no wait list | the row is removed and the frame is torn down: slots, block, handed block |
| the round is running it | the request is recorded on the row and the round honours it when it settles |
| a `spawn` launched it, it holds a lock, or it waits on a primitive's list | the row is abandoned: hidden from every verb, and the outcome is released when the machine finishes |

The abandon rule is in `crates/4-runtime/axle_runtime/src/concurrency/task/table_abandon.rs`. It exists because a teardown would leave a lock held by nobody alive, or leave a wait-list entry for a release to spend its one wake on. A launched machine follows the rule of every `spawn`: its handle may be given up, its work is not stopped.

Guard: `test_cancel_abandons_a_coroutine_that_holds_a_lock` in `park_tests.rs`.

## 11. Who frees what

| Object | Completion | Raise | Cancel | Abandon |
|---|---|---|---|---|
| frame block | freed in `resume_one` | freed in `resume_one` | freed in `axle_coro_cancel`, or by the round after it honours a request | freed by the round when the machine finishes |
| owned frame slots | released by the descriptor walk | released by the descriptor walk | released by the descriptor walk | released by the descriptor walk |
| a borrowed argument (`CallerKeeps`) | the caller releases it, not the frame | the caller releases it | the caller releases it | the caller releases it |
| handed launch block | reclaimed after the frame | reclaimed after the frame | reclaimed after the frame | reclaimed after the frame |
| result value | moved into the `Done` row, then to the awaiter | none (result is `0`) | released by the row's result release | released later, through `take_released_later` |
| exception | kept on the row, re-raised at the await | kept on the row, re-raised at the await | dropped with the row | discarded when released later |
| the row | removed by the await | removed by the await | removed | hidden at once, removed when released later |

Guard: `test_the_owned_frame_field_reaches_the_teardown_descriptor` (cancel releases the field), and `test_is_owed_under_follows_the_creation_for_a_lent_argument_only` in `crates/0-base/axle_hir_core/src/verdict/memory/release/async_drop.rs`.

## Limits / Uncabled

| Case | State | Detail |
|---|---|---|
| A coroutine that waits inside a `synchronized` block | Refused | E0767. The monitor has no suspend form. |
| A cancel on a running coroutine | Deferred | The request is honoured when the round settles the row. |
| A body reached only through a function value | Not cut | The frame keeps a stack; see [`spawn-backing.md`](spawn-backing.md). |

## See also

- [`async-world.md`](async-world.md): the coroutine backing as a whole, and the sections this page details.
- [`spawn-backing.md`](spawn-backing.md): how a `spawn` chooses its backing.
- [`handle-space.md`](handle-space.md): the task table and its rows.
- [`thread-world.md`](thread-world.md): the stackful backing, `spawn` with a stack.
- [`README.md`](README.md): the concurrency index.
- [`/docs/internal/sema/transforms/async-lowering.md`](/docs/internal/sema/transforms/async-lowering.md): the four passes in full.
- [`/docs/internal/codegen/lowering/concurrency.md`](/docs/internal/codegen/lowering/concurrency.md): the codegen half.
- [`/docs/internal/runtime/modules/concurrency.md`](/docs/internal/runtime/modules/concurrency.md): the runtime modules.
