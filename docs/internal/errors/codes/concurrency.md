# Concurrency — dispatch, verbs, and what a task may borrow

**What this page covers.** What may be spawned, which verb consumes which handle,
handle portability, and a task that outlives a value its frame owns.

`spawn` starts a task and mints a `Future<T>`; `Thread::run` starts a platform
thread and mints a `Thread`. Each handle is consumed by one verb. The codes here
refuse the shapes where that contract would break:

- **the launch cannot be lowered** into a thunk (E0710 to E0713);
- **the handle is consumed by the wrong verb** (E0719, E0728);
- **the result or the handle cannot cross a slot or a task boundary** (E0729);
- **a task outlives a value its frame still owns** (E0769).

No code refuses a wait for where it stands: a body that waits in a loop, a
`finally` or a `synchronized` block keeps a stack
([`spawn-backing.md`](../../concurrency/spawn-backing.md)).

```text
spawn f(x)         ──►  Future<T> ──► await h     (task on a carrier)
Thread::run(f, x)  ──►  Thread    ──► t.join()    (platform thread)
```

## Concurrency dispatch (E0710-E0713)

Sema-time rejections on `spawn` call shapes whose ABI codegen cannot lower into a spawn thunk. The check is `crates/2-sema/axle_sema_passes/src/hir_checks/unsupported_features.rs`; the factories are in `crates/2-sema/axle_sema_core/src/error/msg/unsupported.rs`.

| Code | Meaning | Message | Emitted by | Held by sample |
|---|---|---|---|---|
| E0710 | `spawn` of a `#[axle_native]` function with no suspend form, whose Rust-side ABI does not match the thunk's argument unpack | `` `spawn` cannot launch an `extern` function `` | `error/msg/unsupported.rs` (`spawn_native_fn`) | `tests/samples/compile_fail/concurrency/spawn_native_fn.axle` |
| E0711 | `spawn obj.method(...)` on a stdlib handle class: the receiver is the class's `i64` registry handle, not an object pointer | `` `spawn` cannot launch a method of this library class `` | `error/msg/unsupported.rs` (`spawn_handle_class_method`) | none (no compile-fail sample holds this code; the handle-class constructor form is held by E0712's sample) |
| E0712 | `spawn new HandleClass(...)`: a handle class's constructor answers an `i64` registry handle, which the thunk's constructor sequence does not build | `` `spawn new T(…)` does not work with this library class `` | `error/msg/unsupported.rs` (`spawn_handle_class_ctor`) | `tests/samples/compile_fail/concurrency/spawn_handle_ctor.axle` |
| E0713 | `spawn target` where `target` is not a direct function, method, or `new ClassName(...)` (constructor, builtin, lambda and import callees are not lowered) | `` `spawn` needs a direct call to a function or method, or `new ClassName(...)` `` | `error/msg/unsupported.rs` (`spawn_target_not_direct`) | `tests/samples/compile_fail/concurrency/spawn_non_direct.axle` |

**Fix:** wrap the work in an Axle function and `spawn fn(args)`; for a handle
class, construct the value on the calling task and pass it in, or consume the
handle where it was minted.

## Concurrency verbs (E0719, E0728, E0729)

Each handle has one consumption verb. `await` consumes a `Future<T>`, `join()` consumes a `Thread`, and a `Future<T>` is always awaited where it was minted.

