---
name: axle-docs-overview
description: "Axle compiler orientation — the compilation pipeline, the 27-crate workspace and its L0–L4 layering, the two L0 kernels (pass scheduler, fixpoint engines, abstract domains, guarded IR builder, exactly-once release), ports/target gating, the introspection surface, doc integrity and the watchdog suite. Load when the question is \"where does X live\", \"which layer may depend on which\", \"what runs when\", or before any change that crosses a crate boundary."
---

# Axle — overview and orientation

The map before the territory. Area specs live one level down (each has its own
skill); this one answers *where* and *in what order*.

Canonical companions: `ARCHITECTURE.md` (pipeline, 27 crates, L0–L4, R-01…R-09),
`CLAUDE.md` (navigation and build).

## Read first

- @.claude/docs/README.md — index of the whole tree, area by area, plus the status convention (`SPEC ONLY` / `PARTIAL` markers) that tells a shipped page from a design page.

## Orientation

- @.claude/docs/overview/philosophy.md — why Axle exists: Kotlin-like write-ability without GC and without a user-facing borrow checker, and the tradeoff it refuses.
- @.claude/docs/overview/pipeline.md — the whole chain end to end (`.axle` → lexer → parser → AST → sema → HIR → LLVM IR → object → `lld` → binary) and who owns each stage.
- @.claude/docs/overview/crate-layout.md — the workspace crates grouped in five layers L0–L4, and which layer may depend on which (R-01…R-09).
- @.claude/docs/north-star.md — the coherent **target** surface against where the shipped branch stands; tells an intended-but-unbuilt construct from an absent one.
- @.claude/docs/overview/ports.md — one module path, one implementation per target, with no `cfg` expression language (`@target(os = …)`).
- @.claude/docs/overview/introspection.md — asking the compiler why an optimisation did not apply: the `axle_mcp` tools over the decision journal and the pass trace.
- @.claude/docs/overview/profiler.md — `axle profile`: the hooks codegen emits, the per-thread call tree the runtime keeps, the dump and the name table, the flamegraphs, and what the profile cannot see.

## The L0 kernels

- @.claude/docs/overview/kernels.md — the two crates below every Axle domain type (`axle_sema_kernel`, `axle_codegen_kernel`) and what "language-agnostic mechanism" buys.
- @.claude/docs/overview/kernels/pass-scheduler.md — the pass driver every sema table rides: entries, tiers, ordering constraints, the opaque unit/sink/context it threads.
- @.claude/docs/overview/test-suite.md — every place the compiler is proven (units, invariants, samples, compile-and-run, IR guards, the IR floor, the sweeps, doc blocks, gates, fuzzing) and how to choose the layer for a new test.
- @.claude/docs/overview/kernels/dataflow.md — the reusable fixpoint solver skeletons (least fixpoint of a monotone predicate, per-domain instantiations).
- @.claude/docs/overview/kernels/annotations.md — the annotation engine: a `Registry` of `Spec`s and one `resolve` walk yielding the values a site states and the typed refusals.
- @.claude/docs/overview/kernels/induction.md — the induction algebra: polynomials over opaque keys, affine recurrences over a loop nest, the covered span and the wrap argument a precheck rests on.
- @.claude/docs/overview/kernels/domains.md — the abstract domains: the interval lattice, the difference-bound constraints, the bounds oracle.
- @.claude/docs/overview/kernels/graph.md — control-flow graphs and the dominance oracle over caller-minted node ids.
- @.claude/docs/overview/kernels/ir-builder.md — the guarded LLVM construction kernel `axle_codegen` builds its lowerers on.
- @.claude/docs/overview/kernels/ownership.md — exactly-once release: the ledger that makes a double free unrepresentable at L0.

## Keeping the repo honest

- @.claude/docs/overview/doc-integrity.md — what keeps this tree true: CONV-035, `axle_doccheck` (links, anchors, backticked paths, `file.rs:120` citations, closed-namespace names) and the mesh/coverage readings.
- @.claude/docs/overview/watchdogs.md — every gate under `tools/watchdogs/`, what each holds, and the harness that proves each still looks for something.
