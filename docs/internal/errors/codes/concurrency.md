# Concurrency — dispatch, verbs, and async gates

**What this page covers.** What may be spawned, which verb consumes which handle,
handle portability, a task that outlives a value its frame owns, and the
structural gates an `async fn` body must satisfy.

Axle has two ways to start work that runs later: `spawn` starts a stackful
task on the carrier pool, and an `async fn` builds a coroutine that runs when a
caller awaits it. Both mint the same handle type, `Future<T>`, and each handle
is consumed by one verb. The codes on this page refuse the shapes where that
contract would break:

- **the launch cannot be lowered** into a thunk (E0710 to E0713);
- **the handle is consumed by the wrong verb** (E0719, E0728);
- **the result or the handle cannot cross a slot or a task boundary** (E0729);
- **a task outlives a value its frame still owns** (E0769);
- **an `async fn` body has a shape the flat state machine cannot resume** or
  reaches a frame that parks (E0721 to E0726, E0767).

```
spawn f(x)  ──►  Future<T> ──► await h        (task on a carrier)
async fn g() ──► Future<T> ──► await h        (coroutine resumed by the awaiter)
Thread t     ──►  join()                       (platform thread, not a Future)
```

## Concurrency dispatch (E0710-E0713)

Sema-time rejections on `spawn` call shapes whose ABI codegen cannot lower into a spawn thunk. The check is `crates/2-sema/axle_sema_passes/src/hir_checks/unsupported_features.rs`; the factories are in `crates/2-sema/axle_sema_core/src/error/msg/unsupported.rs`.

| Code | Meaning | Message | Emitted by | Held by sample |
|---|---|---|---|---|
| E0710 | `spawn` of a `#[axle_native]` function with no suspend form, whose Rust-side ABI does not match the thunk's argument unpack | `` `spawn` cannot schedule a native function `` | `error/msg/unsupported.rs` (`spawn_native_fn`) | `tests/samples/compile_fail/concurrency/spawn_native_fn.axle` |
| E0711 | `spawn obj.method(...)` on a stdlib handle class: the receiver is the class's `i64` registry handle, not an object pointer | `` `spawn` cannot run a method of a stdlib handle class `` | `error/msg/unsupported.rs` (`spawn_handle_class_method`) | none (no compile-fail sample holds this code; the handle-class constructor form is held by E0712's sample) |
| E0712 | `spawn new HandleClass(...)`: a handle class's constructor answers an `i64` registry handle, which the thunk's constructor sequence does not build | `` `spawn new T(...)` is not supported when `T` is a stdlib handle class `` | `error/msg/unsupported.rs` (`spawn_handle_class_ctor`) | `tests/samples/compile_fail/concurrency/spawn_handle_ctor.axle` |
| E0713 | `spawn target` where `target` is not a direct function, method, or `new ClassName(...)` (constructor, builtin, lambda and import callees are not lowered) | `` `spawn` needs a direct call to a function or method, or `new ClassName(...)` `` | `error/msg/unsupported.rs` (`spawn_target_not_direct`) | `tests/samples/compile_fail/concurrency/spawn_non_direct.axle` |

**Fix:** wrap the work in an Axle function and `spawn fn(args)`; for a handle
class, construct the value on the calling task and pass it in, or consume the
handle where it was minted.

## Concurrency verbs (E0719, E0728, E0729)

Each handle has one consumption verb. `await` consumes a `Future<T>`, `join()` consumes a `Thread`, and a `Future<T>` is always awaited where it was minted.

