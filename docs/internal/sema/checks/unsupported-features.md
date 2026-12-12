# `unsupported_features` — E0700 / E0701 / E0705 + spawn E0710–E0713

**What this page covers.** The rule in `hir_checks/unsupported_features.rs`
that rejects, with a span, the HIR shapes codegen cannot lower yet. The parser
accepts these shapes and type checking passes them, so without this check the
first refusal would come from codegen as a spanless `CodegenError::Unsupported`.
The rule is a compile-time gate: a program that uses one of these shapes stops
at sema and never reaches LLVM.

## Codes emitted by sema

| Code | Trigger |
|---|---|
| E0700 | A lambda outside the closure lowering — `async (params) => body`, one referencing `self`, or a nested capturing closure (this check sees the async shape only; the other two are refused at lowering) |
| E0701 | `async { … }` block at expression position (`HirExprKind::AsyncBlock`) |
| E0792 | A function with a `mut` struct parameter named as a function value (`apply(bump, a)`): the parameter takes the caller's struct by address and a call through a value passes every argument by value (`check_function_value`) |
| E0705 | Nested type declaration (`class` / `struct` / `trait` / `enum` / type alias in a fn body). Raised by the lowering (`hir_builder/stmt/nested.rs`) with the statement's span; this walk is the backstop for a `NestedItemRef::Type` marker, which no lowering builds |

### `spawn` target classification (E0710–E0713)

The same walk inspects every `spawn <expr>` and fires the matching code
at the spawn-site span when codegen could not lower the target:

| Code | Trigger |
|---|---|
| E0710 | `spawn` of a `#[axle_native]` function |
| E0711 | `spawn` of a method on a stdlib handle class |
| E0712 | `spawn new T(...)` where `T` is a stdlib handle class |
| E0713 | `spawn` target is not a direct function / method call or `new ClassName(...)` (constructor / builtin / vector-builtin / lambda / import targets) |

## Codegen-only leak markers

Two HIR shapes are intentionally **not** rejected by this check:

- **`HirExprKind::Global`** — sema accepts top-level `let x = …` and reads from function bodies. The shape is well-formed, and codegen lowers it as a load (`axle_codegen_lowering/src/expr/leaves/globals.rs`, `load_global`), so it is not a leak.
- **`HirCallTarget::Import`** — needs no arm, because lowering builds none. A `use` leaf that resolves to nothing callable is not an opaque link-time import: calling such a name is **E0002** at the call site (`calls::path::free_function`). The HIR variant stands as the shape of an unresolved import; codegen answers any that arrives with `call_target_not_implemented` (`axle_codegen_lowering/src/expr/calls.rs`), a user-facing `Unsupported` error rather than an internal marker. A `std`-rooted path is refused earlier, at the `use` line ([E0756](../../errors/codes/types-and-members.md#stdlib-import-paths-e0756)).

Only the rejected shapes carry leak markers. `LAMBDA_LEAKED_PAST_SEMA`,
`ASYNC_BLOCK_LEAKED_PAST_SEMA` and the `SPAWN_*` / `SUPER_*` markers in
`crates/3-codegen/axle_codegen_lowering/src/error/msg/gate_violations.rs` surface through
`CodegenError::Internal` at their codegen sites.

The `E0702` slot is reserved with no `ErrorCode` variant (see the catalogue),
and this check does not mint it.

## Why a dedicated check rather than let codegen raise

Codegen's `CodegenError::Unsupported { feature: "lambda" }` doesn't carry a span. The user sees "lambda: not supported" without knowing where.

`unsupported_features` walks the HIR and emits a typed diagnostic per shape (for example `async_block_not_implemented`, `nested_type_not_implemented`, `spawn_target_not_direct`), each with an actionable message and the exact span. The messages live in `crates/2-sema/axle_sema_core/src/error/msg/unsupported.rs`.

## When a code transitions from SPEC ONLY to shipped

A rejected shape leaves this table in one order, and the order is what keeps
the program from compiling into a half-lowered binary:

1. The feature lands in sema lowering and in codegen lowering.
2. This check stops rejecting its variant.
3. The `CodegenError::Unsupported` arm for it is removed, or kept as an `internal_err` when only a sema bug could reach it.

## See also

- [`../../errors/catalogue.md`](../../errors/catalogue.md) — E0700-E0713 detail
- [`../../errors/README.md`](../../errors/README.md) — code-add discipline

## Limits / Uncabled

Every shape below is refused by design today; each row names where lowering would plug in once the feature ships.

| Item | State | Where it would plug in |
|---|---|---|
| `async (params) => body` lambdas, lambdas referencing `self`, nested capturing closures (E0700) | rejected; no lowering | the closure lowering in `hir_builder` and `hir_passes/concurrency/async_lowering` |
| `async { … }` block at expression position (E0701) | rejected; no lowering | an `AsyncBlock` lowering beside `hir_builder`'s async-fn path |
| Nested `class` / `struct` / `trait` / `enum` / type alias inside a function body (E0705) | rejected; no lowering | `hir_builder/stmt` declaration handling |
| `spawn` of a method on a stdlib handle class, or `spawn new T(...)` for a stdlib handle (E0711, E0712) | rejected; no spawn thunk | the spawn thunk in `axle_codegen_lowering/src/concurrency/spawn.rs` |
| `HirCallTarget::Import` reaching a call site | no sema stage produces it; codegen answers `call_target_not_implemented` | the defensive arm in `axle_codegen_lowering/src/expr/calls.rs` |
