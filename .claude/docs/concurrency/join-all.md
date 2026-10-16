# `await all` / `Async::all` — join a set of futures into one storable handle

**What.** `await all` and `Async::all`, which wait for a set of futures and return
their results as one array.

**Why.** A program often launches many tasks and needs every result, and a plain
array of handles could not be awaited as one value.

**How.** The join is a coroutine that suspends until every child settles. It reuses
the coroutine machinery, so there is no second state machine to maintain.

> Built on array spread / concat
> ([`../sema/transforms/array-spread-concat.md`](../sema/transforms/array-spread-concat.md)).
> **Founding contract**: sema decides, codegen transcribes. The joined
> element type `T` (`HirJoinCreate.elem_result`) is set on the HIR by
> `hir_builder`; `axle_codegen` only reads it (CONV-001).

---

## 1. Overview

`Async::all(futures)` (and its language sugar `await all futures`) joins a
`Future<T>[]` into **one storable `Future<T[]>` handle** — mint it now,
store it in a variable, pass it as an argument, return it from a function,
await it whenever convenient, exactly like any other `Future<T>`:

```axle
async fn worker(x : i32) : i32 { await Async::sleep(1); return x + 1; }

async fn sumJoined(f : Future<i32[]>) : i32 {
    let results : i32[] = await f;      // awaited here, not at mint time
    return results[0] + results[1];
}

fn main() : i32 {
    let futures : Future<i32>[] = [ worker(10), worker(20) ];
    let f : Future<i32[]> = Async::all(futures); // storable — no restriction
    return await sumJoined(f) - 32;              // passed to another fn
}
```

Two surfaces, one lowering: `Async::all(futures)` (the facade, usable
anywhere an expression is) and `await all futures` (contextual-keyword
sugar for `await Async::all(futures)`). Both accept an array literal or a
variable of type `Future<T>[]`.

**Value**: N futures joined with a single wait, ergonomic result collection
into `T[]`, and **no await-only restriction**: the mint (`Async::all`) and the
consume (`await`) are two independent steps, exactly like calling any other
`async fn` and awaiting its `Future<T>` later.

---

## 2. The storable design — reusing the coroutine machinery, not inventing a second one

The load-bearing decision: **a joined handle is a genuine
`TaskEntry::Coro` entry**, registered via the *same* `axle_coro_create`
every `async fn` call already uses. There is **no dedicated consume-side
HIR node** (`AwaitAllIsDone` / `AwaitAll` do not exist) — `await`,
`.timeout(ms)`, and the machine's readiness re-entry guard all already
work on a joined handle unmodified, because sema never distinguishes it
from a plain coroutine-backed handle at the type level: both are
`HirType::Future(T)`.

### 2.1 The mint — `HirExprKind::JoinCreate`

`Async::all(futures)` lowers to a new **mint-only** HIR node,
`JoinCreate { futures, elem_result }`, analogous to `CoroCreate` (an async
call site): it registers something in the task table and returns a handle,
but is **not itself a suspension**. Its `futures` field is `Async::all`'s
operand, normalised to a **materialised heap `Future<T>[]`** via array
spread's single-spread `ArrayConcat` (`[ ...operand ]`) so a literal, a `Static`
array, or an existing `Dynamic` variable are all handled uniformly.
`elem_result` is `T`, set by sema so codegen's eventual narrow doesn't
have to re-derive it (CONV-001). The element's release is a second stamp,
`HirJoinCreate::elem_drop`, written by `hir_analyses::join_release` once no
later pass can substitute a type into `elem_result` — the mint leaves it `None`,
and the analysis overwrites it unconditionally, so a node reloaded from a
serialised program cannot keep a stale release.

`JoinCreate`'s codegen is three files, one phase each:

| File | Phase |
|---|---|
| `concurrency/join_create.rs` | the entry lowering and the frame build |
| `concurrency/join_resume.rs` | the state machine — `build_join_resume` |
| `concurrency/join_narrow.rs` | the result-conversion walk (below) |

`join_create` does three things, in order:

