# Concurrency — limits and what is not cabled

**Answers.** The limits a program can meet at run time (a task's stack, the
carrier count, the offload pool's cap, a blocking call's duration) and the pieces
of the design that have no route in the code yet.

**Code.** `crates/4-runtime/axle_runtime/src/host/cpu_count.rs`,
`concurrency/coro/offload/pool.rs`, `concurrency/stack/block.rs`.

## Limits

- **One event loop per thread.** A `Future<T>` handle is consumed where its row
  lives; on any other thread the row is absent and the consume raises
  `IllegalStateException`. Sema refuses a `Future` as the result a task or
  coroutine hands back (E0729, `HirType::is_handle_portable`), so a handle
  cannot ride out of its thread on a result. A task the
  runtime distributes is the runtime's own move, not a program's: the handle
  stays on the carrier that minted it, a borrower posts the result there, and
  the frame that awaits it never sees the second thread.
- **A borrowed task that parks stays in the borrower's table.** Everything that
  can wake it — a timer, an armed fd, a handoff slot, a channel — was registered
  on the carrier it is running on, so that carrier is the one that can make it
  runnable again. It is not a limitation to lift: it names the carrier a fact
  belongs to. What keeps it from stranding the task is that **a wake carries** —
  the waiter names the inbox of the thread that parked it, and the primitive that
  fires posts the wake there (`thread::wake_task_homed` →
  `carrier::drain::wake_round`). A spawn from inside a task is distributed on the same
  mechanism, so a nested `spawn` runs on a peer and its `await` resolves across
  the pool.
- **The pool is sized from the machine** (`host/cpu_count.rs`). By default it
  is `cpus - 1`, where `cpus` is what the process's affinity mask allows where
  the platform reports one, clamped to between two and sixty-four.
  `AXLE_CARRIERS` overrides the default: any positive count is honoured, one
  included (the floor of two belongs to the default alone), and a count past
  sixty-four is clamped to it. The pool is built once, on the first spawn from
  a frame, and never resized. The count is not a knob a compiler phase can see:
  it is read once by `carrier_registry`'s boot, and no compiler phase names it.
- **A carrier's idle wait is one park, and a publish reaches it.**
  - `serve` runs the same full step (`run_step`) a booting carrier's frame
    drives, so a borrowed task parked on a dependency of the borrower's own
    table is re-tested by the borrower's own round.
  - Between steps it takes `park_idle`, the one idle park every thread takes:
    on its event queue when an fd is armed, else on its inbox (a handoff's
    kick, a lent task's result, a carried wake, a frame's release, a thread's
    end — and a publish). Around either, it marks the carrier as waiting for
    work after a last look at the injector (`park_for_work`).
  - A publish that picks it nudges the inbox, which ends either park — the
    reactor's through its notifier — so a distributed task starts without
    waiting out a tick.
  - Only a carrier parked on the offload pool's condvar is out of a publish's
    reach; it is not marked waiting, so no publish picks it.
  - A borrowed task parked on a dependency that settles without writing its
    table — an awaited `Timer`, an offload, a thread — is woken by the
    borrower's own round (`wake_due`), and the park's length is bounded by the
    nearest such deadline.
  - An offload finishing while the carrier parks on its event queue is the one
    wake that waits out the cap: the pool's condvar does not notify the queue,
    so the round that sees it is at most `MAX_PARK` away — the same reason
    `MAX_PARK` is a ceiling everywhere it appears.
- **The offload pool is elastic, and capped.** `OFFLOAD_POOL_SIZE` workers are
  kept for good; a job queued while none is idle starts one more, up to
  `OFFLOAD_POOL_MAX`, and a grown worker idle for `IDLE_RETIRE` leaves. A fixed
  pool is the wrong shape for what it runs — blocking calls of unbounded length,
  an `accept` with no client, a read from a peer that says nothing — because
  enough of them hold every worker, and the next call, however short, queues
  behind calls that may never return. A task's blocking foreign call shares the
  pool with the async offloads — one queue, one ceiling.
