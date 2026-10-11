# Async exceptions — `try`/`catch` across a suspension point

The async error model has **one channel**: exceptions. An `async fn`
may `throw`; awaiting its `Future<T>` re-raises at the await site; and a
`try`/`catch` placed around an `await` catches that throw *inside* the
async body — not only at a synchronous edge. Timeout is not a second
channel: `Future<T>.timeout(ms)` throws `TimeoutException`, so the same
`try`/`catch` handles it.

The static half agrees: `exception_check` charges an `async fn`'s (and a
`spawn`ed function's) `!` set at the verb consuming its handle, not at the
call — see
[`../checks/exception-and-return.md`](../checks/exception-and-return.md#a-launched-callee-raises-where-its-handle-is-consumed).

This builds directly on [`async-lowering.md`](async-lowering.md) — read
that first; this page only states why a `try`/`catch` survives a
suspension and what stays gated.

## Why it needs no extra machine state

The machine is a flat `while (true) { if (__state == k) {arm k} … }`.
A naive reading says a `catch` in a later arm cannot see a throw raised
in an earlier one. It can, because of a single structural fact:

> **An `await` inside a `try`/`catch` is not segmented.** It stays
> inline in its arm, and an inline `await` lowers to `axle_await`, the one
> consuming door, which *drives this thread's carrier step* until the
> awaited handle resolves — pumping every other machine round-robin, and one
> stackful task per step — then returns the value, or re-stashes the awaited
> handle's exception into this thread's slot.

So the throw surfaces at the inline `await`'s **post-call unwind check**
(`emit_post_call_unwind_check`, the same poll every may-throw call gets).
That check consults codegen's `try_catch_stack`. When the arm is being
lowered, it is lowered *through* `lower_try_catch`, which has pushed the
catch dispatch block onto that stack — so the throw routes into the
catch, RTTI-matches, and runs the handler, all within the **same resume
invocation**. The resume function re-establishes that catch block on
every entry (it is part of the function body, dispatched by `__state`),
so the catch is always present when the in-`try` arm runs.

No `__handler` word, no `__exc` slot, no state-routing: the existing
synchronous exception path (`try_catch_stack` + post-call poll + the
RTTI dispatch chain) already spans the suspension because the suspension
is hidden *inside* a call the try-scope encloses.

### The cost

An `await` inside a `try` does not cooperatively park its own machine —
it holds its native stack frame while it drives the loop inline (other
machines still progress; only *this* machine is pinned until its awaited
handle resolves). Native-stack depth grows with `try`-nesting, not with
the number of suspensions. For the bare-`await` (no enclosing try) case,
segmentation still applies and the machine parks normally — only
in-`try` awaits trade cooperative parking for the zero-cost catch.

## Uncaught throw — propagation

An `await` whose awaited coroutine threw, with no enclosing `try`,
re-stashes the exception and the resume function returns via the unwind
terminator (`return undef`). The scheduler captures the pending
exception, **tears the frame down** (releasing every owned frame field
through `async_frame_drops`, each entry typed by its `AsyncDropKind`),
and parks a `Done(exception)`
entry. The awaiter of *this* `Future` re-raises one level up — the same
mechanism, recursively, until a `try`/`catch` (async or at the
synchronous edge) catches it or `main` aborts. A value owned by the
throwing frame across the suspension is freed exactly once by that
teardown; a value owned by a not-yet-executed segment was never
constructed.

**Which fields the teardown owns** is read off the releases the body already
carries (`async_lowering::release_nulling`): a `StringFree`, a
`DropOwnedObject`, a `RefcountDec`, each naming the frame field it releases —
plus one `Owned` entry per argument the frame took over (an owned object
parameter whose callee result cannot name it), so an argument a cancel lands
under is released rather than leaked.

- **The kind is the statement's own.** The entry's `AsyncDropKind` carries the
  statement's class when it names one, and none when the pointee is not a
  class — the runtime releases a class-less entry without a destructor, exactly
  as the statement's lowering does.
- **Both lists are walked.** The walk covers the raising nodes' own unwind
  lists as well as the statement list, and nulls the field at each release so
  the teardown cannot free it twice.
- **One field, one entry.** A field both that walk and the frame's layout name
  (a local that owns an FFI string) is one entry, and the two never disagree
  on its kind.

## Timeout as a `TimeoutException`

`Future<T>.timeout(ms)` is the awaitable-with-deadline: it drives the
loop until the handle resolves (→ its value) or the deadline elapses (→
`axle_coro_cancel` then `throw TimeoutException`). The expiry raises
through the **same** inline post-call poll as any other throw, so a
`try`/`catch` around `f.timeout(ms)` catches the timeout with no
second control channel. `TimeoutException` lives in `std/lang`
(`crates/5-stdlib/axle_stdlib/axle/lang/lang.axle`).

A cancel that lands after the machine resolved discards a result nobody
awaited, and that result left the frame through the resume's return value, so
`async_frame_drops` cannot name it. Its release is a second stamp the async
lowering writes beside the first: `HirFunction::async_result_drop`, the
`AsyncDropKind` of the logical return type (`AsyncDropKind::of_value`), which
codegen passes to `axle_coro_create` as the result pair. The kind is kept only
when the function hands its awaiter ownership of the value — the proof
`launch_result` asks of a launch's consumer, read off the function's own
`returns_owned_string` / `returns_fresh_alloc` stamps before the lowering erases
the second. A result that may alias storage another owner releases
(`return h.n;`) carries `None` and leaks on cancel instead of being freed twice.

## What stays gated

These apply to every suspension point — `await` and `.timeout(ms)`
(`AwaitTimeout`) alike, since the timeout drives the loop inline exactly
as a bare `await` does:

- **`await` / `.timeout(ms)` in a loop** (E0721) — the flat machine
  cannot re-enter a structured loop; a loop that awaits belongs in a
  plain function reached through `spawn`, whose task suspends anywhere.
- **`await` in `defer` / `synchronized`** (E0722, narrowed) — these
  fire cleanup at scope exit, and a suspend *is* an exit; no
  suspension-aware model of them exists. A `try (r : T = …)`
  resource's close is a `defer`, so it is covered here; an `await` in
  the resource *body* is an ordinary block await, allowed — unless the
  form carries a `finally`, which is the `try`-with-`finally` case
  below.
- **`await` in a `try` carrying a `finally`** (E0722, narrowed) — a
  `finally` must replay on the suspend/resume edges. The bare
  `try`/`catch` is the lifted case; `finally` across a suspend is not
  modelled.

`async_check` enforces these: a bare `try`/`catch` (no `finally`) is
walked without the `protected` flag; a `try`/`finally`, `defer`, and
`synchronized` keep it.

## Pipeline position

As in [`async-lowering.md`](async-lowering.md): the transform runs after
`drop_insertion`. The in-`try` await is left inline by the
segmenter (`segments::lower_compound` keeps a `TryCatch` statement
verbatim — its interior awaits never split), and the escape pass already
skips `is_async` bodies, so no try-scoped value is stack/arena promoted
across the suspension.

## See also

- [`async-lowering.md`](async-lowering.md) — the base transform.
- [`../../codegen/lowering/concurrency.md`](../../codegen/lowering/concurrency.md)
  — the resume / verb-dispatch codegen half.
- `crates/3-codegen/axle_codegen/src/hir_codegen/exceptions/post_call_check.rs` —
  the post-call poll that routes the in-`try` throw to the catch.
- `crates/4-runtime/axle_runtime/src/concurrency/carrier/drive.rs` — `axle_await`
  and `axle_coro_await`, both over `wait_consumed` (the inline loop driver).
- `crates/4-runtime/axle_runtime/src/concurrency/coro/consume.rs` — the consume
  a wait asks of a handle, and frame teardown on the uncaught path.