| Code | Meaning | Message | Emitted by | Held by sample |
|---|---|---|---|---|
| E0719 | The wrong verb across the two concurrency worlds: `await` on a `Thread`, or `join()` on a `Future<T>` | `` `await` is not a method of `Thread` `` (and `` `join()` is not a method of `Future<T>` ``) | `error/msg/concurrency.rs` (`await_on_thread`, `join_on_future`) | `tests/samples/compile_fail/concurrency/await_on_thread.axle`, `tests/samples/compile_fail/concurrency/join_on_future.axle` |
| E0728 | `await` on a non-`Future` operand, or a `.timeout(ms)` that is not the operand of an `await` | `` `await` needs a `Future<T>`, but this value is a `{found}` ``; `` `.timeout(ms)` bounds a wait, and nothing here waits for it `` | `error/msg/concurrency.rs` (`await_non_future`, `timeout_without_await`), `hir_builder/expr/dispatch/concurrency.rs`, `calls/intrinsics/task_methods.rs` | `tests/samples/compile_fail/concurrency/await_non_future.axle`, `timeout_without_await.axle` |
| E0729 | A result type that cannot ride the uniform `i64` handle slot, or a `Future<T>` handed into a launch | `` `{verb}` of a `{found}` is not allowed, because its result cannot cross a task boundary ``; `` `{verb}` passes a `{found}` to another task, but a `Future<T>` cannot leave the task that created it `` | `error/msg/concurrency.rs` (`handle_type_not_portable`, `future_handle_crosses_launch`) | `tests/samples/compile_fail/concurrency/spawn_non_portable_return.axle`, `tests/samples/compile_fail/concurrency/future_handed_to_spawn_is_e0729.axle` |

A second `await` of a handle that an earlier `await` consumed is a separate gate,
the double-await check in `hir_checks/concurrency/double_await.rs`, with its own
samples `tests/samples/compile_fail/concurrency/await_consumed_future.axle` and
`tests/samples/compile_fail/concurrency/future_all_twice.axle`.

### E0729 — handle portability

The launch thunk widens the result to an `i64` and the consuming verb narrows
it back. `HirType::is_handle_portable` (in `axle_hir_core`, `ty/classify/storage.rs`) is the
single list of types that round-trip:

| Round-trips | Has no defined transport |
|---|---|
| scalars, `Unit`, strings, raw `ptr`s, heap / shared / weak / borrowed / arena pointers, class values, trait objects and stdlib handles, tuples and arrays | a SIMD vector, a function value, a range, a nullable, a nested `Future`, an unresolved type parameter |

**It applies to a result that crosses a slot:**

- a **handed** one — the node's `HirSpawn::result` is `Handed`;
- a discarded one whose entry is an `async fn`: the coroutine widens its result
  into its own handle before the worker reads it.

A synchronous `Thread::run` / `Thread::create` entry's value is `Discarded` —
released on the worker and never carried, since `join()` yields nothing — so
any result type is admitted there.

The gate sits in `hir_checks/concurrency/async_check`, so codegen's
`thunk::widen_value_to_i64` and `await_op::narrow_i64_to_hir_type` never meet a
type they cannot carry; a refusal that reached codegen would be an internal error
(CONV-001).

**It applies to a handle handed into a launch** too
(`future_handle_crosses_launch`). A `Future<T>` is a key into the table of
the task, thread or loop that minted it, and the key does not migrate: a
launch operand — an argument of `spawn f(…)` / `Thread::run(f, …)`, the
receiver of a launched method, an argument of `spawn new T(…)` — that holds
a handle anywhere inside it is refused at the operand. "Inside" is the walk of
`hir_checks/concurrency/type_reach.rs`: the handle itself, an array or tuple of
them, and a field of a class or struct the operand reaches — through
`Shared<T>`, a base class, an enum payload. Without the gate such a program ran
on one carrier and raised *unknown or already-consumed handle* on several.
Samples: `tests/samples/compile_fail/concurrency/future_handed_to_spawn_is_e0729.axle`,
`tests/samples/compile_fail/concurrency/future_in_a_shared_field_handed_to_spawn_is_e0729.axle`.

**Fix:** return a class wrapping the value, built with `new`, or consume the
handle on the task that minted it.

## A task outliving what it borrows (E0769)

A launch hands a value to a task that runs on another carrier. If the launching
function keeps that value and the handle leaves the function, the task may read
a freed local. E0769 refuses that shape.

