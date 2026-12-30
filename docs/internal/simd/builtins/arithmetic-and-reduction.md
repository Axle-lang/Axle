# Arithmetic and reduction operations

**What.** The fused multiply-add `Fma` and the horizontal reductions `Sum`, `Max` and `Min`.

**Why.** Float kernels rely on the fused form, and reductions collapse a vector to one lane. `Fma` takes a runtime-kernel path on the four wired shapes of a target without FMA, and an LLVM intrinsic elsewhere. A float reduction is a fixed halving tree emitted inline; an integer one is the LLVM intrinsic.

**How.** Sema checks the operand shape. Codegen picks the fma kernel or intrinsic by the target, and emits every reduction inline.

This page covers four operations that combine or reduce vectors: `Fma`, `Sum`, `Max`, `Min`.

## `Fma` — `a.fma(b, c) = a * b + c`

Fused multiply-add — float lanes only.

- **Arity**: 3.
- **Args**: each `Vec<elem, lanes>`.
- **Sema**: `vector_builtins/instance.rs::build_fma`, routed from `instance::route`:
  - `!shape.elem.is_float()` → **E0718** (`vector_op_requires_float`).
  - Per-arg `shape.matches_vec` → **E0716** on shape mismatch.
- **Result**: `Vec<elem, lanes>` (= `shape.vec()`).
- **Codegen**: `vector_builtins/arithmetic/fma.rs::lower_fma`:
  - **Runtime kernel path** (when `RuntimeKernel::for_fma(cg, shape)` answers: the shape has a kernel **and** the compiled target has no FMA — see below). Allocates 4 entry-block `alloca <L x elem>` slots (`a`, `b`, `c`, `out`), spills the three input vectors, calls `__axle_simd_fma_<elem>x<lanes>(a*, b*, c*, out*)`, reloads from `out`. The symbol is built via `axle_common::abi::symbol::simd_fma_symbol(elem_tag, lanes)`. The declaration states what the trampoline touches (`fma.rs::trampoline_summary`): the three operands `readonly`, the answer `writeonly`, all four `nonnull`, `captures(none)` and `noalias`, `memory(argmem: readwrite, other: read, errnomem: write)`, `nounwind willreturn nofree`. Without it LLVM reads the call as writing every location, and spills and reloads every value of the loop around it.
  - **Inline intrinsic path** (every other case: a shape with no kernel, or any shape on a target with FMA). Declares `llvm.fma.v<lanes>f<bits>` lazily via `labels::ll_fma_intrinsic` and emits a `call` with the three vector args. Where the target has FMA that is one `vfmadd` (or `fmla`) per vector; where it has not, LLVM emits one exact libm `fma` call per lane.

The four runtime-kernel shapes are exactly `f32x4`, `f32x8`, `f64x2`, `f64x4` — codified in `vector_builtins/arithmetic/runtime_kernel.rs::RuntimeKernel`.

Whether the target has FMA comes from `CodegenOptions::simd`, which the driver fills from the CPU/feature pair stamped on every function (the answer sema plans against), so `--target-cpu native`, `x86-64-v3` or an AArch64 target inline the intrinsic and only the default x86-64 target keeps the kernel.

Both paths round once, so the choice never changes a result.

```text
a.fma(b, c)  ──► build_fma (float lanes, else E0718)
                    │
                    ▼
     RuntimeKernel::for_fma(shape) ?
       yes ─► spill a, b, c ─► call __axle_simd_fma_<elem>x<lanes> ─► reload out
       no  ─► call llvm.fma.v<lanes>f<bits>
```

## Summary by operation

| Builtin | Operands | Float lanes | Integer lanes |
|---|---|---|---|
| `Fma` | `a, b, c : Vec<elem, lanes>` (float only, E0718) | `llvm.fma.v<lanes>f<bits>`; `__axle_simd_fma_<elem>x<lanes>` on a `RuntimeKernel` shape when the target has no FMA | not built (E0718 in sema) |
| `Sum` | `v` | the halving tree of `fadd` | `llvm.vector.reduce.add`, no seed |
| `Max` | `v` | the halving tree of `a > b ? a : b` | `llvm.vector.reduce.smax` / `umax` by lane signedness |
| `Min` | `v` | the halving tree of `a < b ? a : b` | `llvm.vector.reduce.smin` / `umin` by lane signedness |

## Reduction operations — `Sum`, `Max`, `Min`

