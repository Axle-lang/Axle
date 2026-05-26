# SIMD CPU dispatch

Same binary on a 2010 Westmere CPU and a 2023 Zen 4 — Axle programs
that use SIMD pick the best implementation of each kernel at process
startup, without any per-call overhead in user code.

This page explains how. The user-facing API is documented in
[SIMD and auto-vectorisation](../language/simd.md); here we look at
the dispatch model under it.

## The problem

Modern x86-64 CPUs span four microarchitecture levels (Red Hat /
glibc convention):

| Level | Features added |
|---|---|
| Baseline (v1) | SSE2 (required by x86-64 itself) |
| v2 | SSE3, SSSE3, SSE4.1, SSE4.2, POPCNT |
| v3 | AVX, AVX2, FMA, BMI1, BMI2 |
| v4 | AVX-512 F + BW + CD + DQ + VL |

A binary compiled with `-march=x86-64-v3` (assuming AVX2 + FMA)
runs ~2× faster than `-march=x86-64` for SIMD-heavy code — but
crashes with `SIGILL` on an older CPU. The usual answer is to ship
per-level binaries (Steam Runtime, RHEL multi-arch packages), but
that doubles or triples deployment artefacts.

Axle wants one binary that works on every x86-64 host AND uses the
best SIMD on each one.

## The model

For each SIMD kernel that actually benefits from CPU-specific
instructions (currently FMA and horizontal reductions), the runtime
provides:

- **N variants** with different `#[target_feature]` annotations
  (baseline scalar loop, AVX2+FMA inline intrinsics, future AVX-512).
- **One trampoline** with a stable `__axle_simd_<op>_<shape>` symbol
  exposed to generated code.
- **One static `AtomicPtr<()>` slot** per (op, shape) that holds the
  selected variant's function pointer.

At process startup, a CPU probe via `cpuid` selects the highest
level the host supports, and `install()` stores the matching variant
into every slot with `Ordering::Release`. From then on, every
SIMD call from generated code is one `Ordering::Relaxed` load + one
indirect call — predicted perfectly by the branch-target predictor
after the first call.

The pattern is the same one used by `glibc`, `openssl`, `ffmpeg`,
Rust's `multiversion` crate, and every modern game engine. On
x86-64 it costs 1-2 cycles per call ; usually hidden by
instruction-level parallelism behind the surrounding code.

## ABI

Kernel trampolines take **pointer arguments** rather than vector-typed
register arguments :

```text
__axle_simd_fma_f64x4(a*, b*, c*, out*)        — 4 pointers
__axle_simd_reduce_fadd_f64x4(in*, out*)       — 2 pointers
```

This is intentional. x86-64 SysV passes `__m256` in YMM registers ;
Windows x64 passes it as a hidden pointer. Two different ABIs to
maintain per kernel. The pointer-based ABI is identical on every
target — and the caller already allocates each operand in an
`alloca` (the user's `let v : f64x4 = …;` lowers to one), so the
spill is paid for by the source-level binding, not by the call
boundary.

## When the dispatch runs

`__axle_simd_init` is called from generated `main` as one of the
first prologue statements — **but only when the program actually
uses SIMD**. Sema's `vector_builtin::make_vec_call` flips
`HirProgram::uses_simd` the first time it lowers a `VectorBuiltin`
call ; codegen's `functions::main_prologue::emit_simd_init` consults
the flag. Binaries that never touch SIMD emit zero
`__axle_simd_init` references in the IR — they don't pay the ~80
cycles of `cpuid` probing or the 16 atomic stores.

## Layout in the source tree

| Concern | Location |
|---|---|
| CPU detection | `crates/axle_runtime/src/simd_dispatch/cpu_features.rs` |
| FMA kernels + trampoline | `crates/axle_runtime/src/simd_dispatch/fma.rs` |
| Reduce kernels + trampolines | `crates/axle_runtime/src/simd_dispatch/reduce.rs` |
| Public `__axle_simd_init` entry | `crates/axle_runtime/src/simd_dispatch/mod.rs` |
| Codegen call-site lowering | `crates/axle_codegen/src/hir_codegen/vector_builtin/` |
| Sema dispatch | `crates/axle_sema/src/hir_builder/expr/dispatch/calls/vector_builtin/` |
| HIR variant | `axle_hir::HirCallTarget::VectorBuiltin { shape, op }` |
| `(elem, lanes)` wrapper | `axle_hir::VectorShape` |
| Symbol-name factories | `axle_common::abi::symbol::simd_fma_symbol / simd_reduce_symbol` |
| Init-gate flag | `axle_hir::HirProgram::uses_simd` (flipped by sema) |

Each kernel file uses a `define_*_shape!` macro to collapse the
4-shape duplication ; adding a new lane shape is one macro invocation
(~10 lines) plus an arm in the `pick`/`install` table.

## What's not multi-versioned

`Splat`, `LiteralConstruct`, `Load`, `Store`, `Select`, and `Shuffle`
are pure LLVM IR ops — they don't have CPU-specific intrinsics that
would benefit from runtime dispatch. They emit inline through
`axle_codegen::hir_codegen::vector_builtin/{splat,memory,blend}.rs`,
and LLVM's target-feature-aware legaliser picks the right instruction
sequence at compile time. Same applies to FMA and reductions for
shapes that aren't in the dispatch table today (`f32x16`, integer
reductions) — they get the inline `llvm.fma.*` / `llvm.vector.reduce.*`
intrinsic and rely on the compile-time `target-features` baseline.

## See also

- [SIMD and auto-vectorisation](../language/simd.md) — user-facing
  API.
- [Inlining and tail calls](./inlining-and-tail-calls.md) — same
  philosophy of "compile-time decision, no per-call dispatch
  overhead" applied to non-SIMD call sites.
