# Error catalogue — E0xxx + W01xx

Master index of error codes. Source of truth: `axle_sema::error::code` and `axle_codegen::error`.

## Type & shape (E0001-E0019)

| Code | Trigger |
|---|---|
| E0001 | Type / return / shape mismatch (to split) |
| E0002 | Undefined name |
| E0003 | Duplicate declaration |
| E0004 | Catch subtype dispatch limitation (gated on RTTI) |
| E0005 | Checked exception not declared / not caught |
| E0006 | Wrong arity |
| E0008 | break / continue outside loop |
| E0009 | Non-bool condition |
| E0013 | Unreachable statement |
| E0014 | Undefined type / namespace |
| E0015 | Generic type arg mismatch |
| E0016 | Invalid type expression |
| E0017 | Field not in struct |
| E0018 | Method not on class |
| E0019 | Compile-time arithmetic overflow / div by zero |
| E0021 | Missing super(...) call |

## Ownership declaration (E0281-E0282)

| Code | Trigger |
|---|---|
| E0281 | `mut` parameter never mutated |
| E0282 | Refcount op coercion error |

> E0280 (`own` parameter consumed > 1 time, counter-based) was retired in favour of the branch-aware flow walker E0501. The name is preserved as a legacy alias on `ErrorCode::E0501::legacy_name()` so older diagnostics still resolve.

## SIMD & bounds (E0290-E0295)

| Code | Trigger |
|---|---|
| E0290 | Vec type outside numeric context |
| E0293 | load on insufficient-size array |
| E0294 | Index range out-of-bounds (compile-time) |
| E0295 | Bounds analysis violation |

## Ownership flow lattice (E0501-E0508)

| Code | Trigger |
|---|---|
| E0501 | Use after move |
| E0502 | Double move |
| E0503 | Move out of borrow |
| E0504 | Move out of field via mut |
| E0505 | Closure capture move conflicts with caller |
| E0506 | Inconsistent flow states at join |
| E0507 | Move from within destructor |
| E0508 | Self-reference cycle |

## Concurrency (E0509-E0510)

| Code | Trigger |
|---|---|
| E0509 | spawn with captured local borrow |
| E0510 | Double await on same Future |

## Unsupported gates (E0700-E0705)

| Code | Trigger | Status |
|---|---|---|
| E0700 | Lambda expression | SPEC ONLY |
| E0701 | Async block | SPEC ONLY |
| E0702 | (reserved) | gap |
| E0703 | Try-with-resources | SPEC partial |
| E0704 | Top-level non-const global | SPEC ONLY |
| E0705 | Nested type declaration | SPEC ONLY |

## Reserved for GPU (E0600-E0610)

Reserved range for `@gpu` kernel restrictions — **not allocated until implementation starts**. See [`../gpu/kernel-restrictions.md`](../gpu/kernel-restrictions.md).

## Warnings (W01xx)

| Code | Trigger |
|---|---|
| W0101 | Unused let binding |
| W0102 | Dead code after return |
| W0103 | Shadowing without explicit `let` |

## Implementation — adding a code

1. Allocate the slot in `axle_sema::error::code` (or `axle_codegen::error`)
2. Write the check in `crates/axle_sema/src/hir_builder/checks/`
3. Add factory `SemanticError::*` (no inline `format!`)
4. Add fixture in `tests/samples/compile_fail/`
5. Update this catalogue

## See also

- [`README.md`](README.md) — 5 non-negotiable rules
- `.claude/docs/sema/checks/`
