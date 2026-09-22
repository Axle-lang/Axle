# Async lowering — `async fn` → coroutine state machine

`hir_passes/async_lowering/{mod,normalize,frame,rewrite,segments}.rs`
— the transform that makes the async world real. A dedicated pipeline
stage (`SemaPipeline::lower_async`) between `run_blocking_checks` and
`run_post_check`; skipped on the LSP path (hover wants source-shaped
HIR) and whenever a blocking check errored.

## Why this position

- Every blocking check sees the **natural body**: `return_type`
  validates `return e : T`, `double_await` tracks user bindings, and
  `drop_insertion` materialises its cleanup statements — whose
  `HirExpr` operands then travel through the frame rewrite verbatim.
  A frame that runs to completion has already released everything its
  body owned, so frame disposal is a raw `axle_spawn_args_free` — no
  frame destructor exists.
- The **caller** of an async fn surrenders every argument to the
  callee's coroutine frame (fields `1..=P`, *moved in* by `CoroCreate`,
  outliving the synchronous dispatch and owned by the returned
  `Future`). So `drop_insertion` must treat each argument local as
  moved-out and emit **no** scope-exit teardown for it — the awaiting
  callee owns it now. This is the async reading `OwnershipFacts::
  retains_arg_async` encodes; the escape pass and
  `drop_insertion::collect_moved_out` both take it, so the two never
  diverge.
- **Two kinds of argument are copied into the frame, not moved**, and for
  them `collect_moved_out` reads the narrower `retains_arg` instead. A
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
the transform by `hir_checks/async_check` (E0721 await-in-loop, E0722
await-in-`defer`/`synchronized`/`try`-with-`finally`/`try`-with-resources
— a **bare `try`/`catch` is allowed**, see
[`async-exceptions.md`](async-exceptions.md), E0723 async main,
E0725 arena-in-async, E0726 async-fn-no-suspension). Each of those is
scoped to an `async fn` body; E0729 (non-portable handle payload) applies
to any body. `spawn` of an `async fn` is **not** gated — the spawn thunk
emits `axle_coro_create` + `axle_coro_await` on the worker thread, so the
retired E0724 slot stays unused.

## The four passes (per async fn)

1. **`normalize`** — two jobs. (a) Materialise statement-position
   `block.result` trailing expressions as statements (the body
   builder parks a block's last expression there; the segmenter and
   the frame rewrite only walk `stmts` — if-branch contents would
   otherwise be invisible). Block-*expressions* keep their result.
   (b) Hoist every await into `let __awN = await fut;` — root-position
   awaits in decls / bare exprs / assigns are already the normal form
   and stay put. After this pass the only suspension shape is
   `<slot> = await <fut>`. The hoist descends *unconditional* positions
   only: `child_exprs_mut` deliberately does **not** enter `match` arms or
   short-circuit operands (`&&` / `||` / `??`), because hoisting an await
   out of a conditionally-evaluated arm would evaluate it unconditionally
   and break the short-circuit. An await left inside such an arm is lowered
   **inline** (driving the loop where the chosen arm runs), preserving the
   selection — pinned by `compile_pass/concurrency/async_await_in_match.axle`.
2. **`frame`** — synthesise the `__AsyncFrame$<fn>` class
   (post-freeze append, the `synth_dtor` precedent):

   ```text
   field 0          __state : i64    ← the event loop reads ONLY this word
   fields 1..=P     the parameters, moved in by CoroCreate
   fields P+1..=P+L every body local (all hoisted; liveness minimisation
                    is a sized follow-up)
   fields P+L+1..   __pend_k, one Task/Future handle slot per await site
   ```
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
   `__state = ASYNC_STATE_DONE` store. Immediately after,
   `rewrite::rewrite_unwind_cleanups` applies the SAME rewrite to this
   function's own entries of `HirProgram::call_site_unwind_cleanups` — the
   per-throwing-site cleanup snapshots `drop_insertion::stamp_throwing_calls`
   took on the pre-lowering body, still holding raw `Local` / `Param` reads.
   Scoped to the node ids `drop_insertion::collect_throwing_site_ids` finds
   in THIS function's body: `LocalId` is scoped per function
   (`LocalMinter::for_function` restarts every counter at 0), so sweeping
   the whole program-wide table against one frame's layout could
   misidentify an unrelated function's `LocalId(0)` as its own.
