# `range_check` + `double_await` — E0510 + E0517 / E0518 iterable shape

**What this page covers.** Two shape checks that run on the blocking-check
table. `range_check` decides whether a `for … of` iterable is something codegen
can count through. `double_await` decides whether a `Future` handle is consumed
at most once. Both reject at sema, with the span of the offending expression,
a program that codegen would otherwise fail on with a spanless error.

## `range_check.rs` — E0517 / E0518 for-of / for-in iterable

The check is `crates/2-sema/axle_sema/src/hir_checks/flow/range_check.rs`.
`check_for_of_iterable` enforces two facts about a `for x of <expr>` /
`for x in <expr>` iterable, both with the iterable's own span:

- **E0517** — the iterable's HIR type is not `Range<T>`. Standalone
  `a..b` / `a..=b` expressions DO lower (to a
  `{ T start, T end, i1 inclusive }` struct value via
  `axle_codegen::hir_codegen::expr::range_value::range_binary`), so the only remaining
  sema-time gate is the iterable shape. An **array** never reaches this
  check: `hir_builder::stmt::loops::for_of_array` desugars
  `for (v of arr)` into `for (__for_index of 0..arr.length) { let v =
  arr[__for_index]; … }` during lowering, so what the checker sees is
  already a `Range`.
- **E0518** — the iterable *is* a `Range<T>` but the element `T` is not an
  integer (e.g. a floating-point range `0.0..2.0`). The induction steps by
  1 and is carried in an integer register, so a non-integer range element
  has no valid lowering. Rejecting here turns what would be a codegen
  `into_int_value` panic into a pointed diagnostic.

```axle
for (i of 0..10) { ... }         // OK: iterable is Range<i32>
for (v of arr) { ... }           // OK: desugared to the counted loop above
for (x of list) { ... }          // E0517: neither a Range<T> nor an array
for (f of 0.0..2.0) { ... }      // E0518: Range element is not an integer
```

The iterator protocol for arbitrary iterables (collections, strings, …)
is not implemented, so what reaches codegen is a range — either written as
one, or desugared into one from an array. Rejecting the rest at sema time
gives the user a pointed diagnostic with the iterable's span instead of a
spanless `CodegenError::Unsupported`.

The array desugar is gated on the type *saying* array
([`HirType::peel_array`]), which is narrower than "indexable" and
deliberately so: a local declared `T[]` and initialised from
`malloc<T>(n)` types as `T*`, the same type a single heap `T` has, so
accepting it would also accept `for (x of obj)` over one object. While
the type cannot tell the two apart, the `malloc` form keeps its E0517.

## `double_await` — E0510

Linear-use analysis on `Future<T>` handles: a handle is a one-shot
consumable and may be consumed **once**. There are **two consuming forms**,
and both drain the handle through the same runtime door (`axle_await`):
`await f`, which lowers to one `HirExprKind::Await` node
(`crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/concurrency.rs`),
and `f.timeout(ms)`, which lowers to `HirExprKind::AwaitTimeout` and
reaches `axle_await` on its settle path, cancelling the handle
(`axle_coro_cancel`) when the deadline expires — for a stackful task that
stops waiting on it while it runs on. The other handle verbs
**peek** and consume nothing: `t.isAlive()` mints
`HirExprKind::HandleIsAlive`, and the async-lowering re-entry guard mints
`HirExprKind::HandleIsDone` — both answer from the task table without
draining the entry. `calls/intrinsics/task_methods.rs` mints the `isAlive()` peek and
rejects `join` on a future (E0719). A second consumption — either form —
on the same binding reads the slot the runtime already drained (undefined
behaviour), so the check rejects it statically.

```axle
async fn fetch() : i32 {
    await Async::sleep(1);
    return 1;
}

fn main() : i32 {
    let f : Future<i32> = fetch();     // async-fn call → Future<i32>
    let a = await f;                 // OK: first consumption
    let b = await f;                 // E0510: handle already consumed
    return a + b;
}
```

A *different* error, E0719, is the wrong consumption **verb**: `await` on
a `Thread` handle (which is consumed by blocking `.join()`) and `.join()`
on a `Future<T>` (which has no such verb) are both E0719 — caught on the
verb itself, before this check.

A third consuming form drains many handles at once: `Async::all(fs)` /
`await all fs` (`HirExprKind::JoinCreate`) drains every element of `fs` when
it mints the join — each element of an array literal, or every element of an
array binding.

### What the walk names

`hir_checks/concurrency/double_await.rs` runs the shared walk
`hir_analyses/shared/handle_flow/` over every user function. The mechanism is
shared because three readers ask it a question: this check (E0510), `async_check`
(E0769, through `handles_unread_at_exit`) and drop-insertion (the cancel of an
abandoned handle). Its four parts: `handles` (which bindings are tracked),
`flow` (the per-path state), `walk` (the `HirVisit` walker) and `summary` (what
a callee drains).

- **Bindings.** Every `Local` / `Param` typed `Future<T>`, or an array of
  them. A copy (`let g = f;`, `g = f;`) names the same handle as its source:
  the flow records `g` as a copy of `f`'s owner, so `await f; await g;` is
  E0510. Writing a binding a fresh value hands its old handle to the bindings
  that copied it.
