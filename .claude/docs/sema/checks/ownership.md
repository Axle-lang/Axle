# Ownership checks — E0280 / E0281 + flow lattice E0501-E0508

Details the ownership walkers in `hir_builder/checks/ownership/`.

## Three sub-modules

| Sub-module | Code | Role |
|---|---|---|
| `consume.rs` | E0280 | Naive counter: `own<T>` parameter referenced > 1 time |
| `mutate.rs` | E0281 | Naive counter: `mut<T>` parameter never mutated |
| `flow/` | E0501-E0508 | Fixpoint walker on `Live/Moved` lattice |

The first two are simple linters; the third is real flow analysis.

## E0280 — `own<T>` consumed more than once

```axle
fn process(own<MyClass> x) {
    x.field;
    x.other;            // E0280: 'x' is own<T>, second use rejected
}
```

Counter on `HirExprKind::Param(id)` + `HirLValue::Param(id)`. Trivial.

## E0281 — `mut<T>` never mutated

```axle
fn maybeUpdate(mut<MyClass> x) {
    x.field;            // E0281: 'x' is mut<T> but never mutated — use borrow instead
}
```

If the write counter (`x.field = ...`, `x.method_that_mutates()`) is 0, warn.

## Flow lattice E0501-E0508

`flow/` — fixpoint walker catching patterns the counters miss:
- Use-after-move on a CFG path
- Double-move on a path
- Inconsistent states at join (one branch moves, the other doesn't)
- Move from within destructor (cycle)

See [`../../memory/ownership/flow-lattice.md`](../../memory/ownership/flow-lattice.md) for code and algorithm detail.

## See also

- [`../../memory/ownership/keywords.md`](../../memory/ownership/keywords.md) — keywords these checks validate
- [`../../memory/ownership/flow-lattice.md`](../../memory/ownership/flow-lattice.md) — lattice + E05xx codes
- [`../../errors/catalogue.md`](../../errors/catalogue.md)
