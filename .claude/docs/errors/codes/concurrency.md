# Concurrency — dispatch, verbs, and async gates

What may be spawned, which verb consumes which handle, handle portability, and the structural gates an `async fn` body must satisfy.

## Concurrency dispatch (E0710-E0713)

Sema-time rejections on `spawn` call shapes whose ABI codegen cannot lower into a spawn thunk.

| Code | Trigger |
|---|---|
| E0710 | `spawn fn(...)` argument ABI does not match the spawn thunk's unpack contract |
| E0711 | `spawn obj.method(...)` on a stdlib handle class — the receiver is the class's `i64` registry handle, not an object pointer |
| E0712 | `spawn new HandleClass(...)` — a handle class's constructor answers an `i64` registry handle, which the spawn thunk's constructor sequence does not build |
| E0713 | `spawn target` where `target` is not `Free`, `Method`, or `new ClassName(...)` (constructor / builtin / lambda / import callees are not lowered) |

## Concurrency verbs (E0719, E0728, E0729)

| Code | Trigger |
|---|---|
| E0719 | Wrong consumption verb across the two concurrency worlds: `await` on a `Thread` handle (a thread is **joined** — hint points at `.join()`) or `.join()` on a `Future<T>` (a future is **awaited**). |
| E0728 | `await` on a non-`Future` operand — `await` takes a `Future<T>`, and only a call to an `async fn` or a `spawn` yields one, so awaiting an already-resolved value (e.g. the result of `t.timeout(ms)`) has no handle to consume. Both E0719 and E0728 are minted by `error::msg::concurrency`. |
| E0729 | `spawn` / `await` / `t.timeout(ms)` / `Async::all` of a value whose result type cannot ride the uniform `i64` handle ABI, or a launch handed a `Future<T>` — see [below](#e0729--handle-portability). Hint: return a class wrapping the value, built with `new`; consume a handle where it was minted. |

### E0729 — handle portability

The launch thunk widens the result to an `i64` and the consuming verb narrows
it back. `HirType::is_handle_portable` is the list:

| Round-trips | Has no defined transport |
|---|---|
| scalars, strings, raw `ptr`s, heap / shared / weak / borrowed pointers, class values and stdlib handles, tuples and arrays | a SIMD vector, a function value, a range, a nullable, a nested `Future`, an unresolved type parameter |

**It applies to a result that crosses a slot:**

- a **handed** one — the node's `HirSpawn::result` is `Handed`;
- a discarded one whose entry is an `async fn`: the coroutine widens its result
  into its own handle before the worker reads it.

A synchronous `Thread::run` / `Thread::create` entry's value is `Discarded` —
released on the worker and never carried, since `join()` yields nothing — so
any result type is admitted there.

Gated in `hir_checks::async_check`, so codegen's `thunk::widen_value_to_i64` /
`await_op::narrow_i64_to_hir_type` never reject the type with an internal error
(CONV-001).

**It applies to a handle handed into a launch** too
(`future_handle_crosses_launch`). A `Future<T>` is a key into the table of
the task, thread or loop that minted it, and the key does not migrate: a
launch operand — an argument of `spawn f(…)` / `Thread::run(f, …)`, the
receiver of a launched method, an argument of `spawn new T(…)` — that holds
a handle anywhere inside it is refused at the operand. "Inside" is
`hir_checks::concurrency::type_reach`'s walk: the handle itself, an array or
tuple of them, and a field of a class or struct the operand reaches —
through `Shared<T>`, a base class, an enum payload. Without the gate such a
program ran on one carrier and raised *unknown or already-consumed handle* on
several. Samples: `compile_fail/concurrency/future_handed_to_spawn_is_e0729.axle`,
`compile_fail/concurrency/future_in_a_shared_field_handed_to_spawn_is_e0729.axle`.

## A task outliving what it borrows (E0769)

`hir_checks/concurrency/async_check/lent_launch`, in any body. The escape pass
decides, per launch argument, whether the task takes it over
(`HirSpawn::handover`). A local it cannot take — the function still names it, or
the target may hand back a value naming it (`fn child(h : Holder) : Node {
return h.n; }`) — stays `Lent`: the function keeps it and owns it. That is sound
while the function awaits the handle first. E0769 refuses the handle that
**leaves** the function instead:

- returned, or the body's tail;
- stored anywhere but a local of the function or an element of one;
- put in a struct;
- an argument of a callee that keeps it — an `own` parameter, a parameter its
  body parks, any parameter of an `async fn` — or of a constructor that keeps it.

The check reads the launch's handover stamp, not a release statement:
`drop_insertion` withholds a lent argument's release while a handle that may
name it escapes the function (so an abandoned handle leaks rather than frees
under a live task), which is exactly the shape this check refuses — keying on a
release statement would silence it there. The handles are traced through locals,
elements, branches and joins by the walk `exception_check` uses
(`exceptions::handle_origins`), flow-insensitively: a local that once held such
a handle and is returned holding another is refused too. One diagnostic per
leaving site and lent local, at the leaving value. Hint: declare the target's
parameter `own`, or `await` the handle before returning. Samples:
`compile_fail/concurrency/task_borrowing_a_freed_local_returned_is_e0769.axle`,
`compile_pass/concurrency/task_borrowing_a_local_awaited_in_its_frame.axle`.

A **direct call to an `async fn`** is a launch too, though it carries no handover
stamp: the coroutine frame it builds keeps a pointer to a caller-owned argument
for as long as the handle lives. The borrowed locals are derived from the two
facts the caller's release is decided by — the callee captures the argument only
because it is `async` (`retains_arg_async` without `retains_arg`; a `Shared<T>`
and a stdlib handle are answered by the latter and never borrowed), and the call's
result may name storage the argument owns (`result_may_borrow_arguments`; a result
the callee provably mints leaves the frame the owner). Sample:
`tests/samples/compile_fail/concurrency/async_call_borrowing_a_freed_local_returned_is_e0769.axle`.

E0769 also refuses the handle that **dies with the function unread**: a local
minted from such a launch which some path out — an early `return`, the end of the
body, a `throw` outside every `try` — reaches without the binding being read
since. Nobody joins the task, and the function releases the borrowed local on its
way out while the task may still read it. The walk is the one E0510 runs, so its
branches, loops and `try` are the same paths. Any reading settles the handle — an
`await`, a hand-over to a callee, a copy, a store, a `return` — because each leaves
it with someone who can join the task; what is refused is a handle nothing
touches again. A borrowed local is named once per function, whichever way its task
is lost. Samples:
`tests/samples/compile_fail/concurrency/abandoned_task_handle_borrowing_a_local_is_e0769.axle`,
`tests/samples/compile_pass/concurrency/task_handle_awaited_on_every_exit_borrowing_a_local.axle`.

Not refused: a handle held only in a field, a throw inside a `try` (the frame may
go on), and an exception a call raises between the launch and the `await`. An
abandoned task that borrows nothing is not a refusal either — its result is
released: drop-insertion stamps a `HirStmtKind::CancelFutureHandle` on a
`Future<T>` local **no path leaving the frame reads**, and codegen lowers it to
`axle_coro_cancel`, which abandons the task so the result it settles is released.
A handle any path reads — handed on, stored, returned — is not stamped: it is
left to that owner, and leaks where another path abandons it (see
[`../../concurrency/handle-space.md`](../../concurrency/handle-space.md)).

## Async structural gates (E0721-E0723, E0725-E0726, E0767)

`hir_checks/concurrency/async_check` — the shapes the flat coroutine state
machine cannot express, rejected before the `async_lowering`
transform rewrites the body. Each of these fires **only inside an
`async fn` body** (`AsyncRules` is built with
`in_async_body: f.is_async`): the same `await`-in-a-loop shape is legal
in an ordinary function. See
[`../../sema/transforms/async-lowering.md`](../../sema/transforms/async-lowering.md).

| Code | Trigger |
|---|---|
| E0721 | `await` (or `.timeout(ms)`) inside a `while` / `do-while` / `for` / `for-of` loop in an `async fn` body — the loop+dispatch machine cannot re-enter a structured loop |
| E0722 | `await` (or `.timeout(ms)`) inside `defer` / `synchronized` / a `try` carrying a `finally` in an `async fn` body — the per-invocation cleanup scopes would fire at every suspension. A bare `try`/`catch` is allowed. A `try (r : T = …)` resource's close is a `defer`, so it is covered through the `defer` spelling; an `await` in the resource *body* is an ordinary block await and is allowed, unless the form carries a `finally` — that tail is a `try`/`finally` the release runs ahead of, so it is refused here |
| E0723 | `async fn main` — the entry point cannot be a lazily-pumped coroutine |
| E0725 | Arena allocation in an `async fn` body — the arena resets at every exit and a suspension is an exit |
| E0726 | `async fn` without a suspension point (`await` / `.timeout`) — a one-state machine is a plain function paying coroutine overhead |
| E0767 | An `async fn` body calls an ordinary function whose frame **parks** — at an `await`, in a `synchronized` entry or in a native declared `@wait(parks)` — its own, or one of a function it calls in its own right, at any distance, or a destructor the compiler runs at a scope exit; or enters `synchronized` itself (see below) |

### E0767 — the async reach

An `async fn` machine is a flat coroutine running on the stack of whoever
resumes it, so it may not share that stack with a frame that parks. E0767 is the shape E0721 / E0722 refuse when
written inline, reached through the calls a body makes: a frame in between
changes nothing.

#### What parks a plain frame — the seeds

| Seed | Why it parks |
|---|---|
| a body that awaits | it drives the event loop from its own native frame — which is what `spawn` hands it, and what a synchronous caller such as `main` is |
| a body that enters `synchronized` | it waits for the monitor, which parks the task while another holds it |
| a native declared `@wait(parks)` | a native has no body to read, so it says so itself; the word lands on `HirFunction::wait` |

The stdlib declares `@wait(parks)` on every native that waits on another task —
a channel, a lock, a latch, a semaphore, a join, a blocking call handed to the
worker pool. The stdlib's `sleep` and `Process.waitFor` carry it: each parks
the calling task (on a timer, on the worker pool), so each is refused in an
`async fn`.

Where the annotation may be written:

- it is the stdlib's only — a program writing it is E0011;
- it sits on a native alone — on a function or a method with a body it is
  E0012, the body's own calls being what answers;
- and so is it on an `extern` block, whose members each state their own.

#### Teardown the compiler inserts is a call

A destructor runs where a value leaves scope, and no source token marks the
site. The check runs after `drop_insertion` (it requires it), so the statements
that pass leaves in the body are there to read: `StackDtor` and
`DropOwnedObject` run the class destructor, `CloseStdlibHandle` the handle
class's native release, and `RefcountDec{class}` the class destructor when it
drops the last reference — an over-approximation, since which release is the last
is decided at run time. Under `EdgeSemantics::CallerFrameOnly` each is an edge to
that body (`resolve_cleanup_stmt` / `resolve_cleanup_expr` in
`axle_hir_facts::call::resolve`, over the class → destructor index `DtorIndex`), so a plain function whose scope exit runs a
parking destructor is itself a parking frame, and its `async fn` callers are
refused like any caller of one. `EdgeSemantics::EverySite` is shared with
`may_throw` and `nofree` and gets no such edge. In the `async fn` body the walker
refuses the teardown at its own site, once per site and subject
(`SuspendingFrames::statement_cleanup_reach` / `expression_cleanup_reach`;
factory `async_destructor_suspends`, still E0767). Guards:
`tests/samples/compile_fail/concurrency/async_fn_drops_a_parking_destructor_is_e0767.axle`,
`tests/samples/compile_fail/concurrency/async_fn_releases_a_shared_with_a_parking_destructor_is_e0767.axle`,
`tests/samples/compile_fail/concurrency/async_fn_calls_a_plain_fn_that_drops_a_parking_destructor_is_e0767.axle`
and the `async_check` unit tests.

#### Across the stdlib boundary

A user compilation receives stdlib bodies bodiless, so the stdlib build exports
the verdict as `HirFunctionExport::wait` (metadata schema 58): the declared
word, raised to `Parks` by what the body reaches — the declared word alone for
a native, which has no body.

- **Before lowering.** The declared word reaches a sibling before its module is
  lowered — read by `axle_sema::declared_bindings` the way lowering reads it,
  and held to the lowered word for every function a module declares
  (`build_modules::metadata`).
- **A fixpoint across modules.** The stdlib modules are compiled against each
  other's declared surface, so the build iterates the modules' derivations to a
  fixpoint (`build_modules::wait_export`'s `frames_by_module`). Each is seeded
  with the imports its siblings found to park, and re-derived only when one of
  its imports newly parks; the parking set only grows, so the iteration ends.
- **Through trait dispatch.** The derivation runs under the policy
  `async_check` uses on a user program, **expanded** through the trait dispatch
  rows, so a wrapper reaching a parking native through a trait receiver, or
  through another module (`HttpRequest.get`), parks too.

#### Further rules

- **`synchronized` in the `async fn` itself** is refused at the statement,
  beside E0722's refusal of an `await` inside it.
- **Exempt.** The target call of a `spawn` (that is the legal way to reach such
  a function), and a callee that is itself an `async fn` (its suspension belongs
  to the `await` at its caller's site).
- **Through an allocation.** `new T(args)` runs a constructor on the caller's
  frame, so a constructor whose body awaits is the same refusal, read off
  `HeapAlloc` / `StackAlloc` / `SharedAlloc`. An `ArenaAlloc` site stays E0725's
  alone, so one site carries one diagnostic.
- **Unnameable targets.** A call target the program cannot name — a function
  value, an imported body — is refused too, **in the `async fn` body alone**:
  whether the body behind such a site leaves the stack cannot be decided, and
  the machine may not share a stack with a body it cannot vouch for. This
  refuses **every** call through a function value in an `async fn` — a
  non-capturing lambda and a named function included: the value names no body
  either way. The work is reached through `spawn` instead. The refusal
  is transitive the same way — a named callee whose own frame holds such a call
  is refused, and the diagnostic names that callee rather than the site behind
  it.
- **An ordinary frame is unaffected.** It keeps reading the same site as not
  suspending: a call through a function value is what an ordinary caller makes
  all the time, and refusing it there would refuse working programs.

#### How the reaching set is derived

`axle_hir_facts::call::suspending` — a fixpoint over the caller edges, `spawn`
targets and `async { }` blocks excluded (each is another body with a frame of
its own).

A graph that cannot be built is reported as the internal E0001
`suspension_graph_unbuildable`, never read as a verdict:

- once per `async fn`, at that function's own span, since those are the only
  bodies that ask E0767;
- every other `async_check` rule still runs over the bodies; only the E0767
  call and allocation checks are skipped.

Six factories: `async_direct_call_to_suspending`,
`async_direct_call_to_unnamed_suspending`, `async_constructor_suspends`,
`async_synchronized_parks`, `async_call_through_an_unnameable_target`,
`async_call_to_a_frame_holding_an_unnameable_call`.

**E0724 is retired.** The slot stays allocated in
`error::code::ErrorCode` (wire stability), but nothing emits it:
`spawn` of an `async fn` is supported — the thunk builds the coroutine on
the task's own stack, so it is that task's carrier table and reactor the
coroutine registers in, and the thunk then drives it with
`axle_coro_await`. `async_check`'s own
`test_async_check_spawn_async_fn_is_allowed` asserts the code does not
fire; the runtime contract is
`tests/samples/compile_pass/concurrency/spawn_async_worker.axle`.

## See also

- [`../catalogue.md`](../catalogue.md) — the master index of every code
- [`types-and-members.md`](types-and-members.md) — Types, members, and declarations
- [`ownership-and-bounds.md`](ownership-and-bounds.md) — Ownership, bounds, and iteration
- [`unimplemented.md`](unimplemented.md) — Unimplemented language features and the unsafe gate
- [`closures-and-arrays.md`](closures-and-arrays.md) — Closures, array spread, and join
- [`simd.md`](simd.md) — SIMD — vector method dispatch and loop hints
- [`internal-and-codegen.md`](internal-and-codegen.md) — Internal invariants and codegen errors
