# Coroutine lowering — the frame an awaited machine builds, and how its handle is consumed

**What.** The lowering of a call to a machine into a coroutine frame and its registration, the teardown table that frees what the frame still holds, the consuming verbs that read the result back, and the join that waits on several children.

**Why.** A coroutine is created and consumed at different sites, but the handle joins them: the frame's teardown table must say exactly which slots the frame still owns, and each consumer must narrow the same encoding the producer widened.

**How.** A call allocates the frame, moves its arguments in, registers it with `axle_coro_create` and starts the first segment. `await` and `timeout` call one consuming door, check for a pending exception before they narrow the result, and never narrow a raw zero.

## In the code

Files are under `crates/3-codegen/axle_codegen_lowering/src/`.

| Step | File | Entry point |
|---|---|---|
| Create a coroutine frame | `concurrency/frame/coro_create.rs` | `coro_create` |
| `await`, timeout, probes | `concurrency/await_op.rs` | `await_expr`, `await_timeout`, `wait_is_over` |
| Release table of a frame | `concurrency/frame/drop_table.rs` | `define` |

```text
 CoroCreate ─► alloc frame ─► axle_coro_create ─► axle_coro_start ─► handle (i64)
                                     │                                 │
                        teardown table of the frame                    ▼
                                                  await / timeout: consume ─► poll for a
                                                  raise ─► narrow the i64 to T
```

## `CoroCreate` lowering (`coro_create.rs`)

A machine that awaits another builds and starts it. Sema's `machine_lowering` transform
rewrote the call into `HirExprKind::CoroCreate { resume, frame_type,
args }`; codegen transcribes it:

```llvm
%frame = call ptr @axle_spawn_args_alloc(i64 sizeof_%__MachineFrame$f)
store i64 0, ptr %frame                          ; __state = START (word 0)
store i32 %arg0, ptr (gep %frame, 1)             ; params → fields 1..=N
%fut = call i64 @axle_coro_create(ptr @f, ptr %frame, i64 sizeof,
                                  ptr %frame_drops, i64 %frame_drop_count,
                                  i64 %result_kind, ptr %result_dtor)
call void @axle_coro_start(i64 %fut)             ; first segment, on this stack
```

`axle_coro_create` registers the machine and runs nothing. `axle_coro_start`
then resumes it once, up to its first wait, and files the outcome under the
handle: a result, an exception held for the `await`, or a parked machine. The
join's `axle_coro_create` (`JoinCreate`) is not followed by a start: it only
collects.

| Argument | What it is |
|---|---|
| `resume` | the resume fn |
| `frame`, `frame_size` | the owned frame, and its byte size |
| `frame_drops`, `frame_drop_count` | the frame's **teardown descriptor** (below) |
| `result_kind`, `result_dtor` | how to release the payload of a `Future<T>` nobody awaits (below) |

### The teardown descriptor

`frame_drop_count` entries of `{ i64 byte_offset; i64 kind; ptr dtor }`, one per
field the coroutine is the last owner of. The runtime releases each still-live
slot on both teardown paths, completion and exception.