The check lives in `hir_checks/concurrency/async_check/lent_launch.rs` and runs
in any body. The escape pass decides, per launch argument, whether the task takes
the argument over (`HirSpawn::handover`). A local it cannot take — the function
still names it, or the target may hand back a value naming it
(`fn child(h : Holder) : Node { return h.n; }`) — stays `Lent`: the function
keeps it and owns it. That is sound while the function awaits the handle first.
E0769 refuses the handle that **leaves** the function instead:

- returned, or the body's tail;
- stored anywhere but a local of the function or an element of one;
- put in a struct;
- an argument of a callee that keeps it — an `own` parameter, a parameter its
  body parks, any parameter of an `async fn` — or of a constructor that keeps it.

| Code | Meaning | Message | Emitted by | Held by sample |
|---|---|---|---|---|
| E0769 | A handle that leaves the function for a task that borrows one of its locals | `the task borrows `{name}`, and this function returns the task's handle` | `error/msg/async_rules.rs` (`task_borrows_a_value_its_frame_frees`) | `tests/samples/compile_fail/concurrency/task_borrowing_a_freed_local_returned_is_e0769.axle` |
| E0769 | A handle that dies with the function unread: some path out reaches the end without the binding read since | `the task borrows `{name}`, and its handle is not awaited on every exit` | `error/msg/async_rules.rs` (`task_handle_abandoned_while_borrowing`) | `tests/samples/compile_fail/concurrency/abandoned_task_handle_borrowing_a_local_is_e0769.axle` |

The check reads the launch's handover stamp, not a release statement:
`drop_insertion` withholds a lent argument's release while a handle that may
name it escapes the function, so an abandoned handle leaks rather than frees
under a live task. Keying on a release statement would silence the check exactly
where it is needed. The handles are traced through locals, elements, branches and
joins by the walk `concurrency::handle_origins` runs
(`hir_checks/concurrency/handle_origins.rs`), flow-insensitively: a local that once
held such a handle and is returned holding another is refused too. One diagnostic
per leaving site and lent local, at the leaving value.

**Fix:** declare the target's parameter `own`, or `await` the handle before
returning. Samples: `tests/samples/compile_fail/concurrency/task_borrowing_a_freed_local_returned_is_e0769.axle`
and the passing twin `tests/samples/compile_pass/concurrency/task_borrowing_a_local_awaited_in_its_frame.axle`.

A **direct call to an `async fn`** is a launch too, though it carries no handover
stamp: the coroutine frame it builds keeps a pointer to a caller-owned argument
for as long as the handle lives. The borrowed locals are derived from two facts
the caller's release is decided by. The callee captures the argument only because
it is `async` (`retains_arg_async` without `retains_arg`; a `Shared<T>` and a
stdlib handle are answered by the latter and never borrowed). The call's result
may name storage the argument owns (`result_may_borrow_arguments`; a result the
callee provably mints leaves the frame the owner). Sample:
`tests/samples/compile_fail/concurrency/async_call_borrowing_a_freed_local_returned_is_e0769.axle`.

E0769 refuses the handle that **dies with the function unread** as well: a local
minted from such a launch which some path out — an early `return`, the end of the
body, a `throw` outside every `try` — reaches without the binding being read since.
Nobody joins the task, and the function releases the borrowed local on its way out
while the task may still read it. The walk is the one E0510 runs, so its branches,
loops and `try` are the same paths. Any reading settles the handle — an `await`, a
hand-over to a callee, a copy, a store, a `return` — because each leaves it with
someone who can join the task. What is refused is a handle nothing touches again.
A borrowed local is named once per function, whichever way its task is lost.
Passing twin: `tests/samples/compile_pass/concurrency/task_handle_awaited_on_every_exit_borrowing_a_local.axle`.

Not refused:

- a handle held only in a field;
- a throw inside a `try` (the frame may go on);
- an exception a call raises between the launch and the `await`;
- an abandoned task that borrows nothing. Its result is released instead:
  drop-insertion stamps a `HirStmtKind::CancelFutureHandle` on a `Future<T>` local
  **no path leaving the frame reads**, and codegen lowers it to `axle_coro_cancel`,
  which abandons the task so the result it settles is released. What the task
  *raises* is not released: when its function declares an exception, the loss is
  refused by **E0005** (`exception_check/abandoned_handles.rs`).

