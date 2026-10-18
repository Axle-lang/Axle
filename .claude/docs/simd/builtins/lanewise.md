# Lane-by-lane integer operations

**What.** The nine operations that compute each lane from the matching lanes of their operands: `LaneMin`, `LaneMax`, `Abs`, `AddSaturating`, `SubSaturating`, `MulHigh`, `DotPairs`, `LeadingZeros` and `PopCount`.

**Why.** Fixed-point and integer kernels are built from these, and each one must match the lane's signedness exactly.

**How.** Each is an LLVM intrinsic or a target-free pattern that the x86 instruction selector recognises.

This page covers nine operations that compute each lane from the matching
lanes of their operands: `LaneMin`, `LaneMax`, `Abs`, `AddSaturating`,
`SubSaturating`, `MulHigh`, `DotPairs`, `LeadingZeros`, `PopCount`. They are the
arithmetic of fixed-point and integer kernels — a reciprocal multiply that
keeps the high half, a colour transform's multiply-add, a clamp, the bit length
of a coefficient.

## Common rules

- **Instance forms**, on **integer lanes** only: a float lane is **E0718**
  (`vector_lane_op_requires_integer`). The type-name spelling is **E0714**.
- The binary ones (`laneMin`, `laneMax`, `addSaturating`, `subSaturating`,
  `mulHigh`, `dotPairs`) take one more vector of the receiver's exact shape,
  signedness included (**E0716**); the unary ones (`abs`, `leadingZeros`,
  `popcount`) none (**E0715** otherwise).
- The lane's signedness picks every reading: `smin` or `umin`, sign- or
  zero-extension, the signed or unsigned saturation bound.
- Sema: `vector_builtins/lanewise.rs::build_lanewise`. Codegen:
  `hir_codegen/vector_builtins/lanewise.rs`, routed op by op from
  `vector_builtins/mod.rs::lower` — `LaneIntrinsic` for the seven that are one
  intrinsic, `lower_mul_high` and `lower_dot_pairs` for the two that are
  widening arithmetic.
- Nothing names a target instruction. Each is a target-free pattern LLVM's
  x86 selection recognises; `simd_isel_asm` holds that it still does, per CPU
  level.

| Op | Surface | Result | LLVM | x86 |
|---|---|---|---|---|
| `LaneMin` / `LaneMax` | `a.laneMin(b)` / `a.laneMax(b)` | `Vec<elem, L>` | `llvm.{s,u}{min,max}` | `vpmin*` / `vpmax*` |
| `Abs` | `v.abs()` — **signed lanes only**, **E0718** (`vector_op_requires_signed`) otherwise: an unsigned lane is its own absolute value, so accepting one would only hide a wrong type | `Vec<elem, L>`, `INT_MIN` staying `INT_MIN` | `llvm.abs(v, false)` | `vpabs*` |
| `AddSaturating` / `SubSaturating` | `a.addSaturating(b)` / `a.subSaturating(b)` | clamped to the lane's range | `llvm.{s,u}{add,sub}.sat` | `vpadds*` / `vpaddus*` / `vpsubs*` / `vpsubus*` |
| `MulHigh` | `a.mulHigh(b)` | the high half of each double-width product | `{s,z}ext` ×2, `mul`, `lshr` by the lane width, `trunc` | `vpmulhw` / `vpmulhuw` (16-bit lanes) |
| `DotPairs` | `a.dotPairs(b)` — **signed lanes of 8, 16 or 32 bits**, **E0718** (`vector_dot_pairs_lanes`) otherwise | `VectorShape::pair_sums`: lanes `2i` and `2i+1` multiplied at twice the width and summed; the sum wraps | `sext` ×2, `mul`, even / odd `shufflevector`, `add` | `vpmaddwd` (16-bit lanes) |
| `LeadingZeros` | `v.leadingZeros()` | leading zero bits; a zero lane answers its width | `llvm.ctlz(v, false)` | `vplzcntd` / `vplzcntq` (AVX-512 CD) |
| `PopCount` | `v.popcount()` | set bits | `llvm.ctpop` | `vpopcnt*` (AVX-512 VPOPCNTDQ / BITALG) |

## Why `mulHigh` and `dotPairs` are patterns, not intrinsics

LLVM has no target-free intrinsic for either. Written as the arithmetic they
compute, they select the one instruction on x86 and expand to the same value on
every other target. The cost is that the pattern is only as durable as what the
optimiser does to it before selection: InstCombine rewrites `trunc (lshr x, W)`
into a shuffle of a `bitcast` when only some lanes of the result are read,
after which no multiply-high is recognised. A real kernel reads every lane, and
so keeps the pattern; `tests/samples/compile_pass/simd/integer_kernel_isel.axle` is written the same way — every
output read back whole, through loops whose trip count is only known at run
time — so the guard measures the shape a kernel has, not a folded remnant.

`dotPairs`' sum wraps rather than saturates: `pmaddwd` wraps (only
`(-32768)² + (-32768)²` overflows), and a saturating pair sum would select
nothing.

## Fixtures

- `tests/samples/compile_pass/simd/lanewise_integer_ops.axle` — every op, with
  the edges a wrong lowering gets wrong: `abs(INT_MIN)`, a sum clamping at the
  lane bounds, the high half of a negative product rounding toward −∞, a pair
  sum of 2³¹ wrapping, `leadingZeros(0)`.
- `tests/samples/compile_fail/simd/{abs_unsigned_lanes, dot_pairs_unsigned_lanes,
  lane_min_float_lanes}.axle`.
- `crates/6-tools/axle_cli/tests/integration/simd_isel_asm.rs`.

## See also

- [`convert.md`](convert.md) — the widen / narrow / pack steps around these
- [`arithmetic-and-reduction.md`](arithmetic-and-reduction.md) — `max()` /
  `min()` / `sum()`, the **horizontal** reductions. `laneMax` / `laneMin` are
  lane-wise, not horizontal.

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| `dotPairs` on unsigned lanes, and `abs` on unsigned lanes | not built, by design: each is refused with **E0718**, since an unsigned pair sum has no wider signed double and an unsigned lane is its own absolute value | `VectorShape::pair_sums` and the sema check in `hir_builder/expr/dispatch/calls/intrinsics/vector_builtins/lanewise.rs` |
| A dedicated intrinsic for `mulHigh` or `dotPairs` | not built: LLVM has no target-free intrinsic for either, so the widening pattern is the lowering | a new `LaneIntrinsic`-style lowering in `hir_codegen/vector_builtins/lanewise.rs` if LLVM gains one |

> **Unverified:** the InstCombine rewrite described in "Why `mulHigh` and `dotPairs` are patterns" is LLVM behaviour, not checked against the LLVM version this tree builds with.
