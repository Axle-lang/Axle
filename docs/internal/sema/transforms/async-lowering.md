# Async lowering — `async fn` → coroutine state machine

`hir_passes/concurrency/async_lowering/{mod,machine,call_sites,normalize,frame,frame_release,rewrite,extract,release_nulling,flag_classes,departure_hoist}.rs` and `segments/`
— the transform that turns an `async fn` into a coroutine state machine.

An `async fn` must return to its caller at each `await` and resume later, so its locals
cannot live on the native stack. This pass moves them into a heap frame, and splits the
body at each suspension.

A dedicated pipeline stage (`ProgramRun::lower_async`) runs between
`run_blocking_checks` and `run_post_check`. It is skipped in two cases:

- on the LSP path, where hover wants source-shaped HIR;
- whenever a blocking check reported an error.

```text
source body                         after lower_async
─────────────────────               ───────────────────────────────────────────
let a = f();                        fn resume(__frame : HeapOwned<__AsyncFrame$g>) : i64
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

Not every `async fn` it cuts was written as one. A spawned plain function whose
frame can be a machine has an `async` clone, cut by `hir_passes::machine_clone`
at the very start of the program run, so this pass and every check before it
read the clone as a source `async fn`
([`machine-clone.md`](../../concurrency/machine-clone.md)).

### The checks see the natural body

1. `return_type` validates `return e : T`.
2. `double_await` tracks user bindings.
3. `drop_insertion` materialises its cleanup statements, whose `HirExpr`
   operands then travel through the frame rewrite verbatim.
4. `run_post_check` (incl. `slot_class`, last) annotates the **final machine
   shape**, and `run_analyses` (`may_throw`, …) computes over it.

A frame that runs to completion has already released everything its body owned.

Each release nulls its field. So the frame's teardown descriptor (`async_frame_drops`)
finds nothing left, and disposal releases the block alone. No frame destructor exists.

The rules for who releases an argument the frame holds are in
[`async-frame-arguments.md`](async-frame-arguments.md). The shapes the checks refuse,
and the reach of E0767 that decides whether a call may share the stack, are in
[`async-gates.md`](async-gates.md).

## The four passes (per async fn)

| # | Pass | Job |
|---|---|---|
| 1 | `normalize` | give every await the one segmentable shape |
| 2 | `frame` | synthesise the `__AsyncFrame$<fn>` class |
| 3 | `rewrite` | redirect every local, parameter and `self` reference onto the frame |
| 4 | `segments` | split at suspensions and assemble the dispatch machine |

### 1. `normalize`

Two jobs.

**(a) Statement-position trailing expressions.** The body builder parks a
block's trailing expression in `block.result` (`hir_builder/stmt/block.rs`).
The segmenter and the frame rewrite only walk `stmts`, so the contents of an
if-branch would otherwise be invisible. `Hoister::rewrite_block` in
`normalize.rs` turns the result into a statement when the block is in statement
position, where the value is discarded. Block-*expressions* keep their result.

**(b) Hoist every await into `let __awN = await fut;`.** Root-position awaits in
decls / bare exprs / assigns are already the normal form and stay put. After
this pass the only **segmented** suspension shape is `<slot> = await <fut>`.

The hoist descends *unconditional* positions only. `child_exprs_mut`
deliberately does **not** enter `match` arms or short-circuit operands (`&&` /
`||` / `??`), because hoisting an await out of a conditionally-evaluated arm
would evaluate it unconditionally and break the short-circuit.

An await left inside such an arm is lowered **inline**, driving the loop where
the chosen arm runs and preserving the selection. It is pinned by
`compile_pass/concurrency/async_await_in_match.axle`.

Other positions `child_exprs_mut` does not descend also reach the machine
inline, and codegen lowers them there: an assignment target's index or
receiver, a `Compound` value, a block expression, a `spawn` operand. The two
spellable ones are pinned end to end:

- `async_await_in_assign_index_target.axle`: the store lands at the index the
  future resolved to;
- `async_await_in_compound_value.axle`: the operand is added once the future
  resolves.

Hoisting an await ahead of its host statement also moves it ahead of the host's
remaining operands: in `g() + await f`, `f` resolves before `g()` runs.

That reordering is the evaluation-order trade the single suspension shape costs. A
program whose operands have order-sensitive side effects around an await observes it.

### 2. `frame`

`frame` synthesises the `__AsyncFrame$<fn>` class as a post-freeze append (the
`synth_destructors` precedent).

```text
field 0          __state : i64    ← the event loop reads ONLY this word
fields 1..=P     the parameters, moved in by CoroCreate
fields P+1..=P+L every body local (all hoisted; no liveness
                 minimisation)
