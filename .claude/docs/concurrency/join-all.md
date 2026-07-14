# `await all` / `Async::all` — join a set of futures into one storable handle

> **Status**: SHIPPED (feature `feat/async-all`, Phase B). Built on Phase A
> (array spread / concat — [`../sema/transforms/array-spread-concat.md`](../sema/transforms/array-spread-concat.md)).
> **Founding contract**: sema decides, codegen transcribes. The joined
> element type `T` (`HirJoinCreate.elem_result`) is stamped on the HIR by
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
into `T[]`, and — unlike an earlier draft of this spec — **no await-only
restriction**: the mint (`Async::all`) and the consume (`await`) are two
independent steps, exactly like calling any other `async fn` and awaiting
its `Future<T>` later.

---

## 2. The storable design — reusing the coroutine machinery, not inventing a second one

The load-bearing decision of this phase: **a joined handle is a genuine
`TaskEntry::Coro` entry**, registered via the *same* `axle_coro_create`
every `async fn` call already uses. There is **no dedicated consume-side
HIR node** (`AwaitAllIsDone` / `AwaitAll` do not exist) — `await`,
`.timeout(ms)`, and the machine's `FutureIsDone` re-entry guard all already
work on a joined handle unmodified, because sema never distinguishes it
from a plain `Future<T>` at the type level: both are `HirType::Future(T)`.

### 2.1 The mint — `HirExprKind::JoinCreate`

`Async::all(futures)` lowers to a new **mint-only** HIR node,
`JoinCreate { futures, elem_result }`, analogous to `CoroCreate` (an async
call site): it registers something in the task table and returns a handle,
but is **not itself a suspension**. `futures` is `Async::all`'s operand,
normalised to a **materialised heap `Future<T>[]`** via Phase A's
single-spread `ArrayConcat` (`[ ...operand ]`) so a literal, a `Static`
array, or an existing `Dynamic` variable are all handled uniformly.
`elem_result` is `T`, stamped by sema so codegen's eventual narrow doesn't
have to re-derive it (CONV-001).

`JoinCreate`'s codegen (`hir_codegen::concurrency::join_create`) synthesises
a per-call-site **join-resume function** — the same "emit a fresh internal
LLVM function" precedent the spawn thunk (`thunk::build_thunk`) already
uses — and registers it via `axle_coro_create` exactly like any async fn
call: a tiny 3-word frame (`{ state, children_ptr, count }`, no `__pend`
slots, no locals), `axle_coro_create(join_resume_ptr, frame, size, …)`.
**Nothing is driven yet.** `JoinCreate` never touches the child futures'
readiness; it snapshots the materialised buffer's pointer and length into
the frame and returns the handle immediately, lazily.

### 2.2 The consume — ordinary `await` / `FutureIsDone` / `.timeout(ms)`

Because the handle is a real `TaskEntry::Coro`, awaiting it (whenever the
caller chooses) drives the **existing** `axle_coro_await` /
`axle_future_is_done` / `axle_future_wait_for` machinery unmodified. The
first resume of the join's coroutine runs the synthesised join-resume
function, whose body:

1. reads the frame's `children_ptr` / `count`,
2. calls the one new runtime primitive, `axle_join_drive_and_collect`
   (§3), which **drives every child to completion inline** — the same
   "holds its native stack frame while it drives, other coroutines keep
   advancing round-robin" cost model as an in-`try` await
   (`async-exceptions.md`) — collecting each child's raw (unnarrowed)
   `i64` result into a header-bearing buffer, or leaving the
   first-by-array-order exception pending and returning null,
3. polls `axle_has_exception()`: if set, stores `__state = DONE` and
   returns `0` — the scheduler's own post-resume check
   (`coro_scheduler::run_one_round`) captures **any** pending exception
   left by a resume, before it ever inspects the return value, into the
   join's own `Done { exception }`. No join-specific capture code exists;
   this is the exact mechanism a throwing `async fn` already relies on,
4. otherwise narrows each raw child `i64` to `T` (only codegen knows `T`
   here — CONV-001), rebuilds a genuine `T[]` via the ordinary dynamic-array
   allocator, frees the raw buffer and the (`JoinCreate`-owned) children
   buffer, boxes the array pointer through the same composite convention
   any `Future<Array<_>>`-returning coroutine already uses
   (`thunk::widen_value_to_i64`), and returns.