All three horizontal-reduction operations take a single vector and produce the lane scalar.

- **Arity**: 1; each takes only the receiver vector.
- **Sema**: `vector_builtins/instance.rs::build_reduction` (receiver-only check shared across the three).
- **Result**: `elem` (= `shape.elem.to_hir_type()`).

### The order of a float reduction is the language's

A float reduction is a **fixed halving tree**: the low half of the bundle is
combined lane by lane with the high half, and the result folded again, until
one lane is left. Codegen emits exactly that tree through the kernel engine
`FnBuilder::fold_lanes` (`axle_codegen_llvm_kernel::horizontal`), on every shape and
every target:

```text
f32x8 sum   [x0 x1 x2 x3 | x4 x5 x6 x7]
step 1      [x0+x4  x1+x5 | x2+x6  x3+x7]
step 2      [(x0+x4)+(x2+x6) | (x1+x5)+(x3+x7)]
step 3      answer
```

| Property | Why |
|---|---|
| The same bits on every machine and at every optimisation level | the order is written in the IR; no runtime kernel picks another one |
| `lanes` adds become `log2(lanes)` steps | the serial chain of an ordered `llvm.vector.reduce.fadd` is gone |
| No seed, so a sum of `-0.0` lanes is `-0.0` | an ordered reduction seeded with `+0.0` answered `+0.0` and added one step |
| Each `max` / `min` pair is `a > b ? a : b` / `a < b ? a : b` | the scalar `f32.max` / `f64.max` rule (`math.axle`), and on x86 one `maxps` / `minps` per step |

A NaN therefore answers as the scalar rule composed in the tree's order: one in
the low half loses to its partner, one in the last lane of the high half is
carried to the answer. The behaviour is deterministic; a program that wants a
NaN-propagating or a NaN-ignoring reduction tests for NaN itself.

Every step carries the function's fast-math flags. Under `@float(fast)` they
include `reassoc`, so LLVM may re-associate the tree further, which that mode
allows. `tests/samples/compile_pass/simd/float_reduction_halving_tree.axle`
holds the order, the signed zero and both NaN cases.

### `Sum` — `v.sum()`

- **Codegen**: `vector_builtins/arithmetic/reduce.rs::lower_sum` — `fold_lanes(v, LaneFold::Add)` on float lanes; `llvm.vector.reduce.add.v<lanes>i<bits>` on integer lanes, with no accumulator (integer addition is associative, so the back end's order is exact).

### `Max` / `Min` — `v.max()` / `v.min()`

- **Codegen**: `vector_builtins/arithmetic/reduce.rs::lower_reduce_minmax` — `fold_lanes(v, LaneFold::Max / Min)` on float lanes. On integer lanes the lane signedness picks the opcode (`shape.elem.is_signed()`): signed lanes emit `llvm.vector.reduce.smax/smin.v<lanes>i<bits>`, unsigned lanes (`u8x16`, …) emit `umax/umin`. The four intrinsic factories are `labels::ll_reduce_{smax,smin,umax,umin}_intrinsic`.

## Dispatch

All four operations follow the **instance receiver** path: `a.fma(b, c)`, `v.sum()`, `v.max()`, `v.min()` — the vector value is the receiver, routed through `dispatch_vec_instance` in sema.

## See also

- [`../cpu-dispatch.md`](../cpu-dispatch.md) — runtime kernel symbols and CPU dispatch mechanism

Samples: `tests/samples/compile_pass/simd/splat_fma_sum.axle` (`f64x4` FMA and `sum`), `tests/samples/compile_pass/simd/instance_reduce.axle` (the instance-form reductions) and `tests/samples/compile_pass/simd/float_reduction_halving_tree.axle` (the tree's order and NaN rule).

The float `sum` IR shape is pinned by `crates/6-tools/axle_cli/tests/integration/fast_float_reduction.rs`, the tree itself by the kernel tests in `axle_codegen_llvm_kernel/src/builder/operators/horizontal.rs`.

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| `fma` on integer lanes | not built, by design: sema refuses it with **E0718**, and the lowering reports an internal error if one reaches it | `vector_builtins/instance.rs::build_fma` (sema) |
| A float reduction in another order (sequential, NaN-propagating, NaN-ignoring) | not built, by design: the halving tree is the one order the language defines, the same on every target | a second `LaneFold` in `axle_codegen_llvm_kernel::horizontal`, with its own surface name |
