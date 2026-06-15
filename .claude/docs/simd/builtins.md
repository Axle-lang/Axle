# SIMD builtins — every `VectorOp` variant end-to-end

Each of the 12 [`axle_hir::VectorOp`] variants is documented below
with its surface syntax, sema arity / arg validators, codegen
lowering (LLVM op or runtime trampoline), result type, and the error
codes it can mint.

`HirCallTarget::VectorBuiltin { shape: VectorShape, op: VectorOp }` is
the single HIR variant covering every SIMD op (sema's `make_vec_call`
builds it, codegen's `vector_builtins::lower` consumes it).

## Surface API at a glance

```axle
// Broadcast a scalar to every lane.
let v : f64x4 = f64x4.splat(0.0);

// Literal-list constructor — exactly `lanes` args of the lane scalar.
let v : f64x4 = f64x4(1.0, 2.0, 3.0, 4.0);

// Typed `<lanes x elem>` load / store at `&buf[i]`, align=1.
let v : f64x4 = f64x4.load(buf, i);
f64x4.store(buf, i, v);

// Elementwise arithmetic — operands must share `(elem, lanes)`.
let s : f64x4 = a + b;
let p : f64x4 = a * b;
let d : f64x4 = a - b;
let q : f64x4 = a / b;
let r : f64x4 = a % b;

// Fused multiply-add (float lanes only — E0718 on integer lanes).
let r : f64x4 = f64x4.fma(a, b, c);          // a * b + c

// Horizontal reductions to the lane scalar.
let total : f64 = f64x4.sum(v);
let hi    : f64 = f64x4.max(v);
let lo    : f64 = f64x4.min(v);

// Masked blend.
let blended : f64x4 = f64x4.select(mask, a, b);

// Lane permutation by a compile-time const index vector.
let rev : f64x4 = f64x4.shuffle(v, [3, 2, 1, 0]);

// Lane equality — result carries `-1` in matching lanes, `0` elsewhere.
// Receiver is the vector type name; the two operands are positional.
let m : i32x4 = i32x4.eq(a, b);

// Pack each lane's MSB into the low `lanes` bits of an `i32`.
let bits : i32 = i32x4.movemask(m);
```

> **Receiver convention.** Every method form spelled here uses the
> **static-style** receiver — `Tx<L>.method(args)` — because sema's
> dispatch (`try_vector_method`) keys on the receiver type *name*
> (`Identifier("f32x8")`), not on the type of a local. An instance
> form like `v.sum()` on a `f64x4` local would need a separate
> primitive-method dispatch arm and is not wired today. The doc
> comments in `axle_hir/src/expr/vector_op.rs` describing
> `v.sum()` / `v.max()` / `v.min()` reflect the future surface;
> the working form today is `f64x4.sum(v)` etc.

See [`vec-types.md`](vec-types.md) for the supported `(elem, lanes)`
shapes.

## Dispatch model

Sema routes every surface form through `make_vec_call`, which:

1. flips `HirProgram::uses_simd = true` (gates the
   `__axle_simd_init` call in `main`);
2. builds `HirExpr::Call { target: HirCallTarget::VectorBuiltin { shape, op }, args }`
   with the per-op result type (see the per-op table below).

Detection at the call site:

| Source | Sema entry |
|---|---|
| `Tx<L>.method(args)` | `vector_builtins::try_vector_method` (off `dispatch::calls::method_call`) |
| `Tx<L>(args…)` (literal-list) | `vector_builtins::try_vector_construct` (off `dispatch::calls::function_call`) |
| `vec ⊕ vec` (arith) | `expr::binary::arith::check` — see [`vector-arith.md`](vector-arith.md) |

`vector_builtins/mod.rs` does the `method` → `VectorOp` resolution
via `method_to_op`, then delegates to a per-op file (`splat.rs`,
`fma.rs`, `reduce.rs`, `memory.rs`, `blend.rs`, `cmp.rs`, `mask.rs`).
Shared validators live in `shape.rs` (`type_matches_scalar`,
`check_array_buf_arg`, `check_integer_index_arg`,
`check_shuffle_indices_arg`).

Codegen's `vector_builtins/mod.rs::lower` mirrors the same split —
one match arm per `VectorOp` calling into the matching file.

## Result-type table

`make_vec_call` derives the result `HirType` from `shape` + `op`:

| Op | Result |
|---|---|
| `Splat`, `Load`, `Fma`, `Select`, `Shuffle`, `LiteralConstruct` | `Vec<elem, lanes>` (= `shape.vec()`) |
| `Eq` | integer-mask `Vec<int_elem, lanes>` (= `shape.integer_mask().vec()`) — `f32xN` → `i32xN`, `f64xN` → `i64xN`; integer shapes stay themselves |
| `Sum`, `Max`, `Min` | `elem` (= `shape.elem.to_hir_type()`) |
| `Store` | `Unit` |
| `Movemask` | `i32` |

## Per-op specification

### `Splat` — `Tx<L>.splat(v)`

Broadcast a single scalar to every lane.

- **Arity**: 1.
- **Args**: `(v : elem)` — sema checks via `type_matches_scalar`; mismatch fires **E0716**.
- **Sema**: `vector_builtins/splat.rs::build_splat`.
- **Codegen**: `vector_builtins/splat.rs::lower_splat`:
  1. `insertelement undef, v, i32 0` → 1-lane scratch;
  2. `shufflevector scratch, undef, <lanes x i32> zeroinitializer` → broadcast.
  - LLVM lowers the shuffle to the host's broadcast instruction
    (`vbroadcastss` on AVX, `dup` on NEON, `pshufd` on SSE2, …).

### `LiteralConstruct` — `Tx<L>(v0, v1, …, v{L-1})`

Bare type-name constructor; not a method.

- **Arity**: exactly `lanes`. Mismatch fires **E0717** (`vector_literal_lane_mismatch`).
- **Args**: each `v_i : elem` — per-arg `type_matches_scalar`; per-mismatch **E0716**.
- **Sema**: `vector_builtins/splat.rs::build_literal_construct` (reached from `try_vector_construct`).
- **Codegen**: `vector_builtins/splat.rs::lower_literal_construct` — chained `insertelement undef, v_i, i32 i` over each lane.

### `Load` — `Tx<L>.load(buf, i)`

Typed `<L x elem>` load at `&buf[i]`, `align 1`.

- **Arity**: 2.
- **Args**: `(buf : elem[] | elem[N], i : integer)`. `check_array_buf_arg` peels indexable types and checks the element type (E0716 on mismatch); `check_integer_index_arg` accepts any integer width (codegen widens to `i64` via `compute_index_gep`).
- **Sema**: `vector_builtins/memory.rs::build_load`.
- **Codegen**: `vector_builtins/memory.rs::lower_load`:
  1. `compute_index_gep` (the same helper scalar `buf[i]` uses) — handles static and dynamic arrays uniformly;
  2. `load <L x elem>, ptr %gep`;
  3. `inst.set_alignment(1)` — the user-level contract on `&buf[i]` makes no alignment guarantee, so an aligned load would risk `SIGSEGV` on misaligned offsets.

### `Store` — `Tx<L>.store(buf, i, v)`

Typed `<L x elem>` store at `&buf[i]`, `align 1`. Result is `Unit`.

- **Arity**: 3.
- **Args**: `(buf : elem[] | elem[N], i : integer, v : Vec<elem, lanes>)`. Same buf/idx checks as `Load`; `v` validated via `shape.matches_vec`.
- **Sema**: `vector_builtins/memory.rs::build_store`. `VectorOp::has_side_effect() == true` — codegen will NOT treat the call as side-effect-free.
- **Codegen**: `vector_builtins/memory.rs::lower_store`:
  1. `compute_index_gep`;
  2. `store <L x elem> %v, ptr %gep`;
  3. `inst.set_alignment(1)`;
  4. Returns `i8 0` (the canonical `Unit` value) so value-flow stays uniform with scalar statements.

### `Fma` — `Tx<L>.fma(a, b, c) = a * b + c`

Fused multiply-add — float lanes only.

- **Arity**: 3.
- **Args**: each `Vec<elem, lanes>`.
- **Sema**: `vector_builtins/fma.rs::build_fma`:
  - `!shape.elem.is_float()` → **E0718** (`vector_op_requires_float`).
  - Per-arg `shape.matches_vec` → **E0716** on shape mismatch.
- **Codegen**: `vector_builtins/fma.rs::lower_fma`:
  - **Runtime kernel path** (when `has_runtime_kernel(shape)` — see below). Allocates 4 entry-block `alloca <L x elem>` slots (`a`, `b`, `c`, `out`), spills the three input vectors, calls `__axle_simd_fma_<elem>x<lanes>(a*, b*, c*, out*)`, reloads from `out`. The symbol is built via `axle_common::abi::symbol::simd_fma_symbol(elem_tag, lanes)`.
  - **Inline intrinsic path** (every other shape). Declares `llvm.fma.v<lanes>f<bits>` lazily via `labels::ll_fma_intrinsic` and emits a `call` with the three vector args. LLVM legalises per the compile-time `target-features` baseline.

The four runtime-kernel shapes are exactly `f32x4`, `f32x8`,
`f64x2`, `f64x4` — codified in `vector_builtins/mod.rs::has_runtime_kernel`.

### `Sum` — `Tx<L>.sum(v)`

Horizontal reduce-add to the lane scalar.

- **Arity**: 1.
- **Args**: `(v : Vec<elem, lanes>)`.
- **Sema**: `vector_builtins/reduce.rs::build_reduce` (also handles `Max` / `Min`).
- **Codegen**: `vector_builtins/reduce.rs::lower_sum`:
  - **Runtime kernel path** (float lane + `has_runtime_kernel`). Spills `v` to alloca, scalar output alloca, calls `__axle_simd_reduce_fadd_<elem>x<lanes>(in*, out*)`, reloads. Symbol built via `simd_reduce_symbol(op_tag, elem_tag, lanes)` where `op_tag` comes from `VectorOp::reduce_op_tag()` (`Sum → "fadd"`).
  - **Inline float path**. `llvm.vector.reduce.fadd.v<lanes>f<bits>` with a `0.0` accumulator seed.
  - **Inline integer path**. `llvm.vector.reduce.add.v<lanes>i<bits>` — no accumulator (matches LLVM's integer reducer signature).

### `Max` / `Min` — `Tx<L>.max(v)` / `Tx<L>.min(v)`

Horizontal reduce-max / reduce-min.

- **Arity**: 1; same arg shape as `Sum`.
- **Sema**: shared with `Sum` via `build_reduce`.
- **Codegen**: `vector_builtins/reduce.rs::lower_reduce_minmax`:
  - **Runtime kernel path** (float lane + `has_runtime_kernel`). Same `__axle_simd_reduce_<op>_…` symbol family with `op_tag` = `"fmax"` / `"fmin"`.
  - **Inline float path**. `llvm.vector.reduce.fmax/fmin.v<lanes>f<bits>`.
  - **Inline integer path**. `llvm.vector.reduce.smax/smin.v<lanes>i<bits>` — Axle treats integer vectors as **signed** by default (matches the scalar `i32` / `i64` semantics). An `umax` / `umin` helper is reserved in `labels::ll_reduce_umax_intrinsic` for future unsigned-lane work.

### `Select` — `Tx<L>.select(mask, a, b)`

Masked blend.

- **Arity**: 3.
- **Args**:
  - `mask : Vec<int_lanewidth, lanes>` — sema computes the integer mask shape via `shape.integer_mask()` (`f32xN ↔ i32xN`, `f64xN ↔ i64xN`, integer-elem shapes mask to themselves) and rejects mismatches with **E0716** tagged `"select"`.
  - `a`, `b : Vec<elem, lanes>` — rejected with **E0716** tagged `"select (a)"` / `"select (b)"` for per-operand attribution.
- **Sema**: `vector_builtins/blend.rs::build_select`.
- **Codegen**: `vector_builtins/blend.rs::lower_select`:
  1. `icmp ne <mask vector>, 0` → collapses the integer mask to `<lanes x i1>`;
  2. `select <Nxi1>, <NxT> a, <NxT> b` → blended `<NxT>`.
  - LLVM lowers to `blendv*` / `vpblendvb` on x86, masked moves on AVX-512, conditional select on NEON.

### `Shuffle` — `Tx<L>.shuffle(v, indices)`

Permute lanes of `v` by a compile-time const `i32[lanes]` index array.

- **Arity**: 2.
- **Args**:
  - `v : Vec<elem, lanes>` — **E0716** on shape mismatch.
  - `indices : i32[lanes]` (static-size array of `i32`). `check_shuffle_indices_arg` verifies the surface type; the per-entry range check (each entry in `[0, 2·lanes)`) is deferred until int-eval extends to array literals.
- **Sema**: `vector_builtins/blend.rs::build_shuffle`.
- **Codegen**: `vector_builtins/blend.rs::lower_shuffle`:
  - `shufflevector v, undef, <indices>`. LLVM requires the mask operand to be a **constant** `<lanes x i32>` vector; sema is the only line of defence (a non-const reaching codegen would be rejected by LLVM IR verification at link time).

### `Eq` — `Tx<L>.eq(a, b)`

Lane-wise equality. Result is the **integer-mask** shape
`shape.integer_mask()` — `f32xN` → `i32xN`, `f64xN` → `i64xN`, integer
shapes unchanged. Sema stamps that shape on the call type and codegen
emits the matching `sext`, so the two crates agree.

- **Arity**: 2.
- **Args**: each `Vec<elem, lanes>`.
- **Sema**: `vector_builtins/cmp.rs::build_eq`.
- **Codegen**: `vector_builtins/cmp.rs::lower_eq`:
  - Float lanes: `fcmp oeq` (**O**rdered — both operands non-NaN) → `<Nxi1>`.
  - Integer lanes: `icmp eq` → `<Nxi1>`.
  - Both followed by `sext <Nxi1>` to the **integer-mask** lane width
    (`shape.integer_mask()`): for float lanes the bit-equivalent integer
    vector (`f32xN` → `i32xN`, `f64xN` → `i64xN`), since `sext` into a
    float vector is illegal IR; for an already-integer shape the mask
    shape equals the operand shape. The result carries `-1`
    (all-bits-set) in matching lanes and `0` elsewhere.
  - The shape design is deliberate: the `-1 / 0` integer mask feeds
    directly into [`Movemask`] without an intermediate bitcast.

### `Movemask` — `Tx<L>.movemask(v)`

Pack each lane's MSB into the low `lanes` bits of an `i32`. Canonical
post-comparison reducer for SwissTable probing.

- **Arity**: 1.
- **Args**: `(v : Vec<elem, lanes>)`. Sema only validates the shape via `shape.matches_vec` — it does **not** reject float lanes today (the file-level comment in `mask.rs` overstates the check). Codegen is the actual line of defence: a float-lane `Movemask` raises `internal_err(VECTOR_BUILTIN_BAD_LANE_TYPE)`. Float-lane support would need a sign-bit bitcast to the integer-lane shape before the compare; the path is intentionally deferred.
- **Sema**: `vector_builtins/mask.rs::build_movemask`. `VectorOp::requires_float()` returns `false` for `Movemask`, consistent with "integer lanes today, float lanes need extra IR".
- **Codegen**: `vector_builtins/mask.rs::lower_movemask`:
  1. `icmp slt v, 0` → `<lanes x i1>` (bit set ⇔ lane MSB was set);
  2. `bitcast <lanes x i1>` → `i<lanes>` (via `Context::custom_width_int_type(NonZeroU32::new(lanes))`);
  3. `zext i<lanes>` → `i32`.
  - LLVM folds the chain to the host's native bit-mask instruction
    (`pmovmskb` for `i8x16`, NEON `vqmovn` / `vshrn` shapes, etc.).

## Errors — E0714 … E0718

| Code | Factory (`axle_sema::error::msg::simd`) | Trigger |
|---|---|---|
| **E0714** | `vector_method_unknown(vec_type, method)` | `f32x8.frobnicate()` — method name not in the table |
| **E0715** | `vector_method_arity(vec_type, method, expected, got)` | `f32x8.fma(a, b)` — wrong number of arguments |
| **E0716** | `vector_method_arg_type(vec_type, method, expected, got)` | `f32x8.fma(i32, f32x8, f32x8)` — arg type mismatch |
| **E0717** | `vector_literal_lane_mismatch(vec_type, expected, got)` | `f32x8(1.0, 2.0)` — literal-list arity ≠ `lanes` |
| **E0718** | `vector_op_requires_float(vec_type, op)` | `i32x4.fma(...)` — float-only op on integer lanes (carries a hint suggesting scalar arithmetic on integer-lane vectors) |

Diagnostic recovery: every per-op `build_*` returns a typed `Error`
HIR expression (with the per-op result type) on rejection so
downstream passes keep walking the program. `walk_args_for_errors`
descends into the arguments to collect any nested diagnostics before
the recovery node returns.

## Codegen invariants — `axle_codegen::error::msg::*`

Codegen never user-facing-rejects a `VectorBuiltin` op — every sema
clean path must produce a lowerable HIR. When sema regresses,
codegen surfaces the breach through one of:

- `VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA` — arity mismatch (sema's
  `vector_method_arity` should have rejected).
- `VECTOR_BUILTIN_FMA_INTEGER_LEAKED_PAST_SEMA` — integer-lane FMA
  reached codegen (sema's E0718 path should have rejected).
- `VECTOR_BUILTIN_BAD_LANE_TYPE` — the `HirType::Vec` did not map to
  an LLVM vector type, or `Movemask` was called on a float-lane
  shape that codegen does not lower today.
- `VECTOR_BUILTIN_ALIGN_OVERRIDE_FAILED` — the `set_alignment(1)`
  call on a `Load` / `Store` instruction failed (inkwell API drift).
- `VECTOR_BUILTIN_NO_BASIC_VALUE` — an intrinsic call returned a
  non-basic value (LLVM API drift).
- `VECTOR_BUILTIN_UNSUPPORTED_OP` — `reduce_op_tag()` returned `None`
  for a reducer that reached `emit_runtime_reduce` (would only fire
  if `lower_sum` / `lower_reduce_minmax` were given a non-reducer
  `VectorOp` by mistake).

These are `internal_err` markers — they raise `CodegenError::Internal`
and are intended to fail-loud during testing. Production builds rely
on sema rejecting bad shapes earlier.

## Conventions enforced by CI watchdogs

- LLVM SSA labels (`"vec.fma"`, `"vec.load"`, …) live in
  `axle_codegen::labels::LL_VEC_*`. `check_no_inline_ll_label.sh`
  rejects any hand-typed `"vec.…"` string.
- LLVM intrinsic names go through `labels::ll_*_intrinsic` factories.
- Runtime trampoline symbol names go through
  `axle_common::abi::symbol::{SIMD_INIT, simd_fma_symbol, simd_reduce_symbol}`.
  `check_no_inline_abi_symbol.sh` rejects any hand-typed
  `"__axle_simd_*"` string in compiler crates.
- Lane scalar name (`"f32"`, `"i64"`, …) is always read from
  `VectorElem::name()` — never re-derived locally in either sema or
  codegen.

## See also

- [`vec-types.md`](vec-types.md) — `HirType::Vec`, parser, shape helpers
- [`vector-arith.md`](vector-arith.md) — `a + b` etc.
- [`cpu-dispatch.md`](cpu-dispatch.md) — the runtime trampoline implementation
- [`../errors/catalogue.md`](../errors/catalogue.md) §"SIMD vector method dispatch"
- `tests/samples/compile_pass/simd/{splat_fma_sum,load_store_reduce,dot_product}.axle` — working end-to-end fixtures

[`axle_hir::VectorOp`]: ../../../crates/axle_hir/src/expr/vector_op.rs
[`Movemask`]: #movemask--vmovemask
