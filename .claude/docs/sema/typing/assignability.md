# Assignability — coercion + numeric promotion

`crates/2-sema/axle_sema/src/assignability/` — rules for deciding whether `T` is assignable to `U`, and what coercion to apply.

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

No implicit `float → int` — in **every** context (including the loose
ones below). The conversion is lossy and its rounding / out-of-range
behaviour must be named, exactly as the surface `as` cast requires
(`type_ops::cast` emits `float_to_int_cast_forbidden`). The implicit
path emits the sibling `implicit_float_to_int_forbidden` at the call /
return / coercion boundary, so `g(3.9)` into an `i32` param and
`return 3.9;` from an `i32` function are rejected just like
`3.9 as i32`. `numeric_assignable` (`rules.rs`) refuses the
`(float, int)` pair before any context-specific rule runs.

**The int-narrowing / float→int asymmetry is intentional.** An `int → int`
narrowing is legal through an explicit `as` (`i64 as i32`, a
`CastKind::IntTruncation`); a `float → int` conversion is refused *even with*
an explicit `as` in user code (only stdlib may write it, lowered as saturating
`fptosi.sat`). Integer truncation is total and defined — it drops the high
bits — whereas float→int rounding / out-of-range behaviour is not, so it must
be named through `Math::round` / `truncToInt` / … rather than spelled `as`.

In `VariableInit` context the rule is the strict width ordering above
(`numeric_rank(from) <= numeric_rank(to)`, with `f32 → f64` the only
cross-float widening). Every other context (`Return`, `CallArgument`,
comparison, ternary, match-arm) accepts any **lossless** numeric ↔
numeric pair (int widening, `int → float`, `f32 → f64`; `float → int`
excluded as above) and lets codegen reconcile the representation.

### Nullable
- `T → T | null`: allowed (wraps in `Nullable<T>`)
- `T | null → T`: requires a check (`x != null` flow narrowing — see [`nullable-narrowing.md`](nullable-narrowing.md))
- `null → T | null`: allowed

### Heap variants
- `HeapOwned<T>` vs `HeapShared<T>` vs `Borrow<T>` vs `ArenaRef<T>`: all addressable as `T` behind a pointer, but assignment between them carries strict ownership rules. See [`../../memory/ownership/keywords.md`](../../memory/ownership/keywords.md).
- `HeapOwned<i8> → i8[]` (`rules.rs::pointer_wrapper_compatible`): a heap **byte** buffer (`malloc<i8>(n)` is typed `HeapOwned<i8>`) flows into an `i8[]` slot in every pointer-peeling context (call argument / return / variable init) — both carry the same heap data pointer. This rule is **restricted to `i8`** so a non-byte single-object pointer (`new Cls()`) can't reach an array **argument / return** slot, where it would be indexed past the one instance. It is what lets the safe byte→string bridges (`std::text::bytesToString` / `bufferAddr`) take an `i8[]` from a malloc'd buffer without a raw cast at the call site.
- `HeapOwned<T> → T[]` in **`VariableInit` only** (`rules.rs::array_compatible_for_init`): the heap-array constructor `T[N]` / `T[N](v)` is typed `HeapOwned<T>`, so a `let arr : T[N] = T[N](v)` binding promotes to the heap form — for any `T`. (Because of this `VariableInit`-only rule a single `new Cls()` still type-checks into `let arr : Cls[] = new Cls()`; that is a pre-existing imprecision, distinct from the `i8`-only argument rule above.)

### Dynamic-array decay (`as ptr`)
- The only cast off a dynamic array is `array → ptr` (a `Reinterpret` to the buffer's user-data pointer), and it is always **`unsafe`-gated** (E0707 outside `unsafe`). `array → array` (`i8[] as i32[]`, an element-stride reinterpret) and `array → i64` are rejected — `is_reinterpretable_ptr` deliberately excludes arrays so the bounds check can't be silently defeated. (`expr::coerce::type_ops::classify_cast`.)
- The `unsafe` reinterpret gate in `type_ops::cast` keys specifically on the raw `HirType::Ptr` shape: it fires whenever the cast's source **or** target is a `Ptr`, so `ptr ↔ ptr`, `ptr ↔ i64`, and `array → ptr` all require `unsafe`, while managed `T*` (`HeapOwned` / `Shared`) and class up/downcasts carry no `Ptr` and stay safe. A reinterpret bridging a `Nullable<T>` to another pointer shape sidesteps this `Ptr`-keyed gate — a tracked open item in `remaining.md`.

### Class hierarchy
- `Subclass → Superclass`: allowed (upcast)
- `Superclass → Subclass`: requires explicit `as Subclass` (downcast, runtime check via RTTI — not wired today)
- Traits: `Concrete → Trait` allowed if `: Trait` declared

### Generic instantiation
- `ArrayList<i32>` vs `ArrayList<i64>`: different `TypeId`, not assignable (invariance)
- `ArrayList<MyClass>` vs `ArrayList<i32>`: different `TypeId`, not assignable (invariance). Each concrete type-argument tuple monomorphises to its own cached instance (keyed on the argument tuple), so a user class never collapses to a shared dimension — the old `_i64` dimension-erasure model is gone (see [`../lowering/stdlib-class-synthesis.md`](../lowering/stdlib-class-synthesis.md)).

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
promotion result; codegen's `expr::numeric::coerce_numeric` emits
`sext` / `zext` / `fpext` / `trunc` (and the float `sitofp` /
`fptrunc` cases) based solely on `unified_ty` vs the operand type,
never re-deriving the common type at emit time (CONV-001). It is a
pure transcriber of the sema decision — its tolerant pass-throughs
(a `null` / pointer value sitting in a numeric slot, a SIMD `Vec`
operand whose lanes already match, an `i1` widened with `zext` not
`sext`) carry no decision of their own.

## See also

- [`nullable-narrowing.md`](nullable-narrowing.md) — flow tracking for `T | null`
- [`bounds-analysis.md`](bounds-analysis.md) — ranges for checks
- [`../../memory/ownership/keywords.md`](../../memory/ownership/keywords.md) — ownership rules on heap variants
