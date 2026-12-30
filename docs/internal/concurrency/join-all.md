# `Future::all` — join a set of futures into one storable handle

**What.** `Future::all`, which waits for a set of futures and returns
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

`Future::all(futures)` joins a `Future<T>[]` into **one storable `Future<T[]>`
handle**. Mint it now, store it, pass it, return it, await it later, exactly like
any other `Future<T>`:

| Step | Code |
|---|---|
| Lower | `axle_sema_lowering`, `calls::intrinsics::future_all::build_join_create` |
| Emit | `crates/3-codegen/axle_codegen_lowering/src/concurrency/join/` |
| Run | `crates/4-runtime/axle_runtime/src/concurrency/coro/join.rs` |

```axle
fn worker(x : i32) : i32 { sleep(1); return x + 1; }

fn sumJoined(f : Future<i32[]>) : i32 {
    let results : i32[] = await f;      // awaited here, not at mint time
    return results[0] + results[1];
}

fn main() : i32 {
    let futures : Future<i32>[] = [ spawn worker(10), spawn worker(20) ];
    let f : Future<i32[]> = Future::all(futures); // storable — no restriction
    return await sumJoined(f) - 32;              // passed to another fn
}
```

One door: `Future::all(futures)`, usable anywhere an expression is, and
`await Future::all(futures)` to wait for the result at once. It accepts an array
literal or a variable of type `Future<T>[]`. `await all futures` is refused by
the parser with a hint naming `Future::all`.

**Value**: N futures joined with a single wait, ergonomic result collection
into `T[]`, and **no await-only restriction**: the mint (`Future::all`) and the
consume (`await`) are two independent steps, exactly like a
`spawn` and the `await` of its `Future<T>` later.

---

## 2. The storable design — reusing the coroutine machinery, not inventing a second one

The load-bearing decision: **a joined handle is a genuine
`TaskEntry::Coro` entry**, registered via the *same* `axle_coro_create`
every awaited machine already uses. There is **no dedicated consume-side
HIR node** (`AwaitAllIsDone` / `AwaitAll` do not exist) — `await`,
`.timeout(ms)`, and the machine's readiness re-entry guard all already
work on a joined handle unmodified, because sema never distinguishes it
from a plain coroutine-backed handle at the type level: both are
`HirType::Future(T)`.

### 2.1 The mint — `HirExprKind::JoinCreate`

`Future::all(futures)` lowers to a **mint-only** HIR node,
`JoinCreate { futures, elem_result }`. Like `CoroCreate` it registers a row in
the task table and returns a handle, and is **not itself a suspension**.

| Field of `HirJoinCreate` | Holds | Writer |
|---|---|---|
| `futures` | the operand, normalised to a **heap `Future<T>[]`** by a single-spread `ArrayConcat` (`[ ...operand ]`) | `hir_builder` |
| `elem_result` | `T`, so codegen does not re-derive it (CONV-001) | `hir_builder` |
| `collected` | `Owned` when every child is a visible launch proven to hand its value over, else `Borrowed`; not persisted | `drop_insertion` (`set_collected`) |
| `elem_drop` | how the collector releases a `T` it will not hand on | `hir_analyses::memory::join_release` |

`join_release` runs once no later pass can substitute a type into `elem_result`.
It overwrites `elem_drop` unconditionally, so a node reloaded from a serialised
program cannot keep a stale release.

`JoinCreate`'s codegen is three files, one phase each:

| File | Phase |
|---|---|
| `concurrency/join/create.rs` | the entry lowering and the frame build |
| `concurrency/join/resume.rs` | the state machine — `build_join_resume` |
| `concurrency/join/narrow.rs` | the result-conversion walk (below) |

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
   `HirJoinCreate::elem_drop`, the `ValueRelease` of `T`, the same vocabulary
   a coroutine's result carries (`HirFunction::machine_result_drop`) — stamped
   only when every child is a launch the join's function can see and whose
   target is proven to hand its value over; a child returning a field of its
   argument would hand the collector an object its holder still releases, so
   such a join names no release and a cancel leaks what it collected.
3. **Registers the join** via `axle_coro_create` exactly like an awaited
   machine: a 2-word frame (`{ state, collector }`, indexed by `JoinFrameField`,
   no `__pend` slots, no locals),
   `axle_coro_create(join_resume_ptr, frame, size, drops, 1, …)`.

**Nothing is driven yet.** `JoinCreate` never touches the child futures'
readiness; it returns the handle immediately, lazily.

#### The collector's teardown descriptor