| Code | Meaning | Message | Emitted by | Held by sample |
|---|---|---|---|---|
| E0719 | The wrong verb for the handle: `await` on a `Thread`, or `join()` on a `Future<T>` | `` `await` is not a method of `Thread` `` (and `` `join()` is not a method of `Future<T>` ``) | `error/msg/concurrency.rs` (`await_on_thread`, `join_on_future`) | `tests/samples/compile_fail/concurrency/await_on_thread.axle`, `tests/samples/compile_fail/concurrency/join_on_future.axle` |
| E0728 | `await` on a non-`Future` operand, or a `.timeout(ms)` that is not the operand of an `await` | `` `await` needs a `Future<T>`, but this value is a `{found}` ``; `` `.timeout(ms)` does nothing without an `await` `` | `error/msg/concurrency.rs` (`await_non_future`, `timeout_without_await`), `hir_builder/expr/dispatch/concurrency.rs`, `calls/intrinsics/task_methods.rs` | `tests/samples/compile_fail/concurrency/await_non_future.axle`, `tests/samples/compile_fail/concurrency/timeout_without_await.axle` |
| E0729 | A result type that cannot ride the uniform `i64` handle slot, or a `Future<T>` handed into a launch | `` `{verb}` of a `{found}` is not allowed: a task cannot give back this type ``; `` `{verb}` passes a `{found}` to another task, but a `Future<T>` cannot leave the task that created it `` | `error/msg/concurrency.rs` (`handle_type_not_portable`, `future_handle_crosses_launch`) | `tests/samples/compile_fail/concurrency/spawn_non_portable_return.axle`, `tests/samples/compile_fail/concurrency/future_handed_to_spawn_is_e0729.axle` |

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

**It applies to a result that crosses a slot**: the node's `HirSpawn::result` is
`Handed`. A `Thread::run` / `Thread::create` entry's value is `Discarded` —
released on the worker and never carried, since `join()` yields nothing — so any
result type is admitted there.

The gate sits in `hir_checks/concurrency/launch_check`, so codegen's
`thunk::widen_value_to_i64` and `await_op::narrow_i64_to_hir_type` never meet a
type they cannot carry; a refusal that reached codegen would be an internal error
(CONV-001).

**It applies to a handle handed into a launch** too (`future_handle_crosses_launch`).

A `Future<T>` is a key into the table of the task, thread or loop that minted it, and the key does
not migrate: a launch operand — an argument of `spawn f(…)` / `Thread::run(f, …)`, the receiver of a
launched method, an argument of `spawn new T(…)` — that holds a handle anywhere inside it is refused
at the operand. "Inside" is the walk of `hir_checks/concurrency/type_reach.rs`: the handle itself,
an array or tuple of them, and a field of a class or struct the operand reaches — through
`Shared<T>`, a base class, an enum payload.

Without the gate such a program ran on one carrier and raised *unknown or already-consumed handle*
on several. Samples: `tests/samples/compile_fail/concurrency/future_handed_to_spawn_is_e0729.axle`,
`tests/samples/compile_fail/concurrency/future_in_a_shared_field_handed_to_spawn_is_e0729.axle`.

**Fix:** return a class wrapping the value, built with `new`, or consume the
handle on the task that minted it.

## A task outliving what it borrows (E0769)

A launch hands a value to a task that runs on another carrier. If the launching
function keeps that value and the handle leaves the function, the task may read
a freed local. E0769 refuses that shape.

The check lives in `hir_checks/concurrency/launch_check/lent_launch.rs` and runs in any body. The
escape pass decides, per launch argument, whether the task takes the argument over
(`HirSpawn::handover`).

A local it cannot take — the function still names it, or the target may hand back a value naming it
(`fn child(h : Holder) : Node { return h.n; }`) — stays `Lent`: the function keeps it and owns it.
That is sound while the function awaits the handle first.

E0769 refuses the handle that **leaves** the function instead:

- returned, or the body's tail;
- stored anywhere but a local of the function or an element of one;
- put in a struct;
- an argument of a callee that keeps it — an `own` parameter, a parameter its
  body parks — or of a constructor that keeps it.

