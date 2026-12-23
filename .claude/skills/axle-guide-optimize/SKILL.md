---
name: axle-guide-optimize
description: "How to make an Axle program faster — measure first with `axle bench`, read the whole IR with `--emit=llvm`, name the HIR pass that should have fired and did not, and fix it in sema by stamping the missing fact rather than hacking codegen. Covers the catalogue of missing facts (bounds and guard elision, loop form, call effects, strings, aliasing and metadata, memory tiers), the four storage tiers as a tax, the harness and profiling tools, and the accepted refusals. Load for any benchmark, speedup, IR-reading or performance-regression question."
---

# Axle — making it faster

Measure first, then read the IR in full, then move the fix up to sema. An
unmeasured intuition is a rumour, and an optimisation written in codegen buys
the benchmark and sells the contract.

## The rule

**An optimisation is never done in codegen.** A sub-optimal IR means sema did
not prove a fact: a `hir_passes` transform that did not fire, or a
`hir_analyses` pass that did not stamp. The fix lives in sema, in the pass that
should have concluded it.

**`-O1` is the reference level.** At `-O0` neither engine runs — the LLVM pass
pipeline does not execute and `AnalyzeOptions::optional_passes` is `Floor` — so
comparing `-O0` to anything measures the presence of a pipeline, not the quality
of a fact.

**The catalogue is organised by missing fact**, not by symptom, level or bench:
the fact, the pass that would stamp it, and what blocks it today. An entry whose
only effect is on `-O0` emission is build comfort, not a missing fact.

## Measure, then read

- @.claude/roadmap/optimisations.md — the catalogue: the fact the compiler could establish and does not, the pass that would stamp it, the prerequisite that blocks it, and the refusals with their measured reason.
- @.claude/roadmap/perf.md — the numbered `§6.x` items: LLVM metadata, the arena tier, codegen emission shape, build time.
- @.claude/roadmap/README.md — the `§N.M` id map, so a citation from a comment or a fiche lands in the right file.
- @.claude/audit/AXLE_PERF_DEBUG_GUIDE.md — the tooling: benchmarking, reading IR and asm, profiling, LLVM verify, debugging the generated binary.
- @docs/internal/overview/pipeline.md — the HIR-optimisation catalogue and the LLVM emission policies whose attributes are quoted by the bench audits.

## Where the facts live

- @docs/internal/sema/transforms/overview.md — the pre-check and post-check halves, the schedules, and the `PassTier` each transform declares (CONV-037).
- @docs/internal/sema/analyses/decision-journal.md — what a pass concluded *and what it refused*, which is what the introspection tools read back.
- @docs/internal/sema/analyses/value-range.md — guard elision: a runtime check is dead once sema can prove the fact it tests.
- @docs/internal/sema/analyses/relational.md — the same, reasoning between variables rather than per value.
- @docs/internal/codegen/optimization/overview.md — the annotation catalogue the adjustments below feed.
- @docs/internal/codegen/optimization/attrs-fn.md — what each function attribute buys, and which sema analysis computes it.
- @docs/internal/codegen/optimization/metadata.md — `!range`, `!nonnull`, loop metadata; @docs/internal/codegen/optimization/tbaa.md and @docs/internal/codegen/optimization/branch-weights.md for the alias tags and the branch weights.

## The four tiers are a tax

Every object one tier above its minimum is paid for on every execution. The
compiler picks the tier; the question is whether it picked the lowest one.

- @docs/internal/memory/tiers/overview.md — the tiers side by side, and the tier decision as a stamped HIR variant.
- @docs/internal/memory/ownership/escape-analysis.md — the analysis that decides which `new T(...)` can live on the stack.
- @docs/internal/memory/ownership/arena-promotion.md — the analysis that moves an escaping allocation from the heap to the arena.
- @docs/internal/memory/runtime/allocator-routing.md — sema decides the tier, codegen reaches the symbol.
- @docs/internal/memory/tiers/arena.md, @docs/internal/memory/tiers/shared-refcount.md — the two tiers a promotion usually targets, and what each costs.

## Related

- @docs/internal/sema/analyses/effects.md — `may_throw` and purity: an exception poll and a `nounwind` attribute are the same fact read twice.
- @docs/internal/sema/analyses/tail-call-inline.md — `tail_call` and `inline_decision`, the two interprocedural facts.
- @docs/internal/codegen/optimization/const-div.md — the constant-divisor path, and what an absent range forces it to keep.
- The vectorisation half of the same work lives in the SIMD router: `axle-docs-simd`.

## One benchmark or a whole sweep

This skill is the **single-benchmark workflow**. For a sweep across the tree — an inventory of
opportunities, the `-O 0`/`-O 2` comparison, the missing attributes table, a prioritised plan — load
`axle-guide-perf-hunt`, then `axle-perf-sema`, `axle-perf-codegen` and `axle-perf-runtime` for the layer you are
in. `axle-guide-mcp` (`axle_why`, `axle_matrix`) is the cheapest way to see a refusal and to attribute an effect to a pass.
