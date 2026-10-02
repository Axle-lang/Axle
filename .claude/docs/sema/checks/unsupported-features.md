# `unsupported_features` — E0700 / E0701 / E0703 / E0705 + spawn E0710–E0713

Rejects HIR shapes codegen can't (yet) lower, with a span. Without
this check, codegen would surface a spanless
`CodegenError::Unsupported`.

## Codes emitted by sema

| Code | Trigger |
|---|---|
| E0700 | A lambda outside the closure lowering — `async (params) => body`, one referencing `self`, or a nested capturing closure (`HirExprKind::Lambda` on that shape only) |
| E0701 | `async { … }` block at expression position (`HirExprKind::AsyncBlock`) |
| E0703 | `try (resource) { … }` (try-with-resources, `HirStmtKind::TryResources`) |
| E0705 | Nested type declaration (`class` / `struct` / `trait` / `enum` / type alias in a fn body, `NestedItemRef::Type`) |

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

- **`HirExprKind::Global`** — sema accepts top-level `let x = …` and reads from function bodies. The shape is well-formed and consumed by escape / ownership before codegen runs. If codegen still sees it, that is a codegen regression, not a user error.
- **`HirCallTarget::Import`** — needs no arm, because lowering builds none. A `use` leaf that resolves to nothing callable used to become an opaque link-time import on the reading that a "use-then-link" workflow needed one; nothing did, and the shape reached codegen as `Unsupported feature: call target not yet implemented`. Calling such a name is now **E0002** at the call site (`calls::path::free_function`). The HIR variant remains as the shape of an unresolved import, and codegen's arm as a backstop, but this pipeline produces neither. A `std`-rooted path is still refused earlier, at the `use` line ([E0756](../../errors/codes/types-and-members.md#stdlib-import-paths-e0756)).

If either reaches codegen, the corresponding `GLOBAL_LEAKED_PAST_SEMA` / `IMPORT_CALL_LEAKED_PAST_SEMA` marker in `axle_codegen::error::msg::invariants` fires through `CodegenError::Internal`. The `E0702` slot is reserved in `axle_sema::error::code::ErrorCode` for a future "unresolved import" diagnostic but is **not** minted today; these leak markers are codegen-side mnemonics only.

## Why a dedicated check rather than let codegen raise

Codegen's `CodegenError::Unsupported { feature: "lambda" }` doesn't carry a span. The user sees "lambda: not supported" without knowing where.

`unsupported_features` walks the HIR and emits `SemanticError::unsupported_feature(span, kind)` with an actionable message and the exact span.

## When a code transitions from SPEC ONLY to shipped

1. Feature shipped (sema lowering + codegen lowering)
2. The check removes the corresponding variant
3. The remote `CodegenError::Unsupported` is also removed (or stays as `internal_err` if reachable via sema bug)

## See also

- [`../../errors/catalogue.md`](../../errors/catalogue.md) — E0700-E0713 detail
- [`../../errors/README.md`](../../errors/README.md) — code-add discipline