- **Elements.** `fs[c]` at a constant index is its own slot; `await all fs`
  drains the whole array, after which any element — constant index or not —
  is drained; `fs[i]` at a run-time index is refused only once the whole
  array is. Writing `fs[c] = …` refills that slot.
- **Calls.** `summary::param_consumption` reads, for every non-`async`
  function, which parameters its own body drains on **every normal return**
  (a parameter the body rebinds is never claimed). A call to such a free
  function drains the handle passed in that position — outside any `try`
  only, since a callee raising inside one may be caught before it drained it.
  One level deep: a function that only passes its parameter on is not
  summarised, and the cost is a missed report, never a false one. An `async
  fn` is not summarised: its body drains the parameter when the machine is
  driven, a point the caller's walk does not place.

A handle reached through a field, a call result or a collection is named by
no binding; consuming it twice is left to the runtime, which raises
`IllegalStateException` at the second.

> **Unverified:** the exact runtime message text (*await: unknown or already-consumed handle*) was not re-read; only the exception class was confirmed in `crates/4-runtime/axle_runtime/src/concurrency/carrier/drive.rs`.

### Flow sensitivity

The verdict is **must**: the state at a point holds the slots drained on
**every** path reaching it, and E0510 fires only on a slot already in it.
Each arm of an `if` / `match` / ternary — and the right side of `&&` / `||` /
`??`, which runs on one path only — starts from the state before it, and the
join keeps what every arm drained, so `if c { await x } else { await x }` is
clean. A consumption reached on some paths only (`if c { await x; } await
x;`) is not refused: the paths may be correlated (`if c … if !c …`), which
the walk cannot see, and the runtime raises at the second.

A path that leaves — `return`, `throw`, `break`, `continue` — contributes
nothing to the join after its branch (`None` in `flow` is the unreached
point, the identity of the join): after `if c { return; } else { await x; }`
every continuing path drained `x`. A `break`'s state joins the loop's exit, a
`continue`'s the back edge; a `catch` starts from the state before its `try`.

A loop walks its body twice, the second time from the state its back edge
carries (the fall-through end joined with every `continue`), so a handle
drained on one iteration and consumed again on the next fires E0510 — in the
body, the condition, or a `for`'s `update`, all of which run every
iteration; a `for`'s `init` runs once, before. A body that always `break`s
has no back edge and no second iteration. The state after the loop joins the
paths leaving it: the condition failing (on entry, too — a `while` may run
zero times), and every `break`. The statement / expression matches are
enumerated with no wildcard, so a new loop or branch form cannot reach the
walker as straight-line code.

What the second pass must not do is read a **re-declaration** as a repeat:
the handle `let t : Future<i32> = spawn work(i)` names on the second
iteration is a new one, so a `VariableDecl` (and each `for … of` element
binding) clears its slot. A first declaration clears nothing, so the rule
cannot mask a genuine second `await` on a handle declared outside the body.

Samples: [`tests/samples/compile_pass/concurrency/loop_body_declares_fresh_future.axle`](../../../../tests/samples/compile_pass/concurrency/loop_body_declares_fresh_future.axle)
is the shape the rule admits, and
[`tests/samples/compile_fail/concurrency/loop_awaits_handle_declared_outside.axle`](../../../../tests/samples/compile_fail/concurrency/loop_awaits_handle_declared_outside.axle)
is the one it still refuses.
[`tests/samples/compile_pass/concurrency/await_once_per_handle_in_loops.axle`](../../../../tests/samples/compile_pass/concurrency/await_once_per_handle_in_loops.axle)
holds the `break` and the `for … of` element. The copy, the draining call,
the element and the join are refused by
`tests/samples/compile_fail/concurrency/double_await_through_a_copy.axle`,
`tests/samples/compile_fail/concurrency/double_await_after_a_draining_call.axle`,
`tests/samples/compile_fail/concurrency/double_await_of_an_array_element.axle`
and `tests/samples/compile_fail/concurrency/await_all_twice.axle`.

## See also

- [`../../errors/catalogue.md`](../../errors/catalogue.md) — E0510 detailed
- [`../../codegen/lowering/concurrency.md`](../../codegen/lowering/concurrency.md) — how codegen lowers `await`
- [`../transforms/async-lowering.md`](../transforms/async-lowering.md) — the
  sibling `async_check` structural gates (E0721–E0723, E0725–E0726; E0724 is
  retired) that run right after `double_await`, before the async-lowering
  transform rewrites the bodies

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A handle reached through a field, a call result or a collection | not named by any binding, so a second consumption is left to the runtime's `IllegalStateException` | `hir_analyses/shared/handle_flow/handles.rs`, tracking field and element places |
| A consumption reached on some paths only (`if c { await x; } await x;`) | not refused: the walk cannot see that the paths are correlated | `hir_analyses/shared/handle_flow/flow.rs` (a may-state beside the must-state) |
| A callee that only passes its parameter on | not summarised one level deeper; a missed report, never a false one | `hir_analyses/shared/handle_flow/summary.rs` (`param_consumption`) |
| An `async fn` parameter | not summarised: its body drains the handle when the machine is driven, a point the caller's walk does not place | `summary.rs`, reading the coroutine's drain point |