1. **Synthesises a per-call-site join-resume function** through the kernel's
   `SynthFn` region — the same door the spawn thunk (`thunk::build_thunk`) and
   a closure's code pointer (`expr::fn_value`) take, which declares the
   function `Internal` and restores the caller's insertion point on close.
   `axle_internal_lint`'s `synth-fn-outside-region` keeps a fourth site from
   opening one by hand.
2. **Mints the collector.** It hands the materialised `Future<T>[]` buffer to
   the runtime: `axle_join_begin(children, count, elem_kind, elem_dtor)` (see
   the runtime section below) mints the **collector**, which from that point owns the buffer, the
   children, the element results it collects and the first-by-order exception.
   `elem_kind` / `elem_dtor` is the element's release pair —
   `HirJoinCreate::elem_drop`, the `AsyncDropKind` of `T`, the same vocabulary
   a coroutine's result carries (`HirFunction::async_result_drop`) — stamped
   only when every child is a launch the join's function can see and whose
   target is proven to hand its value over; a child returning a field of its
   argument would hand the collector an object its holder still releases, so
   such a join names no release and a cancel leaks what it collected.
3. **Registers the join** via `axle_coro_create` exactly like any async fn
   call: a 2-word frame (`{ state, collector }`, indexed by `JoinFrameField`,
   no `__pend` slots, no locals),
   `axle_coro_create(join_resume_ptr, frame, size, drops, 1, …)`.

**Nothing is driven yet.** `JoinCreate` never touches the child futures'
readiness; it returns the handle immediately, lazily.

#### The collector's teardown descriptor

The collector slot reaches the runtime through a **frame-teardown descriptor**
(`drop_table::define`, the builder `coro_create` shares): one
`{ offset, kind, dtor }` entry, offset 8, a null dtor. The entry's release is a
`drop_table::SlotRelease` — `Value(AsyncDropKind)` for a coroutine's owned
fields, `JoinCollector` (kind `ASYNC_DROP_JOIN_STATE`) here — so no raw
discriminant is spelled outside that one enum.

It is what releases the join on the one path the resume body never runs: a
`.timeout(ms)` cancelling the join while it is parked on a child. On that path
the runtime's frame teardown walks the descriptor and drops the collector,
whose `Drop`:

> **Unverified:** the name `teardown_coro_frame` is cited by `axle_common`'s ABI
> docs, but no Rust function of that name was found under `crates/`; the
> teardown entry was not traced further.

- cancels every child it has not collected;
- releases every value it has;
- discards the stashed exception;
- frees the children buffer header-aware, through the tier dispatcher.

The resume body's terminal steps null the slot after reclaiming the collector,
so a completed join walks the same descriptor and frees nothing twice.

### 2.2 The consume — ordinary `await` / the guard / `.timeout(ms)`

