# `unsupported_features` — E0700 to E0706

Rejects HIR shapes codegen can't (yet) lower, with a span. Without
this check, codegen would surface a spanless
`CodegenError::Unsupported`.

## Codes

| Code | Trigger |
|---|---|
| E0700 | Lambda / closure expression |
| E0701 | `async { … }` block at expression position |
| E0702 | Unresolved `Import` call target |
| E0703 | `try (resource) { … }` (try-with-resources) |
| E0704 | `unset(x)` |
| E0705 | Nested type declaration (`class` / `struct` / … in fn body) |
| E0706 | Top-level global referenced from a function body |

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
