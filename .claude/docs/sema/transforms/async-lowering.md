# Async lowering — `async fn` → coroutine state machine

`hir_passes/concurrency/async_lowering/{mod,normalize,frame,frame_release,rewrite,extract,release_nulling,flag_classes,departure_hoist}.rs` and `segments/`
— the transform that turns an `async fn` into a coroutine state machine. An
`async fn` must return to its caller at each `await` and resume later, so its
locals cannot live on the native stack. This pass moves them into a heap frame
and splits the body at each suspension.

A dedicated pipeline stage (`SemaPipeline::lower_async`) runs between
`run_blocking_checks` and `run_post_check`. It is skipped on the LSP path,
where hover wants source-shaped HIR, and whenever a blocking check reported an
error.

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
unwind edges, and the `__state = DONE` store that every return now performs.

## Why this position

- Every blocking check sees the **natural body**: `return_type`
  validates `return e : T`, `double_await` tracks user bindings, and
  `drop_insertion` materialises its cleanup statements — whose
  `HirExpr` operands then travel through the frame rewrite verbatim.
  A frame that runs to completion has already released everything its
  body owned — each release nulls its field, so the frame's teardown
  descriptor (`async_frame_drops`) finds nothing left and disposal
  releases the block alone. No frame destructor exists.
- The **caller** of an async fn surrenders an argument to the callee's
  coroutine frame (fields `1..=P`, *moved in* by `CoroCreate`,
  outliving the synchronous dispatch and owned by the returned
  `Future<T>`) only when the callee's result cannot name it. When it
  can — `async fn a(h : Holder) : Node { await …; return h.n; }` hands
  back an alias into `h` — the frame would release the object under the
  value it resolved to. Such an argument stays with the caller, which
  keeps and releases it: `drop_insertion` emits its scope-exit teardown
  and `async_lowering` files no descriptor entry for it. The predicate
  `launch_result::result_may_borrow_arguments` decides, and both passes
  read it from the same call, so a field cannot be released twice
  (`FrameLayout::moved_in_param_drops` files the entries of the arguments the
  frame keeps). For
  the surrenderable arguments this is the async reading
  `OwnershipFacts::retains_arg_async` encodes; the escape pass and
  `moved_out::collect_moved_out` both take it.
- **Two kinds of argument are copied into the frame, not moved**, and for
  them `collect_moved_out` (through its `call_keeps_arg`) reads the narrower
  `retains_arg` instead. A
  strong-refcounted argument is co-owned and rides `refcount_balance`'s
  inc-per-alias. A **stdlib handle class** is an `i64` registry index: the
  frame captures the integer, the registration behind it gains no owner and
  the caller loses none, so the caller keeps its scope-exit
  `CloseStdlibHandle`.

  The question this settles is *which scope hands the slot back*, and the
  two wrong answers fail in opposite directions. Letting the callee adopt it
  is a use-after-free — the caller can go on using the handle after the
  coroutine has finished (`main` calling `srv.close()` after awaiting the
  acceptor that was passed `srv`). Letting neither own it — reading the
  capture as a move — leaks one registration per call, never released.

  `close()` is not that release: it shuts the resource down,
  the `Closeable` contract lets a program call it twice, and the
  registration is handed back exactly once by the compiler-stamped
  `__release`. A handler that closes and a caller that releases are
  therefore not two releases of one thing.

  Guard: `axle_cli`'s `handle_release_hir` holds both halves on the
  benchmark's `batch()`/`handle()` split, and
  `compile_pass/concurrency/async_socket_moved_into_handler.axle` runs the
  shape end to end.
- `run_post_check` (incl. `slot_class`, last) annotates the **final
  machine shape**; `run_analyses` (`may_throw`, …) computes over it.