4. **`segments`** — split the stream at suspensions and assemble
   `while(true) { if (__state == k) {arm k} else if … }`:
   - suspension: `frame.__pend_j = <fut>; __state = next; return;`
     (the bare return emits `ret i64 0` via the effective-type zero); the
     pre-lowering `await`'s own node id may key an entry in
     `call_site_unwind_cleanups` (drop_insertion's throwing-site stamp) —
     `emit_suspension` re-keys that entry onto the freshly-minted re-entry
     `Await` below, the node codegen's post-await unwind check actually
     queries;
   - re-entry arm: a **guard** first —
     `if (!is_done(frame.__pend_j)) { return; }`
     (`HirExprKind::FutureIsDone` → `axle_future_is_done`, a
     non-driving peek) so a machine whose dependency is pending
     yields right back to the event loop; then
     `<slot> = await frame.__pend_j; …continuation…` — instant by
     construction, dispatching THREAD_AWAIT or CORO_AWAIT off the
     pend slot's stamped type;
   - an `if` whose branches suspend ends its arm: each branch inlines
     up to its first suspension, branch continuations are their own
     arms ending in a join transition (`__state = join`, fall out,
     the while re-dispatches), and the post-`if` statements become
     the join arm;
   - bare scope blocks flatten (post-drop-insertion braces carry no
     semantics).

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

A callee is named two ways and both are recognised. A free function
names itself by `FunctionId`; a method — static or not — names itself
positionally, by `(class, slot)`, which is why the walk carries a second
index built from the classes' method tables before it takes `&mut` on
the functions. Recognising only the id leaves a method call as a plain
`Call` to what is now `i64 resume(frame*)`, still carrying the user's
arguments: IR that fails LLVM verification with *Call parameter type
does not match function signature*
(`async_static_method_coro_create.axle`). The arguments travel verbatim
in both shapes — an instance method's receiver is `args[0]` on both
sides, matching the frame's first promoted field.

## Execution model — the event loop

`await` enters `axle_coro_await`'s **cooperative event loop** on the
calling thread: every registered coroutine — not just the awaited
one — is resumed round-robin; the re-entry guards make
pending-blocked machines yield instantly, so N machines interleave
on ONE thread (a thousand 30 ms sleepers complete in ~30 ms total —
pinned by `async_thousand_one_thread.axle`). A finished machine
parks its result (or its captured in-flight exception, re-stashed at
consumption) in a `Done` entry; its frame is freed at completion.
When a full round makes no progress the loop parks until the nearest
timer deadline (`Async::sleep`) or a short poll tick for OS-thread
joins. Promise.all semantics fall out for free: awaiting futures one
by one still advances all of them.

`Future.timeout(ms)` (`HirExprKind::AwaitTimeout`) drives the loop with
a deadline: resolved → consume. Expired → `axle_future_cancel` (frame
shell freed, owned strings freed, other field contents not destructed —
the documented cancellation limit), then `throw TimeoutException` via
`axle_raise_timeout`. Timeout is the single error channel — no
value-on-expiry form. See
[`async-exceptions.md`](async-exceptions.md) for the model.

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
  proper. unix `cfg`; elsewhere connect falls back to a bounded
  blocking call on an offload worker.
- **`Offload(Arc<OffloadSlot>)`** — blocking work with no readiness fd
  (`dnsResolveAsync`, and a hostname `connectAsync`) is queued to a
  bounded pool of 4 persistent
  workers, each publishing into the job's slot; an error outcome is
  raised on the CONSUMING thread at the await (the worker's exception
  slot dies with its TLS).

Consume-side polls matter: `await` / `timeout` lowerings emit
the same `emit_post_call_unwind_check` a may-throw Call gets —
without it a re-stashed exception is silently swallowed (found by
the ghost-file regression). And `preregister_signatures` records
`is_async` on the placeholder so RECURSIVE / forward async calls
already type as `Future<T>` (the await-server-by-recursion pattern
depends on it).

## Interactions (all neutralised)

| Pass | Resolution |
|---|---|
| escape stack/arena promotion | skips `is_async` bodies (a promotion would die at every suspend-return) |
| `may_throw` | taints `Await` (the runtime entries can raise; a coroutine re-raises its body's pending exception) |
| `inline_trivial` / `inline_decision` / TRE | skip `is_async` |
| `double_await` / E0510 | runs before the transform on user futures; `join` lowers to the same Await node so it participates |
| arena | explicit use rejected by E0725; promotion skipped |

## Spans

Every synthesised node carries
`Span::Inherited { reason: SyntheticReason::AsyncLowering }` — never
`Span::dummy()`.

## See also

- [`../../codegen/lowering/concurrency.md`](../../codegen/lowering/concurrency.md) —
  the CoroCreate / resume / verb-dispatch codegen half.
- `crates/4-runtime/axle_runtime/src/concurrency/coro/` — the event loop (`mod.rs` + `consume.rs`)
  and the task table (`axle_runtime/src/concurrency/task_table.rs`).
- `tail-call-tre.md` — the structural-rewrite precedent this pass is
  modeled on.
