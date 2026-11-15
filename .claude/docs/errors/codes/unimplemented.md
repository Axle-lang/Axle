# Unimplemented language features and the unsafe gate

Surface the parser accepts and sema rejects. Each code names a reserved shape and
the gap that blocks it. E0707 and E0708 are enforced safety gates rather than gaps:
they confine the unchecked surface to `unsafe` blocks.

## Unimplemented language features (E0700-E0709)

These are sema-side rejections with a precise span, for shapes the parser accepts
but codegen does not lower. Each row names the factory that mints it, the check
that raises it and a sample that holds it.

| Code | Trigger | Status | Emitted by | Sample |
|---|---|---|---|---|
| E0700 | A lambda that is `async`, references `self`, or is itself a nested capturing closure: the one lambda shape still rejected outright. A non-async lambda otherwise lowers: a non-capturing one hoists to a plain function (`HirExprKind::FnValue`), and one capturing only by-value scalars or `Shared<T>` hoists to a closure (`HirExprKind::Closure` + `EnvCapture`). The capture-shape rejections on that path are E0731, E0733 and E0734. | PARTIAL (async lambda unlowered) | `error/msg/unsupported.rs` (`lambda_not_implemented`), `hir_checks/unsupported_features.rs` | `compile_fail/functions/closure_capture_self.axle` |
| E0701 | `async { … }` block at expression position. `spawn fn(...)` and awaiting the `Future<T>` it mints are supported. | LIVE | `error/msg/unsupported.rs` (`async_block_not_implemented`), `hir_checks/unsupported_features.rs` | `compile_fail/unsupported/async_block.axle` |
| E0792 | A function with a `mut` struct parameter, which takes the caller's value by address, named as a function value. A call through a function value knows a signature of types, not how each argument is passed. | LIVE | `error/msg/unsupported.rs` (`by_address_function_as_value`), `hir_checks/unsupported_features.rs` | `compile_fail/functions/by_address_function_as_value.axle` |
| E0704 | Not a slot. `ErrorCode` has no variant for it, and the number is not allocated. It once named an `unset(x)` placeholder; `unset` is not a keyword. | NOT A SLOT | — | — |
| E0705 | A type declaration (`class`, `exception`, `struct`, `enum`, `trait`, type alias) inside a function body, or a `use`, variable declaration or destructuring binding where a body statement cannot hold one. Only a nested `fn` is lifted to a top-level item. | LIVE | `error/msg/unsupported.rs` (`nested_type_not_implemented`, `declaration_not_allowed_here`), raised by `hir_builder/stmt/nested.rs` and `hir_builder/stmt/mod.rs` | `compile_fail/unsupported/nested_type_in_body.axle` |
| E0707 | Raw-pointer operation outside `unsafe`: a dereference of a `ptr<T>`, or an `i64 ↔ ptr<T>` cast. | ENFORCED | `error/msg/memory.rs` (`raw_ptr_op_outside_unsafe`); gates in `hir_builder/expr/access_grp/pointer_ops.rs` (deref) and `hir_builder/expr/coerce/type_ops.rs` (casts) | `compile_fail/unsafe/deref_read_outside_unsafe.axle`, `compile_fail/unsafe/cast_to_ptr_outside_unsafe.axle` |
| E0708 | `getUnchecked` / `setUnchecked`, or an unchecked word access (`getU32BEUnchecked`, …), outside `unsafe`. | ENFORCED | `error/msg/memory.rs`; `hir_builder/expr/dispatch/calls/intrinsics/unchecked_index.rs` | `compile_fail/unsafe/unchecked_index_outside_unsafe.axle`, `compile_fail/unsafe/word_access_unchecked_outside_unsafe.axle` |
| E0709 | A trait-typed field (`source : Trait`, including the `own` and `shared` spellings) whose trait has a genuine class implementer. The field storage lowers to a plain object pointer, but the ownership qualifier is dropped in lowering, so a class object stored there would leak. A boxed value field (a primitive, a `struct` or an `enum` coerced into the trait) is memory-safe and compiles. The non-field positions are released: a trait-typed local, return value and `own` parameter take `DropTraitObject`, and a local `dyn Trait[]` is walked per slot. | ENFORCED | `hir_checks/traits/trait_field_gate.rs`, which tells a box from a class with `HirProgram::trait_box_rows` | none yet (see Limits) |

