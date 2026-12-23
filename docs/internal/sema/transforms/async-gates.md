# Async lowering: the shapes and calls the machine refuses

**What.** The `async_check` rules that reject a body the flat state machine cannot express, and the transitive reach that decides whether a call from an `async fn` may share its stack.

**Why.** A machine that awaits inside a loop, or that shares a stack with a frame that parks, has no defined resume point. Refusing it before the transform keeps the rewrite total over the bodies it accepts.

**How.** `async_check` runs before the transform and reads the shapes directly (E0721 to E0729). E0767 is a fixpoint over the calls each body makes in its own right, derived once per compilation, and each call site is read through `frame_reach`.

## Structural gates the machine cannot express

`hir_checks/concurrency/async_check` rejects these shapes *before* the
transform.

| Code | Refused shape |
|---|---|
| E0721 | `await` in a loop |
| E0722 | `await` in `defer` / `synchronized` / `try`-with-`finally` |
| E0723 | async `main` |
| E0725 | arena in async |
| E0726 | async fn with no suspension |
| E0767 | a direct call to an awaiting plain function, to a call target the compiler cannot name, or to a frame holding one; or `new T(…)` of a class whose constructor awaits |
| E0729 | non-portable handle payload |

A **bare `try`/`catch` is allowed**, see [`async-exceptions.md`](async-exceptions.md).
Each gate except E0729 is scoped to an `async fn` body; E0729 applies to any
body.

`spawn` of an `async fn` is **not** gated. The spawn thunk builds the coroutine
on the task's own stack and drives it with `axle_coro_await`, so the E0724 slot
stays unused.

## E0767: the async reach

E0767 closes the indirection the two body shapes are blind to. A plain function
may await: it is the body of a **stackful task**, driven from its own native
frame.

That frame is what `spawn` gives it (`spawn acceptOne(srv)`) and what the
synchronous `main` frame is (`fetch()`, `oneRound(seed)`, and `main`'s own loop
all await from a non-async frame). What has no defined frame is a **direct
call** to such a function from an `async fn`'s machine: the callee's frame and
the machine would share one stack with no suspend point between them.

The fact is **transitive** and is derived once per compilation by
`axle_sema_facts::call::suspending::derive`, a fixpoint over the calls a body
makes in its own right. The distance between the machine and the suspension is
therefore irrelevant: the fixpoint has already answered at the site, and the
gate reads only the call sites the `async fn`'s own body writes.

### The seeds

The seeds are the plain bodies whose own frame parks:

- an `await` anywhere in the body, a `spawn`'s **arguments** included, since
  those are evaluated on the spawning frame before the hand-off;
- a `synchronized` entry, which waits for the monitor;
- a native declared `@wait(parks)` (`HirFunction::wait`), which has no body to
  read.

The walk stops at an `async { }` block, whose `await` parks its own frame
(`SuspensionKind::IsAnotherBody`), and so does the edge scan.

### The edges

The edges are the caller edges built with `EdgeSemantics::CallerFrameOnly`,
which drops two kinds of callee:

- a `spawn`'s target: the task owns that frame, and reaching a suspending
  function that way is the whole point of `spawn`;
- an `async fn` callee: its suspension belongs to the `await` at *its* caller,
  so its machine is never a frame a caller shares a stack with.

It also adds one kind of callee no call expression names: the destructor or
native release a teardown statement `drop_insertion` left in the body runs
(`StackDtor`, `DropOwnedObject`, `CloseStdlibHandle`, a class `RefcountDec`),
resolved through the class → destructor index.

Those edges exist under this semantics only; `EverySite`, shared with
`may_throw` and `nofree`, has none. They are why `async_check` requires
`drop_insertion` (see
[`../../errors/codes/concurrency.md`](../../errors/codes/concurrency.md)).

### Reading a call site

A call site is read through `frame_reach`, which resolves the target's body the
same way the edge scan does: a method to its own body, a trait slot to every
declarer row. It answers:

| Answer | When |
|---|---|
| `Suspends` | the resolved body parks |
| `Clean` | it does not |
| `UnnameableTarget` (refused) | the callee is one this program **cannot name** |
| `UnnameableFrame` (refused) | the callee is named, but its own frame holds such a call |

For `UnnameableTarget` (a function value, an imported body) whether the body
behind it leaves the stack cannot be decided. A machine may not share a stack
with a body it cannot vouch for.

For `UnnameableFrame` the diagnostic names that callee rather than the site
behind it.

`UnnameableTarget` is read at the site itself. `UnnameableFrame` rides the
**second set** the fixpoint carries beside the suspending one
(`SuspendingFrames::frame_reaches_unnameable`). Neither touches
`frame_suspension`, so an ordinary frame keeps the reading it wants: a call
through a function value answers not-suspending there, which is what lets
`main` make one.

The per-site readers answer the question **the way the graph answers it**. A
resolved callee's verdict is filtered through the same `shares_caller_frame`
predicate the edge scan cuts with, so a call to an `async fn` reads
`DoesNotSuspend` at the site exactly as it contributes no edge to the fixpoint.
A reader that consulted the raw set instead would refuse `await someAsyncFn()`,
the shape E0767's own hint prescribes.

`new T(…)` is the same reach in another spelling. The walk sees an allocation
where the construction happens, and `allocation_frame_reach` resolves the
constructor from `HirExpr::allocation_ctor_type` (the SSOT of the allocation
forms) and reads it through the same filter. An `ArenaAlloc` is excluded: that
site is E0725's, and one site carries one diagnostic.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `await` inside a loop, `defer` / `synchronized`, or a `try` with `finally` | rejected by E0721 / E0722; not modelled | a suspension-aware loop and scope model in the segmenter |

## See also

- [`async-lowering.md`](async-lowering.md): the transform these gates protect, and the machine the accepted bodies become.
- [`async-frame-arguments.md`](async-frame-arguments.md): who releases the arguments of a call the gates let through.
- [`../../errors/codes/concurrency.md`](../../errors/codes/concurrency.md): the E0721 to E0729 codes, with their samples.
