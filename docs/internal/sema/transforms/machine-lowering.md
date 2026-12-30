# Machine lowering — a waiting body becomes a state machine

`hir_passes/concurrency/machine_lowering/{mod,machine}.rs`, with `waits/` (where the body is cut), `frame/` (what it keeps between two resumes) and `launch/` (who starts it)
— the transform that cuts a machine clone at its waits.

**What.** The transform that cuts a waiting body into a state machine.

**Why.** A machine returns to its caller at each `await` and resumes later, so its
locals cannot live on the native stack.

**How to read it.** When the stage runs, then the cuts, the frame and the launch.

A machine must return to its caller at each `await` and resume later, so its locals
cannot live on the native stack. This pass moves them into a heap frame, and splits the
body at each suspension.

A dedicated pipeline stage (`ProgramRun::machine_lowering`) runs between
`run_blocking_checks` and `run_post_check`. It is skipped in two cases:

- on the LSP path, where hover wants source-shaped HIR;
- whenever a blocking check reported an error.

```text
source body                         after machine_lowering
─────────────────────               ───────────────────────────────────────────
let a = f();                        fn resume(__frame : HeapOwned<__MachineFrame$g>) : i64
let b = await g(a);                 while (true) {
return a + b;                         if (__state == 0) { __frame.a = f();
                                         __frame.__pend_0 = g(__frame.a);
                                         __state = 1; return 0; }        ── suspend
                                      if (__state == 1) {
                                         if (!is_done(__frame.__pend_0)) { return 0; }
                                         __frame.b = await __frame.__pend_0;
                                         return __frame.a + __frame.b; }
                                    }
```

The picture is a simplification. The real arms carry the frame writes, the
unwind edges, and the `__state = DONE` store that every return performs.

## Why this position

The pass runs after every blocking check and before the post-check stage. The
checks therefore see the natural body, and the later stages see the final
machine.

What it cuts is the clone `hir_passes::machine_clone` made of a spawned function
whose frame can be a machine. The pass finds it by `MachineForm::Unlowered`
([`machine-clone.md`](../../concurrency/machine-clone.md)).

### The checks see the natural body

1. `return_type` validates `return e : T`.
2. `double_await` tracks user bindings.
3. `drop_insertion` materialises its cleanup statements, whose `HirExpr`
   operands then travel through the frame rewrite verbatim.
4. `run_post_check` (incl. `slot_class`, last) annotates the **final machine
   shape**, and `run_analyses` (`may_throw`, …) computes over it.

A frame that runs to completion has already released everything its body owned.

Each release nulls its field. So the frame's teardown descriptor (`frame_drops`)
finds nothing left, and disposal releases the block alone. No frame destructor exists.

