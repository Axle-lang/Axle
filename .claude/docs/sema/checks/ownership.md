# Ownership checks — E0281 + flow lattice E0501-E0508

Details the ownership walkers in `hir_checks/ownership/`.

## Sub-modules

| Sub-module | Codes | Role |
|---|---|---|
| `mutate.rs` | E0281 | Naive counter: `mut` parameter never mutated |
| `flow/` | E0501-E0508 (E0280 alias) | Fixpoint walker on `Live/Moved` lattice |

`mutate.rs` is a simple linter; `flow/` is real flow-sensitive analysis. Double-consume of an `own` value is a flow-sensitive verdict (E0501), branch- and loop-aware. E0280 is the legacy spelling of E0501 — `axle_diagnostics::ErrorCode::E0501.legacy_name()` returns `Some("E0280")` so older diagnostics and external references still resolve.

## E0281 — `mut` parameter never mutated

```axle
fn maybeUpdate(mut x : MyClass) {
    x.field;            // E0281: 'x' is `mut` but never mutated — use borrow instead
}
```

The write counter tallies assignments / compound-assigns / inc-dec whose
root binding is the parameter — a whole-binding write (`x = ...`), a field
write (`x.field = ...`), or an element write (`x.0 = ...`). A method call
(`x.push(v)`) is **not** counted: distinguishing a mutating method from a
read-only one needs callee introspection the E0281 walker does not do. If
the write counter is 0, warn.

## Flow lattice E0501-E0508

`flow/` — fixpoint walker catching the branch- and loop-sensitive patterns a flat counter cannot:
- Use-after-move on a CFG path
- Double-move on a path
- Inconsistent states at join (one branch moves, the other doesn't)
- Move from within destructor (cycle)

The walker handles short-circuiting branch shapes (`If`, `Ternary`, `Match`, `??` / `NullCoalesce`) with a clone-and-meet pattern: the per-arm state is forked from the post-condition state, walked independently, then joined through the lattice `meet`. A consume that only happens on the rhs of `a ?? b` widens to `MaybeConsumed` past the merge instead of polluting the lhs-succeeded path. Loop bodies (`while` / `do-while` / `for` / `for-of`) converge the binding lattice by re-walking the body until the state stabilises, a bounded fixpoint (cap 8) driven by the shared L0 engine `axle_sema_kernel::dataflow::iterate_to_fixpoint` — the kernel owns the converge-until-`state == prev` loop, the `meet` stays here as policy.

The walker also descends into the bodies of `Throw`, `TryCatch`, `TryResources`, `Synchronized`, `SuperCall` and `Defer`, plus the `ArrayFill` / `ArrayCopy` statements emitted by the `array_idioms` transform — every HIR statement variant that can move or borrow a binding is covered. Scoped-block-bearing statements share the `walk_scoped_block` helper (walk the block, then forget its scope-locals), so a new scoped `HirStmtKind` cannot walk without also forgetting.

A callee parameter consumes its argument in two cases: it is declared `own<T>`, **or** it carries the `ContainerMove::Consumes` stamp — placed by the stdlib-collection reclaim rewrite (`instantiate::element_ownership::insert_reclaim_and_mark_moves`) on a move-in owned container slot (a `string` element today). Either way a later use of the argument fires E0501 (`use_after_consume`), and passing a borrowed binding fires `own_from_borrow`.

See [`../../memory/ownership/flow-lattice.md`](../../memory/ownership/flow-lattice.md) for code and algorithm detail.

## See also

- [`../../memory/ownership/keywords.md`](../../memory/ownership/keywords.md) — keywords these checks validate
- [`../../memory/ownership/flow-lattice.md`](../../memory/ownership/flow-lattice.md) — lattice + E05xx codes
- [`../../errors/catalogue.md`](../../errors/catalogue.md)
