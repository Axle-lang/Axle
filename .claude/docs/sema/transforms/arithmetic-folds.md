# Arithmetic folds — const_fold + peephole + strength_reduce + abs_idiom

Four complementary passes reducing arithmetic expressions. Const_fold + peephole + abs_idiom are pre-check; strength_reduce is post-check.

## `const_fold`

`hir_passes/const_fold.rs` — folds pure literal expressions.

```
2 + 3        → 5
!true        → false
"a" + "b"    → "ab"
```

Doesn't touch expressions with a single non-literal operand.

## `peephole`

`hir_passes/peephole.rs` — expression rewriting patterns.

| Pattern | Rewrite |
|---|---|
| `x + 0` / `x - 0` | `x` |
| `x * 1` / `1 * x` | `x` |
| `x * 0` / `0 * x` | `0` |
| `x / 1` | `x` |
| `x % 1` | `0` (purity-gated) |
| `x | 0` / `x ^ 0` | `x` |
| `x & 0` | `0` |
| `x & x` / `x | x` | `x` |
| `x ^ x` | `0` |
| `x << 0` / `x >> 0` | `x` |
| `x == x` / `x != x` | `true` / `false` (purity-gated) |
| `c ? x : x` | `x` (purity-gated) |
| `!!b` | `b` |

The purity gate (`is_side_effect_free`) accepts only literals / locals /
params / `self` and pure-arith trees over them; it refuses `Field` /
`Index` / `Call` / `Unary`. It guards the rewrites that *drop* an
operand: `x % 1 → 0` may only erase a pure `x` (an impure one might carry
a bound check or call), `c ? x : x → x` may only drop a pure `c`, and
`x == x → true` only when `x` can't throw or side-effect.

## `abs_idiom`

`hir_passes/abs_idiom.rs` — statement-level pattern:
```
if (x < 0) { x = -x; }   →   x = abs(x);
```

## `strength_reduce`

`hir_passes/strength_reduce.rs` — substitutes expensive ops with cheaper ones.
Gated to the signed integer widths `i8` / `i16` / `i32` / `i64` (Axle has no
unsigned integer types).

| Pattern | Rewrite |
|---|---|
| `x * 2^k` | `x << k` |
| `x + x*c` / `x*c + x` | `x*(c+1)` (then folds to `x << k` when `c+1` is a power of two) |
| `x - x*c` / `x*c - x` | `x*(1-c)` (same fall-through into the `mul → shl` rewrite) |

`Div(x, 2^k)` and `Mod(x, 2^k)` are **intentionally not** rewritten: signed
division rounds toward zero while `ashr` rounds toward negative infinity, so
the bit-level form is not equivalent. LLVM's instcombine handles the safe
sub-cases at `-O1+`; the `(x % k).abs()` shape is covered by codegen's
`srem_abs_peephole`.

## Why not all in LLVM

LLVM would do these optimisations at `-O1+`. Axle aims for `-O0` to beat clang `-O0`, so we run them in sema.

## See also

- [`overview.md`](overview.md)
- [`structural.md`](structural.md) — dce + inline_trivial + uninit_alloc
- [`../lowering/int-eval.md`](../lowering/int-eval.md) — AST-time const-eval (different)