The rules for who releases an argument the frame holds are in
[`machine-frame-arguments.md`](machine-frame-arguments.md). Which bodies reach this pass is
decided by the frame form, on
[`spawn-backing.md`](../../concurrency/spawn-backing.md#step-1-the-frame-form).

## In the code

Paths are under `crates/2-sema/axle_sema_passes/src/hir_passes/concurrency/machine_lowering/`.

| Question | File | Entry point |
|---|---|---|
| The order of one machine's rewrite | `machine.rs` | `lower_one` |
| Where the body is cut | `waits/` | `waiting_loops`, `normalize`, `segments::build_machine` |
| What the frame holds and releases | `frame/` | `layout::build_for`, `RefRewriter`, `BodyReleases::file` |
| Who starts the machine | `launch/` | `CallSites`, `StacklessMachines` |

The stage is `ProgramRun::machine_lowering` (`pipeline/program_run.rs`). A finished machine
carries three teardown stamps: its frame field drops, its frame array drops and the drop of
its result.

## The five passes (per machine)

| # | Pass | Job |
|---|---|---|
| 1 | `waiting_loops` | give every loop that waits the one shape `segments` cuts |
| 2 | `normalize` | give every await the one segmentable shape |
| 3 | `frame` | synthesise the `__MachineFrame$<fn>` class |
| 4 | `rewrite` | redirect every local, parameter and `self` reference onto the frame |
| 5 | `segments` | split at suspensions and assemble the dispatch machine |

Two steps on ownership sit between them. `rebound_strings` runs after `normalize`:
a string only the frame frees, bound again by a loop, gives back the one before.
`BodyReleases::file` runs after `rewrite`: it lists what the frame owes at its
teardown. The full order is in [the last table of this page](#the-order-of-one-machines-rewrite).

### 1. `waiting_loops`

A loop that waits becomes a `while (true)`. Its test and its step become
statements at the head of the turn, so `normalize` hoists a wait in either one
like any other.

```text
while (c) { b }        while (true) { if (!c) { break; } b }

for (i; c; u) { b }    i;  let __lp = false;
                       while (true) { if (__lp) { u; } __lp = true;
                                      if (!c) { break; } b }

do { b } while (c)     let __lp = false;
                       while (true) { if (__lp) { if (!c) { break; } } __lp = true;
                                      b }

for (i of lo..hi) { b }   the `for` above over `let i = lo; i < hi; i = i + 1`
```

What runs between two turns sits at the head of the next one. A `continue`
therefore means "back to the header" in all of them, and still runs a step.

A `for … of` keeps its counter in the loop itself, where only codegen sees it.
Rewritten, the counter is a local, and the frame has a field for it. `lo..=hi`
leaves on `i == hi` before it steps, since `hi` may be the last value of its type.
An array and a held range are loops over a range written in place by now.

A loop that does not wait is left as written. A loop that does is rewritten
wherever it stands, inside a `match` arm or a block used as a value included:
`normalize` opens those, and the loop is cut with the rest.

### 2. `normalize`

Three jobs.

**(a) Statement-position trailing expressions.** The body builder parks a
block's trailing expression in `block.result` (`hir_builder/stmt/block.rs`).
The segmenter and the frame rewrite only walk `stmts`, so the contents of an
if-branch would otherwise be invisible. `Hoister::rewrite_block` in
`normalize.rs` turns the result into a statement when the block is in statement
position, where the value is discarded. Block-*expressions* keep their result.

**(b) Hoist every await into `let __awN = await fut;`.** Root-position awaits in
decls / bare exprs / assigns are already the normal form and stay put. After
this pass the only **segmented** suspension shape is `<slot> = await <fut>`.

The hoist descends *unconditional* positions only (`eager_operands_mut` in
`operand_order.rs`): moving a wait out of a branch would run it on every path.

**(c) Open the choices that wait.** A choice one of whose branches waits becomes the
`if`s it means (`waiting_choices`), and those are normalised in turn, so a choice inside
a choice is opened too.

```text
let x = c ? a : b;    let x;  if (c) { x = a; } else { x = b; }

f(a && b)             let __ch_1;
                      if (a) { __ch_1 = b; } else { __ch_1 = false; }
                      f(__ch_1)

let x = a ?? b;       let x;  let __op_1 = a;
                      if (__op_1 == null) { x = b; } else { x = __op_1; }

let x = { s; v };     let x;  s;  x = v;
```

A `match` picks its arm, then runs it. An arm that does not wait runs where it is picked;
the names of one that waits are copied out of the pattern:

```text
let x = match v {           let x;
    Got::Some(n) => a,      let __ch_1 = match v {
    _ => b,                     Got::Some(n') => { n = n'; 0 },
};                              _ => { x = b; 1 },
                            };
                            if (__ch_1 == 0) { x = a; }
```

- A choice that does not wait is left as written.
- A declared or assigned local receives the value itself. Any other position gets a
  temporary, `__ch_N`. It owns nothing: the releases are already filed, and the value
  keeps the consumer it had.
- The scrutinee is evaluated once, by the picking `match`.

**What still waits inline**: a wait in a `match` guard, in a `Compound` value, in a `catch`.
A guard runs while the arm is being picked, where no statement can stand. Such an await
drives the loop where it stands.

| What holds | Guard |
|---|---|
| every shape in every position, and inside every other, launches without a stack | `waiting_choices/tests.rs` |
| a task and a direct call compute the same thing and release what they allocate | `compile_pass/concurrency/a_choice_that_waits_runs_only_its_branch.axle` |
| a guard that waits keeps its stack | `compile_pass/concurrency/spawn_of_a_guard_wait_keeps_its_stack.axle` |

**What is written before a wait runs before it.** Hoisting an await moves it
ahead of its host statement, so the operands the source evaluates first are
computed ahead of it as well, in source order:

```text
first() + await second   =>   let __op_1 = first();
                              let __aw_2 = await second;
                              __op_1 + __aw_2
```

`BeforeAWait::of` says what one operand needs:

| The operand | What happens to it |
|---|---|
| a constant, a name no pointer reaches and no later operand assigns (`AddressTaken::moves_unseen`) | nothing: no one can tell it ran later |
| a place that is not a scalar, an aggregate, a text built from parts | it keeps its place, its own operands are computed ahead |
| storage of one resume (`StackAlloc`, `ArenaAlloc`) | nothing: a name would carry it past the resume |
| anything else (a call, a scalar read from memory, a division, a name assigned later: `f(x, g(x = 5))`) | a name, `__op_N` |

What the later operands assign is `BindingWrites::after_each`, computed once over the
list. `own_arg_temps` lifts arguments ahead of a call under the same question, so the
two passes cannot disagree on which operand may be left behind.

The place of a store is found before its value is computed, so the operands of an
assignment's target obey the same rule, and a wait inside the target is cut like
any other. A name given here owns nothing: the operand keeps the consumer it had.

| What holds | Guard |
|---|---|
| a task and a direct call run every shape in the same order | `compile_pass/concurrency/what_is_written_before_a_wait_runs_before_it.axle` |
| the order at every depth, and no name where none is needed | `normalize.rs`, tests `test_normalize_*_before_a_wait_*` and `test_normalize_nested_operands_keep_the_source_order` |
| an operand keeps the value it read when a later one assigns the name | `compile_pass/concurrency/an_operand_is_read_before_a_wait_assigns_it.axle` |
| the store lands at the index the wait resolved to | `compile_pass/concurrency/wait_in_assign_index_target.axle` |

### 3. `frame`

`frame` synthesises the `__MachineFrame$<fn>` class as a post-freeze append (the
`synth_destructors` precedent).

```text
field 0          __state : i64    ← the event loop reads ONLY this word
fields 1..=P     the parameters, moved in by CoroCreate
fields P+1..=P+L every body local but those a pattern binds
                 (no liveness minimisation)
fields P+L+1..   __pend_k, one Future<T> handle slot per segmented await
```

An `await` left inline is not segmented and gets no pend slot. One in a branch of a
choice is cut like any other: `test_machine_lowering_await_in_ternary_is_cut`.

**A name a pattern binds stays a local of the resume function.** The construct that binds
it, a `for-of` or a `match` arm, stores it itself, so a frame field would be read and
never written. It needs none: an arm that waits was moved out of its `match`, its names
copied to locals no pattern binds, and a `for-of` that waits has become a `while` with a declared counter before the frame is laid out.
`HirBlock::locals_bound_by_patterns` names them. A `catch` variable does cross waits, so it
keeps its field and carries the index (`HirCatchClause::frame_field`). Guard:
`compile_pass/concurrency/a_launched_function_binds_the_names_of_its_patterns.axle`.

### 4. `rewrite` (`RefRewriter`)

Every `Local` / `Param` / `self` reference (expressions AND assignment lvalues)
becomes a frame field access through the sole `__frame` parameter.

- `let x = init` becomes a field store.
- Every `return e` is prefixed with the `__state = MACHINE_STATE_DONE` store.
- `DropEnumPayload` and `DropClosureEnv` release a value where it is stored and name no
  expression: their `ReleasedStorage` is renamed from the local to its field
  (`FrameLayout::storage_of`). Guard:
  `compile_pass/concurrency/a_task_releases_in_place_what_its_frame_keeps.axle`.

#### The receiver

An instance method's receiver is a declared parameter, so `frame` promotes it
like any other. The body spells reading it `HirExprKind::SelfExpr`, not
`Param(id)`, so the rewriter maps that spelling through
`FrameLayout::self_param`.

Left unmapped, `self.field` reads off the frame pointer. The method builds,
links, runs, and answers with the frame's own bytes
(`waiting_method_receiver.axle`).

#### The unwind edges

The same walk also reaches each raising node's own unwind edge: the
per-throwing-site cleanup snapshot `walker_ops::stamp_throwing_calls` took on
the pre-lowering body, still holding raw `Local` / `Param` reads. It redirects
those reads onto the frame.

The edge travels with the node it is stamped on, so the rewrite is scoped to
THIS function's body by construction. `LocalId` is scoped per function
(`LocalMinter::for_function` restarts every counter at 0), and no other
function's body is walked.

The edit is applied to every site of an interned cleanup set alike, since it is
a function of the binding a `Local` names. It therefore goes through the door
that keeps the set's `CleanupSetId`
(`unwind::node_unwind_cleanups_mut_keeping_set`), and the same holds for
`release_nulling`.

### 5. `segments`

`segments` splits the stream at suspensions and assembles
`while(true) { if (__state == k) {arm k} else if … }`.

#### Suspension arm

`frame.__pend_j = <fut>; __state = next; return;`

- The bare return emits `ret i64 0` via the effective-type zero.
- The pre-lowering `await`'s own `UnwindEdge` (drop_insertion's throwing-site
  stamp) travels into the freshly-minted re-entry `Await` below, the node
  codegen's post-await unwind check actually queries.

#### Re-entry arm

1. A **guard** first: `if (!is_done(frame.__pend_j)) { return; }`
   (`HirExprKind::HandleIsDone` → `axle_coro_is_done`, a non-driving peek on the
   *readiness* question). A machine whose dependency is pending yields right
   back to the event loop.
   For a wait with a deadline the guard is
   `!is_done(frame.__pend_j, until frame.__deadline_j)`, over a second slot the
   suspend filled beside the handle.
2. Then `<slot> = await frame.__pend_j; …continuation…`. It is instant by
   construction, and reaches the one `axle_await` door: the node carries no
   static backing choice, and the runtime dispatches on the pend handle's entry
   kind (`TaskEntry`).

#### An `if` whose branches suspend

The `if` ends its arm.

- Each branch inlines up to its first suspension.
- Branch continuations are their own arms ending in a join transition
  (`__state = join`, fall out, the while re-dispatches).
- The post-`if` statements become the join arm.

#### A loop that waits

The loop ends its arm. Its header is an arm, and what follows the loop is another.

- The last arm of a turn transitions back to the header.
- A `break` or a `continue` of that loop, at any depth of `if`, becomes a state
  store and a `continue` of the dispatch loop.
- A jump of a loop nested inside it belongs to that loop and is left alone.

#### A `try` whose body waits

The `try` ends its arm, and the arms of its body are gathered under one `try`
inside the dispatch: [`machine-exceptions.md`](machine-exceptions.md) has the shape
and what keeps it whole.

Bare scope blocks flatten (post-drop-insertion braces carry no semantics).

### Frame teardown ownership (`release_nulling`)

Between the frame rewrite and the segmenter, `release_nulling` decides which
fields the frame's teardown owns.

A value the body lent to tasks that only its normal exits await
(`LaunchJoins::AwaitedAtEveryNormalExit`) is **never on the teardown**. The teardown runs
when the body raises or is abandoned, where a task may still read it.

A field a `throw` hands to its exception is hoisted into a temp and its slot
nulled (`ThrownFields::null_in`) so the descriptor entry survives. The
non-throwing path and a cancel still release it; the throwing path leaves it
with the exception.

This is the one hand-off the frame's own teardown survives. A `return p` still
keeps the field off the descriptor outright.

The FFI-string analysis keeps its flag on such a local in a machine,
since the frame, not the exit sweep, is its releaser. See
[`frame-teardown.md`](../../concurrency/frame-teardown.md).

### The signature mutates in place

`FunctionId` and symbol are preserved.

| Field | New value | Why |
|---|---|---|
| params | `__frame : HeapOwned<User(frame_tid)>` | the sole parameter is the frame |
| `return_type` | stays the logical `T` | callers still type `Future<T>` |
| `effective_return_type` | `I64` | the resume ABI (the `main`-promotion hook) |
| `machine` | `MachineForm::Resume { frame }` | the field codegen dispatches on |
| `returns_fresh_alloc` | back to its conservative `false` | see below |

`returns_fresh_alloc` is the freshness proof giving way with the returns it was
proved over. It described the object a return path mints, and the machine hands
back a resume code in its place. Its reader
([`codegen/optimization/attrs-param.md`](../../codegen/optimization/attrs-param.md))
stamps `noalias` on the *emitted* slot, an attribute LLVM rejects on an `i64`.

Nothing is lost at the caller: `drop_insertion` runs before this pass and has
already read the proof.

`HirFunction::promote_main_signature`, re-run over every function by the later
`main_signature` analysis, keys on `machine_frame().is_some()` to keep the `I64`.
Without that the promoter would reset it to the logical `T`, declaring an
`i64`-returning body as `T` (runs at `-O0` by eax/rax overlap, fails LLVM ISel
at `-O>=1`).

### Every call of a machine becomes `CoroCreate`

A machine awaits another by calling it. **Every** such `Call` becomes
`HirExprKind::CoroCreate { resume, frame_type, args }`. It is one global walk,
after all machines are built, so a machine that awaits a machine composes.

#### The launches that need no stack

`StacklessMachines` (`launch/backing.rs`) stamps a `spawn` of a machine
`SpawnRuntime::Coroutine` when the machine, and every machine that can run on its stack, waits only where it
was cut. `ResumeWaits::of` answers the first half on the finished machine: a
wait that is not the consume of one of the frame's pend slots is inline. The
rule and its cost are in
[`spawn-backing.md`](../../concurrency/spawn-backing.md#step-2-the-launch-backing).

The graph is read before the call-site walk, while a call still names its
machine, and the stamp is written after it. The callers that reach an inline
wait are `CfgGraph::reaching` over the call graph
([kernels/graph.md](../../overview/kernels/graph.md#cfggraphreaching--who-can-reach-a-seed)).

The two outcomes, in a table:

| The spawned machine | `SpawnRuntime` | Launch |
|---|---|---|
| waits only where it was cut, and calls no machine that waits inside a segment | `Coroutine` | `axle_coro_launch`, a frame and no stack |
| holds a wait inside a segment, or calls one at any depth | `Task` | `axle_task_spawn_releasing`, a pooled stack |

A machine that only *spawns* such a machine stays `Coroutine`: the inner
spawn takes its own stack.

#### The unwind-cleanup lists

The walk descends each raising node's **unwind-cleanup lists** as well as the
statement stream. A machine's call that sits in a replay snapshot
is rewritten there too: the snapshot is replayed on the exception path,
where a plain `Call` would hand `i64 resume(frame*)` the user's arguments.

`CallSites::rewrite_unwind_cleanups` rewrites both lists a call carries: the
statements replayed at once and the withheld ones owed after a `finally`.
`CallSites::visit_stmt` rewrites the list of a `super(…)`.
`test_machine_lowering_unwind_lists_hold_no_plain_call_to_a_machine` asserts no
plain call to a machine survives in any of them
(`tests/samples/compile_pass/concurrency/defer_calls_a_waiting_function.axle`
runs the shape).

#### How a callee is named

| Spelling | Names itself by | Outcome |
|---|---|---|
| free function | `FunctionId` | `CoroCreate` |
| method, static or not | positionally, `(class, slot)` | `CoroCreate` |

A call through a trait slot names no single callee, so a body that waits through
one never becomes a machine.

For a method, the walk carries a second index (`MachineFrames::by_method_slot`)
built from the classes' method tables before it takes `&mut` on the functions.
Recognising only the id leaves a method call as a plain `Call` to a function whose
signature is `i64 resume(frame*)`, still carrying the user's arguments. That is IR that
fails LLVM verification with *Call parameter type does not match function
signature* (`waiting_static_method.axle`).

The arguments travel verbatim in both shapes. An instance method's receiver is
`args[0]` on both sides, matching the frame's first promoted field.

## The order of one machine's rewrite

`lower_one` rewrites a function in a fixed order; the table gives each step's
reason and what breaks without it.

| Step | Why | Without it |
|---|---|---|
| Read `ResultOwner::of_returned_value` first | it is the proof the resolved value is the consumer's, read off stamps the rewrite is about to change | the result's release and the argument rule below disagree |
| Normalise, then build the frame | the frame holds one slot per hoisted `__awN` | an await without a slot |
| Redirect `Local` / `Param` to frame fields, in the unwind-cleanup lists too | a raising node replays the same `Local` reads | a cleanup that reads a dead stack slot |
| Null each release in the frame, while the release and its null are adjacent | the pass pairs them by adjacency | a field released twice by the teardown |
| A `throw` clears the sole-owned fields it hands to its exception | the descriptor frees those unconditionally; a field with a release statement keeps the omission path (`handed_on_fields`) | the teardown frees the buffer under the caught exception |
| The layout's sole-owned fields join the drops directly | they have no release statement in the body to find | a leak |
| A moved-in argument gets a frame drop only when the result cannot name it | a result that may alias an argument (`return h.n;`) leaves it with its caller, the rule `moved_out` reads at the call site | a field released by both caller and teardown |
| The freshness stamp is cleared after the result drop is read | the machine returns a resume code, not the declared value | `noalias` on an `i64`, which LLVM rejects |

## The cooperative event loop

An inline `await` reaches the **cooperative event loop** through the
`axle_await` door. The door parks the calling task, or drives the loop when the
calling frame has no task (see
[`machine-exceptions.md`](machine-exceptions.md#park-or-drive)).

Once the loop runs, the scheduler behaves as follows:

- **Every registered coroutine**, not just the awaited one, is resumed
  round-robin. The re-entry guards make pending-blocked machines yield
  instantly, so N machines interleave on ONE thread. Every sleeper is armed
  before the first deadline fires, so the population completes in one timer
  period, not one wait each (pinned by `event_loop_thousand_timers.axle`).
- **A finished machine** parks its result (or its captured in-flight exception,
  re-stashed at consumption) in a `Done` entry; its frame is freed at
  completion.
- **A round with no progress parks the loop** until the nearest timer deadline
  or until a dependency settles: a machine parked on an
  awaited handle is a waiter of it, woken when it settles (see
  [`../../concurrency/handle-space.md`](../../concurrency/handle-space.md)).
- **Every task of the loop advances, whichever one is awaited**: awaiting
  futures one by one takes as long as the slowest, not as long as their sum.

### `Future.timeout(ms)`

`Future.timeout(ms)` (`HirExprKind::AwaitTimeout`) waits on the handle with a
deadline, parking or driving as `await` does. A resolved handle is consumed.

On expiry the task is abandoned with `axle_coro_cancel`: it runs on to its end
and its outcome is released. The lowering then throws `TimeoutException` through
`axle_raise_timeout`.

Timeout is the single error channel, with no value-on-expiry form. See
[`machine-exceptions.md`](machine-exceptions.md) for the model.

`AwaitTimeout` is cut like `Await`, wherever an `await` would be:

```text
arm k   : __pend_j = f;  __deadline_j = __deadline(ms);  __state = k+1;  return;
arm k+1 : if (!is_done(__pend_j, until __deadline_j)) { return; }
          <slot> = await __pend_j until __deadline_j;
```

The node carries the instant, never the delay. A re-entry that read the clock
again would push its own deadline back at every resume.

## IO as futures

Two table entry kinds make every stdlib IO resource awaitable (libuv
architecture).

### `Io(Box<dyn IoPollable>)`

What a machine awaits in place of a socket verb: `connect` (`native/net/connect.rs`),
`accept` (`server_socket.rs`), `read` and `write` (`socket_wait.rs`), and the byte
streams (`stream_wait.rs`).

- The fd is armed once on the thread's OS event queue (`io_poller`).
- A round attempts only the handles the queue reported ready: the reactor
  proper.
- The pending connect takes the same path on every platform (started
  non-blocking, watched writable, judged by `SO_ERROR`; see
  [`../../concurrency/io-reactor.md`](../../concurrency/io-reactor.md)).

### `Offload(Arc<OffloadSlot>)`

Blocking work with no readiness fd: `dnsResolve`, a `connect` to a host name, and a
socket wait under `setTimeoutMillis`.

- It is queued to the elastic offload pool (`OFFLOAD_POOL_SIZE` workers kept,
  growing to `OFFLOAD_POOL_MAX`), each worker publishing into the job's slot.
- An error outcome is raised on the CONSUMING thread at the await, because the
  worker's exception slot dies with its TLS.

### Consume-side polls

`await` / `timeout` lowerings emit the same `emit_post_call_unwind_check` a
may-throw Call gets. Without it a re-stashed exception is silently swallowed.

## Interactions (all neutralised)

| Pass | Resolution |
|---|---|
| escape stack/arena promotion | skips machines (a promotion would die at every suspend-return) |
| `may_throw` | taints `Await` / `AwaitTimeout` (the runtime entries can raise; the consumed handle re-raises its body's pending exception) and `Spawn` (a refused launch raises) |
| `inline_trivial` / `inline_decision` / TRE | skip machines |
| `double_await` / E0510 | runs before the transform on `Future<T>` handles; `await` lowers to the Await node it tracks |
| arena | a body that allocates in one is never cloned; promotion skipped |

## Spans

Every synthesised node carries
`Span::Inherited { reason: SyntheticReason::MachineLowering }` — never
`Span::dummy()`.

## See also

- [`../../concurrency/spawn-backing.md`](../../concurrency/spawn-backing.md) — the
  `Coroutine` / `Task` choice this pass stamps, and why a wait inside a segment
  takes a stack.
- [`../../concurrency/coroutine-lifecycle.md`](../../concurrency/coroutine-lifecycle.md) —
  the lowered machine from its creation to its teardown.
- [`../../codegen/lowering/concurrency.md`](../../codegen/lowering/concurrency.md) —
  the CoroCreate / resume / verb-dispatch codegen half.
- `crates/4-runtime/axle_runtime/src/concurrency/coro/` — the event loop (`mod.rs` + `consume.rs`)
  and the task table (`axle_runtime/src/concurrency/task/table.rs`); the waits
  the lowered code calls (`axle_coro_await`, `axle_coro_wait_until`) are in
  `crates/4-runtime/axle_runtime/src/concurrency/carrier/drive.rs`.
- [`tail-call-tre.md`](tail-call-tre.md) — the structural-rewrite precedent
  this pass is modelled on.
- [`machine-frame-arguments.md`](machine-frame-arguments.md): who releases each argument the frame holds, the question the caller and the teardown share.
- [`launch-checks.md`](launch-checks.md): what a launch may hand across, asked before this pass.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| An owned `T[]` a coroutine resolves to and nobody awaits | a discarded array **result** leaks | a new `SlotDropKind` arm and the runtime release (see [`machine-exceptions.md`](machine-exceptions.md#limits--uncabled)) |
| `DropOwnedObject` without a class, `RefcountDec` without a class, enum payloads | no descriptor entry: the body's own releases are the only ones | `frame_release::FrameSlots::released_slot` |
| `await` in a position the hoist does not descend | not hoisted, not segmented; drives the loop inline | `eager_operands_mut`, or `waiting_choices` for a `match` guard |
| A result that may alias another owner's storage, that nobody awaits | `machine_result_drop` is `None`, so it leaks | the alias proof in `launch_result`, once a fresh-value proof exists |

Notes on the rows above.

**Discarded array result.** A frame's own `T[]` fields are released by its teardown
(`FrameArrayDrop`, one entry per field, carrying the release the body
chose). A discarded array **result** is not: `SlotDropKind`, which describes a
result, has no array arm.

**Releases with no class.** `frame_release::FrameSlots::released_slot` gives no
entry for them, so the teardown has nothing to run.

**Undescended awaits.** The positions are a `match` guard, a `Compound` value and
a `spawn` operand. Such an await holds the native stack frame until it resolves.

**Aliasing result.** The leak is deliberate: freeing the result would be a
second free.