Because the handle is a real `TaskEntry::Coro`, awaiting it (whenever the
caller chooses) drives the **existing** `axle_await` /
`axle_coro_is_done` (the machine's re-entry guard) /
`axle_coro_wait_for` machinery unmodified. The
first resume of the join's coroutine runs the synthesised join-resume
function, whose body:

1. calls `axle_join_step(collector)` — one **non-driving** pass that
   `try_consume`s the not-yet-collected children in array order. On the
   first child still pending it records that child as the join's park
   dependency (`PARK_DEP`) and returns `JOIN_STEP_PENDING`; the join-resume
   then returns `0` with `__state` left at `START`, so the scheduler
   suspends the machine on that child — **no re-entrant driving of the
   event loop from inside a resume**, which deadlocks against the enclosing
   resume batch (it has already claimed every sibling child as `running`).
   The ordinary top-level loop advances the child; settling it re-queues the
   join,
2. on `JOIN_STEP_THREW`, calls `axle_join_finish(collector)` —
   which re-stashes the first-by-order exception and releases everything
   else the collector owns, the values the other children produced included
   — nulls the collector slot, stores `__state = DONE` and returns `0`. The
   scheduler's own post-resume check (`coro_round::run_one_round`) captures
   the pending exception into the join's `Done { exception }`, the exact
   mechanism a throwing `async fn` already relies on; no join-specific capture
   exists,
3. on `JOIN_STEP_DONE`, reads `axle_join_count(collector)` and allocates the
   genuine `T[]` through the ordinary dynamic-array allocator, then calls
   `axle_join_results(collector)`, which exposes the collected `i64[count]`
   in place and hands the values on; narrows each raw `i64` to `T`
   (`HirJoinCreate::elem_result`) into the new array, reclaims the collector
   (`axle_join_finish(collector)`, which frees the results buffer it always
   owned), nulls its slot,
   boxes the array pointer through the same composite convention any
   `Future<Array<_>>`-returning coroutine already uses
   (`thunk::widen_value_to_i64`), stores `__state = DONE` and returns.

A `.timeout(ms)` that expires while the join is parked on a child is the one
path that runs **neither** terminal step: `axle_coro_cancel` drops the handle
directly, and the runtime teardown releases the collector through the
descriptor `join_create` stamped. The null stores on steps 2 and 3 are what
keep that same descriptor from releasing a completed join's collector a second
time.

A status that folded to a constant would mean the step stopped being a runtime
call, and is refused (`msg::JOIN_STEP_GUARD_FOLDED`).

The narrowing in step 3 is `join_narrow.rs`, split out because it is the one
phase about *converting values* rather than about which state the machine is
in. `axle_join_results` exposes an `i64[count]` buffer — every child
result boxed through the uniform 64-bit coroutine slot — and the walk is a
kernel `CountedLoop` over it, narrowing each element to `T` and widening it
to the destination array's storage shape. The per-element conversion is
`await_op::narrow_i64_to_hir_type`, the same one a plain `await` uses, so a
joined child and an awaited one cannot disagree about what an `i64` slot held.

Which encoding that slot carries is `concurrency/abi64_map.rs`'s: the single
projection from `HirType` onto the kernel's `Abi64Encoding`, from which
`widen_to_abi64` and `narrow_from_abi64` are two readings. Written as two
independent matches the failure mode is a value silently corrupted across a
thread boundary, so the type decides once and the kernel derives both
directions.

**Consequence**: the join is a genuine suspending state machine. It parks
on one pending child at a time (its `PARK_DEP`), reusing the existing
`TaskTable::park` / `wake_waiters` waiter machinery exactly as an ordinary
`await` on a coroutine does — no multi-dependency parking, and no nested
event loop. Each resume collects every child that is ready and re-parks on
the next pending one, so a join over `N` children costs at most `N`
resumes.

A join over three children that settle at different times runs like this:

```text
 resume  join step                       child[0]  child[1]  child[2]
 ------  ------------------------------  --------  --------  --------
   1     child[0] pending -> PARK_DEP    running   running   running
         (join suspends)
   2     child[0] Value, child[1] pend   settled   running   running
         -> PARK_DEP = child[1]
   3     child[1] Value, child[2] pend   settled   settled   running
         -> PARK_DEP = child[2]
   4     child[2] Value -> DONE          settled   settled   settled
         axle_join_results -> narrow -> T[]; state = DONE
```

Each child progresses on its own, because the top-level loop resumes every
runnable coroutine. The join only decides the order in which results are
collected.

### 2.3 Wait-for-all, raise-first

`axle_join_step` (`axle_runtime::coro::join`) collects children strictly in
**array order** (not settle order): it walks from the cursor, and on the
first child not yet ready it parks the join on that child and suspends,
resuming (via `wake_waiters`) only once that child settles, before moving
to `i+1`. Because the ordinary top-level `run_one_round` resumes *every*
runnable coroutine each round, all children still progress concurrently
even though they are *collected* in array order. The **first** child (by
index) that settles
exceptionally — or is missing / the wrong verb, an unreachable case in a
well-typed program — decides the outcome; every other child is still
driven to a terminal state, and its outcome is discarded: a value it produced
is released through the element's `AsyncDropKind`, since the awaiter receives
the exception and not the array. Confirmed by the
`await_all_throws_first.axle` sample: the *slower* child (index 0, 15ms)
wins over the *faster* one (index 1, 1ms) because array order, not settle
order, decides.

A losing exception is **discarded**, not leaked: `axle_join_step` calls
`StashedException::discard` on every failure that is not the first by array
order, which frees a user heap exception object (a native throw owns only its
per-thread capture, which drops with the value).

---

## 3. Runtime — the suspending collector

Five primitives (`axle_common::abi::symbol::JOIN_BEGIN` / `JOIN_STEP` /
`JOIN_COUNT` / `JOIN_RESULTS` / `JOIN_FINISH`, `axle_runtime::coro::join`),
around an opaque heap `JoinState` the join frame holds:

```text
axle_join_begin(children: *mut u8, count: i64,
                elem_kind: i64, elem_dtor: ptr) -> *mut u8          // collector
axle_join_step(collector: *mut u8) -> i64                          // JOIN_STEP_{PENDING,DONE,THREW}
axle_join_count(collector: *mut u8) -> i64                         // results collected
axle_join_results(collector: *mut u8) -> *const i64                // the results, in place
axle_join_finish(collector: *mut u8) -> void                       // reclaim (+ restash a held exception)
```

- **`axle_join_step`** does one **non-driving** pass (never re-enters the
  scheduler): it `try_consume_raw`s children from the collector's cursor, pushing
  each ready result. On the first pending child it sets that child as the
  join's `PARK_DEP` and returns `JOIN_STEP_PENDING`, so the join suspends. When
  the cursor reaches `count` it returns `JOIN_STEP_DONE`, or `JOIN_STEP_THREW`
  if any child settled exceptionally.
- **`axle_join_count` / `axle_join_results`** expose the collected raw `i64`s
  where the collector holds them: one buffer, one owner, so no header-bearing
  copy is built and codegen frees nothing. `axle_join_results` also hands the
  *values* on — the array codegen narrows them into owns them — by flipping the
  collector's `ResultsOwner`.
- **`axle_join_finish`** reclaims the collector and restashes the
  first-by-order exception it still holds, if any, into the calling thread's
  slot (`StashedException::restash`), so the scheduler's post-resume capture
  (step 2 of the consume above) picks it up.

**Whether the join threw has one writer, the collector.** `axle_join_step`
returns `JOIN_STEP_THREW` exactly when it holds that exception, and `finish`
acts on the same fact rather than on a flag passed back.

**The collector's `Drop` is the one release of what the join owns**, whichever
way it ends:

- it cancels the children from the cursor to `count` (none, on a terminal
  step);
- it releases the values still in its buffer unless they were handed on (the
  throw path's, and a cancel's);
- it discards an exception nobody re-stashed, and frees the children buffer.

A failed child's slot holds a `0` placeholder, released as null, which every
release primitive tolerates. A terminal step and a cancel therefore differ only
in what is left for the `Drop` to find.

Internally, `try_consume_raw` / `ConsumeRaw` (`coro::consume`) is the
non-restashing sibling of the existing `try_consume` / `Consume`: a
completed-with-exception handle hands back an owned `StashedException`
instead of immediately restashing it, so the join collector can defer the
restash until it knows which exception is first by array order. The
single-await path (`try_consume`) is a thin wrapper over
`try_consume_raw` that restashes immediately.

`TaskTable::park` and `TaskEntry` know nothing of joins — a joined handle is a
plain `TaskEntry::Coro`.

---

## 4. Language semantics

### 4.1 Grammar

```text
await_all   ::= 'await' 'all' expression        // expression : Future<T>[]
facade_all  ::= 'Async' '::' 'all' '(' expression ')'
```

`all` is a **contextual keyword**, recognised only immediately after
`await` and only when followed by a token that can start an expression
(`parse_await_expr`'s `is_contextual_all`). The one theoretical collision —
a `Future` variable literally named `all` written as `await all` with
nothing after — falls through to a plain await, since `all` is then not
followed by an expression.

### 4.2 `Async::all` is a compiler intrinsic, not a native

`Async::all` carries **no declared signature** in `concurrent.axle` (unlike
`Async::sleep`, a genuine `extern "C" fn`). It is recognised directly in
`hir_builder::expr::dispatch::calls::static_call::static_identifier_call`
(the same "`name == "Shared"` / `"Weak"`" special-case style `Shared::wrap`
uses), which calls
`hir_builder::expr::dispatch::calls::async_call::build_join_create` — the
single helper both `Async::all(x)` and `await all x` fund through. Because
`Async` already resolves as a real class (for `sleep`), `is_static_receiver`
already accepts the `Async::` scoped-call form; the `async_call` dispatch
simply intercepts `all` ahead of the generic static-method resolution path.

### 4.3 Ownership of the handle buffer

`Async::all`'s operand is normalised by sema to a **freshly materialised
heap `Future<T>[]`** (array spread's single-spread `ArrayConcat`, see the
mint above).
`JoinCreate` owns that buffer (its frame carries the pointer) and the
collector frees it with itself once the join settles — through the
tier dispatcher, not a bare `libc::free`, because a runtime-sized
`Future<T>[]` may have been served by the mmap'd huge tier and only the
header-recovered byte size can route the release correctly (the element is a
plain `i64` handle, so no per-element free). The *original* operand array
(`futures` in the example above) is untouched — spread always copies, never
aliases — and is freed by its own owner. If the join is instead cancelled
mid-suspend (`.timeout(ms)` expiring), that same release runs from the frame
teardown, alongside the collector box's release.

---

## 5. Pipeline trace

| Stage | Crate | What it carries |
|---|---|---|
| Lexer | `axle_lexer` | none — `all` is a contextual keyword, no new token |
| Parser | `axle_parser` | `parse_await_expr` recognises contextual `all` → `ExpressionKind::AwaitAll` |
| AST | `axle_ast` | new `ExpressionKind::AwaitAll(Box<Expression>)` (+ visitor, + `axle_fmt`) |
| AST→HIR | `axle_sema` | `hir_builder::expr::dispatch::concurrency::await_all_expr` (the sugar) and `calls::async_call::build_join_create` (both surfaces) build `HirExprKind::JoinCreate` wrapped in an ordinary `Await` |
| Check | `hir_checks::async_check` | `JoinCreate` joins the no-gate arm (a mint, not a suspension); the wrapping `Await` is gated exactly like any other await (E0721/E0722); E0729 portability reused via `HirType::is_handle_portable` |
| Sema fix-up | `hir_builder::expr::mem::collections::is_scalar_elem` | `Future<_>` classified as a scalar (buffer-scalar) element, so a spread/concat of `Future<T>` handles needs no `Shared`-style refcount handling |
| Codegen | `axle_codegen::hir_codegen::concurrency::join_create` | `join_create` (the mint) + the synthesised join-resume function; dispatcher arm. No new consume-side lowerer — `await_op::{await_expr, handle_is_done, await_timeout}` handle a joined `Future<T[]>` unmodified |
| Runtime/ABI | `axle_runtime::coro::join` + `axle_common::abi` | `axle_join_{begin,step,count,results,finish}` (+ `symbol::JOIN_{BEGIN,STEP,COUNT,RESULTS,FINISH}`, `JOIN_STEP_{PENDING,DONE,THREW}`, `symbol::JOIN_RESUME_PREFIX`/`join_resume_name`); `coro::consume::{try_consume_raw, ConsumeRaw}`, `StashedException::restash` |
| Stdlib | `axle_stdlib` (`concurrent.axle`) | one doc-comment line on `Async` mentioning `Async::all` / `await all`; no declared signature (it is a compiler intrinsic, above) |
| Samples | `tests/samples` | `compile_pass` + `compile_fail` (listed below) |

---

## 6. Diagnostics

| Code | Factory | Trigger |
|---|---|---|
| E0738 | `async_all_operand_not_future_array(found, span)` | `Async::all(x)` / `await all x` where `x` is not `Future<T>[]` (not an array, or wrong element type) |
| E0739 | `async_all_arity(count, span)` | `Async::all` called with the wrong number of arguments — it takes exactly one (the futures array) |

Reused: **E0729** (`T` must be handle-portable — `handle_type_not_portable("Async::all", …)`), **E0721/E0722** (an `await all` suspension in a loop / protected scope, exactly like a bare `await`), **E0510** (double-await on a stored `Future<T[]>` — the existing linear-use walker tracks any `Future<_>`-typed local/param uniformly; a joined handle needs no dedicated code).

**No "must be awaited directly" restriction.** `Async::all` is fully
storable, so no code gates where its handle is awaited. E0738 is the
operand-shape check and has never meant anything else; the arity gate carries
its own distinct E0739.

---

## 7. Tests & samples

**`tests/samples/compile_pass/concurrency/`** (compile-AND-run corpus)
- `await_all_basic.axle` — `await all [ w(1), w(2), w(3) ]`, exit 0.
- `await_all_stored_future.axle` — **the storability proof**: `Async::all`'s
  result stored in a `let`, passed as an argument to another `async fn`,
  awaited only there.
- `await_all_facade.axle` — `await Async::all(list)` matches `await all list`.
- `await_all_throws_first.axle` — two futures both throw; the slower one
  (array index 0) wins over the faster one (index 1) — proves array-order,
  not settle-order.
- `await_all_timeout_cancel.axle` — an `Async::all(...)` handle (`Future<i32[]>`)
  given a `.timeout(ms)` that expires while the join is parked on children that
  out-sleep it: the cancel path tears the join frame down, releasing the
  collector and everything it owns. The double-free half (a slot left non-null
  after a terminal step) is a crash this sample's exit code catches. The
  descriptor itself is pinned by `axle_cli`'s `coro_frame_drop_hir`.
- `await_all_releases_the_values_it_discards.axle` — the leak half, observed
  through a destructor counter: the values beside a throwing child, and the
  value a cancelled join had collected, are each destructed exactly once, and
  the child the cancelled join never reached is cancelled with it. The
  runtime's `coro::tests` pin the same two releases against the collector
  directly, and pin that values handed on through `axle_join_results` are not
  released a second time by the collector. `axle_cli`'s `coro_frame_drop_hir`
  pins the resume's shape in the IR: results read off the collector, and a
  finish call that carries the collector alone.

**`tests/samples/compile_fail/concurrency/`**
- `async_all_not_array.axle` (`await all 5`) → E0738.
- `async_all_wrong_elem.axle` (`await all` of `i32[]`) → E0738.

---

## 8. Known limitations

- **A `.timeout(ms)` on a joined handle is the only cancel path** and it
  releases the collector through the descriptor `join_create` stamps,
  cancelling the
  children it had not collected. A stackful (`spawn`) or loaned child cannot be
  stopped from outside: `axle_coro_cancel` abandons it, so it runs on and the
  outcome it settles is released rather than filed.
- **Catching inside an `async fn` and reading a field off the caught
  value** (e.g. `e.message`) is fully supported. The catch binding is a
  body local, so `async_lowering::rewrite` promotes it to a coroutine-frame
  field and redirects every read of it to that slot; because the
  caught-exception store is synthesised by codegen *outside* the HIR body,
  the rewrite stamps the field index on `HirCatchClause.frame_field` and
  codegen stores the unwound pointer into that frame
  slot (not a per-resume entry alloca a suspension would drop). The binding
  therefore survives an `await` inside the handler. Covered by
  `compile_pass/concurrency/async_catch_reads_exception_field.axle`.
- **Handle-buffer double-consume** — if a user *also* awaits an individual
  element of the source array after passing it to `Async::all`, that
  double-consumes the element future at run time. Not statically caught
  (E0510 tracks single handles, not array elements); a non-goal.

---

## 9. See also
- [`../sema/transforms/array-spread-concat.md`](../sema/transforms/array-spread-concat.md)
  — array spread / concat, the `Future<T>[]` buffer substrate.
- [`async-world.md`](async-world.md) — the async execution model, `TaskEntry::Coro`,
  the scheduler's post-resume exception capture.
- [`../sema/transforms/async-exceptions.md`](../sema/transforms/async-exceptions.md)
  — the scheduler's per-resume exception capture the join's throw path reuses.
- [`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md) —
  `CoroCreate` / `await_op`, the machinery `join_create` reuses.
- [`../errors/catalogue.md`](../errors/catalogue.md) — E0738.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Release of aliased child results on cancel | When `HirJoinCreate::collected` is `Borrowed` (a child may return an alias), `elem_drop` stays `None`, so a cancelled join leaks its collected values rather than releasing them. | A launch-result proof wider than `hir_analyses::memory::launch_result`, consumed by `drop_insertion::join_ownership`. |
