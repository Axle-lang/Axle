# Spawn backing — how a `spawn` gets a stack or a frame

**What.** A `spawn` runs its work on one of two backings: a **task** with a stack of its own, or a **coroutine** with a heap frame and no stack. The source never names the backing. The compiler picks it.

**Why.** A task costs a stack for as long as it waits. A coroutine costs only its frame. A body that can wait as a state machine should not pay for a stack. A body that cannot must keep one, or it parks the carrier that runs it.

**How.** Two decisions, in order. First, the frame form of each plain function the `spawn` runs: can its wait be a state machine? Second, the launch backing of the `spawn` itself: does the machine wait only where it was cut? Both are facts stamped in sema. Codegen reads the stamp and does not derive it.

## The decision, as a tree

```text
 spawn f(args)
   │
   ├── f is a parking native with a suspend form (sleep)
   │      └──► a timer: no body runs, no backing is chosen
   │          (hir_passes::native_launch)
   │
   ├── f is a plain function, free or a class's method
   │      │
   │      │  frame form of f's natural body (suspending fact)
   │      ├── RunsToCompletion ──────────────────► Task
   │      ├── NeedsStack(reason) ────────────────► Task
   │      └── Machine
   │            └── machine_clone gives f a clone f$machine
   │                  └──► step 2 below
   │
   └── f is a value type's method or a constructor
          └──► no machine clone is made for it ──► Task
                (machine-clone.md)

 step 2: the launch backing, once machine_lowering has cut the machine
   │
   ├── the machine, and every machine it can run on its own stack,
   │   waits only between segments ─────────────────► Coroutine
   │
   └── it holds a wait inside a segment, or it calls at any depth
       a machine that does ─────────────────────────► Task
```

## Step 1: the frame form

`FrameForm` is read on the natural body of one plain function. It is derived in `axle_sema_facts::call::suspending` and it is a least fixpoint over the call graph.

| `FrameForm` | Meaning | Backing a spawn of it gets |
|---|---|---|
| `RunsToCompletion` | nothing on the frame waits | `Task`: no machine exists |
| `Machine` | every wait has a machine form | a clone `f$machine`, then step 2 |
| `NeedsStack(reason)` | a wait has no machine form | `Task` |

A `spawn` inside a loop does not make the spawning frame wait. Its own call runs on the task's frame, so the spawner stays `RunsToCompletion`. The guard is `test_frame_form_spawn_of_a_waiting_body_in_a_loop_runs_to_completion`.

### Why a frame keeps a stack

The table lists every way a frame keeps a stack. Each row is one variant of `StackReason` in `crates/0-base/axle_hir_core/src/verdict/control/frame_form.rs`, or a blocker it carries.

