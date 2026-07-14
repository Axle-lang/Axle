# `await all` / `Async::all` — join a set of futures

> **Status**: SPEC (feature `feat/async-all`, Phase B). Not yet implemented.
> **Founding contract**: sema decides, codegen transcribes. The
> is-suspension-point decision, the runtime (Coro/Thread), the pend-slot shape,
> and every other shape fact are stamped on the HIR by an `axle_sema` pass;
> `axle_codegen` only reads the field (CONV-001…004).

This is **Phase B**. It is built on **Phase A** (array spread / concat /
dynamic arrays — [`../sema/transforms/array-spread-concat.md`](../sema/transforms/array-spread-concat.md)),
which it reuses to materialise its `Future<T>[]` handle buffer. Read Phase A's
§1–§3 first if you have not.

---

## 1. Overview

Today you await one future at a time:

```axle
let fa = fetch(1);        // eager-register: fetch's coroutine is queued now
let fb = fetch(2);        // fetch(2)'s coroutine queued too
let a  = await fa;        // drives the loop; fetch(1) AND fetch(2) interleave
let b  = await fb;        // fetch(2) already (mostly) done
```

`fa`/`fb` already run **concurrently** on the one cooperative thread
("eager-register, lazy-execute" — calling an `async fn` queues its coroutine in
`runnable`; the first `await` starts pumping). But the awaiter suspends on each
handle *in turn*: it parks on `fb` only after `fa` resolves. `await all`
suspends on the **whole set at once** and resolves when *every* future is done,
collecting their results into a `T[]`:

```axle
async fn worker() : i32[] {
    let jobs : Future<i32>[] = [ fetch(1), fetch(2), fetch(3) ];
    let results : i32[] = await all jobs;   // one suspension point for all 3
    return results;                          // {r1, r2, r3}
}

// Two surfaces, one lowering:
let xs = await all [ f(), g(), h() ];       // language syntax
let ys = await Async::all(futureList);      // stdlib facade (for long / built lists)
```

**Value**: a single suspension point (not N sequential ones), so N futures are
joined with one re-entry guard and one frame slot; and an ergonomic
result-collection into a `T[]`.

**What does not change**: the execution model stays **mono-thread cooperative**
(§9). `await all` adds no multi-core parallelism — the N coroutines still
interleave on one thread; `await all` only changes *how the awaiter waits*.

---

## 2. Goals & Non-Goals

**Goals (V1)**
- `await all <arrayExpr>` (language) and `Async::all(<arrayExpr>)` (stdlib
  facade), both accepting an array **literal** or an array **variable** of type
  `Future<T>[]`.
- Both lower to **one** HIR variant `AwaitAll` = **one** suspension point,
  dimensioned for a buffer of handles (not N pend slots).
- Wait for **all** futures to settle, then collect results in array order into
  `T[]`.
- Two new runtime intrinsics `axle_future_all_is_done` /
  `axle_future_all_collect`, declared through `axle_common::abi` (CONV-005).

**Non-Goals (V1)** — documented simplifications:
- **Exceptions**: wait for *all* to settle, then re-raise the **first** (by
  array order) exception. **Not** reject-on-first (JS `Promise.all`). Later
  exceptions are discarded (§8). Documented, assumed.
- **No multi-dependency parking**: V1 leaves the joined machine in `runnable`,
  re-tested every scheduler tour. `TaskTable::park` is **not** extended to a
  set of dependencies (that is a perf follow-up, `roadmap/optimisations.md`).
- `Async::all` is supported **only as the direct operand of `await`**
  (`await Async::all(x)`), or via `await all x`. Storing the facade result in a
  variable and awaiting later is rejected (**E0738**) — see §7.1.
- All set members must be `Future<T>` (Coro). Mixing `Task<T>` (thread handles)
  in one `await all` is out of scope for V1 (the element type must be uniform
  `Future<T>`).
- Element type `T` must be handle-portable (reuses **E0729**).

---

## 3. Language semantics

### 3.1 Grammar

```
await_all   ::= 'await' 'all' expression        // expression : Future<T>[]
facade_all  ::= 'Async' '::' 'all' '(' expression ')'
```

