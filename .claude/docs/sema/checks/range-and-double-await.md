# `range_check` + `double_await` — E0510 + E0517 non-`Range<T>` iterables

## `range_check.rs` — E0517 non-`Range<T>` for-of / for-in iterable

Rejects a `for x of <expr>` / `for x in <expr>` whose iterable's HIR type
is not `Range<T>`. Standalone `a..b` / `a..=b` expressions DO lower (to a
`{ T start, T end, i1 inclusive }` struct value via
`axle_codegen::hir_codegen::stubs::range_binary`), so the only remaining
sema-time gate is the iterable shape.

```axle
for (i of 0..10) { ... }         // OK: iterable is Range<i32>
for (x of items) { ... }         // E0517: iterable is not a Range<T>
```

The iterator protocol for arbitrary iterables (collections, strings, …)
is not implemented yet, so until it ships only `for x of (lo..hi)` and
`for x of <range-typed binding>` are accepted. Rejecting at sema time
gives the user a pointed diagnostic with the iterable's span instead of a
spanless `CodegenError::Unsupported`.

## `double_await.rs` — E0510

Linear-use analysis on `Future<T>` / `AsyncFuture<T>` handles: a future
can only be `await`-ed **once** (the runtime drains the slot on the first
`await`).

```axle
let f = spawn fn();
let a = await f;                 // OK: first await
let b = await f;                 // E0510: Future already awaited
```

The walker pre-indexes every `Future`- / `AsyncFuture`-typed `Local` /
`Param` (keyed by a `FutureKey::{Local, Param}`) and rides `HirVisit`,
recording each awaited binding in a set; a second `HirExprKind::Await` on
the same binding emits E0510.

### Limits

- Not branch-aware today — an `await` consumed "for the rest of the
  function" rather than per-branch, so an `await` in `if` + another in
  `else` is rejected even if only one executes. Workaround: bind to an
  intermediate local or restructure.

## See also

- [`../../errors/catalogue.md`](../../errors/catalogue.md) — E0510 detailed
- [`../../codegen/lowering/concurrency.md`](../../codegen/lowering/concurrency.md) — how codegen lowers `await`
