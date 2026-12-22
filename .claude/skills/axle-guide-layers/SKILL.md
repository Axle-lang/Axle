---
name: axle-guide-layers
description: "How to respect the Axle layering — the 39-crate workspace and its L0–L4 levels, the R-01…R-09 rules, the rule that dependencies descend while data returns upward through return values, the four L0 crates and their purity boundary, what belongs in which crate, and where a shared mechanism or a new crate goes. Load before adding a crate, a dependency edge, a module that crosses phases, or when a `use` looks like it climbs."
---

# Axle — the layers

Dependencies go **down**; data comes back **up** through return values. That
symmetry holds whatever the depth, and a rising edge is a dead design, not a
shortcut. The mechanical verdict is `tools/watchdogs/check_layers.sh`.

## The map

```
L4  axle_cli, axle_lsp, axle_bench, axle_stdlib_drift,
    axle_toolchain                                             drivers — never imported
L3  axle_codegen_kernel, axle_codegen_llvm_kernel,
    axle_codegen_lowering, axle_codegen, axle_link,
    axle_runtime, axle_reactor, axle_stdlib,
    axle_stdlib_macros, axle_tls, axle_project, axle_fmt       back end, runtime, stdlib, tools
L2  axle_lexer, axle_parser, axle_sema_facts,
    axle_sema_ownership, axle_sema_decisions, axle_sema_core,
    axle_sema_lowering, axle_sema_passes, axle_sema            front end and sema
L1  axle_ast, axle_hir, axle_hir_exports                       the trees
L0  axle_common, axle_diagnostics, axle_interval,
    axle_hir_core, axle_sema_kernel                            vocabulary and pure mechanism
```

- @docs/internal/overview/crate-layout.md — the authoritative table of the crates, their levels, and R-01…R-09.
- @docs/internal/overview/pipeline.md — where each stage sits, and why the order is an invariant.
- @docs/internal/overview/ports.md — what each level may reach for from outside, and how target gating is expressed.

## The kernels — the boundary with teeth

The kernels hold a repeated mechanism **once**, under every Axle domain type:
the pass scheduler and fixpoint engines on the sema side, the guarded IR builder
on the codegen side. R-09 is the frontier — `axle_sema_kernel` depends only on
`axle_common` and `axle_interval`, `axle_codegen_llvm_kernel` on `axle_common` and `inkwell`, and
`axle_codegen_kernel` on nothing; none names an Axle domain type. A
`use axle_hir::…` inside a kernel ends the reusability and the isolated tests in
one line.

The split is clean: **the kernel owns termination and algebra; the consumer owns
correctness** — monotonicity of the transfer functions, the widening thresholds,
the projection from the HIR onto the domain.

- @docs/internal/overview/kernels.md — what each kernel holds, and the ownership boundary in full.
- @docs/internal/overview/kernels/pass-scheduler.md — schedule, `requires` / `forbids` edges, and the `PassTier` each pass declares.
- @docs/internal/overview/kernels/ir-builder.md — the guarded builder that is the single door to IR construction, so a raw builder is rejected.
- @docs/internal/overview/kernels/ir-regions.md, @docs/internal/overview/kernels/ir-emission.md — the regions and the emission doors of the same kernel.
- @docs/internal/overview/kernels/domains.md, @docs/internal/overview/kernels/dataflow.md — the abstract domains and the fixpoint engines a consumer projects onto.
- @docs/internal/sema/ownership-engine.md — the exactly-once release ledger, and why the opposite failure is unreportable.

## Deciding where something goes

```
Does it touch I/O, allocation, global state?      → a higher level, never "data"
Is it a pure structure, contract or constant?     → the data level, zero rising imports
Is it one phase's orchestration?                  → that phase's crate
Is it a repeated mechanism with no Axle semantics?→ a kernel (L0)
Is it a capability a lower level needs?           → declare the contract below, implement above; never import upward
```

- @docs/internal/codegen/README.md — the back-end's own layout, so a lowering lands in the right folder.
- @docs/internal/sema/tree.md — the sema module inventory and the pipeline stage each module belongs to.
- @docs/internal/runtime/README.md — the runtime crate's structure and its ABI surface.
- @docs/internal/runtime/modules/concurrency.md, @docs/internal/runtime/modules/ffi-and-exceptions.md — the two runtime areas most likely to be reached from the wrong level.

## What the machine cannot see

`check_layers.sh` measures the **direction** of an edge, not the **uniqueness**
of a fact. A fact written in two places passes every mechanical gate and is
still a violation. That is the part an eye has to cover.

- @docs/internal/overview/watchdogs.md — every gate, one invariant each.
- @.claude/rules/CONVENTIONS.md — the SSOT rules (one symbol, one label, one threshold, one message) and the mutation-window rules, each with its enforcement.
