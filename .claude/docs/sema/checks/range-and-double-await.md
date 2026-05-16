# `range_check` + `double_await` — E0510 + range outside iterables

## `range_check.rs` — range outside iterables

Rejects `a..b` / `a..=b` expressions outside a `for-of` iterable.

```axle
let r = 0..10;                   // E0001: standalone range not yet supported
for (i of 0..10) { ... }         // OK
```

`Range<T>` as a first-class type isn't shipped yet. Tracking in [`.claude/roadmap/remaining.md`](../../../roadmap/remaining.md) §"Priority 3".

When standalone Range lands:
- `HirExprKind::RangeBinary` lowering to `StructInit` of the stdlib `Range<T>`
- For-of iterables accept the new shape

## `double_await.rs` — E0510

Linear-use analysis on `Future<T>` handles: a `Future` can only be `await`-ed **once**.

```axle
let f = spawn fn();
let a = await f;                 // OK: first await
let b = await f;                 // E0510: Future already awaited
```

The walker tracks handles by `LocalId` and checks no `HirExprKind::Await(...)` is applied twice to the same source expression.

### Limits

- Not branch-aware today — an `await` in `if` + another in `else` is rejected even if only one executes. Workaround: bind to an intermediate local or restructure.

## See also

- [`../../errors/catalogue.md`](../../errors/catalogue.md) — E0510 detailed
- [`../../codegen/lowering/concurrency.md`](../../codegen/lowering/concurrency.md) — how codegen lowers `await`