Two things are reserved at the declaration as well as at the call.

- `getUnchecked` and `setUnchecked` are intercepted by name before any user
  function is looked up. A top-level `fn` under either name is **E0003**, raised
  by `reserved_intrinsic_name` in `error/msg/name.rs`.
- The unchecked intrinsics lower to an ordinary `HirExprKind::Index` read or
  `HirLValue::Index` write. Their bounds policy is stamped `BoundsCheckPolicy::Waived`,
  so codegen emits no guard and reads the field it already reads for a checked
  `arr[i]`.

### Where the unsafe gate fires

```text
deref  p           ──▶ access_grp/pointer_ops::dereference      ──┐
cast   i64 ↔ ptr   ──▶ coerce/type_ops                          ──┤
getUnchecked(...)  ──▶ intrinsics/unchecked_index                ──┼──▶ outside unsafe { } ? E0707 / E0708
unchecked word op  ──▶ intrinsics/unchecked_index                ──┘
```

The per-function `unsafe` scope, and the adjacent array-cast rules, are consolidated
in [`../../sema/checks/unsafe-gate.md`](../../sema/checks/unsafe-gate.md).

## See also

- [`../catalogue.md`](../catalogue.md) — the master index of every code
- [`types-and-members.md`](types-and-members.md) — Types, members, and declarations
- [`ownership-and-bounds.md`](ownership-and-bounds.md) — Ownership, bounds, and iteration
- [`closures-and-arrays.md`](closures-and-arrays.md) — Closures, array spread, and join
- [`concurrency.md`](concurrency.md) — Concurrency — dispatch, verbs, and async gates
- [`simd.md`](simd.md) — SIMD — vector method dispatch and loop hints
- [`internal-and-codegen.md`](internal-and-codegen.md) — Internal invariants and codegen errors

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| E0700 for an `async` lambda | Not lowered. The shape is refused with a span. | The closure lowering in `hir_builder`, once an async lambda has an environment and a state machine to run in. |
| E0701 for `async { … }` at expression position | Not lowered. | A block-level coroutine lowering in `hir_passes::async_lowering`, reached from the expression dispatcher. |
| E0704 | No variant. The number is free to claim, but only by adding the variant first. | `error/code.rs`, with a factory and a sample. |
| E0709 has no `compile_fail` sample | The shape needs a source that declares a class implementing a trait and stores it in a trait-typed field. | A `compile_fail` sample for the trait-typed owned field. |

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| E0700 refuses a lambda that is `async` (table row and Limits row) | the parser sets `is_async: false` on every lambda, so no async lambda reaches the gate; the message and hint of `lambda_not_implemented` name only a captured `self` and a nested capturing closure | wrong | `crates/1-frontend/axle_parser/src/expressions/lambda.rs` (`finish_lambda`); `crates/2-sema/axle_sema/src/error/msg/unsupported.rs` (`lambda_not_implemented`) |
| E0700 refuses an `async` lambda | `docs/src/language/tour.md` says an async lambda is a parse error, while `.claude/docs/language/unimplemented.md` says it is gated by E0700 | contradiction | `docs/src/language/tour.md`; `.claude/docs/language/unimplemented.md` |
| E0709 has no `compile_fail` sample: `none yet` | `trait_typed_field.axle` holds this exact shape but its header expects E0513, not E0709; no sample under `tests/samples` names E0709 | miswired | `tests/samples/compile_fail/oop/trait_typed_field.axle`; `crates/2-sema/axle_sema/src/hir_checks/traits/trait_field_gate.rs` (`check`) |
| E0709 covers a trait-typed field "including the `own` and `shared` spellings" | the parser refuses an `own` / `shared` field qualifier (`ERR_FIELD_OWNERSHIP_QUALIFIER`), so those spellings never reach the gate | wrong | `crates/1-frontend/axle_parser/src/messages.rs` (`ERR_FIELD_OWNERSHIP_QUALIFIER`) |