A handle any path reads — handed on, stored, returned — is not stamped: it is
left to that owner, and leaks where another path abandons it (see
[`../../concurrency/handle-space.md`](../../concurrency/handle-space.md)).

## Async structural gates (E0721-E0723, E0725-E0726, E0767)

`hir_checks/concurrency/async_check` holds the shapes the flat coroutine state
machine cannot express, rejected before the `async_lowering` transform rewrites
the body. Each of these fires **only inside an `async fn` body**
(`AsyncRules` is built with `in_async_body: f.is_async`): the same
`await`-in-a-loop shape is legal in an ordinary function. See
[`../../sema/transforms/async-lowering.md`](../../sema/transforms/async-lowering.md).

| Code | Meaning | Message | Emitted by | Held by sample |
|---|---|---|---|---|
| E0721 | `await` (or `.timeout(ms)`) inside a `while` / `do-while` / `for` / `for-of` loop: the loop-and-dispatch machine cannot re-enter a structured loop | `` `await` inside a loop is not supported in an `async fn` `` | `error/msg/async_rules.rs` (`async_await_in_loop`) | `tests/samples/compile_fail/concurrency/async_await_in_loop.axle`, `tests/samples/compile_fail/concurrency/async_timeout_in_loop.axle` |
| E0722 | `await` (or `.timeout(ms)`) inside `defer`, `synchronized`, or a `try` carrying a `finally`: the per-invocation cleanup would fire at every suspension | `` `await` inside a `{ctx}` block is not supported in an `async fn` `` | `error/msg/async_rules.rs` (`async_await_in_protected`) | `tests/samples/compile_fail/concurrency/async_await_in_try_finally.axle`, `tests/samples/compile_fail/concurrency/async_timeout_in_finally.axle` |
| E0723 | `async fn main`: the entry point cannot be a lazily-pumped coroutine | `` `main` cannot be an `async fn` `` | `error/msg/async_rules.rs` (`async_main`) | `tests/samples/compile_fail/concurrency/async_main.axle` |
| E0725 | Arena allocation in an `async fn` body: the arena resets at every exit, and a suspension is an exit | `arena allocation is not supported in an `async fn` body` | `error/msg/async_rules.rs` (`async_arena_alloc`) | none (a plain frame that allocates in the arena and awaits is E0767, shown by `tests/samples/compile_fail/concurrency/arena_plus_await_transitively_is_e0767.axle`); the unit test `test_async_check_arena_alloc_in_async_emits_e0725` holds this code |
| E0726 | `async fn` without a suspension point: a one-state machine is a plain function paying coroutine overhead | `` `async fn` never suspends, because its body has no `await` `` | `error/msg/async_rules.rs` (`async_without_await`) | `tests/samples/compile_fail/concurrency/async_no_suspension.axle` |
| E0767 | An `async fn` body reaches a frame that parks (see the next section) | see the seven factories below | `error/msg/async_rules.rs` | `tests/samples/compile_fail/concurrency/async_direct_call_to_suspending_fn.axle`, `tests/samples/compile_fail/concurrency/async_fn_enters_synchronized_is_e0767.axle` |

**Fix** for the loop, protected-scope and arena codes: hoist the awaited call
out of the loop or scope, or move the work into a plain function and reach it
through `spawn`.

### E0767 — the async reach

An `async fn` machine is a flat coroutine running on the stack of whoever resumes
it, so it may not share that stack with a frame that parks. E0767 is the shape
E0721 and E0722 refuse when written inline, reached through the calls a body
makes: a frame in between changes nothing.

Seven factories carry E0767, one per way a body reaches a parking frame:

