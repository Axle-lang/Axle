# Vector operators — arithmetic `+ - * / %` and bitwise `& | ^ ~ << >> >>>`

**What.** The operators on `Vec<elem, lanes>` values: arithmetic, bitwise, and shifts, applied lane by lane.

**Why.** A vector operator should emit the same LLVM instruction a scalar one does, but with a vector type. Routing it through the scalar operator keeps the shape rule and the emission in one place each.

**How.** Sema checks the operand shapes, then the operator lowers the same way a scalar does, with a vector type.

```text
a + b          both operands Vec<f32, 8>
  │ sema: expr::binary::arith::check     same elem and lanes, no broadcast
  ▼ ArithBinary, typed Vec<f32, 8>
  │ codegen: ops/arith.rs::arith → arith_vector → build_float_op
  ▼ fadd <8 x float>        (integer lanes: build_int_op; / and % guarded lane-wise)

v >> n         n a scalar of the lane type
  │ sema: bit::check → shift_count::confine → bit_vector::check_operands → broadcast_count
  ▼ BitBinary on Vec, its count a Splat built by sema
  │ codegen: ops::bit → bit_vector::bit_vector
  ▼ ashr <8 x i32> or lshr <8 x i32>, by the stamped ScalarSignedness
```

The binary operators between `Vec<elem, lanes>` operands, and `~` on an integer-lane vector, lower as lane-wise `<lanes x elem>` instructions.

Neither family has an HIR opcode of its own: a vector `a + b` is an `ArithBinary`, a vector `a >> b` a `BitBinary`, a vector `~a` a `Unary`, each typed `Vec`, and each lowers through the scalar operator's lowerer, which routes a `HirType::Vec` result to its vector branch.

