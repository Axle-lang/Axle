# `unsupported_features` — E0700 / E0701 / E0703 / E0704 / E0705

Rejects HIR shapes codegen can't (yet) lower, with a span. Without
this check, codegen would surface a spanless
`CodegenError::Unsupported`.

## Codes emitted by sema

| Code | Trigger |
|---|---|
| E0700 | Lambda / closure expression |
| E0701 | `async { … }` block at expression position |
| E0703 | `try (resource) { … }` (try-with-resources) |
| E0704 | `unset(x)` |
| E0705 | Nested type declaration (`class` / `struct` / … in fn body) |

## Codegen-only leak markers (E0702, E0706)

Two HIR shapes are intentionally **not** rejected by sema:

- **`HirExprKind::Global`** — sema accepts top-level `let x = …` and reads from function bodies. The shape is well-formed and consumed by escape / ownership before codegen runs. If codegen still sees it, that is a codegen regression, not a user error.
- **`HirCallTarget::Import`** — opaque link-time imports (`use std::foo::bar` for an unresolved `bar`) deliberately stay as `Import(_)` so the "use-then-link" workflow keeps working.

If either reaches codegen, the corresponding `GLOBAL_LEAKED_PAST_SEMA` / `IMPORT_CALL_LEAKED_PAST_SEMA` marker in `axle_codegen::error::msg::invariants` fires through `CodegenError::Internal`. Those messages reference slots E0706 / E0702 for symmetry, but neither slot is allocated in `axle_sema::error::code::ErrorCode` — the codes are codegen-side mnemonics only.

## Why a dedicated check rather than let codegen raise

Codegen's `CodegenError::Unsupported { feature: "lambda" }` doesn't carry a span. The user sees "lambda: not supported" without knowing where.

`unsupported_features` walks the HIR and emits `SemanticError::unsupported_feature(span, kind)` with an actionable message and the exact span.

## When a code transitions from SPEC ONLY to shipped

1. Feature shipped (sema lowering + codegen lowering)
2. The check removes the corresponding variant
3. The remote `CodegenError::Unsupported` is also removed (or stays as `internal_err` if reachable via sema bug)

## See also

- [`../../errors/catalogue.md`](../../errors/catalogue.md) — E0700-E0706 detail
- [`../../errors/README.md`](../../errors/README.md) — code-add discipline