| Code | Meaning | Message | Emitted by | Held by sample |
|---|---|---|---|---|
| E0769 | A handle that leaves the function for a task that borrows one of its locals | `` The task uses `{name}`, which this function releases, but the function returns before the task ends `` | `error/msg/launches.rs` (`task_borrows_a_value_its_frame_frees`) | `tests/samples/compile_fail/concurrency/task_borrowing_a_freed_local_returned_is_e0769.axle` |
| E0769 | A handle that dies with the function unread: some path out reaches the end without the binding read since | `` The task uses `{name}`, which this function releases, and some path never awaits it `` | `error/msg/launches.rs` (`task_handle_abandoned_while_borrowing`) | `tests/samples/compile_fail/concurrency/abandoned_task_handle_borrowing_a_local_is_e0769.axle` |

The check reads the launch's handover stamp, not a release statement: `drop_insertion` withholds a
lent argument's release while a handle that may name it escapes the function, so an abandoned handle
leaks rather than frees under a live task.

Keying on a release statement would silence the check exactly where it is needed.

The handles are traced through locals, elements, branches and joins by the walk
`concurrency::handle_origins` runs (`hir_checks/concurrency/handle_origins.rs`), flow-insensitively:
a local that once held such a handle and is returned holding another is refused too.

An argument the target declares `own` is no loan: the target releases it, so the handle may leave.

One diagnostic per leaving site and lent local, at the leaving value.

**Fix:** declare the target's parameter `own`, or `await` the handle before
returning. Samples: `tests/samples/compile_fail/concurrency/task_borrowing_a_freed_local_returned_is_e0769.axle`
and the passing twin `tests/samples/compile_pass/concurrency/task_borrowing_a_local_awaited_in_its_frame.axle`.

E0769 refuses the handle that **dies with the function unread** as well: a local minted from such a
launch which some path out — an early `return`, the end of the body, a `throw` outside every `try` —
reaches without the binding being read since.

Nobody joins the task, and the function releases the borrowed local on its way out while the task
may still read it. The walk is the one E0510 runs, so its branches, loops and `try` are the same
paths.

Any reading settles the handle — an `await`, a hand-over to a callee, a copy, a store, a `return` —
because each leaves it with someone who can join the task. What is refused is a handle nothing
touches again.

A borrowed local is named once per function, whichever way its task is lost. Passing twin:
`tests/samples/compile_pass/concurrency/task_handle_awaited_on_every_exit_borrowing_a_local.axle`.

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

## `@wait(parks)`: how the compiler knows that a native waits

A native has no body to read, so the stdlib declares the fact and it lands on
`HirFunction::wait`. The frame form of every caller rests on it.

- a program that writes it is refused with **E0011**
  (`tests/samples/compile_fail/annotations/a_program_cannot_declare_a_wait.axle`);
- on a function or method **with a body** it is **E0012**: the body's own calls
  answer for it;
- on an `extern` block it is honoured per member, and the block itself admits
  only `@target` (E0012 otherwise).

A user compilation receives stdlib bodies bodiless, so the stdlib build exports
the verdict as `HirFunctionExport::wait`: the declared word, raised to `Parks` by
what the body reaches. The modules are compiled against each other's declared
surface, so `build_modules/wait_export.rs` iterates to a fixpoint; the parking set
only grows, which ends it.

## Limits / Uncabled

| Code | State | Why it cannot fire / where it would plug in |
|---|---|---|
| E0701, E0721 to E0726, E0767 | reserved; the numbers are held in `error::code::ErrorCode` for wire stability | nothing emits them |

## See also

- [`../catalogue.md`](../catalogue.md) — the master index of every code
- [`types-and-members.md`](types-and-members.md) — Types, members, and declarations
- [`ownership-and-bounds.md`](ownership-and-bounds.md) — Ownership, bounds, and iteration
- [`unimplemented.md`](unimplemented.md) — Unimplemented language features and the unsafe gate
- [`closures-and-arrays.md`](closures-and-arrays.md) — Closures, array spread, and join
- [`simd.md`](simd.md) — SIMD — vector method dispatch and loop hints
- [`internal-and-codegen.md`](internal-and-codegen.md) — Internal invariants and codegen errors
