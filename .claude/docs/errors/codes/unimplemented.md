# Unimplemented language features and the unsafe gate

Surface the parser accepts and sema rejects. Each code names a reserved shape and the gap that blocks it; E0707 and E0708 are enforced safety gates rather than gaps.

## Unimplemented language features (E0700-E0709)

These are sema-side rejections with a precise span for shapes the parser accepts but codegen does not lower yet.

| Code | Trigger | Status |
|---|---|---|
| E0700 | A lambda that is `async`, references `self`, or is itself a nested capturing closure — the one shape still rejected outright. A non-async lambda otherwise lowers fully: non-capturing hoists to a plain `HirFunction` (`HirExprKind::FnValue`), and one capturing only by-value scalars / `Shared<T>` hoists to a closure (`HirExprKind::Closure` + `EnvCapture`) — see E0731/E0733/E0734 for the capture-shape rejections on that accepted path. | PARTIAL (async lambda unlowered) |
| E0701 | `async { … }` block at expression position (`spawn fn(...)` and awaiting the `Future<T>` it mints are supported) | SPEC ONLY |
| E0703 | `try (resource) { … }` (try-with-resources) | SPEC ONLY |
| E0704 | Not a slot — `ErrorCode` has no variant for it; the number once named an `unset(x)` placeholder, and `unset` is not a keyword | NOT A SLOT |
| E0705 | Nested type declaration (nested `class` / `struct` / `trait` — only nested `fn` is lifted) | SPEC ONLY |
| E0707 | Raw-pointer operation outside `unsafe` — dereference of a `ptr<T>` or an `i64 ↔ ptr<T>` cast performed outside an `unsafe { … }` block | ENFORCED |
| E0708 | `getUnchecked(arr, i)` / `setUnchecked(arr, i, v)`, or an unchecked word access (`getU32BEUnchecked`, …), used outside an `unsafe { … }` block | ENFORCED |
| E0709 | A **trait-typed field** (`source : Trait`, incl. the `own` / `shared` spellings) whose trait has a genuine (non-box) **class implementer**. The field storage lowers to a plain object pointer, but the ownership qualifier is dropped in lowering (the parser collapses `own` / `shared` onto a `StructField.is_shared` bool sema never reads), so a class object stored in it would **leak** — an `own` field is never freed, a `shared` one never refcount-balanced. A **boxed value** field (a primitive / `struct` / `enum` coerced into the trait) is memory-safe (conservatively leaked) and **compiles** — only the class case is rejected, before the silent resource leak ships. Raised by `hir_checks::trait_field_gate`, gated off the LSP / stdlib paths. Told apart from a box by `HirProgram::trait_box_rows` (`box_class`). Partitioned against **E0605** (a trait with no implementor at all in a value position). Hint: hold a concrete class type, or a `Shared<SomeClass>`. | ENFORCED |

E0707 and E0708 are not unimplemented-feature placeholders: they are the
active memory-safety gates that confine the unchecked-access surface to
`unsafe` blocks (so the danger stays grep-exhaustive). E0707 is raised
by `axle_sema`'s raw-op gates in `hir_builder::expr::coerce::type_ops`
(casts) and `hir_builder::expr::access_grp` (deref read / write). E0708
is raised by `hir_builder::expr::dispatch::calls::unchecked_index` — the
two reserved intrinsic names `getUnchecked` / `setUnchecked` (reserved at
the declaration too: a top-level user `fn` under either name is E0003 in
`preregister_ids`, since the call resolves to the intrinsic ahead of any
user function) are the
bounds-guard-skipping counterpart of Rust's `slice::get_unchecked`: each
lowers to an ordinary `HirExprKind::Index` read / `HirLValue::Index`
write stamped `BoundsCheckPolicy::Elided`, so codegen needs no new path
— it reads the field it already reads for a checked `arr[i]` (CONV-001).
The full mechanism — gated operations, the per-function `unsafe` scope,
and the adjacent array-cast rules — is consolidated in
[`../../sema/checks/unsafe-gate.md`](../../sema/checks/unsafe-gate.md).

## See also

- [`../catalogue.md`](../catalogue.md) — the master index of every code
- [`types-and-members.md`](types-and-members.md) — Types, members, and declarations
- [`ownership-and-bounds.md`](ownership-and-bounds.md) — Ownership, bounds, and iteration
- [`closures-and-arrays.md`](closures-and-arrays.md) — Closures, array spread, and join
- [`concurrency.md`](concurrency.md) — Concurrency — dispatch, verbs, and async gates
- [`simd.md`](simd.md) — SIMD — vector method dispatch and loop hints
- [`internal-and-codegen.md`](internal-and-codegen.md) — Internal invariants and codegen errors