| Factory | Message |
|---|---|
| `async_direct_call_to_suspending` | `` `{name}` can suspend, so an `async fn` cannot call it directly `` |
| `async_direct_call_to_unnamed_suspending` | `this call can suspend, so an `async fn` cannot make it directly` |
| `async_synchronized_parks` | `entering `synchronized` can park, so an `async fn` cannot enter it directly` |
| `async_constructor_suspends` | `The constructor of `{name}` can suspend, so an `async fn` cannot run it directly` |
| `async_destructor_suspends` | `dropping `{name}` runs a destructor that can suspend, so an `async fn` cannot drop it directly` |
| `async_call_through_an_unnameable_target` | `this call's target is a function value, so the compiler cannot tell whether it suspends` |
| `async_call_to_a_frame_holding_an_unnameable_call` | `` `{name}` calls a function value, so the compiler cannot tell whether it suspends `` |

#### What parks a plain frame — the seeds

| Seed | Why it parks |
|---|---|
| a body that awaits | it drives the event loop from its own native frame — which is what `spawn` hands it, and what a synchronous caller such as `main` is |
| a body that enters `synchronized` | it waits for the monitor, which parks the task while another holds it |
| a native declared `@wait(parks)` | a native has no body to read, so it says so itself; the word lands on `HirFunction::wait` |

The stdlib declares `@wait(parks)` on the natives that wait on another task: a
countdown latch's `waitFor` (`crates/5-stdlib/axle_stdlib/axle/concurrent/concurrent.axle`)
and a child process's `waitFor` (`crates/5-stdlib/axle_stdlib/axle/sys/process.axle`),
among others. The annotation is the stdlib's alone:

- a program that writes it is refused with **E0011**
  (`tests/samples/compile_fail/annotations/a_program_cannot_declare_a_wait.axle`);
- on a function or method **with a body** it is **E0012**: the body's own calls
  answer for it;
- on an `extern` block it is honoured per member, and the block itself admits
  only `@target` (E0012 otherwise).

`Async::sleep` is not among them: its declaration in
`crates/5-stdlib/axle_stdlib/axle/concurrent/concurrent.axle` carries no
`@wait(parks)`. It returns a `Future<void>` that a timer resolves, so an
`async fn` awaits it as a suspension point rather than as a parking frame.

#### Teardown the compiler inserts is a call

A destructor runs where a value leaves scope, and no source token marks the
site. The check runs after `drop_insertion` (it requires it), so the statements
that pass leaves in the body are there to read: `StackDtor` and `DropOwnedObject`
run the class destructor, `CloseStdlibHandle` the handle class's native release,
and `RefcountDec{class}` the class destructor when it drops the last reference.
The last is an over-approximation, since which release is the last is decided at
run time.

Under `EdgeSemantics::CallerFrameOnly` each is an edge to that body
(`resolve_cleanup_stmt` / `resolve_cleanup_expr` in `axle_sema_facts/src/call/resolution/resolve.rs`,
over the class-to-destructor index `DtorIndex`). So a plain function whose scope
exit runs a parking destructor is itself a parking frame, and its `async fn`
callers are refused like any caller of one. `EdgeSemantics::EverySite` is shared
with `may_throw` and `nofree` and gets no such edge.

In the `async fn` body the walker refuses the teardown at its own site, once per
site and subject (`SuspendingFrames::statement_cleanup_reach` /
`expression_cleanup_reach` in `hir_checks/concurrency/async_check/async_cleanup.rs`).
Guards: `tests/samples/compile_fail/concurrency/async_fn_drops_a_parking_destructor_is_e0767.axle`,
`tests/samples/compile_fail/concurrency/async_fn_releases_a_shared_with_a_parking_destructor_is_e0767.axle`,
`tests/samples/compile_fail/concurrency/async_fn_calls_a_plain_fn_that_drops_a_parking_destructor_is_e0767.axle`,
and the `async_check` unit tests.

#### Across the stdlib boundary

A user compilation receives stdlib bodies bodiless, so the stdlib build exports
the verdict as `HirFunctionExport::wait`: the declared word, raised to `Parks` by
what the body reaches. For a native, which has no body, it is the declared word
alone.

- **Before lowering.** The declared word reaches a sibling before its module is
  lowered: `axle_sema`'s `declared_bindings` reads it the way lowering reads it,
  and it is held to the lowered word for every function a module declares
  (`axle_stdlib/build_modules/metadata.rs`).