- **A worker's job is not bounded in time, so a blocking call can hold a worker
  for as long as the kernel takes.** An `accept` with no peer, a `recv` with
  nothing arrived: the worker is inside the syscall and nothing preempts it.
  Growth keeps the next call from queueing behind such calls until the cap; past
  `OFFLOAD_POOL_MAX` blocked calls, a later one — a socket read, a name lookup
  the async path offloads — queues behind them. The wait is bounded by the
  peer, never by the runtime, so a program that serves more concurrent blocking
  peers than the cap must give the connections a task each rather than a
  blocking call each.
- **The scheduler's secondary indices are over-complete, and there is no IO
  index** — both under `concurrency/task/table.rs`, see [`carrier-loop.md`](carrier-loop.md).
- **A task that outgrows its reservation aborts, naming the task by its handle
  — every spawned task shares the name `task`, the spawn knowing an entry
  address and no source name — and the reservation's size.** The reservation is a `StackLayout`
  parameter and not a baked constant, so a program may size it; the default is
  a megabyte, the same order as a native thread's stack. The failure is a
  diagnostic rather than a write into the neighbouring stack. This is the
  ceiling a stackful task inherits from every OS thread — not one the runtime
  adds.


## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Windows activation-context stack on a task | Swapped per task: each block owns a stack and the Windows arms exchange the thread's pointer with it. A task starts on an empty stack and does not inherit the context active on its carrier. Both a cancelled block's teardown and a finished task's `into_stack` hand the frames and the loader's cached blocks to `RtlFreeActivationContextStack`, resolved from `ntdll` at the first stack that holds frames. | `concurrency/stack/switch/activation_stack.rs`, `activation_release.rs`. |
| A thread the runtime did not create that boots the pool | It becomes carrier 0. Its teardown retires its row and drops the results posted to it; borrowed tasks parked in its table go with the table, because a block that has run cannot migrate. | `carrier/registry.rs` (`boot`), with a re-homing step for parked borrowed tasks. |
| Blocking regular-file IO | No async verb exists for a file, which has no readiness to report. A blocking read or write holds its carrier and every task on it until the call returns. | A file door on `blocker::hand_off_blocking`, the route the socket natives already take. |
| Awaited recursion as an accept loop | Each open level keeps its coroutine frame live until its callee resolves, so an unbounded accept holds one frame per served connection. Coverage stops at `n = 50`. | An accept shape the coroutine machine expresses without recursion, admitted past E0721. |
| Owned `T[]` field of a coroutine frame | No release kind exists for it: `AsyncDropKind` names `String`, `Shared` and `Owned` only, so an array-typed frame field gets no descriptor entry. | `crates/0-base/axle_hir/src/program/model/async_drop.rs` (`AsyncDropKind`) and the frame stamp in `crates/2-sema/axle_sema/src/hir_passes/concurrency/async_lowering/frame.rs`. |


## See also

- [`carrier-registry.md`](carrier-registry.md): where the carrier count is read at boot.
- [`coroutines-and-blocking.md`](coroutines-and-blocking.md): the offload pool and the blocking door.
- [`stackful-tasks.md`](stackful-tasks.md): the stack reservation a task may outgrow.
- [`../concurrency.md`](../concurrency.md): the index.

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| An idle carrier marks itself waiting for work after a last look at the injector (`park_for_work`) | `park_for_work` marks the carrier waiting first, then runs `has_work_for_me`. The order is mark, then look. Contradicts `injector-and-loans.md` | wrong | `crates/4-runtime/axle_runtime/src/concurrency/coro/idle_park.rs` (`park_for_work`) |
| An owned `T[]` frame field gets no descriptor entry: no release kind exists for it | `AsyncFrameArrayDrop` carries the array release, and the descriptor names `ASYNC_DROP_ARRAY` with a codegen-emitted destructor. The `AsyncDropKind` list itself (String, Shared, Owned) is accurate | stale | `crates/0-base/axle_hir/src/program/model/async_drop.rs` (`AsyncFrameArrayDrop`); `crates/4-runtime/axle_runtime/src/concurrency/thread/spawn_args.rs` (`teardown_coro_frame`) |
