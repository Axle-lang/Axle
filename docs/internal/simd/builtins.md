# SIMD builtins — every `VectorOp` variant end-to-end

**What.** The 39 vector operations (`splat`, `load`, `fma`, `sum`, `shuffle`, the conversions, the lane-wise integer ops, …), each with its surface form, its sema check, its LLVM lowering and its error codes.

**Why.** Each builtin has a surface spelling, a shape rule and an LLVM target. Keeping them in one table lets a reader find which check and which emission belong to a given spelling.

**How.** Every surface form becomes one `VectorBuiltin` HIR call. Sema checks it and codegen lowers it, one arm per operation.

The 39 [`axle_hir_core::vector::VectorOp`] variants are organized into six pages by operation family. Each variant is documented with its surface syntax, sema arity / arg validators, codegen lowering (LLVM op or runtime trampoline), result type, and error codes.

`HirCallTarget::VectorBuiltin { shape: VectorShape, op: VectorOp }` is
the single HIR variant covering every SIMD op (sema's `make_vec_call`
builds it, codegen's `vector_builtins::lower` consumes it).

## Master matrix — all 39 operations

| Op | Surface form | Arity | Sema check | LLVM / Runtime | Result | Errors |
|---|---|---|---|---|---|---|
| **Splat** | `Tx<L>::splat(v)` | 1 | `type_matches_scalar` → E0716 | `insertelement` + `shufflevector` → broadcast | `Vec<elem,L>` | E0716 |
| **LiteralConstruct** | `Tx<L>(v₀,…,v_{L-1})` | L | exact arity E0717, per-arg E0716 | chained `insertelement` | `Vec<elem,L>` | E0716, E0717 |
| **Load** | `Tx<L>::load(buf, i)` | 2 | `check_array_buf_arg` E0716, `check_integer_index_arg` | `compute_index_gep` + `load <L x elem>` + alignment | `Vec<elem,L>` | E0716 |
| **Store** | `v.store(buf, i)` | 3 | buf/idx as Load, `shape.matches_vec` E0716 | `compute_index_gep` + `store <L x elem>` + alignment | `Unit` | E0716 |
| **Fma** | `a.fma(b, c)` | 3 | float-only E0718, per-arg shape E0716 | `llvm.fma.v<L>f<bits>`, or the runtime kernel on a target without FMA | `Vec<elem,L>` | E0716, E0718 |
| **Sum** | `v.sum()` | 1 | receiver shape only | float: the halving tree of `fadd`; integer: `llvm.vector.reduce.add` | `elem` | none |
| **Max** | `v.max()` | 1 | receiver shape only | float: the halving tree of `a > b ? a : b`; integer: `llvm.vector.reduce.{s,u}max` | `elem` | none |
| **Min** | `v.min()` | 1 | receiver shape only | float: the halving tree of `a < b ? a : b`; integer: `llvm.vector.reduce.{s,u}min` | `elem` | none |
| **Eq** | `a.eq(b)` | 2 | per-arg shape E0716 | `{i,f}cmp` + `sext` to integer-mask | `Vec<int_elem,L>` | E0716 |
| **Lt** / **Gt** | `a.lt(b)` / `a.gt(b)` | 2 | per-arg shape E0716 (signedness included) | `icmp {s,u}lt` / `{s,u}gt` by lane signedness, or ordered `fcmp olt` / `ogt`, + `sext` to integer-mask | `Vec<int_elem,L>` | E0714, E0715, E0716 |
| **Movemask** | `v.movemask()` | 0 | integer-only E0718 | `icmp slt` + `bitcast` + `zext` to the mask word | `i32`, `i64` above 32 lanes | E0718 |
| **EqMovemask** | fusion of `a.eq(b).movemask()` | 2 | integer-only (fusion) | `icmp eq` + `bitcast` + `zext` | the mask word | none |
| **Select** | `Tx<L>::select(mask,a,b)` | 3 | mask shape E0716, per-arg shape E0716 | `icmp ne` + `select <Nxi1>` | `Vec<elem,L>` | E0716 |
| **Shuffle** | `v.shuffle([i₀,…,i_{L-1}])` | 2 | indices literal-only E0716, in-range E0716 | indices → `LiteralConstruct`, `shufflevector` | `Vec<elem,L>` | E0716 |
| **Extract** | `v[k]` / `v.lane(k)` | 1 | const-folding E0716, in-range E0716 | `extractelement <L x elem>` | `elem` | E0716 |
| **Insert** | `v.withLane(k, x)` | 2 | Extract's `k` checks, `type_matches_scalar` E0716 | `insertelement <L x elem>` | `Vec<elem,L>` | E0716 |
| **Permute** | `a.shuffle(b, idx)` / `v.shuffle(idx)` of another length | 2–3 | indices literal-only, below `lanes` or `2·lanes` E0716, result shape nameable E0716 | two-source `shufflevector` | `Vec<elem,n>` | E0715, E0716 |
| **StoreCompressed** | `v.storeCompressed(buf, i, mask)` | 4 | buf/idx as Store, mask = integer-mask shape E0716 | `llvm.masked.compressstore` | `Unit` | E0716 |
| **Convert** | `T::convert(v)` | 1 | same lanes E0716 | integers: `sext` / `zext` / `trunc`; with floats, the scalar `as`: `sitofp` / `uitofp`, `fptosi.sat` / `fptoui.sat`, `fpext` / `fptrunc` | `Vec<to,L>` | E0714–E0716 |
| **Saturate** | `T::saturate(v)` | 1 | as Convert, integer lanes E0718, and narrowing E0716 | `{s,u}max` + `{s,u}min` + `trunc` | `Vec<to,L>` | E0714–E0718 |
| **Reinterpret** | `T::reinterpret(v)` | 1 | same whole width E0716 | `bitcast` | `T` | E0714–E0716 |
| **LaneMin** / **LaneMax** | `a.laneMin(b)` / `a.laneMax(b)` | 2 | shape E0716 | integers: `llvm.{s,u}{min,max}`; floats: `fcmp olt` / `ogt` + `select` (`combine_lanes`) | `Vec<elem,L>` | E0715, E0716 |
| **Abs** | `v.abs()` | 1 | signed or float lanes E0718 | integers: `llvm.abs`; floats: `llvm.fabs` | `Vec<elem,L>` | E0715, E0718 |
| **AddSaturating** / **SubSaturating** | `a.addSaturating(b)` / `a.subSaturating(b)` | 2 | integer lanes E0718, shape E0716 | `llvm.{s,u}{add,sub}.sat` | `Vec<elem,L>` | E0715, E0716, E0718 |
| **MulHigh** | `a.mulHigh(b)` | 2 | integer lanes E0718, shape E0716 | ext + `mul` + `lshr` + `trunc` | `Vec<elem,L>` | E0715, E0716, E0718 |
| **DotPairs** | `a.dotPairs(b)` | 2 | signed 8/16/32-bit lanes E0718, shape E0716 | `sext` + `mul` + even/odd `shufflevector` + `add` | `pair_sums` | E0715, E0716, E0718 |
| **LeadingZeros** / **PopCount** | `v.leadingZeros()` / `v.popcount()` | 1 | integer lanes E0718 | `llvm.ctlz` / `llvm.ctpop` | `Vec<elem,L>` | E0715, E0718 |
| **Sqrt** / **Floor** / **Ceil** / **Trunc** / **Round** | `v.sqrt()` / `v.floor()` / `v.ceil()` / `v.trunc()` / `v.round()` | 1 | float lanes E0718 | `llvm.sqrt` / `floor` / `ceil` / `trunc` / `round` | `Vec<elem,L>` | E0715, E0718 |
| **Gather** | none: built by `hir_passes::idioms::gather_literal` from a literal list whose lanes all read one fixed-size buffer | 1 + L | none: the pass builds it, no surface form reaches sema | `llvm.masked.gather`, or a load and `insertelement` per lane, each lane guarded | `Vec<elem,L>` | none |
| **GatherAddresses** | none: built by `hir_passes::idioms::gather_addresses` from a literal list whose lanes each call a function that is one raw read | L | none: the pass builds it, no surface form reaches sema | `llvm.masked.gather` over `inttoptr` pointers, or an unaligned load and `insertelement` per lane, no guard | `Vec<elem,L>` | none |
| **LoadInterleaved** | none: built by `hir_passes::loops::auto_vectorize` for a loop reading every member of a record | 2 | none: the pass builds it | one `load <stride*L x elem>` + de-interleaving `shufflevector`, unchecked | `Vec<elem,L>` | none |

## Pages by operation family

| Page | Covers |
|---|---|
| [`builtins/construct-and-memory.md`](builtins/construct-and-memory.md) | **Splat**, **LiteralConstruct**, **Load**, **Store**, **StoreCompressed**, **Gather** (sema's form of a literal list that reads one buffer), **GatherAddresses** (the same for a list of raw reads), **LoadInterleaved** (the auto-vectoriser's record read) — vector construction and memory I/O |
| [`builtins/arithmetic-and-reduction.md`](builtins/arithmetic-and-reduction.md) | **Fma**, **Sum**, **Max**, **Min** — arithmetic and horizontal reductions |
| [`builtins/compare-and-mask.md`](builtins/compare-and-mask.md) | **Eq**, **Lt**, **Gt**, **Movemask**, **EqMovemask**, **Select**, **Shuffle**, **Permute** — comparison, masking, and permutation |
| [`builtins/convert.md`](builtins/convert.md) | **Convert**, **Saturate**, **Reinterpret** — lane-type changes: widen, narrow, pack |
| [`builtins/lanewise.md`](builtins/lanewise.md) | **LaneMin**, **LaneMax**, **Abs**, **Sqrt**, **Floor**, **Ceil**, **Trunc**, **Round**, **AddSaturating**, **SubSaturating**, **MulHigh**, **DotPairs**, **LeadingZeros**, **PopCount** — lane-by-lane arithmetic, float and integer |
| [`builtins/lanes.md`](builtins/lanes.md) | **Extract**, **Insert** — lane read / write |

## Dispatch model

Sema routes every surface form through `make_vec_call`, which:

1. flips `HirProgram::uses_simd = true` (gates the
   `__axle_simd_init` call in `main`);
2. builds `HirExpr::Call { target: HirCallTarget::VectorBuiltin { shape, op }, args }`
   with the per-op result type.

Detection at the call site:

| Source | Sema entry |
|---|---|
| `Tx<L>::method(args)` (producers + `select` + literal) | `vector_builtins::try_vector_method` (off `dispatch::calls::method_call`) |
| `v.method(args)` (value receiver) | `vector_builtins::dispatch_vec_instance` (off `method_call`'s `Vec` branch, via `VectorShape::from_vec_type`) |
| `v[k]` (lane index sugar) | `vector_builtins::build_lane_extract` (off `mem::collections::index_access`) |
| `Tx<L>(args…)` (literal-list) | `vector_builtins::try_vector_construct` (off `dispatch::calls::function_call`) |
| `vec ⊕ vec` (arith) | `expr::binary::arith::check` — see [`vector-arith.md`](vector-arith.md) |
| `vec ⊕ vec`, `vec << n`, `~vec` (bitwise) | `expr::binary::bit_vector::check_operands` — see [`vector-arith.md`](vector-arith.md); a scalar shift count becomes a `Splat` built by `make_vec_call` |

A method name resolves to its `VectorOp` through `VectorOp::from_method_name` (`axle_hir_core`), which is derived from `VectorOp::method_name`: a builtin's name is written once, and the lowering, the diagnostics and any tool that lists the builtins read the same table.

The type-name path `type_receiver::dispatch_method` handles only the producers, `select` and the conversions (delegating to `splat.rs` / `memory.rs::build_load` / `blend.rs::build_select` / `convert.rs`) and rejects every instance op's type-name spelling with **E0714**.

The conversions and the general shuffle carry data on the op (`Convert { to }`, `Permute { lanes }`), so they are built by their modules rather than selected by name.

The instance path `instance::dispatch_vec_instance` rejects producers, `Select` and the conversions with **E0714**, then hands every other op to `instance::route` — one exhaustive `match`, one arm per `VectorOp`, each calling the builder that assembles the HIR args in the order codegen reads them (e.g. `memory::build_store` → `[buf, idx, v]`).

The lane ops go to the SSOT builders `lane::build_lane_extract` / `build_lane_insert` (shared with the index `v[k]` form). A new `VectorOp` breaks the table until it is routed. Shared validators live in `shape.rs` (`type_matches_scalar`, `check_array_buf_arg`, `check_integer_index_arg`, `check_shuffle_indices_arg`).

```text
 surface form                  sema entry                          HIR                              codegen
 Tx<L>::splat(v), Tx<L>(…) ──►  try_vector_method / try_vector_construct ────┐
 v.sum(), a.fma(b, c) ─────►   dispatch_vec_instance ──► route (one match) ──┤
 v[k] ─────────────────────►   build_lane_extract ───────────────────────────┤
                                                                             ▼
                                         make_vec_call ──► HirCallTarget::VectorBuiltin { shape, op }
                                                                             │
                                                                             ▼
                                         vector_builtins::lower (one match arm per VectorOp)
```

Codegen's `vector_builtins/mod.rs::lower` mirrors the same split —
one match arm per `VectorOp` calling into the matching file.

## Receiver convention

Operations follow two receiver patterns:

- **Type-name receiver** — `Tx<L>::method(args)`: `Splat`, `Load`, `LiteralConstruct`, `Select`, `Convert`, `Saturate`, `Reinterpret` — the receiver names the shape produced. The type name (`Identifier("f32x8")`) is keyed on by `try_vector_method` / `try_vector_construct`. An instance spelling of a type-name op (e.g. `v.splat(x)`) is rejected with **E0714**.

- **Instance receiver** — `v.method(args)`: `Store`, `StoreCompressed`, `Fma`, `Sum`, `Max`, `Min`, `Eq`, `Lt`, `Gt`, `Movemask`, `Shuffle`, `Permute`, `Extract`, `Insert`, and the lane-wise integer ops. The vector value is the receiver, routed through `dispatch_vec_instance`. A type-name spelling (e.g. `f32x8::sum(v)`) is rejected with **E0714**.

- **Index sugar** — `v[k]`: a type-safe spelling of `v.lane(k)`, intercepted before the array index path.

## Error codes

**E0714** to **E0718** cover every vector method refusal. `movemask` has no lane-count refusal: above 32 lanes it answers an `i64`.

| Code | Factory | Trigger |
|---|---|---|
| **E0714** | `vector_method_unknown(vec_type, method)` | `f32x8::frobnicate()` — method name not in the table |
| **E0714** | `vector_op_needs_instance_receiver(vec_type, method)` | `f32x8::sum(v)` — type-name spelling of an instance op |
| **E0714** | `vector_op_needs_type_receiver(vec_type, method)` | `v.splat(x)` — value spelling of a type-name op |
| **E0715** | `vector_method_arity(vec_type, method, expected, got)` | `a.fma(b)` — wrong number of arguments |
| **E0716** | `vector_method_arg_type(vec_type, method, expected, got)` | `a.fma(b, 7)` — arg type mismatch |
| **E0716** | `vector_lane_index_out_of_range(vec_type, idx, lanes)` | `v[4]` on `f64x4` — lane index outside `[0, lanes)` |
| **E0716** | `vector_lane_index_not_const(vec_type)` | `v[i]` with non-const `i` |
| **E0716** | `vector_shuffle_index_out_of_range(vec_type, idx, lanes)` | `v.shuffle([4, …])` with out-of-range literal |
| **E0716** | `vector_shuffle_index_not_const(vec_type)` | `v.shuffle(idx)` with variable or non-const-foldable mask |
| **E0716** | `vector_shuffle_result_shape(vec_type, count, result)` | `v.shuffle([0, 1, 2])` on `i32x4` — 96 bits is no vector |
| **E0716** | `vector_convert_lane_count(to, method, from, from_lanes, to_lanes)` | `i32x4::convert(i16x8)` |
| **E0716** | `vector_saturate_not_narrowing(to, from)` | `i32x8::saturate(i16x8)` |
| **E0716** | `vector_reinterpret_width(to, from, from_bits, to_bits)` | `i32x8::reinterpret(i16x8)` |
| **E0717** | `vector_literal_lane_mismatch(vec_type, expected, got)` | `f32x8(1.0, 2.0)` — literal-list arity ≠ `lanes` |
| **E0718** | `vector_op_requires_float(vec_type, op)` | `a.fma(b, c)` on `i32x4` |
| **E0718** | `vector_op_requires_integer(vec_type, op)` | `v.movemask()` on float lanes |
| **E0718** | `vector_lane_op_requires_integer(vec_type, op)` | `i32x4::convert(f32x4)`, `a.laneMin(…)` on an `f32x4` |
| **E0718** | `vector_op_requires_signed(vec_type, op)` | `v.abs()` on `u16x8` |
| **E0718** | `vector_dot_pairs_lanes(vec_type)` | `a.dotPairs(b)` on `u16x8` or `i64x4` |

Diagnostic recovery: every per-op `build_*` returns a typed `Error`
HIR expression (with the per-op result type) on rejection so
downstream passes keep walking the program. `walk_args_for_errors`
descends into the arguments to collect any nested diagnostics before
the recovery node returns.

## Codegen invariants

Codegen never user-facing-rejects a `VectorBuiltin` op — every sema
clean path must produce a lowerable HIR. When sema regresses,
codegen surfaces the breach through one of:

- `VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA` — arity mismatch.
- `VECTOR_BUILTIN_FMA_INTEGER_LEAKED_PAST_SEMA` — integer-lane FMA.
- `VECTOR_BUILTIN_BAD_LANE_TYPE` — the `HirType::Vec` did not map to
  an LLVM vector type.
- `INTERLEAVED_MEMBER_OUTSIDE_RECORD` / `INTERLEAVED_RECORDS_TOO_WIDE` — a
  `LoadInterleaved` whose record description does not fit.
- `VECTOR_BUILTIN_ALIGN_OVERRIDE_FAILED` — LLVM refused the element alignment.
  It takes one only on an instruction carrying a memory operand, so a refusal
  means the load or store the override was aimed at is not one.
- `VECTOR_BUILTIN_NO_BASIC_VALUE` — the intrinsic call site produced no value,
  which means the intrinsic was declared returning `void`.

These are `internal_err` markers — they raise `CodegenError::Internal`
and fail-loud during testing.

## Conventions enforced by CI watchdogs

- LLVM SSA labels (`"vec.fma"`, `"vec.load"`, …) live in
  `axle_codegen_lowering::labels::LL_VEC_*`. `axle_internal_lint`'s `inline-symbol-literal`
  rejects any hand-typed `"vec.…"` string.
- LLVM intrinsic names go through `labels::ll_*_intrinsic` factories.
- Runtime trampoline symbol names go through
  `axle_common::abi::symbol::{SIMD_INIT, simd_fma_symbol}`.
  The same rule rejects any hand-typed `"__axle_simd_*"` string in compiler crates.
- Lane scalar name (`"f32"`, `"i64"`, …) is always read from
  `VectorElem::name()` — never re-derived locally in either sema or
  codegen.

## See also

- [`vec-types.md`](vec-types.md) — `HirType::Vec`, parser, shape helpers
- [`vector-arith.md`](vector-arith.md) — `a + b`, `a & b`, `v >> n` etc.
- [`cpu-dispatch.md`](cpu-dispatch.md) — the runtime trampoline implementation
- [`../errors/codes/simd.md`](../errors/codes/simd.md) — SIMD vector method dispatch (E0714-E0718)
- `tests/samples/compile_pass/simd/{splat_fma_sum,load_store_reduce,dot_product,lane_extract,withlane_roundtrip,instance_reduce}.axle` — working end-to-end fixtures

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| `movemask` on float lanes | not built; sema refuses it with **E0718** | `vector_builtins/mask.rs::check_movemask_shape` in sema, with a sign-bit bitcast in `axle_codegen_lowering/src/vector_builtins/comparison/mask.rs::lower_movemask` |
| An aligned (`align 64`) vector access whose index is a multiple of the lane count | not built; the access carries the element alignment | the `index_divisibility` analysis described in [`vec-types.md`](vec-types.md#the-alignment-of-an-indexed-load--store) |

[`axle_hir_core::vector::VectorOp`]: /crates/0-base/axle_hir_core/src/vector/op.rs