| `StackReason` | Blocker | What the frame does | Guard |
|---|---|---|---|
| `ParksWithoutASuspendForm` | none | Learned to park from a module the build does not see, or declares `@wait(parks)` with no twin in the suspend-form table. The table names a twin for every parking native of the stdlib. | `test_frame_form_a_wait_known_from_outside_needs_a_stack` |
| `UntransformableShape` | `AwaitInProtectedScope(TryFinally)` | Waits inside a `try` that has a `finally`. | `test_frame_form_await_inside_try_finally_needs_a_stack` |
| `UntransformableShape` | `AwaitInProtectedScope(Synchronized)` | Waits inside a `synchronized` block. Never the reason reported: entering the block is found first. | none of its own |
| `UntransformableShape` | `AwaitInProtectedScope(Defer)` | Waits inside a statement a `defer` runs at exit. | `test_machine_clone_wait_inside_a_defer_has_no_clone` |
| `UntransformableShape` | `ParksOnAMonitor` | Enters a `synchronized` block, whose monitor has no suspend form. | `test_frame_form_journal_names_why_each_function_keeps_a_stack` |
| `ReachesAnUnnameableCall` | none | Reaches a call through a function value, or into an imported body whose wait cannot be seen. | `test_frame_form_call_through_a_function_value_needs_a_stack` |
| `CallsABodyThatNeedsAStack(f)` | none | Calls a body that keeps a stack. The callee is named in the reason. | `test_frame_form_caller_of_a_stack_body_needs_one_and_names_it` |
| `WaitsThroughAnUnawaitableCall` | `BorrowsCallersValue` | Waits through a callee handed the address of a value in the calling frame: a value type's method, or a function with a `mut` struct parameter. | `test_frame_form_wait_through_a_value_method_needs_a_stack` |
| `WaitsThroughAnUnawaitableCall` | `ResultCrossesNoHandle` | Waits through a function that returns a nullable or a function value, which no handle slot carries. | `test_frame_form_wait_for_a_nullable_needs_a_stack` |
| `WaitsThroughAnUnawaitableCall` | `TraitSlot` | Waits through a trait call, which dispatches at run time. | `test_frame_form_journal_names_why_each_function_keeps_a_stack` |
| `WaitsThroughAnUnawaitableCall` | `Constructor` | Waits through a constructor, which runs in an allocation. | `test_frame_form_journal_names_why_each_function_keeps_a_stack` |
| `WaitsThroughAnUnawaitableCall` | `Teardown` | Waits in a destructor or a release that a scope exit runs. | `test_frame_form_journal_names_why_each_function_keeps_a_stack` |
| `WaitsThroughAnUnawaitableCall` | `UnresolvedBody` | Reaches a wait through a call the reader cannot resolve to one function. | none of its own |

The reason is the first one found, so a report names one site to change. Every undecided case answers `NeedsStack`, because the cost of the wrong answer is a stack, not a wrong program.

### What the answer rests on

The fixpoint is least and runs the safe way. Wrongly keeping a stack costs its
memory; wrongly cutting a machine puts a native frame under a resume that
cannot park. So every undecided case answers `NeedsStack`.

The shapes come from one walk, `uncuttable_wait::first_uncuttable_wait`. It
counts each call a machine would turn into an `await` beside the `await`s
written: `sleep(1)` under a `finally` is as uncuttable as an `await` there.

What a call or a statement waits on is one classification, `SiteWait`
(`crates/2-sema/axle_sema_facts/src/call/suspending/site_wait.rs`):

| `SiteWait` | The site |
|---|---|
| `Nothing` | does not wait |
| `Machine` | awaits the machine of a free function or class method called by name |
| `Twin` | awaits the suspend form of a parking native |
| `NeedsAStack` | reaches a wait only a stack can hold |
| `Unawaitable` | waits through a call no machine can await |

The frame form and the machine clone both read it, so a body is never judged
cuttable by one and cut otherwise by the other.

`SuspendingFrames::first_wait` reads the same classification over one body, in
evaluation order, and answers the first site that waits and what it waits on: an
`await`, a lock, a call, a constructor or a destructor. A call to a trait's shared
dispatcher is answered as the trait method it stands for. No pass reads it. It is
for whoever explains a function to its author, the editor's hover first.

## Step 2: the launch backing

Step 2 runs on a `spawn` whose target is a machine. The decision is `StacklessMachines`, a step of `machine_lowering`, in `crates/2-sema/axle_sema_passes/src/hir_passes/concurrency/machine_lowering/launch/backing.rs`.

It asks two questions of the finished machine.

### Why a wait inside a segment needs a stack

**One thing takes the stack back: a wait inside a segment.** An `await` the
segmenter leaves inline (a `match` guard, a `catch`), with a deadline or
without, waits where it stands. On a task's stack that parks the task. On
a carrier's stack it would drive the loop from inside a resume, which takes the
next launch, which waits in turn: the nesting would grow with the number of
launches.

### Question A: does the machine wait inside a segment?

`ResumeWaits::of` reads the machine after cutting:

| Answer | Meaning |
|---|---|
| `BetweenSegments` | every wait returns from the resume |
| `InsideASegment` | some wait does not return from the resume |

A wait is inside a segment when the segmenter left it inline. Two cases are the usual ones: an `await` in a `match` guard, and one in a `catch`. A choice that waits in a branch is opened into `if`s and cut. A `.timeout(ms)` follows the same rule as a plain `await`.