- **A fixpoint across modules.** The stdlib modules are compiled against each
  other's declared surface, so the build iterates the derivations to a fixpoint
  (`build_modules/wait_export.rs`, `frames_by_module`). Each module is seeded with
  the imports its siblings found to park, and re-derived only when one of its
  imports newly parks. The parking set only grows, so the iteration ends.
- **Through trait dispatch.** The derivation runs under the policy `async_check`
  uses on a user program, **expanded** through the trait dispatch rows, so a
  wrapper that reaches a parking native through a trait receiver, or through
  another module, parks too.

The metadata layout that carries `HirFunctionExport::wait` is versioned by
`CURRENT_SCHEMA_VERSION` in `axle_hir_exports/src/schema/mod.rs`; a change to
the field bumps it.

#### Further rules

- **`synchronized` in the `async fn` itself** is refused at the statement, beside
  E0722's refusal of an `await` inside it.
- **Exempt.** The target call of a `spawn` (the legal way to reach such a
  function), and a callee that is itself an `async fn` (its suspension belongs to
  the `await` at its caller's site).
- **Through an allocation.** `new T(args)` runs a constructor on the caller's
  frame, so a constructor whose body awaits is the same refusal, read off
  `HeapAlloc` / `StackAlloc` / `SharedAlloc`. An `ArenaAlloc` site stays E0725's
  alone, so one site carries one diagnostic.
- **Unnameable targets.** A call target the program cannot name — a function
  value, an imported body — is refused in the `async fn` body alone: whether the
  body behind such a site leaves the stack cannot be decided, and the machine may
  not share a stack with a body it cannot vouch for. This refuses **every** call
  through a function value in an `async fn`, a non-capturing lambda and a named
  function included, because the value names no body either way. The work is
  reached through `spawn` instead. The refusal is transitive: a named callee whose
  own frame holds such a call is refused, and the diagnostic names that callee
  rather than the site behind it.
- **An ordinary frame is unaffected.** It keeps reading the same site as not
  suspending: a call through a function value is what an ordinary caller makes all
  the time, and refusing it there would refuse working programs.

#### How the reaching set is derived

`axle_sema_facts/src/call/suspending/` computes the set as a fixpoint over the
caller edges, with `spawn` targets and `async { }` blocks excluded (each is another
body with a frame of its own).

A graph that cannot be built is reported as the internal **E0001**
`suspension_graph_unbuildable`, never read as a verdict:

- once per `async fn`, at that function's own span, since those are the only
  bodies that ask E0767;
- every other `async_check` rule still runs over the bodies; only the E0767 call
  and allocation checks are skipped.

## Limits / Uncabled

| Code | State | Why it cannot fire / where it would plug in |
|---|---|---|
| E0724 | retired; the number is held in `error::code::ErrorCode` for wire stability | nothing emits it: `spawn` of an `async fn` is supported. A body that waits only where it was cut is launched as a frame with no stack (`axle_coro_launch`). A body that waits inside a segment gets a stack: the thunk builds the coroutine on the task's own stack, registers it in that task's carrier table and reactor, and drives it with `axle_coro_await`. See [`spawn-backing`](/docs/internal/concurrency/spawn-backing.md). The unit test `test_async_check_spawn_async_fn_is_allowed` asserts the code does not fire, and the runtime contract is `tests/samples/compile_pass/concurrency/spawn_waiting_worker.axle` |

## See also

- [`../catalogue.md`](../catalogue.md) — the master index of every code
- [`types-and-members.md`](types-and-members.md) — Types, members, and declarations
- [`ownership-and-bounds.md`](ownership-and-bounds.md) — Ownership, bounds, and iteration
- [`unimplemented.md`](unimplemented.md) — Unimplemented language features and the unsafe gate
- [`closures-and-arrays.md`](closures-and-arrays.md) — Closures, array spread, and join
- [`simd.md`](simd.md) — SIMD — vector method dispatch and loop hints
- [`internal-and-codegen.md`](internal-and-codegen.md) — Internal invariants and codegen errors