**Consequence**: the whole join settles inside **one** resume invocation —
not a re-tested "is everyone done yet" peek repeated every scheduler tour.
This improves on this spec's original V1 sketch, which anticipated O(N)
polling per round; `TaskTable::park` is untouched either way (no
multi-dependency parking was added — the owner constraint holds, it simply
turned out unnecessary).

### 2.3 Wait-for-all, raise-first

`axle_join_drive_and_collect` (`axle_runtime::coro::join`) drives children
strictly in **array order** (not settle order): for index `i`, it drives
the shared event loop (`run_one_round` / `park_idle`, the same primitives
`axle_coro_await` uses) until `children[i]` settles, before moving to
`i+1`. Because `run_one_round` resumes *every* runnable coroutine each
round, all children still progress concurrently even though they are
*observed* in array order. The **first** child (by index) that settles
exceptionally — or is missing / the wrong verb, an unreachable case in a
well-typed program — decides the outcome; every other child is still
driven to a terminal state (so its resources are released), but its
outcome (success or failure) is discarded. Confirmed by the
`await_all_throws_first.axle` sample: the *slower* child (index 0, 15ms)
wins over the *faster* one (index 1, 1ms) because array order, not settle
order, decides.

A losing exception's heap payload is dropped without an explicit free — a
leak, not a crash (mirrors the documented "later exceptions are discarded"
V1 simplification; see §6).

---

## 3. Runtime — `axle_join_drive_and_collect`

One new primitive (`axle_common::abi::symbol::JOIN_DRIVE_AND_COLLECT`,
`axle_runtime::coro::join`):

```
axle_join_drive_and_collect(children_ptr: *const i64, count: i64) -> *mut u8
```

Drives every handle in `children_ptr[0..count)` to completion (§2.3),
collecting each raw `i64` result into a fresh header-bearing `i64[count]`
buffer (`[ capacity | length ]`, matching `axle_common::limits::ARRAY_HEADER_SIZE` —
built directly via `libc::malloc` + manual header write, not through any
codegen-side allocator). On the first-by-order failure it restashes that
exception into the calling thread's slot (`coro::consume::restash_exception`)
and returns null; codegen's `axle_has_exception()` poll (§2.2 step 3) picks
it up.

Internally, `try_consume_raw` / `ConsumeRaw` (`coro::consume`) is the
non-restashing sibling of the existing `try_consume` / `Consume`: a
completed-with-exception handle hands back an owned `StashedException`
instead of immediately restashing it, so the join collector can defer the
restash until it knows which exception is first by array order. The
single-await path (`try_consume`) is now a thin wrapper over
`try_consume_raw` that restashes immediately — no behavioural change there.

No change to `TaskTable::park` or `TaskEntry` — a joined handle is a plain
`TaskEntry::Coro`.

---

## 4. Language semantics

### 4.1 Grammar