The structural gates the machine cannot express are rejected *before*
the transform by `hir_checks/concurrency/async_check` (E0721 await-in-loop, E0722
await-in-`defer`/`synchronized`/`try`-with-`finally`
— a **bare `try`/`catch` is allowed**, see
[`async-exceptions.md`](async-exceptions.md), E0723 async main,
E0725 arena-in-async, E0726 async-fn-no-suspension, E0767 direct call to
an awaiting plain function — or to a call target the compiler cannot name, or
to a frame holding one — or `new T(…)` of a class whose constructor
awaits). Each of those is
scoped to an `async fn` body; E0729 (non-portable handle payload) applies
to any body. `spawn` of an `async fn` is **not** gated — the spawn thunk
builds the coroutine on the task's own stack and drives it with
`axle_coro_await`, so the E0724 slot stays unused.

E0767 closes the indirection the two body shapes are blind to. A plain
function may await: it is the body of a **stackful task**, driven from its
own native frame — which is what `spawn` gives it (`spawn acceptOne(srv)`)
and what the synchronous `main` frame is (`fetch()`, `oneRound(seed)`, and
`main`'s own loop all await from a non-async frame). What has no defined
frame is a **direct call** to such a function from an `async fn`'s machine:
the callee's frame and the machine would share one stack with no suspend
point between them.

The fact is **transitive** and is derived once per compilation by
`axle_hir_facts::call::suspending::derive` — a fixpoint over the calls a body
makes in its own right. The distance between the machine and the suspension is
therefore irrelevant: the fixpoint has already answered at the site, and the
gate reads only the call sites the `async fn`'s own body writes.

**The seeds** are the plain bodies whose own frame parks:

- an `await` anywhere in the body — a `spawn`'s **arguments** included, since
  those are evaluated on the spawning frame before the hand-off;
- a `synchronized` entry, which waits for the monitor;
- a native declared `@wait(parks)` (`HirFunction::wait`), which has no body to
  read.

The walk stops at an `async { }` block, whose `await` parks its own frame
(`SuspensionKind::IsAnotherBody`), and so does the edge scan.

**The edges** are the caller edges built with `EdgeSemantics::CallerFrameOnly`,
which drops two kinds of callee:

- a `spawn`'s target — the task owns that frame, and reaching a suspending
  function that way is the whole point of `spawn`;
- an `async fn` callee — its suspension belongs to the `await` at *its* caller,
  so its machine is never a frame a caller shares a stack with.

It also adds one kind of callee no call expression names: the destructor or
native release a teardown statement `drop_insertion` left in the body runs
(`StackDtor`, `DropOwnedObject`, `CloseStdlibHandle`, a class `RefcountDec`),
resolved through the class → destructor index. Those edges exist under this
semantics only — `EverySite`, shared with `may_throw` and `nofree`, has none —
and are why `async_check` requires `drop_insertion`
(see [`../../errors/codes/concurrency.md`](../../errors/codes/concurrency.md)).

**A call site is read through `frame_reach`**, which resolves the target's body
the same way the edge scan does — a method to its own body, a trait slot to
every implementor row — and answers:

| Answer | When |
|---|---|
| `Suspends` | the resolved body parks |
| `Clean` | it does not |
| `UnnameableTarget` (refused) | a callee this program **cannot name** — a function value, an imported body: whether the body behind it leaves the stack cannot be decided, and a machine may not share a stack with a body it cannot vouch for |
| `UnnameableFrame` (refused) | a callee this program names whose own frame holds such a call; the diagnostic names that callee rather than the site behind it |

`UnnameableTarget` is read at the site itself; `UnnameableFrame` rides the
**second set** the fixpoint carries beside the suspending one
(`SuspendingFrames::frame_reaches_unnameable`). Neither touches
`frame_suspension`, so an ordinary frame keeps the reading it wants: a call
through a function value answers not-suspending there, which is what lets
`main` make one.

The per-site readers answer the question **the way the graph answers it**: a
resolved callee's verdict is filtered through the same `shares_caller_frame`
predicate the edge scan cuts with, so a call to an `async fn` reads
`DoesNotSuspend` at the site exactly as it contributes no edge to the fixpoint.
A reader that consulted the raw set instead would refuse `await someAsyncFn()`
— the shape E0767's own hint prescribes.

`new T(…)` is the same reach in another spelling: the walk sees an allocation
where the construction happens, and `allocation_frame_reach` resolves the
constructor from `HirExpr::allocation_ctor_type` (the SSOT of the allocation
forms) and reads it through the same filter. An `ArenaAlloc` is excluded — that
site is E0725's, and one site carries one diagnostic.

## The four passes (per async fn)

1. **`normalize`** — two jobs. (a) Materialise statement-position
   `block.result` trailing expressions as statements (the body
   builder parks a block's last expression there; the segmenter and
   the frame rewrite only walk `stmts` — if-branch contents would
   otherwise be invisible). Block-*expressions* keep their result.

   The body builder parks a block's trailing expression in `block.result`
   (`hir_builder/stmt/block.rs`). `Hoister::rewrite_block` in `normalize.rs`
   turns it into a statement when the block is in statement position, where
   the value is discarded.

   (b) Hoist every await into `let __awN = await fut;` — root-position
   awaits in decls / bare exprs / assigns are already the normal form
   and stay put. After this pass the only **segmented** suspension shape is
   `<slot> = await <fut>`. The hoist descends *unconditional* positions
   only: `child_exprs_mut` deliberately does **not** enter `match` arms or
   short-circuit operands (`&&` / `||` / `??`), because hoisting an await
   out of a conditionally-evaluated arm would evaluate it unconditionally
   and break the short-circuit. An await left inside such an arm is lowered
   **inline** (driving the loop where the chosen arm runs), preserving the
   selection — pinned by `compile_pass/concurrency/async_await_in_match.axle`.
   Other positions `child_exprs_mut` does not descend — an assignment
   target's index or receiver, a `Compound` value, a block expression, a
   `spawn` operand — also reach the machine inline, and codegen lowers them
   there. The two spellable ones are pinned end to end:
   `async_await_in_assign_index_target.axle` (the store lands at the index the
   future resolved to) and `async_await_in_compound_value.axle` (the operand is
   added once the future resolves).

   Hoisting a hoisted await ahead of its host statement also moves it ahead of
   the host's remaining operands: in `g() + await f`, `f` resolves before `g()`
   runs. That reordering is the evaluation-order trade the single suspension
   shape costs, and a program whose operands have order-sensitive side effects
   around an await observes it.
2. **`frame`** — synthesise the `__AsyncFrame$<fn>` class
   (post-freeze append, the `synth_dtor` precedent):

   ```text
   field 0          __state : i64    ← the event loop reads ONLY this word
   fields 1..=P     the parameters, moved in by CoroCreate
   fields P+1..=P+L every body local (all hoisted; no liveness
                    minimisation)
   fields P+L+1..   __pend_k, one Future<T> handle slot per segmented await
   ```

   An `await` in a value position (a ternary branch, a `match` arm, a
   short-circuit operand) is not segmented. It stays inline and gets no pend
   slot. The test `test_async_lowering_await_in_ternary_stays_inline` pins this.
3. **`rewrite`** (`RefRewriter`) — every `Local` / `Param` / `self`
   reference (expressions AND assignment lvalues) becomes a frame field
   access through the sole `__frame` parameter. An instance method's
   receiver is a declared parameter, so `frame` promotes it like any
   other — but the body spells reading it `HirExprKind::SelfExpr`, not
   `Param(id)`, so the rewriter maps that spelling through
   `FrameLayout::self_param`. Left unmapped, `self.field` reads off the
   frame pointer: the method builds, links, runs, and answers with the
   frame's own bytes (`async_instance_method_receiver.axle`); `let x = init` becomes a
   field store; every `return e` is prefixed with the
   `__state = ASYNC_STATE_DONE` store. The same walk also reaches each
   raising node's own unwind edge — the per-throwing-site cleanup
   snapshot `walker_ops::stamp_throwing_calls` took on the pre-lowering
   body, still holding raw `Local` / `Param` reads — and redirects those
   reads onto the frame. The edge travels with the node it is stamped
   on, so the rewrite is scoped to THIS function's body by construction:
   `LocalId` is scoped per function (`LocalMinter::for_function` restarts
   every counter at 0), and no other function's body is walked. The edit is
   applied to every site of an interned cleanup set alike — it is a function
   of the binding a `Local` names — so it goes through the door that keeps the
   set's `CleanupSetId` (`unwind::node_unwind_cleanups_mut_keeping_set`); the
   same holds for `release_nulling`.
4. **`segments`** — split the stream at suspensions and assemble
   `while(true) { if (__state == k) {arm k} else if … }`:
   - suspension: `frame.__pend_j = <fut>; __state = next; return;`
     (the bare return emits `ret i64 0` via the effective-type zero); the
     pre-lowering `await`'s own `UnwindEdge` (drop_insertion's
     throwing-site stamp) travels into the freshly-minted re-entry
     `Await` below, the node codegen's post-await unwind check actually
     queries;
   - re-entry arm: a **guard** first —
     `if (!is_done(frame.__pend_j)) { return; }`
     (`HirExprKind::HandleIsDone` → `axle_coro_is_done`, a
     non-driving peek on the *readiness* question) so a machine whose
     dependency is pending
     yields right back to the event loop; then
     `<slot> = await frame.__pend_j; …continuation…` — instant by
     construction, and reaching the one `axle_await` door: the node
     carries no static backing choice, and the runtime dispatches on
     the pend handle's entry kind (`TaskEntry`);
   - an `if` whose branches suspend ends its arm: each branch inlines
     up to its first suspension, branch continuations are their own
     arms ending in a join transition (`__state = join`, fall out,
     the while re-dispatches), and the post-`if` statements become
     the join arm;
   - bare scope blocks flatten (post-drop-insertion braces carry no
     semantics).

