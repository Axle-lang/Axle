# Vector arithmetic — `a + b` / `a - b` / `a * b` / `a / b` / `a % b`

Binary arithmetic between two `Vec<elem, lanes>` operands lowers as
elementwise `<lanes x elem>` arithmetic. Implemented as one branch in
the scalar arith path — no separate HIR opcode, no separate codegen
file. Both lane families route through the shared op→builder tables in
`ops/arith.rs` — `build_float_op` / `build_int_op`, generic over
inkwell's `FloatMathValue` / `IntMathValue` (implemented for both the
scalar values and `VectorValue`) and emitting through the kernel
`FnBuilder` (`cg.ir()`), so the same table emits `fadd <NxT>` /
`add <NxT>` IR when handed vector operands. The lane signedness picks
`sdiv`/`srem` vs `udiv`/`urem` on integer div / rem.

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

No new codegen file. The HIR carries the arith node with both sides
typed `Vec<elem, lanes>`; codegen's `ops/arith.rs::arith` routes a
`HirType::Vec` result to `arith_vector`, which feeds the vector
operands into the same `build_float_op` / `build_int_op` tables the
scalar paths use (via the kernel `FnBuilder`, `fb.float_add` /
`fb.int_add` / …). Inkwell's vector-typed operands flow through
transparently: the float-add row emits `fadd <8 x float>` without
further intervention, and float-lane results take the same `FpMode`
fast-math stamp as the scalar path.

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

Integer-lane vectors lower the same shape through `build_int_op`:
`i32x4 % i32x4` produces `srem <4 x i32>`, and an unsigned-lane shape
(`u32x4`) produces `udiv` / `urem` via the `signed` flag read off
`HirType::Vec`.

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
