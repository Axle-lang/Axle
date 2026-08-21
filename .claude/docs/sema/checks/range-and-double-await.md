# `range_check` + `double_await` — E0510 + E0517 / E0518 iterable shape

## `range_check.rs` — E0517 / E0518 for-of / for-in iterable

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
accepting it would also accept `for (x of obj)` over one object. That
ambiguity is ledger `§22.1`; until it is closed, the `malloc` form keeps
its E0517.

## `double_await.rs` — E0510

Linear-use analysis on `Task<T>` / `Future<T>` handles: a handle is a
one-shot consumable and may be consumed **once** (the runtime drains the
slot on the first consumption; a second read goes through a freed promise
— undefined behaviour). The two worlds spell the consumption differently
but share one rule: `.join()` on a `Task<T>` lowers to the **same**
`HirExprKind::Await` node as `await` on a `Future<T>`
(`hir_builder::…::task_methods`), so a single check covers both
double-await and double-join.

```axle
async fn fetch() : i32 {
    await Async::sleep(1);
    return 1;
}

fn main() : i32 {
    let f : Future<i32> = fetch();   // async-fn call → Future<i32>
    let a = await f;                 // OK: first consumption
    let b = await f;                 // E0510: handle already consumed
    return a + b;
}
```

The identical rule rejects a double `.join()` on a `Task<T>`. Mixing the
verbs across worlds (`await` on a `Task<T>`, `.join()` on a `Future<T>`)
is a *different* error, E0719 — caught before this check, on the wrong
verb itself.

The walker pre-indexes every `Task`- / `Future`-typed `Local` / `Param`
(keyed by a `TaskKey::{Local, Param}`) and rides `HirVisit`, recording
each consumed binding in a set; a second `HirExprKind::Await` on a binding
already in the set emits E0510.

### Flow sensitivity

The analysis is **branch-aware**: the `awaited` set holds the bindings
consumed on **every** control-flow path reaching the current point. Each
arm of an `if` / `match` / `ternary` starts from the pre-branch snapshot and
the join keeps only the bindings consumed on all arms, so
`if c { await x } else { await x }` is clean — `x` is consumed on exactly
one path at runtime. E0510 fires when a binding is consumed a second time
on a path where it was already consumed (a repeat in a loop body, or a
re-consume after a consume that dominates it).

A loop replays its body once over the same `awaited` state, so a handle
awaited on the first iteration reads as already-consumed on the second and
fires E0510. The C-style `for` is handled position by position: its `init`
runs exactly once and is visited before the loop, its `condition` once, then
its **`body` and `update` replay together twice** — because both run on every
iteration. So an `update` that consumes a handle (an `update` like `t.join()`)
is re-observed as already-consumed on iteration 2 exactly as a `body` consume
would be. The statement / expression matches are enumerated with no wildcard, so
a new loop form cannot reach the walker without a body replay (which would miss
the second-iteration double-await).

## See also

- [`../../errors/catalogue.md`](../../errors/catalogue.md) — E0510 detailed
- [`../../codegen/lowering/concurrency.md`](../../codegen/lowering/concurrency.md) — how codegen lowers `await`
- [`../transforms/async-lowering.md`](../transforms/async-lowering.md) — the
  sibling `async_check` structural gates (E0721–E0723, E0725–E0726; E0724 is
  retired) that run right after `double_await`, before the async-lowering
  transform rewrites the bodies