The guard for the `match` case is `test_waiting_choices_a_guard_that_waits_keeps_its_stack`.

### Question B: does the machine call a machine that waits inside a segment?

A machine that calls such a machine runs the callee's first segment on its own stack. The same round then resumes it. So the caller also needs a stack. `StacklessMachines::among` walks the call graph from every function that may wait inside a segment, and keeps only the machines the walk does not reach.

A `spawn` in the body does not count. Only a call does.

### The stamp

`StacklessMachines::stamp_launches` stamps `SpawnRuntime::Coroutine` on each `spawn` of a machine that passes both questions. Every other pooled `spawn` keeps `SpawnRuntime::Task`.

| Machine | Question A | Question B | Stamp |
|---|---|---|---|
| waits only where it was cut | `BetweenSegments` | no callee needs a stack | `Coroutine` |
| waits in a `match` guard | `InsideASegment` | | `Task` |
| calls, at any depth, a machine that holds an inline wait | `BetweenSegments` | yes | `Task` |
| only spawns such a machine | `BetweenSegments` | no | `Coroutine`, because the launch has a stack of its own |

The verdict reads the call graph under `EdgeSemantics::CallerStack` before the call sites become
`CoroCreate`. A graph that cannot be built leaves every launch a `Task` and is
reported as E0001.

The guards are `test_spawn_of_a_machine_that_waits_between_segments_has_no_stack`, `test_spawn_of_a_machine_that_times_a_wait_out_has_no_stack` and `test_spawn_of_a_machine_that_waits_inside_a_segment_keeps_its_stack`, all in `launch/backing.rs`.

## What differs at run time

| | `Task` | `Coroutine` |
|---|---|---|
| Door | `axle_task_spawn_releasing` | `axle_coro_launch` |
| Thunk | yes: the worker unpacks the arguments on its own stack | no: the frame is built at the launch |
| Storage | a stack from the carrier's pool | a heap frame, with no stack |
| Wait | parks the task, and the carrier runs the others | returns from the resume; the round resumes it later |
| A wait inside a segment | parks the task: the only safe shape | not possible: such a machine is stamped `Task` |
| Expired `.timeout` | abandoned: runs on to its end | abandoned: runs on to its end |
| Result nobody awaits | released by the release pair the spawn names | released by the row's result release |

### A launched machine is not an awaited one

A launched machine differs from one another machine awaits, in two ways:

- **None of its body runs at the launch.** A call runs the first segment on the
  caller's stack; a `spawn` hands the machine to whichever carrier takes it.
- **It releases what the launch handed it.** With no thunk to do it after the
  target returned, the frame's teardown calls the launch's reclaim last.

The stack pool is described in [`thread-world.md`](thread-world.md). The frame lifecycle is described in [`coroutine-lifecycle.md`](coroutine-lifecycle.md).

## Which side decides

| Fact | Decided by | Stamped as | Read by |
|---|---|---|---|
| `FrameForm` of a plain function | `axle_sema_facts::call::suspending` | the suspension fact, read through `frame_form` | `machine_clone` plan, `launch_check` journal |
| which plain functions get a clone | `machine_clone::plan` | the clone table | `retarget` |
| the launch backing | `StacklessMachines::among` | `HirSpawn::set_runtime` | codegen |
| the door | nobody: `SpawnDoor::of(runtime)` | none | `spawn_door.rs` |

Codegen does not walk the HIR to decide a backing. `SpawnDoor::of` maps the stamp to a runtime door, and that mapping is total, so a new backing breaks compilation there. This is the rule of CONV-001.

## How to read the verdict on a program

Three ways, in order of cost.

1. **The IR.** Emit the raw IR and count the doors:

   ```text
   axle build prog.axle --emit=llvm-raw
   ```

   Look at the body of `main`. `@axle_coro_launch(` means a `Coroutine`. `@axle_task_spawn_releasing(` means a `Task`. A `Thread::run` is `@axle_thread_spawn(`. The tests in `crates/6-tools/axle_cli/tests/integration/launch_door_ir.rs` read the IR this way.