The collector slot reaches the runtime through a **frame-teardown descriptor**
(`drop_table::define`, the builder `coro_create` shares): one
`{ offset, kind, dtor }` entry, offset 8, a null dtor. The entry's release is a
`drop_table::SlotRelease` — `Value(SlotDropKind)` for a coroutine's owned
fields, `JoinCollector` (kind `SLOT_DROP_JOIN_STATE`) here — so no raw
discriminant is spelled outside that one enum.

It releases a join that never reaches a terminal step: an expired `.timeout(ms)`
drops it while it waits for a child (`CoroTask::is_waiting_join`). A join runs no
code of the program, so nothing is cut short, and the collected values do not wait
for the slowest child. `teardown_coro_frame` (`concurrency/thread/spawn_args.rs`)
walks the descriptor and drops the collector, whose `Drop`:

- gives up on every child it has not collected;
- releases every value it has;
- discards the stashed exception;
- frees the children buffer header-aware, through the tier dispatcher.

The resume body's terminal steps null the slot after reclaiming the collector,
so a completed join walks the same descriptor and frees nothing twice.

### 2.2 The consume — ordinary `await` / the guard / `.timeout(ms)`

Because the handle is a real `TaskEntry::Coro`, awaiting it (whenever the
caller chooses) drives the **existing** `axle_await` /
`axle_coro_is_done` (the machine's re-entry guard) /
`axle_coro_wait_until` machinery unmodified. The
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
   mechanism a throwing machine already relies on; no join-specific capture
   exists,
3. on `JOIN_STEP_DONE`, reads `axle_join_count(collector)` and allocates the
   genuine `T[]` through the ordinary dynamic-array allocator, then calls
   `axle_join_results(collector)`, which exposes the collected `i64[count]`
   in place and hands the values on; narrows each raw `i64` to `T`
   (`HirJoinCreate::elem_result`) into the new array, reclaims the collector
   (`axle_join_finish(collector)`, which frees the results buffer it always
   owned), nulls its slot,
   widens the array's address into the slot as any coroutine returning a `T[]`
   does (`thunk::widen_value_to_i64`), stores `__state = DONE` and returns.

A `.timeout(ms)` that expires while the join is parked on a child is the one
path that runs **neither** terminal step: `axle_coro_cancel` drops the row, and
the frame teardown releases the collector through the descriptor. The null stores
on steps 2 and 3 keep that descriptor from releasing a completed join's collector
a second time.

A status that folded to a constant would mean the step stopped being a runtime
call, and is refused (`msg::JOIN_STEP_GUARD_FOLDED`).

The narrowing in step 3 is `join/narrow.rs`, split out because it is the one
phase about *converting values* rather than about which state the machine is
in. `axle_join_results` exposes an `i64[count]` buffer — every child
result carried through the uniform 64-bit coroutine slot — and the walk is a
kernel `CountedLoop` over it, narrowing each element to `T` and widening it
to the destination array's storage shape.

The per-element conversion is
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
event loop.

Each resume collects every child that is ready and re-parks on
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
even though they are *collected* in array order.

**The first child by index that settles exceptionally decides the outcome**, even
if a later child failed sooner. (A missing or wrong-verb child counts too, which
a well-typed program cannot reach.)

- Every other child is still driven to a terminal state.
- Its outcome is discarded: a value it produced is released through the element's
  `SlotDropKind`, since the awaiter receives the exception and not the array.

Guard: `future_all_throws_first.axle`, where the slower child (index 0) wins over
the faster one (index 1).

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

- it gives up on the children from the cursor to `count` (none, on a terminal
  step);
- it releases the values still in its buffer unless they were handed on (the
  throw path's, and a dropped join's);
- it discards an exception nobody re-stashed, and frees the children buffer.

A failed child's slot holds a `0` placeholder, released as null, which every
release primitive tolerates. A terminal step and a cancel therefore differ only
in what is left for the `Drop` to find.

Internally, `try_consume_raw` / `ConsumeRaw` (`coro::consume`) is the
non-restashing sibling of the existing `try_consume` / `Consume`: a
completed-with-exception handle hands back an owned `StashedException`
instead of immediately restashing it, so the join collector can defer the
restash until it knows which exception is first by array order.

The single-await path (`try_consume`) is a thin wrapper over
`try_consume_raw` that restashes immediately.

`TaskTable::park` and `TaskEntry` know nothing of joins — a joined handle is a
plain `TaskEntry::Coro`.

---

## 4. Language semantics

### 4.1 Grammar

```text
join_all    ::= 'Future' '::' 'all' '(' expression ')'   // expression : Future<T>[]
```

`parse_await_expr` refuses `await all <set>` (an identifier `all` right after
`await`, followed by a name or an array literal) with `ERR_AWAIT_ALL` and a hint
naming `Future::all`. A variable literally named `all` is awaited like any other:
`await all`, `await all.timeout(ms)`.

### 4.2 `Future::all` is a compiler intrinsic, not a native

`Future` is the compiler's own wrapper type: no class stands behind it in the
stdlib, so `Future::all` has no declared signature and needs no import. Two
places in `axle_sema_lowering` know the name:

- `static_call::is_static_receiver` accepts `Future` before `::`, beside
  `Shared` and `Weak`;
- `static_call::static_identifier_call` hands `all` to
  `calls::intrinsics::future_all::build_join_create`, the single helper every
  join goes through.

### 4.3 Ownership of the handle buffer

`Future::all`'s operand is normalised by sema to a **freshly materialised
heap `Future<T>[]`** (array spread's single-spread `ArrayConcat`, see the
mint above).
`JoinCreate` owns that buffer (its frame carries the pointer) and the
collector frees it with itself once the join settles — through the
tier dispatcher, not a bare `libc::free`, because a runtime-sized
`Future<T>[]` may have been served by the mmap'd huge tier and only the
header-recovered byte size can route the release correctly (the element is a
plain `i64` handle, so no per-element free).

The *original* operand array
(`futures` in the example above) is untouched — spread always copies, never
aliases — and is freed by its own owner. A join dropped by an
expired `.timeout(ms)` releases it from the frame teardown, with the collector.

---

## 5. Pipeline trace

| Stage | Crate | What it carries |
|---|---|---|
| Lexer | `axle_lexer` | none — `all` is an ordinary identifier |
| Parser | `axle_parser` | `parse_await_expr` refuses `await all` before a name or an array literal and parses the call spelling as an ordinary `Await` of a call |
| AST | `axle_ast` | no node of its own: an ordinary call under `ExpressionKind::Await` |
| AST→HIR | `axle_sema_lowering` | `calls::intrinsics::future_all::build_join_create` builds `HirExprKind::JoinCreate`; an `await` around the call is the ordinary `Await` |
| Check | `hir_checks::launch_check` | E0729 portability, asked through `HirType::is_handle_portable`; `JoinCreate` is a mint, not a wait |
| Sema fix-up | `hir_builder::expr::mem::collections::is_scalar_elem` | `Future<_>` classified as a scalar (buffer-scalar) element, so a spread/concat of `Future<T>` handles needs no `Shared`-style refcount handling |
| Codegen | `axle_codegen_lowering::concurrency::join_create` | `join_create` (the mint) + the synthesised join-resume function; dispatcher arm. No new consume-side lowerer — `await_op::{await_expr, wait_is_over, await_timeout}` handle a joined `Future<T[]>` unmodified |
| Runtime/ABI | `axle_runtime::coro::join` + `axle_common::abi` | `axle_join_{begin,step,count,results,finish}` (+ `symbol::JOIN_{BEGIN,STEP,COUNT,RESULTS,FINISH}`, `JOIN_STEP_{PENDING,DONE,THREW}`, `symbol::JOIN_RESUME_PREFIX`/`join_resume_name`); `coro::consume::{try_consume_raw, ConsumeRaw}`, `StashedException::restash` |
| Samples | `tests/samples` | `compile_pass` + `compile_fail` (listed below) |

---

## 6. Diagnostics

| Code | Factory | Trigger |
|---|---|---|
| E0738 | `future_all_operand_not_future_array(found)` | `Future::all(x)` where `x` is not `Future<T>[]` (not an array, or wrong element type) |
| E0739 | `future_all_arity(count)` | `Future::all` called with the wrong number of arguments — it takes exactly one (the futures array) |

Reused: **E0729** (`T` must be handle-portable — `handle_type_not_portable("Future::all", …)`), **E0510** (double-await on a stored `Future<T[]>` — the existing linear-use walker tracks any `Future<_>`-typed local/param uniformly; a joined handle needs no dedicated code).

**No "must be awaited directly" restriction.** `Future::all` is fully
storable, so no code gates where its handle is awaited. E0738 is the
operand-shape check and has never meant anything else; the arity gate carries
its own distinct E0739.

---

## 7. Tests & samples

**`tests/samples/compile_pass/concurrency/`** (compile-AND-run corpus)
- `future_all_basic.axle` — `await Future::all([ w(1), w(2), w(3) ])`, exit 0.
- `future_all_stored_future.axle` — **the storability proof**: `Future::all`'s
  result stored in a `let`, passed as an argument to another function,
  awaited only there.
- `future_all_facade.axle` — `await Future::all(list)` over a stored array.
- `future_all_throws_first.axle` — two futures both throw; the slower one
  (array index 0) wins over the faster one (index 1) — proves array-order,
  not settle-order.
- `future_all_timeout_cancel.axle` — an `Future::all(...)` handle (`Future<i32[]>`)
  given a `.timeout(ms)` that expires while the join is parked on children that
  out-sleep it: the join frame is torn down, releasing the collector and
  everything it owns, and the children run on. The
  descriptor itself is pinned by `axle_cli`'s `coro_frame_drop_hir`.
- `future_all_releases_the_values_it_discards.axle` — the leak half, observed
  through a destructor counter: the values beside a throwing child, and the
  value a given-up join had collected, are each destructed exactly once. The
  runtime's `coro::tests` pin the same two releases against the collector
  directly, and pin that values handed on through `axle_join_results` are not
  released a second time by the collector. `axle_cli`'s `coro_frame_drop_hir`
  pins the resume's shape in the IR: results read off the collector, and a
  finish call that carries the collector alone.

**`tests/samples/compile_fail/concurrency/`**
- `future_all_not_array.axle` (`await Future::all(5)`) → E0738.
- `future_all_wrong_elem.axle` (`await Future::all(xs)` over an `i32[]`) → E0738.
- `future_all_twice.axle` (the same array joined twice) → E0510.

`compile_pass` also holds `future_all_result_owns_its_objects.axle` (the joined
array owns and destroys each object once) and
`future_all_boxed_element_with_arena_mark.axle` (a struct element in a frame with
arena objects).

---

## 8. Known limitations

- **A `.timeout(ms)` on a joined handle drops the join, not the children.** They
  run on, and what they settle is released rather than filed.
- **Catching inside a machine and reading a field off the caught
  value** (e.g. `e.message`) is fully supported. The catch binding is a
  body local, so `machine_lowering::frame::rewrite` promotes it to a coroutine-frame
  field and redirects every read of it to that slot; because the
  caught-exception store is synthesised by codegen *outside* the HIR body,
  the rewrite stamps the field index on `HirCatchClause.frame_field` and
  codegen stores the unwound pointer into that frame
  slot (not a per-resume entry alloca a suspension would drop). The binding
  therefore survives an `await` inside the handler. Covered by
  `compile_pass/concurrency/catch_in_a_waiting_body_reads_the_exception.axle`.
- **Handle-buffer double-consume is caught by E0510.** `Future::all` consumes the
  array's element handles, so a second join of the same array, and an `await`
  of an element after a join, are both refused. The verdict is a *must*
  analysis: it fires only when every path reaching the second consumption has
  drained the handle. Guard: `tests/samples/compile_fail/concurrency/future_all_twice.axle`
  and `test_double_await_all_emits_e0510`.

---

## 9. See also
- [`../sema/transforms/array-spread-concat.md`](../sema/transforms/array-spread-concat.md)
  — array spread / concat, the `Future<T>[]` buffer substrate.
- [`coroutine-lifecycle.md`](coroutine-lifecycle.md) — one coroutine from creation to teardown, the frame the collector uses.
- [`event-loop.md`](event-loop.md) — the execution model, `TaskEntry::Coro`,
  the scheduler's post-resume exception capture.
- [`../sema/transforms/machine-exceptions.md`](../sema/transforms/machine-exceptions.md)
  — the scheduler's per-resume exception capture the join's throw path reuses.
- [`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md) —
  `CoroCreate` / `await_op`, the machinery `join_create` reuses.
- [`../errors/catalogue.md`](../errors/catalogue.md) — E0738.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Release of aliased child results nobody receives | When `HirJoinCreate::collected` is `Borrowed` (a child may return an alias), `elem_drop` stays `None`, so a dropped or throwing join leaks its collected values rather than releasing them. | A launch-result proof wider than `hir_analyses::memory::launch_result`, consumed by `drop_insertion::program::join_ownership`. |
| Objects and strings inside an array a child returned and nobody receives | The array's buffer is released and its counted slots are; an object or a string in a slot is left, since the join knows its children hand their arrays over and not what the slots hold. | A slot verdict beside `HirJoinCreate::collected`, read off each child's `HirFunction::returned_array_cleanup`. |