An argument is one such field when its parameter is `own`, or when the creation
says the frame takes its borrowed arguments over
(`HirCoroCreate::lent_arguments`). The same machine therefore has up to two
tables, one per answer. The rule is
[who releases a moved-in argument](../../sema/transforms/machine-frame-arguments.md#who-releases-a-moved-in-argument).

| Field's `SlotClaim` | `LentArguments::CallerKeeps` | `LentArguments::FrameTakesOver` |
|---|---|---|
| `Always` (the body's own value, or an `own` parameter) | listed | listed |
| `LentArgument` (a borrowed argument) | left out | listed |

- **Which table a creation gets.** `DropEntry::of_frame` filters the slots
  by `SlotClaim::is_owed_under` (`axle_hir_core`, `verdict/memory/release/frame_drop.rs`).
- **Which global holds it.** `labels::ll_frame_drops(resume_fid, lent)` names
  `axle.frame.drops.<fid>` for `CallerKeeps` and `axle.frame.drops.<fid>.taken_over`
  for `FrameTakesOver`, so the two tables never share a name.
- **Which creation a site uses.** `MachineSite` (`coro_create.rs`) carries
  the resume function, the frame type and the `lent_arguments` fact of one
  creation site. It is read off `HirCoroCreate` once, and both the direct call
  and the spawn thunk build their frame through it.

- **The layout is `axle_common::abi`'s `FRAME_DROP_*`**, stated there
  because both sides read the same bytes with no type between them.
- **One builder lays it out**, `concurrency/frame/drop_table.rs`, for the coroutine
  and the join alike. Its `SlotRelease` is the one place an entry's kind is
  spelled: `Value(SlotDropKind)` for a coroutine's fields, `Array(ArrayRelease)`
  for an owned `T[]`, `JoinCollector` for the join's slot. The runtime never
  re-derives a kind — see `axle_runtime::coro::types::SlotDrop`. The builder
  checks the entry type it lays out against `FRAME_DROP_STRIDE` and the
  three field offsets, and refuses to emit on a mismatch. It also refuses two
  entries on one field: `of_frame` concatenates the value list and the array
  list, and a slot claimed by both would be released twice on every teardown
  path.
- **An owned `T[]` is `SLOT_DROP_ARRAY`, and its destructor word is a function
  codegen emits** (`concurrency/frame/array_drop.rs`, named by
  `symbol::array_drop_thunk_name`). The runtime has no primitive for an array:
  the element walk and the buffer's header and allocator tier depend on the
  element type and on the evidence the body's release was chosen under. Sema
  records that release whole (`FrameArrayDrop`, from the body's `FreeArray` /
  `DropArray`), and the function is the same lowering the scope-exit statement
  gets (`lower_free_array_ptr` / `lower_drop_array_ptr`), opening with the same
  null guard. The runtime calls it on a non-null slot; an entry that names none
  leaks.
- **It is a constant global** named via `labels::ll_frame_drops(resume_fid, lent)`.
- **Codegen nulls every field it names at frame creation**: `frame_pool`
  recycles frames, so a stale pointer there would be released twice.
- **A drifted layout is refused.** The frame layout (word-0 `__state`, then
  params, locals, pend slots) is sema's contract — codegen GEPs the indices it
  is given. When an owned field index resolves to no byte offset in the LLVM
  frame struct — sema's and codegen's frame layouts have drifted — the lowering
  bails with a typed `internal_err(msg::CORO_FRAME_DROP_FIELD_OUT_OF_RANGE)`
  rather than emitting a bad table.

### The result pair

The release is sema's: `HirFunction::machine_result_drop`, a `ValueRelease` `machine_lowering` settles while the function still has its logical return type, kept only when the function is proven to hand its awaiter ownership of the value.

It is the same vocabulary a descriptor entry's kind is spelled in, passed as its `axle_common::abi::SLOT_DROP_*` discriminant and read back through the `ResultDrop::from_abi` value door:

| Kind | Release |
|---|---|
| `NONE` | nothing — a plain scalar, a shape with no runtime release, or a value that may alias storage another owner releases |
| `STRING` | `axle_string_free` |
| `SHARED` | `axle_refcount_decrement`, then on the last strong drop the class destructor and `axle_shared_free` |
| `OWNED` | the class destructor, then `libc::free` |
| `ARRAY` | the function emitted for the array's shape, shared with a frame slot of the same shape: the walk its slots are owed, then the buffer |

`result_dtor` is the class `__dtor` for the kind's class, null when there is
none.

A frame's descriptor names two further kinds the result pair never uses: `JOIN_STATE`, the collector that owns the whole join, and `ARRAY`, an owned `T[]`.

Only the frame teardown decodes them (`SlotDrop::from_abi`, wrapping the value door); a result or join-element kind carrying either decodes to `NONE`, so a value is never treated as a collector or an array. See [`../../concurrency/join-all.md`](../../concurrency/join-all.md).

### The resume function

The resume function is the rewritten clone itself:

- its `i64 (ptr)` LLVM signature falls out of `effective_return_type = I64` +
  the sole `HeapOwned` frame param;
- a suspension `return;` produces `ret i64 0` via the effective-type zero
  substitution in the exit chain;
- every valued `return` widens through the spawn thunk's shared
  `widen_value_to_i64` (`exit/clean.rs::machine_resume_logical_ty`).

## Consumption — one door (`await_op.rs`)

`await t` lowers to a single `HirExprKind::Await`
(`HirAwait { future, unwind }`), which emits one runtime call:

| Node | Runtime entry | Source verb |
|---|---|---|
| `HirExprKind::Await` | `axle_await` (the one consuming door) | `await t` |
| `HirExprKind::AwaitTimeout` | `axle_coro_wait_until` then `axle_await` | `await t.timeout(ms)` |
| `HirExprKind::HandleIsDone` | `axle_coro_is_done`, or `axle_coro_is_done_by` for a wait with a deadline (non-consuming readiness peeks) | the machine's re-entry guard |
| `HirExprKind::HandleIsAlive` | `axle_task_is_alive` (non-consuming liveness peek) | `t.isAlive()` |

The two peeks are one question asked twice and are **not** each other's
negation: on a handle this thread's table does not hold they disagree, and
the guard's answer there is the one that keeps a pending dependency pending
(see [`../../concurrency/handle-space.md`](../../concurrency/handle-space.md#the-peeks-one-per-question)).

Both are emitted by `concurrency/await_op.rs`
through one `peek` helper — a label names which question the call asks
(`handle.is_done`, `handle.is_alive`; the consume is `handle.await`), so an IR
dump says which one it shows, and none names a backing, since nothing at the
call site knows one.

**The peeks are plain declared calls; every entry that can park goes through
`RuntimeCall`.**

- `axle_await`, `axle_coro_wait_until` and `axle_coro_cancel` switch contexts or
  run user code. A switch is where another task moves the arena chunk this
  frame cached and reallocates a buffer a cached load points into, so the
  runtime-call door flushes and refills the cursor and drops the local load
  cache around them.
- The two peeks touch only the task table — they never park and run no user
  code. Sending them through the door would flush the cursor and drop every
  cached load at each re-entry guard for a callee that touches neither; their
  catalogue row's `inaccessiblemem` summary is the claim that lets LLVM keep
  those loads. The summary is read-*write*: the answer is state a peer carrier
  moves, and a read summary let LICM lift `t.isAlive()` out of the loop polling
  it (see [`../optimization/runtime-attrs.md`](../optimization/runtime-attrs.md#a-read-summary-is-a-loop-invariance-claim)).

`axle_await` chooses its wait by the caller, not by the handle: a frame on a
task's stack parks the task on the handle, and a frame with no task to park
(`main`, an OS thread's body) runs the carrier's step — the coroutine round
and one stackful task — until the handle resolves.

The handle's backing is a
run-time row of the task table. Nothing in the HIR discriminates, so codegen
has no fact to re-derive (CONV-001);
`axle_coro_await` stays reachable behind the door and is called directly
only from a `spawn f()` thunk, which drives the coroutine it just
created on the task's own carrier.

`HirExprKind::AwaitTimeout` carries a **deadline**, an instant on the monotonic
clock. `ms` is a delay only in the source: sema lowers it to one call of
`std/sys`'s `__deadline(ms)`, read where the wait begins, so a machine resumed
many times still waits once. It lowers to `axle_coro_wait_until` + branch:

- consume via `axle_await`;
- or, on the expiry edge, cancel via `axle_coro_cancel` + `axle_raise_timeout`
  — the single-channel `TimeoutException`.

Every backing a `Future<T>` can have waits there: a caller on a task's stack
parks on the handle and the deadline, a plain frame drives its loop, and
cancelling a spawned task stops waiting on it while it runs on.

Only an OS-thread handle is refused: `axle_coro_wait_until` raises and answers
`true`, and that raise is polled right after the wait, before either edge, so
it never reaches the consume.

A timer is `axle_timer_create`, reached through `std/sys`'s `__timer`
declaration, as a deadline is `axle_deadline` through `__deadline`. Neither is a
codegen builtin.

Both consuming entries return the widened `i64`; `narrow_i64_to_hir_type`
converts back (trunc / bitcast / inttoptr / composite unbox).

### Poll before narrowing a composite result

A coroutine that finished **exceptionally** re-stashes its exception in the thread-local slot and the consuming entry hands back `i64 0`. A composite `narrow` on that raw `0` would `inttoptr(0)` and load from null.

So both `await_expr` and `await_timeout` (`await_op.rs`) emit the post-call unwind check (`exceptions::emit_post_call_unwind_check`) **before** `narrow_i64_to_hir_type` — the `axle_has_exception` poll diverts the throwing path to the unwind landing pad before any box is dereferenced.

On `await t.timeout(ms)` the expiry edge's raised
`TimeoutException` is routed through the same post-call check on the
merge path; the consume edge was already polled before its narrow, so it
reaches the merge exception-free.

## Uniform widen/narrow ABI

Handed thunk results, resume returns and both awaits share one convention: scalars sext/zext, floats bitcast through f64, pointers (a `T[]` is the address of its buffer) ptrtoint/inttoptr, composites (a tuple, a struct, a static array) boxed via `axle_spawn_args_alloc` and unboxed+freed on the consumption side.

On the thunk's composite-box path a `None` result — the target returned void yet the HIR result type is composite — bails with `internal_err(msg::SPAWN_COMPOSITE_RESULT_NONE)` (sema's E0729 should already have rejected it). E0729 gates every value that crosses a slot.

A `Thread` entry's discarded value never rides a slot, so its type need not have an encoding.

**Which encoding a type gets is decided once**, in `abi64_map.rs`: the single
projection from `HirType` onto the kernel's `Abi64Encoding`, and
`FnBuilder::widen_to_abi64` / `narrow_from_abi64` are two readings of that one
value.

The pair must be exact inverses, and written as two independent matches over `HirType` nothing holds them together — the failure is a value silently corrupted across a thread boundary, surfacing far from the site that encoded it.

A variant added to `Abi64Encoding` breaks both directions inside the kernel; one added to `HirType` breaks the projection here. `None` means the slot cannot carry that type, which E0729 already refuses, so a `None` reaching a caller is drift and both callers surface it as a typed internal error.

## The join — a synthesised suspending machine

`JoinCreate` (`Future::all`) is the third `SynthFn` site beside
the spawn thunk and a closure's code pointer, and it splits three ways:
| File in `concurrency/join/` | Job |
|---|---|
| `create.rs` | lowers the entry and builds the `{ state, collector }` frame |
| `resume.rs` | emits the state machine the frame is registered with |
| `narrow.rs` | converts its result |

The machine reads `axle_join_step`'s status through `CondGuard` regions rather than blocks it appends itself, and the narrowing is a `CountedLoop` over the collector's own `i64[count]` results (`axle_join_results`, read in place and freed with the collector, never by codegen) that reuses `await_op::narrow_i64_to_hir_type` — so a joined child and an awaited one cannot disagree about what a 64-bit slot held.

The protocol, the parking discipline and the raise-first order are [`../../concurrency/join-all.md`](../../concurrency/join-all.md).

## The frame releases after it awaits

An object a task is launched on cannot be freed under the task, so the escape
walk marks it `Escapes` and no scope releases it. When the frame awaits every
such task, the verdict is refined to `AllocEscape::EscapesToJoinedTasks` and the
frame owes the release after the awaits.

The proof is the pending-obligations engine (`axle_sema_kernel::dataflow::pending`), fed by `escape/handover/joined_tasks`: each launch that is the whole initialiser of a `let f = spawn …` opens an obligation, and an `await f`, with a deadline or without, that is evaluated on every path through its statement settles it.

`await spawn …` opens none: the task has ended when the expression has a value, so its arguments are held like a plain call's: a result that may name one keeps that one alive with it. The object qualifies when no normal exit finds any of its obligations open and none was opened again while open.

| Not a join | Why |
|---|---|
| `f.isAlive()`, `f.isDone()` | they observe, they wait for nothing |
| an `await` under a conditional value, a short-circuit's right operand, a closure | it may not run |
| an `await` of a rebound future | it may name another launch |

| Refused outright | Why |
|---|---|
| a body with a `finally` | it also runs on the way out of a `return` or an uncaught raise, two paths the graph has no edge for |
| a launch neither awaited on the spot nor a `let`'s whole initialiser, or an OS thread | nothing to await by name |
| a launch whose task keeps the argument that carries the value, or a `let`-bound one whose result may name it | someone else releases it |
| a launch through an alias of the object | its task is not among the obligations |

A handler is entered from each point of its `try` that can raise, with what is
pending there (`cfg::descent`, `HandlerWiring::FromEveryRaise`):

| What raises | What the handler finds pending |
|---|---|
| a launch | nothing of its own: a refused launch left no task |
| an `await` alone in its statement | nothing of its own: the task has ended |
| an `await` beside another raising call | its task, since the call may raise first |
| a wait with a deadline, on a name or on the spot | its task, still running when the deadline fires |
| a block read as a value | every task it launches: it may raise ahead of its waits |
| anything else | what was pending before it |

A raise reaches the enclosing handlers too, because which one catches it depends
on its class. So an `await` in the `try` is enough when nothing raises ahead of
it; otherwise the handler has to await as well.

#### A wait with a deadline

Past the wait, the task has ended. When the deadline fires, the wait raises and the task
still reads what it was lent. So the frame releases on the way out of a wait that
succeeded, and what matters is whether a handler goes on in the scope of the object:

```text
 let c = new Cell();                      try {
 try {                                        let c = new Cell();
     await (spawn read(c)).timeout(ms) ─┐     await (spawn read(c)).timeout(ms) ─┐
 } catch e { … }  ◄── c is alive ───────┘ } catch e { … }  ◄── c is out of scope ─┘
 return …;        releases c?             return …;        nothing of c to release

 c keeps escaping: a leak                 c is the frame's
```

Entering the handlers of a `try` settles each task lent only what that `try` declares
(`Descend::enters_handlers_of`). A reassigned local is left out: a value it displaced is
kept beyond its scope.

An object made in the arguments (`await (spawn f(new Obj())).timeout(ms)`) has no name when
this proof runs, and is as old as the wait. It is the frame's without asking the graph, and
`own_arg_temps` names it when the result may be a part of it.

An object whose wait expired is released by nobody.

#### Which exits release a value a task may read

An array, or what a call handed back, is the frame's to release with or without a task. What
the launches change is **where**. The stamp sits on the name (`HirLocal::launch_joins`), not on
what made the value, so no kind of storage is left out:

| A task on the value may run | Stamp | Normal exits | Where the body raises |
|---|---|---|---|
| at no raise and at no normal exit | `Unproven` | released | released |
| at a raise only: ahead of its `await`, or past a deadline | `AwaitedAtEveryNormalExit` | released | kept |
| past a deadline a handler goes on from | `MayOutliveTheFrame` | kept | kept |
| past the frame, on an object the source did not name ([`launched_parts`](../../sema/transforms/overview.md#launched_parts)) | `MayOutliveTheFrame` | kept | kept |

```text
 let xs = make();
 let f = spawn read(xs);
 risky();            ── raises ──► the task still reads xs: kept
 await f;
 risky();            ── raises ──► no task is left: released
 return xs[0];                     released
```

A body the graph does not describe (one with a `defer`) gets the prudent row:
`MayOutliveTheFrame` when a wait has a deadline or the object has no name in the source,
`AwaitedAtEveryNormalExit` otherwise.

`PendingFlow::at_raises` tells the first two rows apart. A launch on a second name (`let ys =
xs`), on a part (`b.cell`), or on what a call may hand back of its argument counts against
the owner too (`Survey::owners_lent_by`).

One door reads the stamp: `Walker::register_release_in`, where every entry that releases a name
is made. The names `own_arg_temps` gives to what is made in the arguments of a timed wait
carry the stamp from their birth. The teardown of a machine leaves out every stamped name.

#### A block read as a value

`let r = match (k) { … => { let f = spawn read(c); … } };` is one node of the graph. The flow
of the block is asked on its own, by the same engine, and the node opens the tasks the block
leaves running.

The release is filed as `CleanupEntry::ReleaseAfterTasks`, which a normal exit
runs and an unwind edge or a `throw` does not (`Walker::raise_of` is the one
place every raise reads its entries from). A throw between the launch and the
join therefore leaks the object and frees it under no running task — memory-safe,
unbalanced.

### A stdlib handle

A handle given to a task is left open by default: its slot is an index the task reads, and nothing says when the task is done with it. The same proof closes it.

When every launch on the one name of a handle is joined at every normal exit, `joined_tasks` lends it (`ArgHandover::Lent` in place of `Abandoned`) and stamps `HirLocal::launch_joins`, and `drop_insertion` files its close behind the awaits, at normal exits only.

A handle a second name is bound to is refused: a launch on that name is not among the obligations.

### In a machine

A body that will run as a machine gets the same proof, since the escape passes read it before it is cut at its waits. Its frame is torn down when the body raises or is abandoned, and a task may still be reading what it was lent.

So `machine_lowering` leaves every local stamped `AwaitedAtEveryNormalExit` out of the teardown's list: the body's own exits release it, a raise leaks it. A displaced value is not covered there, because the temporary that would keep it has no stamp.

### A value a reassignment displaces

A reassigned local holds several objects over the body, so the proof is asked of the local: when every launch that reads it is joined at every normal exit, `joined_tasks` stamps `HirLocal::launch_joins` as `AwaitedAtEveryNormalExit`.

Its objects are promoted to `EscapesToJoinedTasks` together, or none is: one release serves the name, whichever object it holds at the exit.

```text
 var c = new Cell(5);          ─┐ both escape by the launches on `c` alone,
 let task = spawn read(c);      │ and every launch is awaited:
 c = new Cell(9);              ─┘ both become EscapesToJoinedTasks
 │
 ├─ the store     keeps the old object in a snapshot, released after the awaits
 └─ the exit      releases the object `c` holds, after the awaits
```

| The local's launches | Its objects |
|---|---|
| all awaited at every normal exit | the frame's, after the awaits |
| one may outlive the frame's wait (`.timeout(ms)`, a machine's body) | a declared leak, `LeakReason::LentToAnUnjoinedTask` |

Which stores displace a value the local alone holds is the reclaim proof's question (`reclaim::local_reclaim::eligible_after_tasks`): it is the floor with the launch reads counted as holds rather than escapes, and a read still keeps the local from being taken over by another name. A task that waits holds its arguments in its frame, which is the same hold: its launch is joined like any other.

At such a store `reclaim::joined_displaced` binds the displaced value to a temp
ahead of the store and files `ReleaseAfterTasks` for the temp, under the plan the
local holds, in the block that declares the local. The release therefore runs
behind the awaits, at normal exits only.

| Served | Why |
|---|---|
| a statement of the declaring block, storing a fresh allocation or a handing-over call | no path reaches the exit around the snapshot |

| Left as a leak | Why |
|---|---|
| a store in a nested block or a loop | an exit may be reached around the snapshot |
| `s = c` from another name | the value is shared, not the local's alone |
| a body with a `finally`, a raise that leaves the body before the await | no proof, or an unwind edge that skips the entry |

Guard: `crates/3-codegen/axle_codegen_lowering/src/concurrency/contract_tests.rs` and `crates/6-tools/axle_cli/tests/integration/coro_frame_drop_hir.rs`.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A frame array slot whose entry names no release function | leaks | `concurrency/frame/array_drop.rs` |
| A throw between a launch and its join | the object leaks | `ReleaseAfterTasks`, which an unwind edge skips |

## See also

- [`concurrency.md`](concurrency.md) — the `spawn` side, whose thunk drives a coroutine on the task's own stack.
- [`spawn-doors.md`](spawn-doors.md) — the machine door a `spawn` of a waiting function takes instead of a thunk.
- [`exceptions.md`](exceptions.md) — the poll an `await` runs before it narrows.
- [`../../concurrency/coroutine-lifecycle.md`](../../concurrency/coroutine-lifecycle.md) — one coroutine from its frame to its teardown, in the order the codegen steps run.
- [`../../concurrency/join-all.md`](../../concurrency/join-all.md) — the join protocol and its parking discipline.
- [`../../sema/transforms/machine-lowering.md`](../../sema/transforms/machine-lowering.md) — the state-machine transform that mints `CoroCreate` and the resume body shape.