`all` is a **contextual keyword**, recognised only immediately after `await`
(no lexer change; `all` stays a normal identifier elsewhere). The parser reads
`await`, and if the next token is the identifier `all` **followed by an
expression-starting token**, it parses the `await all` form; otherwise `await`
takes its normal operand (which may itself be an identifier named `all`). The
one theoretical collision — a `Future` variable literally named `all` written
as `await all` with nothing after — resolves to the plain await, since `all` is
then not followed by an expression. Documented; acceptable.

### 3.2 Evaluation & suspension

- The operand array is evaluated first: for a literal `[ f(), g() ]`, each
  `async fn` call (a `CoroCreate` after async lowering) **eagerly registers**
  its coroutine. By the time the machine suspends, all N coroutines are in
  `runnable`.
- `await all` is **one suspension point**. The joined machine yields; the
  scheduler keeps pumping every runnable coroutine round-robin. On each re-entry
  the machine tests `axle_future_all_is_done(ptr, count)` — a **non-driving**
  peek over all handles — and yields again until every future is done, then
  collects.
- Result: a fresh `T[]` (`Array { size: Dynamic }`), element `j` = the result
  of future `j`, in array order.

### 3.3 Ownership of the handle buffer

`await all`'s operand is normalised by sema to a **freshly materialised heap
`Future<T>[]`** (via Phase A's `ArrayConcat` single-spread `[ ...operand ]`, §7.2).
`AwaitAll` **owns and frees** that buffer (bare `libc`/huge free — a `Future`
handle is an `i64`, consumed by the collect, not a memory resource of the
buffer). The original operand array (`jobs`) is **borrowed** by the spread copy
and freed by its own owner (`drop_insertion`) — no double-free. This makes
`AwaitAll` uniform in value **and** statement position (no synthetic local
needed), at the cost of one N-`i64` copy per `await all`.

---

## 4. Pipeline trace

| Étage | Crate | Ce qui change |
|---|---|---|
| Lexer | `axle_lexer` | none — `all` is a contextual keyword |
| Parser | `axle_parser` | `parse_await_expr`: recognise contextual `all` → `ExpressionKind::AwaitAll` |
| AST | `axle_ast` | new `ExpressionKind::AwaitAll(Box<Expression>)` (+ visitor, + `axle_fmt`) |
| AST→HIR | `axle_sema` | new `HirExprKind::AwaitAll(HirAwaitAll)` + `HirExprKind::AwaitAllIsDone(Box<HirExpr>)`; `await` lowering folds `await Async::all(x)` and `AwaitAll(x)` into `AwaitAll` |
| Check | `axle_sema::hir_checks::async_check` | AwaitAll is a suspension → E0721 (loop) / E0722 (protected); E0738 (`Async::all` not awaited); E0739 (operand not `Future<T>[]`); E0729 reused (non-portable `T`) |
| Transform | `axle_sema::hir_passes::async_lowering` | `normalize` hoists AwaitAll like Await; `segments` treats it as a suspension: **one** pend slot holds the handle buffer, guard = `AwaitAllIsDone`, consume = `AwaitAll` |
| Drop | `axle_sema::hir_passes::drop_insertion` | AwaitAll node ids added to `CallIdCollector` (owned-local cleanup on the consume's unwind edge, like Await/AwaitTimeout) |
| Codegen | `axle_codegen::hir_codegen::concurrency` | `await_all` lowerer (collect + build `T[]` + free buffer), `await_all_is_done` guard; dispatcher arms |
| Runtime/ABI | `axle_runtime::coro` + `axle_common::abi` | `axle_future_all_is_done`, `axle_future_all_collect` (+ `symbol::FUTURE_ALL_IS_DONE` / `FUTURE_ALL_COLLECT`) |
| Stdlib | `axle_stdlib` (`concurrent.axle`) | `Async::all` static-method declaration (typing / hover / docs); sema-recognised, body never runs |
| Samples | `tests/samples` | `compile_pass` (run corpus) + `compile_fail` (§12) |

> No codegen case derives a fact: the suspension guard is `AwaitAllIsDone` (a
> stamped node the transform planted), the element type is `HirAwaitAll.elem_result`,
> the runtime is `HirAwaitAll.runtime`. All read off fields.

---

## 5. Forms — AST & HIR

### 5.1 AST

```rust
// axle_ast::ExpressionKind
/// `await all <arr>` — await every future in `arr : Future<T>[]`, yield T[].
/// `Async::all(arr)` reaches sema as a normal call and is folded into the
/// same HIR node at await lowering.
AwaitAll(Box<Expression>),
```

### 5.2 HIR

```rust
// axle_hir::expr::payloads
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirAwaitAll {
    /// A fresh heap `Future<T>[]` (Array { Future<T>, Dynamic }) — normalised
    /// by sema to a materialised buffer AwaitAll owns and frees (§3.3).
    pub futures: Box<HirExpr>,
    /// The awaited element result type `T` — codegen narrows each collected
    /// i64 to this (reuses `narrow_i64_to_hir_type`). Stamped by sema, not
    /// peeled from `futures.ty` in codegen (CONV-001).
    pub elem_result: HirType,
    /// V1: always `Coro` (all members are `Future<T>`). Kept for symmetry with
    /// `HirAwait.runtime`; a future `Task<T>` set would stamp `Thread`.
    pub runtime: AwaitRuntime,
}

// axle_hir::expr::HirExprKind
/// `await all` / `await Async::all(...)` — one suspension point over a set of
/// futures, resolving to `T[]` (Array { size: Dynamic }). The consume drives
/// the loop until every handle is done, collects results in order, re-raises
/// the first-by-order exception, and frees the handle buffer.
AwaitAll(HirAwaitAll),

/// Compiler-inserted re-entry guard planted by `async_lowering::segments`
/// around every `AwaitAll` suspension consume — the multi-handle sibling of
/// `FutureIsDone`. Operand is the futures array (the pend read). Codegen emits
/// `axle_future_all_is_done(ptr, length)`. Non-driving, non-throwing; records
/// NO single park-dep (the machine stays runnable, re-tested each tour).
AwaitAllIsDone(Box<HirExpr>),
```

The `AwaitAll` node's `HirExpr.ty` is `Array { elem: T, size: Dynamic }`
(= the `Future<T[]>` facade's payload). Exhaustiveness (CONV-003/028): both new
variants go into `HirVisit`/`HirVisitMut`, `hir_dump`, and every enumerated
`match &kind` (`async_check`, `double_await`, ownership-flow, drop-insertion
collectors, …).

---

## 6. Sema — building `AwaitAll`

### 6.1 Await lowering folds both surfaces (one recognition site)

The `await` lowering (`hir_builder`, handler for `ExpressionKind::Await`) is the
single place that recognises the facade, so `Async::all` is understood in
exactly one spot:

- Operand is `ExpressionKind::AwaitAll(arr)` → `build_await_all(ctx, arr)`.
- Operand is a call resolving to `Async::all` (static method of class `Async`)
  → `build_await_all(ctx, call.args[0])`.
- Otherwise → the normal `Await` lowering.

A bare `Async::all(...)` call that reaches ordinary call dispatch (i.e. **not**
folded by an enclosing `await`) is rejected — **E0738** (§7.1). `Async::all` is
therefore a **sema-recognised** static method (like `Shared::wrap` / SIMD
builtins), not a real native; its `concurrent.axle` declaration exists only for
typing, hover and docs.

### 6.2 `build_await_all`

1. Lower `arr`. Require `arr.ty` = `Array { elem: Future<T>, .. }`; else
   **E0739** (operand not a future array).
2. Extract `T = Future`'s payload. Require `T` handle-portable (reuse
   **E0729**) so the collected `i64` narrows back to `T`.
3. **Normalise the buffer to a fresh heap `Future<T>[]`** (§3.3, §7.2): wrap
   `arr` in Phase A's `ArrayConcat { segments: [Spread(arr)], copy_inc: None }`
   (a `Future` handle copies as a plain `i64` — `copy_inc = None`). This gives
   `AwaitAll` a pointer-backed, header-bearing buffer it owns, uniformly for a
   literal or a variable operand, in value or statement position.
4. Emit `HirExprKind::AwaitAll(HirAwaitAll { futures: <the ArrayConcat>,
   elem_result: T, runtime: Coro })` typed `Array { T, Dynamic }`.

> Phase A must classify `Future<T>` (and `Task<T>`) as a **buffer-scalar**
> element (no per-slot memory cleanup — the handle is consumed by the collect,
> the buffer freed bare). Add `HirType::Future(_)` / `HirType::Task(_)` to
> Phase A's `is_heapable_elem` / element classification so `[ f(), g() ]` and
> `[ ...jobs ]` produce a heap `Future<T>[]` and its scope-exit free is a bare
> buffer free.

### 6.3 Async structural checks (`async_check`)

Add `HirExprKind::AwaitAll(_)` to the suspension arm (alongside `Await` /
`AwaitTimeout`): set `has_suspension = true`; fire **E0721** in a loop, **E0722**
in a `defer`/`finally`/`synchronized`/try-with-resources. Add
`AwaitAllIsDone(_)` to the no-gate arm (compiler-inserted peek, like
`FutureIsDone`). The portability gate reads the AwaitAll node's element `T` for
**E0729** (the whole `T[]` rides no ABI directly; `T` is what narrows).

---

## 7. The suspension transform (`async_lowering`)

### 7.1 Where `AwaitAll` sits

Same stage and invariants as the existing `Await` lowering
([`../sema/transforms/async-lowering.md`](../sema/transforms/async-lowering.md)):
`normalize` hoists a statement-position `AwaitAll` into its own
`let __awN = await all <buf>;` (the segmenter's uniform suspension shape); a
value-position `AwaitAll` (ternary/match arm) stays inline, exactly like a
value-position `Await`.

E0738 (`Async::all` not awaited) is diagnosed earlier in `async_check`, so the
transform only ever sees an `AwaitAll` that a valid await produced.

### 7.2 Segmentation — one pend slot for the whole set

`segments.rs` currently extracts `<slot> = await <fut>` and emits, per
suspension: a `Future<T>` pend slot, a `FutureIsDone` re-entry guard, an
`Await` consume. Generalise the extracted shape:

```rust
enum Suspension { Single(HirExpr /*fut*/), All(HirExpr /*futures buffer*/) }
```

`try_extract_suspension` recognises both an `Await` value and an `AwaitAll`
value (bare and as an `Assign` RHS). `emit_suspension` then branches:

- **Single** (unchanged): pend slot type `Future<T>`; guard
  `FutureIsDone(pend_read)`; consume `Await(pend_read)`.
- **All**: **one** pend slot whose type is the **futures buffer type**
  (`Array { Future<T>, Dynamic }`) — the whole handle set in one field, NOT N
  slots; guard `AwaitAllIsDone(pend_read)`; consume `AwaitAll(pend_read)` (with
  `elem_result` / `runtime` carried through).

```text
arm k:   frame.__pend_j = <futures buffer>;   __state = k+1; return;
arm k+1: if !AwaitAllIsDone(frame.__pend_j) return;   // non-driving, all handles
         <slot> = AwaitAll(frame.__pend_j);            // collect + free buffer
```

The count is the buffer's header length — no separate count field. The single
pend slot is exactly the owner's requested "un `__pend_k` dimensionné pour un
buffer de handles, pas N".

### 7.3 Frame teardown

The pend slot holds an owned heap `Future<T>[]` buffer. Normal completion frees
it inside the `AwaitAll` consume (§8). A **mid-suspend cancel** (e.g. an outer
`.timeout` on the joining machine) leaks it — the documented general
async-cancel limitation (the frame is a headerless struct with no synthesised
dtor; state-machine drops don't run on cancel). No new leak class; tracked with
the existing limitation in
[`async-world.md`](async-world.md) §"Frame teardown".

---

## 8. Codegen (`hir_codegen::concurrency`)

### 8.1 `AwaitAllIsDone` — the guard

```
lower futures → user ptr;  len = array_len(futures)   // header load
call axle_future_all_is_done(ptr, len) -> i1
```

Non-driving, non-throwing (no `emit_post_call_unwind_check`), mirrors
`future_is_done`. Dispatcher arm:
`HirExprKind::AwaitAllIsDone(f) => concurrency::await_all_is_done(cg, f)`.

### 8.2 `AwaitAll` — the consume

```
1. lower `futures` → buffer user ptr;  len = array_len(buffer)
2. raw = call axle_future_all_collect(ptr, len) -> ptr
        // drives the loop until ALL done, returns a header-bearing i64[len]
        // of widened results, and re-stashes the first-by-order exception
        // (if any future threw) into this thread's exception slot.
3. emit_post_call_unwind_check(cg, Some(node_id))
        // routes that first exception to an enclosing catch / propagates —
        // the exact post-call poll `await_expr` runs. AwaitAll node ids carry
        // the owned-local cleanup stamp (drop_insertion CallIdCollector).
4. result = malloc_array_core(cg, T, len, Dynamic-strategy, /*check*/ false)  // fresh T[len]
   for j in 0..len:
       v = narrow_i64_to_hir_type(cg, raw[j], T)     // reuse the await narrow
       store result[j] = widen_to_storage(v, T)
5. free the raw i64 buffer (bare) and the `futures` buffer (bare)
6. return result   // the T[] value
```

Dispatcher arm:
`HirExprKind::AwaitAll(a) => concurrency::await_all(cg, &a.futures, &a.elem_result, a.runtime, expr.id)`.

Everything read is stamped: `elem_result` (T), `runtime`, the buffer length
from the header. No element type peeled to decide the narrow (CONV-001).

> **Blocking vs machine context** — one intrinsic covers both, like
> `axle_coro_await`. `axle_future_all_collect` **always** drives the loop until
> all done. In a machine, `AwaitAllIsDone` has already returned true, so the
> collect returns immediately; in a sync fn (`main`), the collect blocks-drives
> the whole set. No second entry point.

---

## 9. Runtime / ABI (`axle_runtime::coro`)

Two new intrinsics, names in `axle_common::abi::symbol` (CONV-005):

```rust
/// `axle_future_all_is_done(handles_ptr, count) -> bool` — non-driving peek:
/// true iff every handle in [handles_ptr, handles_ptr+count) is done. Records
/// NO single park-dep (V1: the joined machine stays runnable, re-tested each
/// scheduler tour — TaskTable::park is not extended to a set).
pub const FUTURE_ALL_IS_DONE: &str = "axle_future_all_is_done";

/// `axle_future_all_collect(handles_ptr, count) -> ptr` — drive the event loop
/// until every handle is done, collect each i64-widened result into a fresh
/// header-bearing i64[count] buffer (malloc), and return it. If any future
/// completed exceptionally, re-stash the FIRST (lowest index) exception into
/// this thread's exception slot before returning (mirrors axle_coro_await's
/// re-stash). Each handle is consumed exactly once.
pub const FUTURE_ALL_COLLECT: &str = "axle_future_all_collect";
```

Implementation notes (`coro/consume.rs` / `coro/mod.rs`):
- `all_is_done` iterates handles via the same readiness check `axle_future_is_done`
  uses, but **without** the `PARK_DEP` recording (so the machine is not parked on
  one dependency — the multi-dep park is the V1 non-goal).
- `all_collect` reuses `axle_coro_await` per handle to drive + drain; it drives
  the shared loop until the last is ready, then reads each result. The
  first-by-order exception is snapshotted/re-stashed like the single-await path
  ([`async-world.md`](async-world.md) §"Exceptions across suspensions"); later
  exceptions are **discarded** (V1 simplification — their owned payloads may
  leak; documented).
- The handle buffer (`Future<T>[]`) is owned by codegen (§8 frees it); the
  collect does not free it.

No change to `TaskTable::park` (owner constraint honoured).

---

## 10. Stdlib — the `Async::all` facade

`crates/axle_stdlib/axle/concurrent/concurrent.axle`, on the existing `Async`
class (next to `sleep`):

```axle
class Async {
    // ... existing sleep ...

    /**
     * Await every future in `futures`, resolving to their results in order.
     * Waits for ALL to settle, then re-raises the first (by array order)
     * exception. Compiler-recognised: must be used as `await Async::all(...)`.
     */
    static fn all<T>(futures : Future<T>[]) : Future<T[]>;
}
```

The body is never emitted — sema folds `await Async::all(x)` into `AwaitAll`
(§6.1). It is declared (not `native`) so no FFI shim exists; add it to whatever
recognised-static-method table `Shared::wrap` etc. use, and ensure the
facade-delegation watchdog (`check_facade_delegates.sh`) does not expect a
`native fn` here.

---

## 11. Diagnostics

New factories (`error/msg/concurrency.rs`), codes appended to `error/code.rs`:

| Code | Factory | Message intent | Trigger sample |
|---|---|---|---|
| E0738 | `async_all_not_awaited(span)` | "`Async::all(…)` must be awaited directly: `await Async::all(…)` (or `await all …`)." | `let f = Async::all(xs);` |
| E0739 | `await_all_operand_not_future_array(found, span)` | "`await all` needs a `Future<T>[]`; `<found>` is not an array of futures." | `await all 5` ; `await all [1, 2]` |

Reused: **E0729** (non-portable element `T`), **E0721** (`await all` in a loop),
**E0722** (`await all` in `defer`/`finally`/`synchronized`), **E0510** (double
await — partial; see §14).

All factories take a real `Span` (the `all` keyword / the operand). No inline
`format!` (CONV-008); pretty-print `T` via `pretty_type` (CONV-009).

---

## 12. Tests & samples

**`tests/samples/compile_pass/concurrency/`** (compile-AND-run corpus —
`cargo test -p axle_cli --test integration`)
- `await_all_basic.axle` — `await all [ f(1), f(2), f(3) ]`, assert the result
  array equals the three results, exit 0.
- `await_all_variable.axle` — build a `Future<i32>[]` variable, `await all` it.
- `await_all_facade.axle` — `await Async::all(list)` produces the same result as
  `await all list`.
- `await_all_concurrency.axle` — three futures whose interleaving is observable
  (e.g. shared counter) proves they ran concurrently under one `await all`.
- `await_all_string_result.axle` — `Future<string>[]` → `string[]`, checks the
  collected owned strings are freed once (run-corpus: no leak / no double-free).
- `await_all_throws_first.axle` — futures where #2 throws; assert the **first**
  (array-order) throw is the one caught by an enclosing `try/catch`, and the
  others are swallowed (V1 semantics).

**`tests/samples/compile_fail/concurrency/`**
- `async_all_not_awaited.axle` → **E0738**.
- `await_all_not_array.axle` (`await all 5`) → **E0739**.
- `await_all_wrong_elem.axle` (`await all [1, 2]` — not futures) → **E0739**.
- `await_all_in_loop.axle` → **E0721**.
- `await_all_nonportable.axle` (`Future<Range<i32>>[]`) → **E0729**.

**Invariants** (`crates/axle_sema/tests/invariants.rs`)
- Both `await all x` and `await Async::all(x)` lower to a single
  `HirExprKind::AwaitAll`.
- After `async_lowering`, an async fn with one `await all` has **exactly one**
  `__pend` slot whose type is `Array { Future<T>, Dynamic }` (the handle buffer
  — not N slots) and its re-entry guard is `AwaitAllIsDone` (not
  `FutureIsDone`). This locks the "one suspension point, buffer-dimensioned
  pend" contract.

---

## 13. Task breakdown (ordered — depends on Phase A being landed)

0. **Phase A** ([`../sema/transforms/array-spread-concat.md`](../sema/transforms/array-spread-concat.md))
   fully landed, plus `Future`/`Task` classified as buffer-scalar elements.
1. **AST** — `ExpressionKind::AwaitAll` (+ visitor + `axle_fmt`).
2. **Parser** — contextual `all` after `await` in `parse_await_expr`;
   `test_parse_await_all_*`.
3. **HIR** — `HirAwaitAll`, `HirExprKind::{AwaitAll, AwaitAllIsDone}`; add to
   `HirVisit`/`HirVisitMut` + `hir_dump`. _Watchdog_: workspace build
   (exhaustiveness), `check_no_hir_visit_in_codegen.sh`.
4. **ABI** — `symbol::FUTURE_ALL_IS_DONE` / `FUTURE_ALL_COLLECT`. _Watchdog_:
   `check_no_inline_abi_symbol.sh`.
5. **Runtime** — `axle_future_all_is_done` / `axle_future_all_collect` in
   `axle_runtime::coro`; rebuild the staticlib before the integration test.
6. **Sema lowering** — `build_await_all`, the `await` fold, `Async::all`
   recognition, E0738/E0739 factories + codes.
7. **async_check** — AwaitAll suspension gates (E0721/E0722/E0729),
   AwaitAllIsDone no-gate arm.
8. **async_lowering** — generalise `try_extract_suspension` /
   `emit_suspension` to the `All` shape (buffer pend slot, `AwaitAllIsDone`
   guard). _Watchdog_: `crates/axle_sema/tests/invariants.rs`.
9. **drop_insertion** — AwaitAll node ids into `CallIdCollector`.
10. **Codegen** — `await_all` + `await_all_is_done`; dispatcher arms.
    _Watchdogs_: `check_no_kind_match_outside_dispatcher.sh`,
    `check_no_hir_walker_in_codegen.sh`, `check_no_into_value_panic.sh`.
11. **Stdlib** — `Async::all` static declaration; rebuild `axle_cli` (embeds
    stdlib) before running samples.
12. **Samples + invariants** — §12; keep the run corpus green.

Files stay ≤450 production lines (CONV-017): the `await_all` lowerer and the
`emit_suspension` `All` branch are focused additions, not a rewrite.

---

## 14. Risks & alternatives

- **`emit_suspension` generalisation** is the top risk — the segmenter is
  subtle (arm indices, `targeted` set, empty-arm skip). The `All` branch must
  reuse the same pend-slot/state-store/return-guard skeleton and only swap the
  guard expr + consume expr. The one-pend-slot invariant test (§12) is the
  guard.
- **Exception re-stash order** (`axle_future_all_collect`) — re-stashing the
  *first-by-order* exception while discarding later ones must mirror the
  single-await snapshot logic exactly, or a native throw's per-thread
  placeholder gets overwritten. Reuse the existing snapshot path; the
  `await_all_throws_first.axle` run-corpus sample is the guard.
- **Handle-buffer double-free / double-await** — `AwaitAll` frees the buffer it
  owns; the borrowed source is freed by its owner. If a user *also* awaits an
  individual element of the source (`await jobs[0]`) they double-consume that
  future at run time — **not** statically caught by E0510 in V1 (the double-await
  walker tracks single handles, not array elements). Documented non-goal.
- **Runtime re-test cost** — leaving the joined machine in `runnable` re-tests
  `all_is_done` every tour (O(N) per tour). Accepted for V1 per owner
  constraint; the multi-dep park is the perf follow-up
  (`roadmap/optimisations.md`), and must NOT extend `TaskTable::park` in this
  phase.
- **Alternative rejected**: N pend slots + N `FutureIsDone` guards (await each
  in turn inside the machine) — rejected; it is exactly today's sequential
  await, not a single join point, and needs N frame fields.
- **Alternative rejected**: reject-on-first-exception (JS semantics) — rejected
  per owner; "wait all, raise first" avoids cancelling in-flight coroutines,
  which the V1 scheduler cannot cleanly interrupt mid-suspend.

---

## 15. See also
- [`../sema/transforms/array-spread-concat.md`](../sema/transforms/array-spread-concat.md)
  — Phase A, the `Future<T>[]` buffer substrate.
- [`async-world.md`](async-world.md) — the async execution model, suspension /
  re-entry, exceptions across suspensions, frame teardown.
- [`../sema/transforms/async-lowering.md`](../sema/transforms/async-lowering.md)
  — the state-machine transform `emit_suspension` extends.
- [`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md) —
  the codegen half `await_all` joins.
- [`../errors/catalogue.md`](../errors/catalogue.md) — E0721/E0722/E0729 reused,
  E0738/E0739 added.
