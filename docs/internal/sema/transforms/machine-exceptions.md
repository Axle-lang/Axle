# Machine exceptions — `try`/`catch` across a suspension point

**What this page covers.** How a `try`/`catch` around an `await` catches a throw
raised on the other side of a suspension; which shapes keep a stack instead;
what the frame teardown releases after a throw; and how a timeout
rides the same channel. It builds on [`machine-lowering.md`](machine-lowering.md),
which you should read first.

A task reports failure in one way only: it throws. Awaiting its
`Future<T>` re-raises that throw at the await site, and a `try`/`catch` placed
around the `await` catches it inside the body. Timeout is not a second
channel: `Future<T>.timeout(ms)` throws `TimeoutException`, so the same
`try`/`catch` handles it.

```axle
fn load(id : i32) : i32 {
    try {
        return await spawn fetch(id);  // a throw inside fetch() lands here
    } catch e : IOException {
        return -1;
    }
}
```

The static half agrees. `exception_check` charges a
`spawn`ed function's `!` set at the verb that consumes its handle, not at the
call. See
[`../checks/exception-and-return.md`](../checks/exception-and-return.md#a-launched-callee-raises-where-its-handle-is-consumed).

## Why it needs no extra machine state

The machine is a flat `while (true) { if (__state == k) {arm k} … }`. A naive
reading says a `catch` in a later arm cannot see a throw raised in an earlier
one. It can, because of one structural fact:

> **An `await` inside a `try`/`catch` is not segmented.** It stays inline in its
> arm. The inline `await` lowers to `axle_await`, and whether that call parks or
> drives depends on who calls it (see below). Either way it returns the value,
> or re-stashes the awaited handle's exception into this thread's slot.

The throw surfaces at the inline `await`'s post-call unwind check, the same poll
that every may-throw call gets (`emit_post_call_unwind_check`). That check asks
the frame's scope stacks for the innermost try (`innermost_try()`), and
`lower_try_catch` has opened that scope around the body
(`emit_try_body_with_scope`). So the throw routes into the catch dispatch
(`route_into_try_scope`), is matched by its runtime type, and the handler runs,
all in the **same resume invocation**.

```text
resume invocation
  arm k:  try {
            x = await fetch(id)   ── axle_await ──▶ handle fails
                                                    │ re-stash exception
            ◀── post-call poll  ◀───────────────────┘
            │ innermost_try() = this try's scope
            ▼
          dispatch: IOException? ──▶ catch body ──▶ return -1
          }
```

The resume function re-establishes the catch block on every entry, because the
block is part of the function body and is dispatched by `__state`. So the catch
is always present when the in-`try` arm runs. No `__handler` word, no `__exc`
slot and no state routing are needed. The existing synchronous exception path
already spans the suspension, because the suspension is hidden inside a call the
try-scope encloses.

### Park or drive

The waits in the carrier decide between two cases, on one question: is the
calling frame a task?

| Caller | What `axle_await` does |
|---|---|
| a stackful task | **parks** the task; its carrier runs the other tasks |
| a frame with no task (`main`, an OS thread body, a coroutine resume on the thread's own frame) | **drives** the event loop until the handle resolves |

A machine's body runs as a coroutine resume. One that holds an inline `await` is
launched on a task's stack, so that `await` parks the task.

### The cost

An `await` that stays inline does not park its own machine. It keeps its native
stack frame while it drives the loop. Other machines still progress, but this
one is pinned until its handle resolves. Native-stack depth grows with `try`
nesting, not with the number of suspensions.

Inline is the shape of every await the segmenter does not split: one inside a
`try`, and one in value position (a ternary branch, a match arm, a
short-circuit operand), which `normalize` leaves un-hoisted to keep evaluation
order. An await at statement level, or inside an `if` or a plain block, is
segmented, so the machine parks normally. Only an inline await trades
cooperative parking for the zero-cost catch.

## Uncaught throw — propagation

An `await` whose awaited coroutine threw, with no enclosing `try`, re-stashes
the exception. The resume function then returns through the unwind terminator
(`return undef`). The scheduler captures the pending exception and tears the
frame down, releasing the owned frame fields through the descriptor
(`frame_drops`, `frame_array_drops`). It then parks a `Done(exception)`
entry.

The awaiter of this `Future` re-raises one level up. That repeats until a
`try`/`catch` catches the throw, or until
`main` aborts. A value owned by the throwing frame across the suspension is
freed exactly once by the teardown. A value owned by a segment that has not run
yet was never constructed.

```text
callee frame raises
  │ resume returns undef, exception stashed
  ▼
scheduler: teardown_coro_frame(frame, frame_drops)   ── frees owned fields once
  │ Done(exception) parked
  ▼
awaiter: await re-raises ──▶ outer try/catch?  yes → catch
                                               no  → next awaiter … → main aborts
```

**Which fields the teardown owns** is read off the releases the body already
carries. `machine_lowering::release_nulling` walks the body and its unwind lists.
`frame_release::FrameSlots::released_slot` maps each release statement that
reads a frame field to an entry:

| Release in the body | Entry | List |
|---|---|---|
| `StringFree` | `FrameFieldDrop` of kind `String` | `frame_drops` |
| `DropOwnedObject` with a class | `FrameFieldDrop` of kind `Owned(class)` | `frame_drops` |
| `RefcountDec` with a class | `FrameFieldDrop` of kind `Shared(class)` | `frame_drops` |
| `FreeArray` | `FrameArrayDrop`, the walked release with its element cleanup | `frame_array_drops` |
| `DropArray` | `FrameArrayDrop`, the buffer release (header, free size) | `frame_array_drops` |

Each argument the frame took over also gets an `Owned` entry, when the callee's
result cannot name that argument (see
[`machine-lowering.md`](machine-lowering.md)).

- **The kind comes from the statement.** The release `drop_insertion` chose
  decides the kind. It is not re-derived from the field's type.
- **Both lists are walked.** The walk covers the statement list and the unwind
  lists that raising nodes carry. It nulls the field at each release, so the
  teardown cannot free it twice.
- **One field, one entry.** A field that both the walk and the frame layout name
  (a local that owns an FFI string) gets a single entry, and the two agree on its
  kind.
- **A field handed on gets no entry.** A field the body also returns as a whole
  value (`return p`) is kept off the descriptor, so the caller's release is not
  duplicated. The body's own releases are the only ones.

## Timeout as a `TimeoutException`

`Future<T>.timeout(ms)` waits on the handle with a deadline, using the same
park-or-drive rule as `await`. It resolves to the value, or it throws
`TimeoutException` when the deadline elapses. `TimeoutException` is declared in
`crates/5-stdlib/axle_stdlib/axle/lang/lang.axle`. The expiry raises through the
same post-call poll as any other throw, so a `try`/`catch` around `await f.timeout(ms)`
catches it with no second channel.

The work is not stopped on expiry, whatever its backing: `axle_coro_cancel`
abandons the task, which runs to its end, and its outcome is released, not filed.

A result nobody awaits left the frame through the resume's return value, so
`frame_drops` cannot name it. The release is a second stamp that
`machine_lowering` writes beside the first: `HirFunction::machine_result_drop`, the
`SlotDropKind` of the logical return type (`SlotDropKind::of_value`), which
codegen passes to `axle_coro_create` as the result pair.

The kind is kept only when the function hands its awaiter ownership of the
value (`hands_result_over` in `machine_lowering`). That is the same proof
`hir_analyses::memory::launch_result` asks of a launch's consumer, read from the
function's `returns_owned_string` and `returns_fresh_alloc` stamps before the
lowering erases them. A result that may alias storage another owner releases
(`return h.n;`) carries `None` and leaks when nobody awaits it rather than being freed twice.

## Which shapes keep a stack

A `try` with a `finally`, a `defer` and a `synchronized` block run their cleanup
at the scope's exit, and a suspension is an exit. A body that waits inside one is
never cloned: its task keeps a stack
([`spawn-backing.md`](../../concurrency/spawn-backing.md#why-a-frame-keeps-a-stack)).
A `try (r : T = …)` resource's close is a `defer`, so it is one of them.

A bare `try`/`catch` is not: its waits stay inline, and the machine is launched on
a stack.

## Pipeline position

As in [`machine-lowering.md`](machine-lowering.md), the transform runs after
`drop_insertion`, between the blocking checks and the post-check transforms. The
segmenter (`machine_lowering/segments`) leaves the in-`try` await inline. Its
`lower_compound` splits an `if` and flattens a plain block, and keeps any other
compound statement verbatim. A `try` is such a statement, so its interior awaits
never split.

The escape analysis still stamps a machine, because `drop_insertion` needs
the answer, but the promotion to the stack or the arena skips it: no try-scoped
value is promoted across the suspension.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| An owned `T[]` result of a coroutine, or the element of a join, discarded unawaited | `SlotDropKind::of_value` classifies an array as nothing: unlike a frame field, no statement in the frame says how its release was chosen, so it leaks. A frame's own `T[]` field is released (`FrameArrayDrop`). | a release carried with the launch, as `HirSpawn::result_release` does for a thread's result |
| `DropOwnedObject` whose pointee is not a class | `released_slot` returns `None` for it, so there is no entry: only the body releases the object. | `frame_release::FrameSlots::released_slot`; an `Owned(None)` kind would need a runtime arm that frees without a destructor |
| `RefcountDec` whose class is absent | No entry: only the body releases the count. | `frame_release::FrameSlots::released_slot` |
| An enum payload held across a suspension | No entry (the release has no runtime counterpart): only the body releases it. | a runtime release for enum payloads, then `released_slot` |
| A result that may alias another owner's storage (`return h.n;`) that nobody awaits | `machine_result_drop` is `None`, so it leaks rather than being freed twice. This is deliberate. | the alias proof behind `hands_result_over` (`launch_result`); only a proof that the value is fresh would lift it |
| `finally` across a suspension | Not modelled: the body keeps a stack. | the `finally` replay on the suspend and resume edges in `machine_lowering` |
| A task whose wait timed out | Not stopped. The caller stops waiting, the task runs to its end, and its outcome is released. | by design (`TaskTable::abandon` in `concurrency/task/table_abandon.rs`) |

## See also

- [`machine-lowering.md`](machine-lowering.md) — the base transform.
- [`../../codegen/lowering/concurrency.md`](../../codegen/lowering/concurrency.md)
  — the resume and verb-dispatch codegen half.
- `crates/3-codegen/axle_codegen_lowering/src/exceptions/post_call_check.rs` —
  the post-call poll that routes the in-`try` throw to the catch.
- `crates/4-runtime/axle_runtime/src/concurrency/carrier/drive.rs` — `axle_await`
  and `axle_coro_await`, both over `wait_consumed` (park or drive).
- `crates/4-runtime/axle_runtime/src/concurrency/coro/consume.rs` — the consume a
  wait asks of a handle, and the cancel that gives one up.
