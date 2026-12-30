# SIMD — vector method dispatch and loop hints

The vector builtin dispatch errors and the `@vectorize` width gate. Every code on
this page is a sema-time rejection with a span at the surface call site. Codegen
never sees a program that breaks one of these rules.

## Vectorize loop hint (E0292)

`@vectorize(width: N)` pins the lane width of a loop. A width the emitted code
cannot execute is refused: the cap is the lane count of the build's target
(`--target`, `--target-cpu`, `--target-features`), which is the compiling machine's
only when no target is named. The message names "the target of this build", true in
both cases.

| Code | Meaning | Factory | Emitted by | Sample |
|---|---|---|---|---|
| E0292 | `N` exceeds the emitted CPU's maximum f32 lane count, whatever the element type. The hint suggests dropping the width or lowering it. | `vectorize_width_unsupported(width, max)` | `error/msg/simd.rs`, raised by the loop-hint check; the cap comes from `SimdCapabilities` (`axle_common::target::features`) | `tests/samples/compile_fail/simd/vectorize_width_exceeds_the_machine.axle` |
| E0292 | A `@vectorize` on a `for … of` over an iteration protocol: the loop is a `while` over method calls, which no vector directive applies to. | `vectorize_on_iteration_protocol()` | `error/msg/simd.rs`, raised by `hir_builder/stmt/loops.rs` | `compile_fail/loops/for_of_vectorize_protocol.axle` |

```text
@vectorize(width: 64)        build target executes at most 8 f32 lanes
     │
     └──▶ E0292: `@vectorize(width: 64)` asks for more lanes than the target of this build can execute (at most 8)
```

## SIMD vector method dispatch (E0714-E0718)

Sema-time rejections at the surface call site for vector builtins. The per-shape
detail is in [`../../simd/builtins.md`](../../simd/builtins.md).

| Code | Meaning | Factory | Example | Test |
|---|---|---|---|---|
| E0714 | Unknown method on a vector type, or the type-name spelling of an instance op | `vector_method_unknown(vec_type, method)` | `f32x8::frobnicate()`; `f64x4::sum(v)` (call it on the value: `v.sum()`) | `tests/samples/compile_fail/simd/convert_on_a_value.axle`, `vector_lt_static_form_rejected.axle`; `crates/2-sema/axle_sema/tests/pipeline/core/simd.rs` (`simd_unknown_method_is_e0714`, `simd_static_instance_op_form_is_e0714`) |
| E0715 | Wrong number of arguments for a vector builtin | `vector_method_arity(vec_type, method, expected, got)` | `a.fma(b)`, where `fma` takes two operands | `crates/2-sema/axle_sema/tests/pipeline/core/simd.rs` (`simd_fma_arity_is_e0715`) |
| E0716 | Argument shape or index out of contract: an operand of the wrong shape, a lane index outside `[0, lanes)` or not const, or a shuffle index outside `[0, 2·lanes)` | `validate_lane_index`, the shuffle check | `a.fma(b, 7)`; `v.lane(k)` with `k` out of range; `v.shuffle([…, 4, …])` on an `i32x4` | `tests/samples/compile_fail/simd/lane_index_dynamic.axle`, `lane_index_out_of_range.axle`, `vector_method_arg_type.axle`, `shuffle_index_out_of_range.axle` and others in the folder; `crates/2-sema/axle_sema/tests/pipeline/core/simd.rs` (`simd_shuffle_index_in_undef_half_is_e0716`) |
| E0717 | Literal-list constructor with the wrong lane count | `vector_literal_lane_mismatch(vec_type, expected, got)` | `f64x4(1.0, 2.0)` | `tests/samples/compile_fail/simd/vector_literal_lane_mismatch.axle`; `crates/2-sema/axle_sema/tests/pipeline/core/simd.rs` (`simd_literal_lane_mismatch_is_e0717`) |
| E0718 | Lane-kind op on the wrong lane family: a float-only op (`fma`) on integer lanes, an integer-only op (`movemask`, `laneMin`, `mulHigh`, …) on float lanes, or `abs` on unsigned lanes | `vector_lane_op_requires_integer(vec_type, op)`, `vector_op_requires_integer` | `a.fma(b, c)` on an `i32x4`; `v.laneMin(a)` on an `f32x8` | `tests/samples/compile_fail/simd/abs_unsigned_lanes.axle`, `sqrt_integer_lanes.axle`, `movemask_float_lanes.axle` and others in the folder |

Retired:

| Code | Meaning |
|---|---|
| E0727 | Retired. `v.movemask()` above 32 lanes answers an `i64` mask word (`VectorShape::mask_word_bits`), so there is no refusal to emit. |

### Where a leak would be caught

Codegen repeats the two rules that matter for memory and for lane kinds, so a
synthesised HIR site that bypasses sema still gets a typed internal error rather
than wrong IR:

| Codegen check | Trips when |
|---|---|
| `VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA` (`lower_fma`) | an `fma` reaches codegen with an argument count other than three |
| `VECTOR_BUILTIN_FMA_INTEGER_LEAKED_PAST_SEMA` (`vector_builtins/arithmetic/fma.rs`) | an `fma` reaches codegen on an integer shape |

## See also

- [`../catalogue.md`](../catalogue.md) — the master index of every code
- [`internal-and-codegen.md`](internal-and-codegen.md) — Internal invariants and codegen errors
- [`unimplemented.md`](unimplemented.md) — Unimplemented language features and the unsafe gate
- [`../../simd/builtins.md`](../../simd/builtins.md) — the builtin table each code checks against
- [`../../simd/target-features.md`](../../simd/target-features.md) — `SimdCapabilities`, the source of the E0292 cap

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| E0292 on a `--target` other than the host | The cap is the emitted target's: `--target`, `--target-cpu` and `--target-features` set it. | A per-target lane cap read from the port, if a cross-target build must refuse widths the target lacks. |
