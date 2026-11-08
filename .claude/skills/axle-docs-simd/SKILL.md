---
name: axle-docs-simd
description: "Axle's SIMD subsystem — the `Vec<elem, lanes>` type family, the `VectorOp` builtins end to end (splat, load/store, fma, sum/max/min, compare + movemask, select, shuffle, lane extract/insert), vector arithmetic and bitwise operators, the sema auto-vectorize rewrite plus `@vectorize` / `@unroll` loop hints, target-feature detection (`SimdCapabilities`), and the runtime CPU multi-version dispatch kernels. Load for anything touching vector types, vector builtins, or automatic vectorisation."
---

# Axle — SIMD

A fully-typed vector surface lowered through one HIR variant
(`HirCallTarget::VectorBuiltin`), plus two auto-vectorisation paths for
ordinary scalar loops. Design and code move together here: the folder documents
lexer → sema → HIR → codegen → runtime for the whole subsystem.

## Read first

- @.claude/docs/simd/README.md — the capability/status table: what is shipped, what is partial, and the surface ops list.
- @.claude/docs/simd/vec-types.md — `HirType::Vec`: the lane element kinds and how the type is spelled and mapped to LLVM.

## Builtins

- @.claude/docs/simd/builtins.md — the index over every `VectorOp` variant: surface syntax, sema arity/arg validation, codegen lowering, runtime, per variant.
- @.claude/docs/simd/builtins/construct-and-memory.md — `Splat`, `LiteralConstruct`, `Load`, `Store`.
- @.claude/docs/simd/builtins/arithmetic-and-reduction.md — `Fma`, `Sum`, `Max`, `Min`.
- @.claude/docs/simd/builtins/compare-and-mask.md — `Eq`, `Lt`, `Gt`, `Movemask`, `EqMovemask`, `Select`, `Shuffle`: mask representation and NaN behaviour.
- @.claude/docs/simd/builtins/lanes.md — `Extract` and `Insert`.
- @.claude/docs/simd/builtins/lanewise.md — the nine lane-by-lane integer operations (`LaneMin`, `LaneMax`, `Abs`, saturating add/sub, `MulHigh`, `DotPairs`, `LeadingZeros`, …): each must match the lane's signedness exactly.
- @.claude/docs/simd/builtins/convert.md — `Convert`, `Saturate`, `Reinterpret`: changing the lane type, with sign and overflow behaviour stated.

## Operators

- @.claude/docs/simd/vector-arith.md — lane-wise `+ - * / %` and `& | ^ ~ << >> >>>` between matching shapes, and where the divisor guard sits.

## Vectorisation

- @.claude/docs/simd/auto-vectorize.md — the two complementary paths: the sema rewrite of an affine element-wise loop (vector main loop + scalar tail) and the `@vectorize` / `@unroll` hints delegated to LLVM's loop pipeline.

## Dispatch and target features

- @.claude/docs/simd/cpu-dispatch.md — the runtime that gives one binary the best implementation of FMA and the horizontal reductions, selected at process startup.
- @.claude/docs/simd/target-features.md — `SimdCapabilities` and `host_simd_capabilities`: the coarse lane-width snapshot derived from the host feature string.

## Related

- @.claude/docs/errors/codes/simd.md — the dispatch errors and the `@vectorize` width gate.
- @.claude/docs/sema/transforms/gather-prefetch.md — the pass that anticipates the load the hardware cannot.
- @.claude/docs/codegen/optimization/metadata.md — the `!llvm.loop.*` metadata the hints become.
