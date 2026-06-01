# Assignability — coercion + numeric promotion

`crates/axle_sema/src/assignability/` — rules for deciding whether `T` is assignable to `U`, and what coercion to apply.

## Coercion categories

### Identity
`T → T`: trivial, no coercion emitted.

### Numeric widening
- `i8 → i16 → i32 → i64` — sign-extended
- `f32 → f64`

Only `is_integer()` / `is_float()` types participate in implicit numeric
assignability; `bool` and `char` are **not** numeric here, so `bool → i32`
/ `char → i32` require an explicit `as` cast (handled in
`expr::coerce::type_ops`), not implicit widening.

No implicit narrowing — `i64 → i32` requires explicit `as`.

In `VariableInit` context the rule is the strict width ordering above
(`numeric_rank(from) <= numeric_rank(to)`, with `f32 → f64` the only
cross-float widening). Every other context (`Return`, `CallArgument`,
comparison, ternary, match-arm) accepts any numeric ↔ numeric pair and
lets codegen reconcile the representation.

### Nullable
- `T → T?`: allowed (wraps in `Nullable<T>`)
- `T? → T`: requires a check (`x != null` flow narrowing — see [`nullable-narrowing.md`](nullable-narrowing.md))
- `null → T?`: allowed

### Heap variants
- `HeapOwned<T>` vs `HeapShared<T>` vs `Borrow<T>` vs `ArenaRef<T>`: all addressable as `T` behind a pointer, but assignment between them carries strict ownership rules. See [`../../memory/ownership/keywords.md`](../../memory/ownership/keywords.md).

### Class hierarchy
- `Subclass → Superclass`: allowed (upcast)
- `Superclass → Subclass`: requires explicit `as Subclass` (downcast, runtime check via RTTI — not wired today)
- Interfaces: `Concrete → Interface` allowed if `implements` declared

### Generic instantiation
- `ArrayList<i32>` vs `ArrayList<i64>`: different `TypeId`, not assignable (invariance)
- `ArrayList<MyClass>` vs `ArrayList<i32>`: same `TypeId` (collapses to mono dim `i32`), assignable

## Rules dispatch

`assignability/rules.rs` holds the main dispatcher.

## Numeric promotion

When a binary operator receives two different numeric types
(`i32 + i64`), `promote_numeric(a: &HirType, b: &HirType) ->
Option<HirType>` returns the common type. Same rules as widening:
take the wider. Returns `None` when neither operand is numeric (e.g.
`bool + i32` or `string + i32` — those go through dedicated paths
such as `StringifyAndConcat`).

The resolved common type is stamped on the binary node itself —
`HirArithBinary::unified_ty` and `HirCmpBinary::unified_ty` — so
codegen reads the field directly. Sema is the sole writer of the
promotion result; codegen emits `sext` / `zext` / `fpext` / `trunc`
based solely on `unified_ty` vs the operand type, never re-deriving the
common type at emit time (CONV-001).

## See also

- [`nullable-narrowing.md`](nullable-narrowing.md) — flow tracking for `T?`
- [`bounds-analysis.md`](bounds-analysis.md) — ranges for checks
- [`../../memory/ownership/keywords.md`](../../memory/ownership/keywords.md) — ownership rules on heap variants