Unary `-` is wired too; see [Negation](#negation---v) below.

## Arithmetic — `+ - * / %`

Both lane families route through the shared op→builder tables in `ops/arith.rs` — `build_float_op` / `build_int_op`, generic over the kernel's `FloatOperand` / `IntOperand` (implemented for both the scalar value types and `Vector`) and emitting through the kernel `FnBuilder` (`cg.ir()`), so the same table emits `fadd <NxT>` / `add <NxT>` IR when handed vector operands.

The lane signedness picks `sdiv`/`srem` vs `udiv`/`urem` on integer div / rem.

### Shape rule

Implemented in `axle_sema_lowering::hir_builder::expr::binary::arith::check`:

| Operands | Verdict |
|---|---|
| `Vec<elem, lanes>` ⊕ `Vec<elem, lanes>` (exact shape match) | Accepted |
| `Vec<elem_a, lanes_a>` ⊕ `Vec<elem_b, lanes_b>` (any mismatch on `elem` or `lanes`) | Rejected: `vector_operand_mismatch` (E0001) |
| `Vec<elem, lanes>` ⊕ scalar (or scalar ⊕ vector) | Rejected, `vector_operand_mismatch` (E0001): no implicit broadcasting |
| a non-numeric operand | Rejected: `arithmetic_non_numeric` |

The verdict is `HirType::promote_numeric`, which answers only for two identical vector shapes, so the diagnostic and the result type cannot disagree.

Two consequences of the strict rule:

- `f64x4 + 1.0` is rejected. The user writes `a + f64x4::splat(1.0)`
  explicitly — the broadcast cost is visible in the source.
- `f64x4 + f64x2` is rejected. Cross-shape arith would need a
  scalarised loop or a shape-specific shuffle; both are deliberately
  out of scope so the surface stays a thin map over LLVM vector ops.

The shared "this operand is numeric or already-errored, keep going" predicate
accepts `Vec<elem, …>` when `elem.is_numeric()`, so a `f32x8 + f32x8` expression
passes the numeric guard and reaches the shape check above.

### Codegen path

Codegen's `ops/arith.rs::arith` routes a `HirType::Vec` result to `arith_vector`, which feeds the vector operands into the same `build_float_op` / `build_int_op` tables the scalar paths use.

The float-add row emits `fadd <8 x float>` without further intervention, and float-lane results take the same `FpMode` fast-math stamp as the scalar path. The shape match in sema means codegen never has to handle a "mismatched lanes" path.

Integer-lane vectors lower through `build_int_op`: `i32x4 % i32x4` produces
`srem <4 x i32>`, and an unsigned-lane shape (`u32x4`) produces `udiv` / `urem`,
the signedness read off the lane type.

### Divisor guard

Integer vector `/` and `%` carry the same runtime UB guard as their scalar counterparts, lifted lane-wise (`ops/vector_div_guard.rs::emit_vector_div_guard`, called from `ops/arith.rs`): the per-lane "bad divisor" mask (`r == 0`; for signed integers also `l == INT_MIN && r == -1`) folds to one `i1` through `llvm.vector.reduce.or.vNi1` and aborts via `axle_panic_msg` before the divide.

A zero lane therefore traps like a scalar zero divisor instead of producing a poison (`sdiv`) lane. A float vector division takes no guard: like the scalar one it follows IEEE-754, so a zero lane is `±Inf` or `NaN`.

`auto_vectorize` rewrites an integer `/` only by a literal divisor no lane can trap on (`0` and `-1` are refused), so its vector loop carries no guard; a float `/` is rewritten whatever its divisor, since no lane can trap. The guard covers every other integer vector division.

Fixture: `tests/samples/compile_pass/simd/vector_div_nonzero_lanes.axle`.

The guard is dropped when sema proves it dead. `hir_analyses::arithmetic::div_guard` stamps `DivGuard::ProvenPositiveDivisor` on a vector `/` `%` whose divisor is `T.splat(c)` or `T(c0, …)` with every lane an integer literal in `1..=lane_max`: no lane is zero, and none is `-1`.

One lane at `0`, below `1`, past the lane range, or not a literal keeps the whole guard, since it is one branch over all lanes.

`ops/arith.rs` reads the stamp through `div_guard::stamped_clauses`
(`DivGuardClauses::Elided`) and does not call `emit_vector_div_guard`. A
compound `v /= splat(4)` carries no node and keeps its guard; a divisor written
`splat(7 as i8)` is a cast, not a literal, and keeps it too.

## Negation — `-v`

`-v` negates every lane, as the scalar `-x` does: on float lanes the sign bit
flips (`-(+0.0)` is `-0.0`, a NaN stays a NaN), on signed integer lanes it
wraps (`-INT_MIN` is `INT_MIN`). An unsigned lane is refused with **E0038**
(`negate_unsigned`), as an unsigned scalar is.

Sema admits it in `coerce::unary` (a `Vec` operand of signed or float lanes);
codegen's `ops::lower_neg` routes a `Vec` result to `lower_vector_neg`: `fneg`
carrying the function's fast-math flags, or the wrapping `0 - x`.

## Bitwise and shifts — `& | ^ ~ << >> >>>`

### Shape rule

Implemented once, in `axle_sema_lowering::hir_builder::expr::binary::bit_vector::check_operands`,
and called by both the stand-alone operator (`binary::bit::check`) and the
compound `v &= w` / `v >>= n` (`assignment::compound`), so the two spellings
admit the same programs. `~` is admitted in `coerce::unary` on an integer-lane
vector.

| Operands | Verdict | Diagnostic |
|---|---|---|
| integer-lane `Vec` ⊕ the same `Vec` | Accepted: result is that shape | — |
| float-lane `Vec` ⊕ anything | Rejected | `bitwise_non_integer` (E0001) |
| `Vec` ⊕ a different `Vec` (lane type, signedness or lane count) | Rejected | `vector_bitwise_shape_mismatch` (E0001) |
| `Vec & \| ^` scalar | Rejected: no broadcasting, as for arithmetic | `vector_bitwise_shape_mismatch` (E0001) |
| scalar ⊕ `Vec` (either family) | Rejected: the result would broadcast the scalar | `vector_bitwise_shape_mismatch` (E0001) |
| `Vec << >> >>>` scalar count of the lane type | Accepted: count broadcast into a `Splat` | — |
| `Vec << >> >>>` literal count `< 0` or `≥` lane width | Rejected | `shift_count_too_wide` (E0001) |
| `Vec << >> >>>` scalar count of another type | Rejected | `vector_shift_count_type` (E0001) |

**The scalar count is the one broadcast the surface allows**, because a uniform count is what almost every shift is.

Sema materialises it: the literal first adopts the lane type (`u32x16 >> 3` means the `u32` 3), then `broadcast_count` (`expr/binary/bit_vector.rs`) wraps it in a `VectorBuiltin { shape: lhs, op: Splat }` built by the same `make_vec_call` the `Tx<L>::splat(v)` spelling reaches.

Codegen therefore never meets a scalar beside a vector and never chooses how to widen one. A non-literal count must already be the lane type — the rule every lane argument follows (`splat`, the literal constructor) — so an `i32` count on `u32` lanes is written `n as u32`.

The literal range check runs before adoption, so `i32x8 << 32` reports the
out-of-range count rather than a type mismatch. A non-literal count is masked into
`[0, width)` by `shift_count::confine`, as a scalar shift masks it, so no lane
reads a poison count. Only a literal count outside the width is refused.

### Signedness

`>>` is arithmetic on a signed lane and logical on an unsigned one; `>>>` is logical on both.

The choice is `HirBitBinary::signedness`, stamped by `hir_analyses::arithmetic::scalar_signedness` from the left operand's type through `HirType::scalar_signedness`, which answers a `Vec` by its lane — `u32x16` is `Unsigned` exactly as `u32` is.

The compound path has no node to carry a stamp and reads the slot type through the same producer.

### Codegen path

`ops::bit` (stand-alone) and `assign::apply_bit_op` (compound) route a `Vec` result to `ops/bit_vector.rs::bit_vector`; `ops::unary` routes a `Vec` `~` to `complement_vector`. Both operands are already the same vector type, so none of the scalar path's width reconciliation (`reconcile_bitop_widths`, `match_shift_width`) applies.

The kernel's `and` / `or` / `xor` / `left_shift` / `right_shift(of: Signedness)` / `not` doors are generic over `IntOperand`, which `Vector` implements, and the labels are the scalar ones (`LL_AND`, `LL_ASHR`, …).

A float-lane vector reaching these doors is the internal error `VECTOR_BIT_FLOAT_LANES_LEAKED_PAST_SEMA`, not an `and` over floats.

| Source | IR |
|---|---|
| `a & b` on `i16x16` | `and <16 x i16>` |
| `v >> n` on `i32x8` | `ashr <8 x i32>` |
| `v >> n` on `u32x8`, `v >>> n` on either | `lshr <8 x i32>` |
| `v << 7` | `shl <N x iM> %v, splat (iM 7)` |
| `~v` | `xor <N x iM> %v, splat (iM -1)` |

Fixtures: `tests/samples/compile_pass/simd/vector_shift_signed_vs_scalar_agree.axle`,
`vector_shift_unsigned_vs_scalar_agree.axle`, `vector_bitwise_vs_scalar_agree.axle`
(every lane against the scalar operator), and
`tests/samples/compile_fail/simd/vector_shift_float_lanes.axle`,
`vector_bitwise_signedness_mismatch.axle`, `vector_shift_count_too_wide.axle`.

## Why not route through `VectorBuiltin`

A vector operator would have lowered to the same LLVM instruction either way. Bouncing through a `VectorOp::Add` or `VectorOp::Shr` variant would add a HIR variant, a sema dispatch arm and a codegen lowering arm for **zero IR difference**.

Routing through the scalar operator keeps both sides minimal: sema's operator check owns the shape rule, codegen's operator lowerer owns the emission. The shift count's `Splat` is the one `VectorBuiltin` the bitwise family builds, and it is an operand, not the operator.

## Sample

```axle
let a : f64x4 = f64x4::splat(2.0);
let b : f64x4 = f64x4(1.0, 2.0, 3.0, 4.0);

let sum  : f64x4 = a + b;          // fadd <4 x double>
let quot : f64x4 = a / b;          // fdiv (IEEE-754: a zero lane gives ±Inf / NaN)
let rem  : f64x4 = a % b;          // frem (IEEE remainder per lane)

var v : u32x8 = u32x8::splat(4000000000);
let hi : u32x8 = v >> 28;          // lshr <8 x i32>, count broadcast by sema
let m  : u32x8 = (v & hi) ^ ~v;    // and / xor / xor-with-all-ones
v >>= 1;                           // compound, same rule and same lshr
```

## See also

- [`builtins.md`](builtins.md) — every method-form op
- [`vec-types.md`](vec-types.md) — what counts as a matching shape

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| Scalar broadcast beside a vector (a shift count excepted) | refused by design; write `splat` | `binary::arith::check_with`, `binary::bit_vector::check_operands` |
| Guard elision on a compound `v /= w` or `v %= w` | the guard always stays: no node carries a stamp | `assignment/assign.rs`, which passes `DivGuardClauses::Full` |
| Guard elision for a divisor that is not literal lanes | the guard stays | `hir_analyses::arithmetic::div_guard`, `Divisor::of_lanes` |