Between the frame rewrite and the segmenter, `release_nulling` decides which
fields the frame's teardown owns. A field a `throw` hands to its exception is
hoisted into a temp and its slot nulled (`ThrownFields::null_in`) so the
descriptor entry survives: the non-throwing path and a cancel still release it,
the throwing path leaves it with the exception. This is the one hand-off the
frame's own teardown survives — a `return p` still keeps the field off the
descriptor outright. The FFI-string analysis keeps its flag on such a local for
an `async` body, since the frame, not the exit sweep, is its releaser. See
[`../../concurrency/async-world.md`](../../concurrency/async-world.md#frame-teardown).

Then the signature mutates in place (FunctionId / symbol preserved):
params → `__frame : HeapOwned<User(frame_tid)>`, `return_type` stays
the logical `T`, `effective_return_type = I64` (the resume ABI — the
`main`-promotion hook), `async_frame = Some(frame_tid)` (the field
codegen dispatches on), `returns_fresh_alloc` back to its conservative
`false`. That last one is the freshness proof giving way with the returns
it was proved over: it described the object a return path mints, the
machine hands back a resume code in its place, and its reader
([`codegen/optimization/attrs-param.md`](../../codegen/optimization/attrs-param.md))
stamps `noalias` on the *emitted* slot — an attribute LLVM rejects on an
`i64`. Nothing is lost at the caller: `drop_insertion` runs
before this pass and has already read the proof. A stdlib `async fn`
would export the `false` and leak its awaited result rather than free it
twice, which is the direction a missing proof must fail in.
`HirFunction::promote_main_signature` —
re-run over every function by the later `main_signature` analysis —
keys on `async_frame.is_some()` to keep this `I64`; without that the
promoter would reset it to the logical `T`, declaring an `i64`-returning
body as `T` (runs at `-O0` by eax/rax overlap, fails LLVM ISel at
`-O>=1`).

Finally, **every** `Call` of an async fn — in sync bodies and inside
the machines — becomes `HirExprKind::CoroCreate { resume, frame_type,
args }` (one global walk, after all machines are built, so
async-awaits-async composes).

The walk descends each raising node's **unwind-cleanup lists** as well as the
statement stream. `defer work();` over an async `work` puts the call in the
call site's replay snapshot, and the snapshot is replayed on the exception path,
where a plain `Call` would hand `i64 resume(frame*)` the user's arguments.
`CallSites::rewrite_unwind_cleanups` rewrites both lists a call carries (the
statements replayed at once and the withheld ones owed after a `finally`), and
`test_async_lowering_unwind_lists_hold_no_plain_call_to_an_async_fn` asserts no
plain call to an async fn survives in any of them
(`tests/samples/compile_pass/concurrency/async_defer_call_is_coro_create.axle` runs the shape).

A callee is named two ways and both are recognised. A free function
names itself by `FunctionId`; a method — static or not — names itself
positionally, by `(class, slot)`, which is why the walk carries a second
index (`AsyncFrames::by_method_slot`) built from the classes' method tables
before it takes `&mut` on the functions. Recognising only the id leaves a method call as a plain
`Call` to what is now `i64 resume(frame*)`, still carrying the user's
arguments: IR that fails LLVM verification with *Call parameter type
does not match function signature*
(`async_static_method_coro_create.axle`). The arguments travel verbatim
in both shapes — an instance method's receiver is `args[0]` on both
sides, matching the frame's first promoted field.

A third spelling — a trait slot (`HirCallTarget::TraitMethod`) — names no single
callee: codegen dispatches on the receiver's runtime `__type_id` over the
implementor rows. A trait contract cannot be declared `async`, so an `async`
implementation is reached by a call typed from the synchronous contract, with
the user arguments, and no call site can become a `CoroCreate`. Trait
conformance refuses the implementation: `signature_matches` compares `is_async`
and raises the conformance signature diagnostic (`E0029`) before lowering runs.
Pinned by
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


An inline `await` reaches the **cooperative event loop** through the `axle_await`
door. The door parks the calling task, or drives the loop when the calling frame
has no task (see [`async-exceptions.md`](async-exceptions.md#park-or-drive)).
Once the loop runs, the scheduler behaves as follows:

- **Every registered coroutine** — not just the awaited one — is resumed
  round-robin. The re-entry guards make pending-blocked machines yield
  instantly, so N machines interleave on ONE thread: every sleeper is armed
  before the first deadline fires, so the population completes in one timer
  period, not one wait each (pinned by `async_thousand_one_thread.axle`).
- **A finished machine** parks its result (or its captured in-flight
  exception, re-stashed at consumption) in a `Done` entry; its frame is freed
  at completion.
- **A round with no progress parks the loop** — until the nearest timer
  deadline (`Async::sleep`), or until a dependency settles: a machine parked
  on an awaited handle is a waiter of it, woken when it settles (see
  [`../../concurrency/handle-space.md`](../../concurrency/handle-space.md)).
- **Promise.all semantics fall out for free**: awaiting futures one by one
  still advances all of them.

`Future.timeout(ms)` (`HirExprKind::AwaitTimeout`) waits on the handle with a
deadline, parking or driving as `await` does. A resolved handle is consumed. On
expiry, a coroutine backing is cancelled with `axle_coro_cancel`, which tears the
frame down and releases every owned field the teardown descriptor names. A
spawned task is abandoned instead. Either way the lowering then throws
`TimeoutException` through `axle_raise_timeout`. Timeout is the single error
channel, with no value-on-expiry form. See
[`async-exceptions.md`](async-exceptions.md) for the model, and its Limits section
for the shapes a cancel leaks.

`AwaitTimeout` is lowered **inline** (it is not split into its own
machine segment): the deadline drive happens where the expression sits.
Because it suspends the calling machine while it drives, it carries the
same structural restrictions as `await` — `async_check` rejects it inside
a loop (E0721) and inside a protected scope (E0722). At the top level of
an async body its result, like any local live across a later real `await`,
is promoted into the frame by the ref-rewriter.

## IO as futures

Two table entry kinds make every stdlib IO resource awaitable
(libuv architecture):

- **`Io(Box<dyn IoPollable>)`** — readiness-driven non-blocking
  socket ops (`connectAsync` / `acceptAsync` / `readAsync` /
  `writeAsync`, impls in `axle_stdlib/native/net/async_io.rs`). The fd
  is armed once on the thread's OS event queue (`io_poller`); a round
  attempts only the handles the queue reported ready — the reactor
  proper. The pending connect takes the same path on every platform
  (started non-blocking, watched writable, judged by `SO_ERROR`; see
  [`../../concurrency/io-reactor.md`](../../concurrency/io-reactor.md)).
- **`Offload(Arc<OffloadSlot>)`** — blocking work with no readiness fd
  (`dnsResolveAsync`, and a hostname `connectAsync`) is queued to the
  elastic offload pool (`OFFLOAD_POOL_SIZE` workers kept, growing to
  `OFFLOAD_POOL_MAX`), each worker publishing into the job's slot; an
  error outcome is raised on the CONSUMING thread at the await (the
  worker's exception slot dies with its TLS).

Consume-side polls matter: `await` / `timeout` lowerings emit
the same `emit_post_call_unwind_check` a may-throw Call gets —
without it a re-stashed exception is silently swallowed. And `preregister_signatures` records
`is_async` on the placeholder so RECURSIVE / forward async calls
already type as `Future<T>` (the await-server-by-recursion pattern
depends on it).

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

- [`../../codegen/lowering/concurrency.md`](../../codegen/lowering/concurrency.md) —
  the CoroCreate / resume / verb-dispatch codegen half.
- `crates/4-runtime/axle_runtime/src/concurrency/coro/` — the event loop (`mod.rs` + `consume.rs`)
  and the task table (`axle_runtime/src/concurrency/task/table.rs`); the waits
  the lowered code calls (`axle_coro_await`, `axle_coro_wait_for`) are in
  `crates/4-runtime/axle_runtime/src/concurrency/carrier/drive.rs`.
- [`tail-call-tre.md`](tail-call-tre.md) — the structural-rewrite precedent
  this pass is modelled on.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| An owned `T[]` a coroutine resolves to and nobody awaits | A frame's own `T[]` fields are released on cancel (`AsyncFrameArrayDrop`, one entry per field, carrying the release the body chose). A discarded array **result** is not: `AsyncDropKind`, which describes a result, has no array arm, so it leaks. | a new `AsyncDropKind` arm and the runtime release (see [`async-exceptions.md`](async-exceptions.md#limits--uncabled)) |
| `DropOwnedObject` without a class, `RefcountDec` without a class, enum payloads | `frame_release::FrameSlots::released_slot` gives no entry, so a cancel leaks them. | `frame_release::FrameSlots::released_slot` |
| `await` in a lazy operand (ternary branch, `match` arm, `&&` / `\|\|` / `??`) or in a position the hoist does not descend (assignment target index, `Compound` value, block expression, `spawn` operand) | Not hoisted and not segmented. It drives the loop inline, holding the native stack frame until it resolves; the assignment/compound shapes are pinned by samples. | the segmenter, if lazy operands were split into arms |
| `await` inside a loop, `defer` / `synchronized`, or a `try` with `finally` | Rejected by E0721 / E0722. Not modelled. | a suspension-aware loop and scope model in the segmenter |
| A result that may alias another owner's storage, cancelled after it resolved | `async_result_drop` is `None`, so it leaks. Deliberate: freeing it would be a second free. | the alias proof in `launch_result`, once a fresh-value proof exists |