```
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
`Async::sleep`, a genuine `native fn`). It is recognised directly in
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
heap `Future<T>[]`** (Phase A's single-spread `ArrayConcat`, §2.1).
`JoinCreate` owns that buffer (its frame carries the pointer) and the
synthesised join-resume function frees it (bare buffer free — a `Future`
handle is a plain `i64`, not a memory resource) once the join settles. The
*original* operand array (`futures` in the example above) is untouched —
spread always copies, never aliases — and is freed by its own owner.

---

## 5. Pipeline trace

| Étage | Crate | Ce qui change |
|---|---|---|
| Lexer | `axle_lexer` | none — `all` is a contextual keyword, no new token |
| Parser | `axle_parser` | `parse_await_expr` recognises contextual `all` → `ExpressionKind::AwaitAll` |
| AST | `axle_ast` | new `ExpressionKind::AwaitAll(Box<Expression>)` (+ visitor, + `axle_fmt`) |
| AST→HIR | `axle_sema` | `hir_builder::expr::dispatch::concurrency::await_all_expr` (the sugar) and `calls::async_call::build_join_create` (both surfaces) build `HirExprKind::JoinCreate` wrapped in an ordinary `Await` |
| Check | `hir_checks::async_check` | `JoinCreate` joins the no-gate arm (a mint, not a suspension); the wrapping `Await` is gated exactly like any other await (E0721/E0722); E0729 portability reused via `handle_type_is_portable` (now `pub(crate)`) |
| Sema fix-up | `hir_builder::expr::mem::collections::is_scalar_elem` | `Task<_>` / `Future<_>` classified as scalar (buffer-scalar) elements, so a spread/concat of futures needs no `Shared`-style refcount handling |
| Codegen | `axle_codegen::hir_codegen::concurrency::join_create` | `join_create` (the mint) + the synthesised join-resume function; dispatcher arm. No new consume-side lowerer — `await_op::{await_expr, future_is_done, await_timeout}` handle a joined `Future<T[]>` unmodified |
| Runtime/ABI | `axle_runtime::coro::join` + `axle_common::abi` | `axle_join_drive_and_collect` (+ `symbol::JOIN_DRIVE_AND_COLLECT`, `symbol::JOIN_RESUME_PREFIX`/`join_resume_name`); `coro::consume::{try_consume_raw, ConsumeRaw, restash_exception}` |
| Stdlib | `axle_stdlib` (`concurrent.axle`) | one doc-comment line on `Async` mentioning `Async::all` / `await all`; no declared signature (§4.2) |
| Samples | `tests/samples` | `compile_pass` (§7) + `compile_fail` (§6) |

---

## 6. Diagnostics

| Code | Factory | Trigger |
|---|---|---|
| E0738 | `async_all_operand_not_future_array(found, span)` | `Async::all(x)` / `await all x` where `x` is not `Future<T>[]` (not an array, or wrong element type) |
| E0739 | `async_all_arity(count, span)` | `Async::all` called with the wrong number of arguments — it takes exactly one (the futures array) |

Reused: **E0729** (`T` must be handle-portable — `handle_type_not_portable("Async::all", …)`), **E0721/E0722** (an `await all` suspension in a loop / protected scope, exactly like a bare `await`), **E0510** (double-await on a stored `Future<T[]>` — the existing linear-use walker tracks any `Future<_>`-typed local/param uniformly; a joined handle needs no dedicated code).

**No "must be awaited directly" restriction.** An earlier draft of this
spec reserved a code for exactly that restriction and non-goaled
storability. The owner overrode both: `Async::all` is fully storable, and
the operand-shape check took E0738 instead (no code was ever shipped for
the old meaning, so nothing was "retired"). The arity gate carries its own
distinct E0739.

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

**`tests/samples/compile_fail/concurrency/`**
- `async_all_not_array.axle` (`await all 5`) → E0738.
- `async_all_wrong_elem.axle` (`await all` of `i32[]`) → E0738.

---

## 8. Known limitations (unchanged or new)

- **Losing exceptions leak their payload** (§2.3) — a documented, accepted
  V1 simplification, not new to this design.
- **Catching inside an `async fn` and reading a field off the caught
  value** (e.g. `e.message`) is fully supported. The catch binding is a
  body local, so `async_lowering::rewrite` promotes it to a coroutine-frame
  field and redirects every read of it to that slot; because the
  caught-exception store is synthesised by codegen *outside* the HIR body,
  the rewrite stamps the field index on `HirCatchClause.frame_field` and
  codegen's `emit_catch_handlers` stores the unwound pointer into that frame
  slot (not a per-resume entry alloca a suspension would drop). The binding
  therefore survives an `await` inside the handler. Covered by
  `compile_pass/concurrency/async_catch_reads_exception_field.axle`.
- **Handle-buffer double-consume** — if a user *also* awaits an individual
  element of the source array after passing it to `Async::all`, that
  double-consumes the element future at run time. Not statically caught
  (E0510 tracks single handles, not array elements) — same non-goal the
  original draft carried.

---

## 9. See also
- [`../sema/transforms/array-spread-concat.md`](../sema/transforms/array-spread-concat.md)
  — Phase A, the `Future<T>[]` buffer substrate.
- [`async-world.md`](async-world.md) — the async execution model, `TaskEntry::Coro`,
  the scheduler's post-resume exception capture.
- [`../sema/transforms/async-exceptions.md`](../sema/transforms/async-exceptions.md)
  — the in-`try` inline-drive cost model `axle_join_drive_and_collect` mirrors.
- [`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md) —
  `CoroCreate` / `await_op`, the machinery `join_create` reuses.
- [`../errors/catalogue.md`](../errors/catalogue.md) — E0738.