fields P+L+1..   __pend_k, one Future<T> handle slot per segmented await
```

An `await` in a value position (a ternary branch, a `match` arm, a
short-circuit operand) is not segmented. It stays inline and gets no pend slot.
The test `test_async_lowering_await_in_ternary_stays_inline` pins this.

### 3. `rewrite` (`RefRewriter`)

Every `Local` / `Param` / `self` reference (expressions AND assignment lvalues)
becomes a frame field access through the sole `__frame` parameter.

- `let x = init` becomes a field store.
- Every `return e` is prefixed with the `__state = ASYNC_STATE_DONE` store.

#### The receiver

An instance method's receiver is a declared parameter, so `frame` promotes it
like any other. The body spells reading it `HirExprKind::SelfExpr`, not
`Param(id)`, so the rewriter maps that spelling through
`FrameLayout::self_param`.

Left unmapped, `self.field` reads off the frame pointer. The method builds,
links, runs, and answers with the frame's own bytes
(`async_instance_method_receiver.axle`).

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

### 4. `segments`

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

Bare scope blocks flatten (post-drop-insertion braces carry no semantics).

### Frame teardown ownership (`release_nulling`)

Between the frame rewrite and the segmenter, `release_nulling` decides which
fields the frame's teardown owns.

A field a `throw` hands to its exception is hoisted into a temp and its slot
nulled (`ThrownFields::null_in`) so the descriptor entry survives. The
non-throwing path and a cancel still release it; the throwing path leaves it
with the exception.

This is the one hand-off the frame's own teardown survives. A `return p` still
keeps the field off the descriptor outright.

The FFI-string analysis keeps its flag on such a local for an `async` body,
since the frame, not the exit sweep, is its releaser. See
[`frame-teardown.md`](../../concurrency/frame-teardown.md).

### The signature mutates in place

`FunctionId` and symbol are preserved.

| Field | New value | Why |
|---|---|---|
| params | `__frame : HeapOwned<User(frame_tid)>` | the sole parameter is the frame |
| `return_type` | stays the logical `T` | callers still type `Future<T>` |
| `effective_return_type` | `I64` | the resume ABI (the `main`-promotion hook) |
| `async_frame` | `Some(frame_tid)` | the field codegen dispatches on |
| `returns_fresh_alloc` | back to its conservative `false` | see below |

`returns_fresh_alloc` is the freshness proof giving way with the returns it was
proved over. It described the object a return path mints, and the machine hands
back a resume code in its place. Its reader
([`codegen/optimization/attrs-param.md`](../../codegen/optimization/attrs-param.md))
stamps `noalias` on the *emitted* slot, an attribute LLVM rejects on an `i64`.

Nothing is lost at the caller: `drop_insertion` runs before this pass and has
already read the proof. A stdlib `async fn` would export the `false` and leak
its awaited result rather than free it twice, which is the direction a missing
proof must fail in.

`HirFunction::promote_main_signature`, re-run over every function by the later
`main_signature` analysis, keys on `async_frame.is_some()` to keep the `I64`.
Without that the promoter would reset it to the logical `T`, declaring an
`i64`-returning body as `T` (runs at `-O0` by eax/rax overlap, fails LLVM ISel
at `-O>=1`).

### Every call of an async fn becomes `CoroCreate`

**Every** `Call` of an async fn, in sync bodies and inside the machines, becomes
`HirExprKind::CoroCreate { resume, frame_type, args }`. It is one global walk,
after all machines are built, so async-awaits-async composes.

#### The launches that need no stack

`launch_backing` stamps a `spawn` of a machine `SpawnRuntime::Coroutine` when
the machine, and every machine that can run on its stack, waits only where it
was cut. `ResumeWaits::of` answers the first half on the finished machine: a
wait that is not the consume of one of the frame's pend slots is inline. The
rule and its cost are in
[`spawn-backing.md`](../../concurrency/spawn-backing.md#step-2-the-launch-backing).

The graph is read before the call-site walk, while a call still names its
`async fn`, and the stamp is written after it. The callers that reach an inline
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
statement stream. `defer work();` over an async `work` puts the call in the call
site's replay snapshot, and the snapshot is replayed on the exception path,
where a plain `Call` would hand `i64 resume(frame*)` the user's arguments.

`CallSites::rewrite_unwind_cleanups` rewrites both lists a call carries: the
statements replayed at once and the withheld ones owed after a `finally`.
`test_async_lowering_unwind_lists_hold_no_plain_call_to_an_async_fn` asserts no
plain call to an async fn survives in any of them
(`tests/samples/compile_pass/concurrency/async_defer_call_is_coro_create.axle`
runs the shape).

#### How a callee is named

A callee is named three ways; the first two are recognised, the third is
refused.

| Spelling | Names itself by | Outcome |
|---|---|---|
| free function | `FunctionId` | `CoroCreate` |
| method, static or not | positionally, `(class, slot)` | `CoroCreate` |
| trait slot (`HirCallTarget::TraitMethod`) | no single callee | the implementation is refused (`E0029`) |

For a method, the walk carries a second index (`AsyncFrames::by_method_slot`)
built from the classes' method tables before it takes `&mut` on the functions.
Recognising only the id leaves a method call as a plain `Call` to a function whose
signature is `i64 resume(frame*)`, still carrying the user's arguments. That is IR that
fails LLVM verification with *Call parameter type does not match function
signature* (`async_static_method_coro_create.axle`).

The arguments travel verbatim in both shapes. An instance method's receiver is
`args[0]` on both sides, matching the frame's first promoted field.

A trait slot is dispatched by codegen on the receiver's runtime `__type_id`
over the declarer rows. A trait contract cannot be declared `async`, so an
`async` implementation is reached by a call typed from the synchronous
contract, with the user arguments, and no call site can become a `CoroCreate`.

Trait conformance refuses the implementation: `signature_matches` compares
`is_async` and raises the conformance signature diagnostic (`E0029`) before
lowering runs. Pinned by
`tests/samples/compile_fail/concurrency/async_trait_impl_is_refused.axle`.

## The order of one async fn's rewrite

`lower_one` rewrites a function in a fixed order; the table gives each step's
reason and what breaks without it.

| Step | Why | Without it |
|---|---|---|
| Read `hands_result_over` first | it is the proof the resolved value is the consumer's, read off stamps the rewrite is about to change | the result's release and the argument rule below disagree |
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
[`async-exceptions.md`](async-exceptions.md#park-or-drive)).

Once the loop runs, the scheduler behaves as follows:

- **Every registered coroutine**, not just the awaited one, is resumed
  round-robin. The re-entry guards make pending-blocked machines yield
  instantly, so N machines interleave on ONE thread. Every sleeper is armed
  before the first deadline fires, so the population completes in one timer
  period, not one wait each (pinned by `async_thousand_one_thread.axle`).
- **A finished machine** parks its result (or its captured in-flight exception,
  re-stashed at consumption) in a `Done` entry; its frame is freed at
  completion.
- **A round with no progress parks the loop** until the nearest timer deadline
  (`Async::sleep`), or until a dependency settles: a machine parked on an
  awaited handle is a waiter of it, woken when it settles (see
  [`../../concurrency/handle-space.md`](../../concurrency/handle-space.md)).
- **Promise.all semantics fall out for free**: awaiting futures one by one
  still advances all of them.

### `Future.timeout(ms)`

`Future.timeout(ms)` (`HirExprKind::AwaitTimeout`) waits on the handle with a
deadline, parking or driving as `await` does. A resolved handle is consumed.

On expiry, a coroutine backing is cancelled with `axle_coro_cancel`, which tears
the frame down and releases every owned field the teardown descriptor names. A
spawned task is abandoned instead. Either way the lowering then throws
`TimeoutException` through `axle_raise_timeout`.

Timeout is the single error channel, with no value-on-expiry form. See
[`async-exceptions.md`](async-exceptions.md) for the model, and its Limits
section for the shapes a cancel leaks.

`AwaitTimeout` is lowered **inline**: it is not split into its own machine
segment, and the deadline drive happens where the expression sits. Because it
suspends the calling machine while it drives, it carries the same structural
restrictions as `await`: `async_check` rejects it inside a loop (E0721) and
inside a protected scope (E0722).

At the top level of an async body its result, like any local live across a
later real `await`, is promoted into the frame by the ref-rewriter.

## IO as futures

Two table entry kinds make every stdlib IO resource awaitable (libuv
architecture).

### `Io(Box<dyn IoPollable>)`

Readiness-driven non-blocking socket ops: `connectAsync` / `acceptAsync` /
`readAsync` / `writeAsync`, impls in `axle_stdlib/native/net/async_io.rs`.

- The fd is armed once on the thread's OS event queue (`io_poller`).
- A round attempts only the handles the queue reported ready: the reactor
  proper.
- The pending connect takes the same path on every platform (started
  non-blocking, watched writable, judged by `SO_ERROR`; see
  [`../../concurrency/io-reactor.md`](../../concurrency/io-reactor.md)).

### `Offload(Arc<OffloadSlot>)`

Blocking work with no readiness fd (`dnsResolveAsync`, and a hostname
`connectAsync`).

- It is queued to the elastic offload pool (`OFFLOAD_POOL_SIZE` workers kept,
  growing to `OFFLOAD_POOL_MAX`), each worker publishing into the job's slot.
- An error outcome is raised on the CONSUMING thread at the await, because the
  worker's exception slot dies with its TLS.

### Consume-side polls

`await` / `timeout` lowerings emit the same `emit_post_call_unwind_check` a
may-throw Call gets. Without it a re-stashed exception is silently swallowed.

`preregister_signatures` records `is_async` on the placeholder so RECURSIVE /
forward async calls already type as `Future<T>` (the await-server-by-recursion
pattern depends on it).

## Interactions (all neutralised)

| Pass | Resolution |
|---|---|
| escape stack/arena promotion | skips `is_async` bodies (a promotion would die at every suspend-return) |
| `may_throw` | taints `Await` / `AwaitTimeout` (the runtime entries can raise; the consumed handle re-raises its body's pending exception) and `Spawn` (a refused launch raises) |
| `inline_trivial` / `inline_decision` / TRE | skip `is_async` |
| `double_await` / E0510 | runs before the transform on `Future<T>` handles; `await` lowers to the Await node it tracks |
| arena | explicit use rejected by E0725; promotion skipped |

## Spans

Every synthesised node carries
`Span::Inherited { reason: SyntheticReason::AsyncLowering }` — never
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
  the lowered code calls (`axle_coro_await`, `axle_coro_wait_for`) are in
  `crates/4-runtime/axle_runtime/src/concurrency/carrier/drive.rs`.
- [`tail-call-tre.md`](tail-call-tre.md) — the structural-rewrite precedent
  this pass is modelled on.
- [`async-frame-arguments.md`](async-frame-arguments.md): who releases each argument the frame holds, the question the caller and the teardown share.
- [`async-gates.md`](async-gates.md): the shapes `async_check` refuses before this pass, and the E0767 reach.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| An owned `T[]` a coroutine resolves to and nobody awaits | a discarded array **result** leaks | a new `AsyncDropKind` arm and the runtime release (see [`async-exceptions.md`](async-exceptions.md#limits--uncabled)) |
| `DropOwnedObject` without a class, `RefcountDec` without a class, enum payloads | a cancel leaks them | `frame_release::FrameSlots::released_slot` |
| `await` in a lazy operand, or in a position the hoist does not descend | not hoisted, not segmented; drives the loop inline | the segmenter, if lazy operands were split into arms |
| A result that may alias another owner's storage, cancelled after it resolved | `async_result_drop` is `None`, so it leaks | the alias proof in `launch_result`, once a fresh-value proof exists |

Notes on the rows above.

**Discarded array result.** A frame's own `T[]` fields are released on cancel
(`AsyncFrameArrayDrop`, one entry per field, carrying the release the body
chose). A discarded array **result** is not: `AsyncDropKind`, which describes a
result, has no array arm.

**Releases with no class.** `frame_release::FrameSlots::released_slot` gives no
entry for them, so the cancel has nothing to run.

**Lazy and undescended awaits.** The lazy operands are a ternary branch, a
`match` arm and `&&` / `||` / `??`. The undescended positions are an assignment
target index, a `Compound` value, a block expression and a `spawn` operand. Such
an await holds the native stack frame until it resolves, and the
assignment/compound shapes are pinned by samples.

**Aliasing result.** The leak is deliberate: freeing the result would be a
second free.
