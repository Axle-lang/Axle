# `unsupported_features` — E0700 to E0705

Rejects HIR shapes codegen can't (yet) lower, with a span. Without this check, codegen would surface a spanless `CodegenError::Unsupported`.

## Codes

| Code | Trigger | Status |
|---|---|---|
| E0700 | Lambda expression | SPEC ONLY |
| E0701 | Async block expression | SPEC ONLY |
| E0702 | (reserved) | gap |
| E0703 | Try-with-resources | SPEC partial |
| E0704 | Top-level non-const global | SPEC ONLY |
| E0705 | Nested type declaration | SPEC ONLY |

## Why a dedicated check rather than let codegen raise

Codegen's `CodegenError::Unsupported { feature: "lambda" }` doesn't carry a span. The user sees "lambda: not supported" without knowing where.

`unsupported_features` walks the HIR and emits `SemanticError::unsupported_feature(span, kind)` with an actionable message and the exact span.

## When a code transitions from SPEC ONLY to shipped

1. Feature shipped (sema lowering + codegen lowering)
2. The check removes the corresponding variant
3. The remote `CodegenError::Unsupported` is also removed (or stays as `internal_err` if reachable via sema bug)

## See also

- [`../../errors/catalogue.md`](../../errors/catalogue.md) — E0700-E0705 detail
- [`../../errors/README.md`](../../errors/README.md) — code-add discipline
