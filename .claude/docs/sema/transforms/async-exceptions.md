# Async exceptions — `try`/`catch` across a suspension point

The async error model has **one channel**: exceptions. An `async fn`
may `throw`; awaiting its `Future<T>` re-raises at the await site; and a
`try`/`catch` placed around an `await` catches that throw *inside* the
async body — not only at a synchronous edge. Timeout is not a second
channel: `Future<T>.timeout(ms)` throws `TimeoutException`, so the same
`try`/`catch` handles it.

This builds directly on [`async-lowering.md`](async-lowering.md) — read
that first; this page only states why a `try`/`catch` survives a
suspension and what stays gated.

## Why it needs no extra machine state

The machine is a flat `while (true) { if (__state == k) {arm k} … }`.
A naive reading says a `catch` in a later arm cannot see a throw raised
in an earlier one. It can, because of a single structural fact:

> **An `await` inside a `try`/`catch` is not segmented.** It stays
> inline in its arm, and an inline `await` lowers to `axle_coro_await`,
> which *drives the event loop on this thread* until the awaited handle
> resolves — pumping every other machine round-robin — then returns the
> value, or re-stashes the awaited coroutine's exception into this
> thread's slot.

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

## Timeout as a `TimeoutException`

`Future<T>.timeout(ms)` is the awaitable-with-deadline: it drives the
loop until the handle resolves (→ its value) or the deadline elapses (→
`axle_future_cancel` then `throw TimeoutException`). The expiry raises
through the **same** inline post-call poll as any other throw, so a
`try`/`catch` around `f.timeout(ms)` catches the timeout with no
second control channel. `TimeoutException` lives in `std/lang`
(`crates/5-stdlib/axle_stdlib/axle/lang/lang.axle`).

## What stays gated

These apply to every suspension point — `await` and `.timeout(ms)`
(`AwaitTimeout`) alike, since the timeout drives the loop inline exactly
as a bare `await` does:

- **`await` / `.timeout(ms)` in a loop** (E0721) — `for await` is a
  separate CFG-conversion chantier.
- **`await` in `defer` / `synchronized`** (E0722, narrowed) — these
  fire cleanup at scope exit, and a suspend *is* an exit; their
  suspension-aware model is future work.
- **`await` in a `try` carrying a `finally`, or a `try`-with-resources**
  (E0722, narrowed) — a `finally` (and the implicit `close()` of a
  resource) must replay on the suspend/resume edges. The bare
  `try`/`catch` is the lifted case; `finally` across a suspend is
  future work.

`async_check` enforces these: a bare `try`/`catch` (no `finally`) is
walked without the `protected` flag; a `try`/`finally`,
`try`-with-resources, `defer`, and `synchronized` keep it.

## Pipeline position

Unchanged from [`async-lowering.md`](async-lowering.md): the transform
runs after `drop_insertion`. The in-`try` await is left inline by the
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
- `crates/4-runtime/axle_runtime/src/concurrency/coro/consume.rs` — `axle_coro_await` (the
  inline loop driver) and frame teardown on the uncaught path.
