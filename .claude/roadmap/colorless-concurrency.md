# Colorless concurrency — suspension inferred, `spawn` picks its backing

> **Status**: in progress on `feat/colorless-concurrency`. Landed: the baseline
> bench `idle_tasks`, the coroutine's waits in the runtime (lock holder, wait
> lists, timer and thread wakes, the `poll_*` forms), the frame-form fact
> (`SuspendingFrames::frame_form`, journal subject `frame form`) and the
> suspend-form table (`axle_common::abi::suspend_form`), the machine clone,
> the `spawn` that runs a machine with no stack, and the language without `async`. Umbrella entry `§1137`.
> **Goal**: a function is a function and may wait whatever runs it. `spawn f(x)`
> runs `f` as a state machine whenever the compiler can prove it may, on the
> carrier's own stack when nothing on the path waits, and with a stack of its own
> otherwise — never as an error. A hundred thousand waiting tasks cost what a
> hundred thousand coroutine frames cost today.
> **Risk class**: a fact the clone of a body does not carry is a silent
> miscompile; a machine that takes a lock without an identity of its own shares
> its thread's ownership; a stackless spawn without `SendFrame` loses the
> parallelism a stackful one has.
> **Out of scope**: `Task<T>`, `Chan<T>`, `TaskGroup` from the 2026-11 spec;
> migrating a task after it first ran; cancelling a task from outside.

## The model

| `spawn f(x)` where… | Backing |
|---|---|
| nothing on `f`'s frame waits | runs to completion on the stack of the carrier that takes it |
| every wait on the path has a machine form | state machine, one heap frame per call that waits |
| anything else | a stack of its own, as today |

What removes eligibility: a function value on a path that may wait; a parking
native with no suspend form; a shape `machine_lowering` cannot transform yet; a
wait inside `synchronized` if R2 is adopted. Direct calls, methods,
constructors, generics, recursion and trait slots (closed set of declarer rows)
keep it. Every refusal is written to the decision journal with the site that
caused it.

A timeout abandons the task whatever its backing: it runs on to its end, as the
stackful rule already says (`docs/internal/concurrency/README.md`, *On expiry*).

## Decisions awaiting the user

- R2: is a wait inside `synchronized` allowed (kept today) or refused?
- The migration tool: a repository script under `tools/`, or a shipped `axle`
  subcommand.
- The LSP hover saying a function suspends.
- The timeout rule above, taken as the default without an answer.

## Index

| id | Title | Size | Area |
|---|---|---|---|
| `§1137` | Colorless concurrency (umbrella) | XL | sema, codegen, runtime, stdlib, docs |
| `§1141` | A `synchronized` block cannot make a coroutine wait | M | runtime, stdlib |
| `§1145` | `machine_lowering` cannot cut a `defer`, a `finally` or an arena | XL | sema |
| `§1150` | The idle-task baseline is Windows-only and has no waiting-connection half | S | tooling |
| `§1186` | A raise that leaves the body before the await leaks what it lent to the task | M | sema |

---

### §1137 — Colorless concurrency (umbrella)

The work this file holds, in order: the runtime (`§1141`, then `§117`
and `§179`), the lowering (`§1145`), the measures (`§1150`).

**Docs**: `docs/internal/concurrency/README.md`, `docs/internal/concurrency/event-loop.md`, `docs/internal/sema/transforms/machine-lowering.md`, `docs/internal/runtime/modules/concurrency/injector-and-loans.md`
**Guard.** `idle_tasks` near the coroutine figure (61 MB for 100 000 tasks, from 1 684 MB stackful); the `compile_pass/concurrency` corpus unchanged in result when the backing switches; `spawn_burst`, `crew_fanout`, `fan_out_scaling` and `wake_hops` not regressed.
**Size**: XL

### §1141 — A `synchronized` block cannot make a coroutine wait 🟡

Semaphore, latch, `ReentrantLock`, `ReadWriteLock` and both channel verbs have
a `poll_*` form a resume can call (`wait/poll_form_tests.rs`); a `Thread`
handle is already waited on by the peek and its settle watch. `axle_mutex_lock`
has none: it counts the waiter on the registry entry (`refs`) so the owner's
last unlock cannot recycle the entry's lock under a registered waiter, and a
look repeated at every resume would count it again. A suspend form needs the
frame to carry "counted" across resumes — a word the machine owns, or a
registry keyed by the coroutine — and an uncounted look would leave a stale
waiter on a recycled lock, which spends the next key's wakes. Decide with
`§1145`, which owns the frame layout, and with R2 (a wait inside
`synchronized`).

