# Arithmetic folds — const_fold + peephole + strength_reduce + abs_idiom

Four complementary passes reducing arithmetic expressions. Const_fold + peephole + abs_idiom are pre-check; strength_reduce is post-check.

## `const_fold`

`transforms/const_fold.rs` — folds pure literal expressions.

```
2 + 3        → 5
!true        → false
"a" + "b"    → "ab"
```

Doesn't touch expressions with a single non-literal operand.

## `peephole`

`transforms/peephole.rs` — 14 expression rewriting patterns.

| Pattern | Rewrite |
|---|---|
| `x + 0` / `x - 0` | `x` |
| `x * 1` / `1 * x` | `x` |
| `x * 0` / `0 * x` | `0` |
| `x / 1` | `x` |
| `x | 0` / `x ^ 0` | `x` |
| `x & 0` | `0` |
| `x & x` / `x | x` | `x` |
| `x ^ x` | `0` |
| `x << 0` / `x >> 0` | `x` |
| `x == x` / `x != x` | `true` / `false` (purity-gated) |
| `!!b` | `b` |

The purity check for `x == x` refuses if `x` can throw or side-effect.

## `abs_idiom`

`transforms/abs_idiom.rs` — statement-level pattern:
```
if (x < 0) { x = -x; }   →   x = abs(x);
```

## `strength_reduce`

`transforms/strength_reduce.rs` — substitutes expensive ops with cheaper ones.

| Pattern | Rewrite |
|---|---|
| `x * 2^k` | `x << k` (signed) |
| `x / 2^k` (unsigned) | `x >> k` |
| `x % 2^k` (unsigned) | `x & (2^k - 1)` |

## Why not all in LLVM

LLVM would do these optimisations at `-O1+`. Axle aims for `-O0` to beat clang `-O0`, so we run them in sema.

## See also

- [`overview.md`](overview.md)
- [`structural.md`](structural.md) — dce + inline_trivial + uninit_alloc
- [`../lowering/int-eval.md`](../lowering/int-eval.md) — AST-time const-eval (different)
