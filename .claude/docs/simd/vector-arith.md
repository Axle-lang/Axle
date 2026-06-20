# Vector arithmetic — `a + b` / `a - b` / `a * b` / `a / b` / `a % b`

Binary arithmetic between two `Vec<elem, lanes>` operands lowers as
elementwise `<lanes x elem>` arithmetic. Implemented as one branch in
the scalar arith path — no separate HIR opcode, no separate codegen
file. Float lanes go through `build_float_{add,sub,mul,div,rem}`,
integer lanes through `build_int_{add,sub,mul,signed_div,signed_rem}`
(inkwell's `*MathValue` trait is implemented for both `IntValue` and
`VectorValue`, so the same scalar builders emit `fadd <NxT>` / `add <NxT>`
IR when called with vector operands).

## Shape rule

Implemented in
`axle_sema::hir_builder::expr::binary::arith::check`:

| Operands | Verdict |
|---|---|
| `Vec<elem, lanes>` ⊕ `Vec<elem, lanes>` (exact shape match) | ✅ accepted |
| `Vec<elem_a, lanes_a>` ⊕ `Vec<elem_b, lanes_b>` (any mismatch on `elem` or `lanes`) | ❌ rejected via `arithmetic_non_numeric` |
| `Vec<elem, lanes>` ⊕ scalar (or scalar ⊕ vector) | ❌ rejected — no implicit broadcasting |

Two consequences of the strict rule:

- `f64x4 + 1.0` is rejected. The user writes `a + f64x4.splat(1.0)`
  explicitly — the broadcast cost is visible in the source.
- `f64x4 + f64x2` is rejected. Cross-shape arith would need a
  scalarised loop or a shape-specific shuffle; both are deliberately
  out of scope so the surface stays a thin map over LLVM vector ops.

## `is_numeric_or_deferred` extension

The shared "this operand is numeric or already-errored, keep going"
predicate accepts `Vec<elem, …>` when `elem.is_numeric()`. That
means a `f32x8 + f32x8` expression passes the numeric guard and
reaches the (now-permissive) shape check above — no extra opcode
required.

## Codegen path

No new codegen file. The HIR carries `HirExprKind::Binary(Add, lhs, rhs)`
with both sides typed `Vec<elem, lanes>`; codegen's `ops/arith.rs`
dispatches on the operand type and calls the matching inkwell
builder method (`build_float_add` / `build_int_add` / `build_float_sub`
/ …). Inkwell's vector-typed operands flow through transparently:
`build_float_add(<8xfloat>, <8xfloat>)` emits `fadd <8 x float>`
without further intervention.

The shape match in sema means codegen never has to handle a
"mismatched lanes" path — the operand types are guaranteed identical
on every reachable arith site.

## Why not route through `VectorBuiltin`

Vector arith would have lowered to the same LLVM `fadd <NxT>` either
way. Bouncing through a `VectorOp::Add` variant would have added a
HIR variant + a sema dispatch arm + a codegen lowering arm for **zero
IR difference**. Routing through the scalar arith path keeps both
sides minimal — sema's existing `arithmetic_non_numeric` diagnostic
covers the shape mismatch, codegen's existing scalar arith dispatch
covers the IR emission.

## Sample

```axle
let a : f64x4 = f64x4.splat(2.0);
let b : f64x4 = f64x4(1.0, 2.0, 3.0, 4.0);

let sum  : f64x4 = a + b;          // fadd <4 x double>
let diff : f64x4 = a - b;          // fsub
let prod : f64x4 = a * b;          // fmul
let quot : f64x4 = a / b;          // fdiv
let rem  : f64x4 = a % b;          // frem (IEEE remainder per lane)
```

Integer-lane vectors lower the same shape: `+ - * / %` map to
`build_int_add` / `_sub` / `_mul` / `_signed_div` / `_signed_rem`,
so `i32x4 % i32x4` produces `srem <4 x i32>`.

## Divisor guard

Vector `/` and `%` carry the same runtime UB guard as their scalar
counterparts, lifted lane-wise (`ops/vector_div_guard.rs::emit_vector_div_guard`,
called from `ops/arith.rs`):
the per-lane "bad divisor" mask (`r == 0`; for integers also
`l == INT_MIN && r == -1`) folds to one `i1` through
`llvm.vector.reduce.or.vNi1` and aborts via `axle_panic_msg` before the
divide. A zero lane therefore traps like a scalar zero divisor instead
of producing a poison (`sdiv`) or `±Inf` (`fdiv`) lane. `auto_vectorize`
never reaches this (it excludes `Div`); the guard covers hand-written
vector expressions. Fixture:
`tests/samples/compile_pass/simd/vector_div_nonzero_lanes.axle`.

Working end-to-end fixture:
`tests/samples/compile_pass/simd/dot_product.axle` exercises arith
in the FMA path implicitly (`fma(va, vb, acc)` is `va * vb + acc`)
plus the explicit broadcast through `f64x4.splat`.

## See also

- [`builtins.md`](builtins.md) — every method-form op
- [`vec-types.md`](vec-types.md) — what counts as a matching shape