**Where**: `crates/4-runtime/axle_runtime/src/concurrency/synchronized/entries.rs`
**Docs**: `docs/internal/runtime/modules/concurrency/threads-and-locks.md`
**Guard.** A coroutine contending a `synchronized` key with the thread's frame waits, is woken, and leaves `refs` at zero and the registry empty.
**Size**: M

### §1145 — `machine_lowering` cannot cut a `defer`, a `finally` or an arena 🟡

The machine is a flat dispatch over structured segments: a wait in a
`defer` / `synchronized` / `finally`, or in a body that allocates in the arena
keeps its task on a stack. The general form runs cleanups at
the real exit only, routes a value crossing a wait off the arena, and shares
frame slots between locals whose lives do not overlap.

A wait inside a `catch` keeps a stack too. Cutting it needs a release of the caught object that is a statement of the body: codegen
writes it at the handler's end, which a cut would put in another arm.

The journal is wrong about a `defer`: `fn w() : i32 { defer sleep(1); return 5; }`
is filed as a machine, because `launch_check` reads the body once `drop_insertion`
has copied the `defer` out, while `spawn w()` takes the task door. The line should
come from the stage that decides, `machine_clone`.

**Where**: `crates/2-sema/axle_sema_passes/src/hir_passes/concurrency/machine_lowering/`, `crates/2-sema/axle_sema_passes/src/hir_checks/concurrency/launch_check/`
**Docs**: `docs/internal/sema/transforms/machine-lowering.md`, `docs/internal/sema/transforms/machine-exceptions.md`, `docs/internal/memory/tiers/arena.md`
**Guard.** The waiting samples of `compile_pass/concurrency/`, with the wait inside a `defer` and a `finally`, all balanced under `--alloc-stats`.
**Size**: XL

### §1150 — The idle-task baseline is Windows-only and has no waiting-connection half 🟢

`idle_tasks` measures sleeping tasks on Windows. The plan's second half, a
hundred thousand connections parked on reads, and the Linux figures are not
taken.

**Where**: `tests/bench/concurrency/idle_tasks/idle_tasks.axle`, `tests/bench/manifest.json`
**Guard.** A second bench with its IR-floor row and inventory.
**Size**: S

### §1186 — A raise that leaves the body before the await leaks what it lent to the task 🟡

A frame releases an object, and closes a stdlib handle, once it has awaited every
task it lent them to. The release is owed at normal exits only: an exception that
leaves the body before the await finds the task still running, so the value leaks,
one allocation or one registry slot. A body with a `finally` is refused whole, since
the graph has no edge for the exits a `finally` runs on.

```axle
fn serve(srv : ServerSocket) : i32 ! IOException {
    let peer : Socket = srv.accept();
    let h : Future<i32> = spawn handle(peer);
    log.append("accepted");     // raises: `peer` stays open
    return await h;
}
```

**Where**: `crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/handover/joined_tasks/flow.rs`
**Docs**: `docs/internal/codegen/lowering/coroutine-await.md`
**Guard.** A sample whose task outlives a raise of its launcher: balanced, and the task reads the object unharmed.
**Size**: M

### §1188 — An object made for a call awaited with a `.timeout(ms)` leaks when the result may name it 🟡

`await (spawn child(new Holder(5)))` releases the `Holder` with the value it gave a
part of. The same launch behind `.timeout(ms)` releases neither, whether the wait
expires or not: `HirExpr::produced_by_call` answers nothing for a bounded wait,
because a task whose wait expired still reads what it was lent, and no reader
tells the two ends apart.

```axle
fn child(b : Holder) : Node { sleep(1); return b.node; }
fn fresh() : i32 {
    let n : Node = await (spawn child(new Holder(5))).timeout(5000);
    return n.v;                 // the `Holder` and its `Node` are never freed
}
```

The value belongs to the exit that saw the wait succeed; at the raise of an expired
wait it belongs to the task, which can release it when it ends (`HandedArguments`).

**Where**: `crates/0-base/axle_hir/src/query/flow/call_result.rs`,
`crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/collector/reassign.rs`,
`crates/2-sema/axle_sema_passes/src/hir_passes/memory/own_arg_temps/operands.rs`
**Docs**: `docs/internal/memory/runtime/task-and-thread-results.md`
**Guard.** The program above under `--alloc-stats`, once settled in time and once expired: balanced both times, and the expired task reads its argument unharmed.
**Size**: M