2. **The decision journal.** Three subjects, one question each. `axle_why` and `--emit=decisions` print them.

   | Subject | Pass | Question |
   |---|---|---|
   | `frame form` | `launch_check` | could this function's body wait without a stack? Asked of every function that waits, spawned or not |
   | `machine clone` | `machine_clone` | is it copied into a machine for the `spawn`s that run it? |
   | `launch backing` | `machine_lowering` | does that machine run on the carrier's stack, or on a task's? |

   A refusal names its first reason, and the callee it comes from when there is one. A function that never waits files nothing.

   The first two lines can disagree, and the second is the one that ran. `launch_check` reads the body once `drop_insertion` has copied each `defer` to the exits of its scope, so a wait in a `defer` reads there as an ordinary wait. `machine_clone` runs earlier, and refuses for what a machine cannot hold: see [what the plan declines](machine-clone.md#a-second-body-for-a-spawned-plain-function).

3. **The tests.** When the question is why one shape got one backing, read the test of that shape in `call/suspending/` or `launch/backing.rs`.

## Guards

| Claim | Test | File |
|---|---|---|
| a `spawn sleep(ms)` is a timer | `test_spawn_of_a_native_with_a_suspend_form_is_that_form` | `launch_door_ir.rs` |
| a `spawn` of a machine launches the frame | `test_spawn_of_a_machine_launches_it_without_a_stack` | `launch_door_ir.rs` |
| a spawned plain function that sleeps launches its machine | `test_spawn_of_a_waiting_plain_function_launches_its_machine` | `launch_door_ir.rs` |
| a wait in an arm keeps the task | `test_spawn_of_a_machine_waiting_in_an_arm_drives_it_on_a_task` | `launch_door_ir.rs` |
| a plain `spawn` takes the task door | `test_a_plain_spawn_takes_the_task_door` | `launch_door_ir.rs` |
| a spawn inside a coroutine takes the task door | `test_a_spawn_inside_a_coroutine_takes_the_task_door` | `launch_door_ir.rs` |
| a spawned sleeper runs its machine | `test_machine_clone_spawned_sleeper_runs_its_machine_clone` | `machine_clone/tests.rs` |
| a function never spawned has no clone | `test_machine_clone_function_never_spawned_has_no_clone` | `machine_clone/tests.rs` |
| a spawned native has its timer, not a body | `test_native_launch_spawned_sleep_is_its_timer` | `native_launch.rs` |
| a native with no form is refused | `test_native_launch_native_without_a_form_is_refused` | `native_launch.rs` |

## Limits / Uncabled

| Shape | State | Detail |
|---|---|---|
| `WaitsThroughAnUnawaitableCall(UnresolvedBody)` | Unguarded | No program is known to reach it: a call that waits names a body the program holds |
| `spawn` of a method on a stdlib handle class | Refused, E0711 | a method has no machine of its own |
| `spawn` of a call that is neither a direct call nor `new` | Refused, E0713 | the spawn target must be a call |
| `spawn` of a native with no suspend form | Refused, E0710 | nothing to launch |
| a body reached only through a function value | Keeps a stack | `ReachesAnUnnameableCall` |

## See also

- [`README.md`](README.md): the concurrency index and the three handles.
- [`machine-clone.md`](machine-clone.md): the second body of a spawned plain function, and a spawned native.
- [`event-loop.md`](event-loop.md): the coroutine backing as a whole.
- [`coroutine-lifecycle.md`](coroutine-lifecycle.md): what a coroutine does after its launch.
- [`thread-world.md`](thread-world.md): the stackful backing.
- [`/docs/internal/sema/transforms/machine-lowering.md`](/docs/internal/sema/transforms/machine-lowering.md): the pass that cuts the machine.
- [`/docs/internal/sema/checks/unsupported-features.md`](/docs/internal/sema/checks/unsupported-features.md): E0710 to E0713.
