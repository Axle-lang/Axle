---
name: axle-guide-feature
description: "How a feature is added to the Axle compiler, end to end — the canonical twelve-step order from lexer token and AST variant through HIR lowering, checks, transforms and the sema analysis that stamps the fact, to the codegen lowerer that reads it, the runtime symbol, the stdlib surface and the samples that lock it. Also the sema/codegen boundary rule, the single-writer window, and the spec to produce before any Rust is written. Load when adding a language construct, an HIR variant, a sema pass, a diagnostic or a runtime builtin."
---

# Axle — adding a feature

Every stage answers the same question: **who decides, who transcribes, and what
makes the fact impossible to lose.** A feature is done when every stage that has
to know about it does.

## The boundary rule, before anything else

A **shape decision** — stack or heap? can this throw? is this index
non-negative? is this loop unrollable? — is a **fact stamped on the HIR by a sema
pass**, one writer, one declared window. Codegen **reads** the field and never
re-derives it (CONV-001…004). Two sources for one truth is the costliest drift
in a compiler: the binary stops honouring the semantics nobody re-checked.
When in doubt between sema and codegen, the answer is sema.

- @docs/internal/overview/pipeline.md — the AST → HIR → LLVM trace, what each stage may decide, and the HIR-optimisation catalogue.
- @docs/internal/sema/lowering/ast-to-hir-contract.md — what sema guarantees when it hands a `HirProgram` to codegen.
- @docs/internal/sema/analyses/lowering-stamps.md — the analyses whose only job is to stamp a field, and which field each one owns.

## The order — backend first, each step a compile error until the next lands

1. **token** — `axle_lexer`, if the construct has a keyword.
2. **AST variant** — `axle_ast`.
3. **parsing** — `axle_parser`, plus a `test_parse_<unit>_<scenario>_<expected>`.
4. **HIR variant** — `axle_hir`, plus `axle_hir_core::naming` if the construct is addressable, and `axle_hir_core::verdict` for a decision a node carries.
5. **lowering AST → HIR** — `axle_sema_lowering`.
6. **check E0xxx** — `hir_checks`, with its position in `CheckRegistry` and its `requires()`.
7. **transform** — `hir_passes`, if the feature introduces a rewrite.
8. **analysis** — `hir_analyses`, which **stamps the field**. This is the single writer.
9. **codegen lowerer** — reads the field, in an exhaustive dispatcher arm.
10. **runtime symbol + ABI** — `axle_common::abi` is the SSOT for the name.
11. **stdlib surface** — if the user reaches the feature through `std`.
12. **samples + invariant** — `compile_pass` / `compile_fail`, and the pass-order invariant when ordering is at stake.

## Routes per step

- Steps 2–5 (front-end and lowering): @docs/internal/sema/pipeline/overview.md, @docs/internal/sema/pipeline/pre-passes.md, @docs/internal/sema/pipeline/config.md
- Step 6 (the diagnostic): @docs/internal/errors/README.md, @docs/internal/errors/catalogue.md
- Step 7 (a rewrite): @docs/internal/sema/transforms/overview.md
- Step 9 (the lowerer): @docs/internal/codegen/pipeline/dispatch.md, @docs/internal/codegen/pipeline/overview.md
- Step 10 (the runtime side): @docs/internal/codegen/runtime-interface/runtime-calls.md, @docs/internal/runtime/README.md, @docs/internal/runtime/modules/memory.md
- The area you are changing: the area router — `axle-docs-sema`, `axle-docs-codegen`, `axle-docs-memory`, `axle-docs-stdlib`, `axle-docs-errors`.
- The mechanism a shared piece of it needs: @docs/internal/overview/kernels.md, @docs/internal/overview/kernels/pass-scheduler.md

## Before writing any Rust — produce the spec

The pipeline table, one row per stage, is the deliverable. A row that says
"codegen detects / recomputes" is a CONV-001 violation; an analysis row without
a named single writer is an incomplete row. Cross every interaction the feature
can have — ownership × exceptions × async × memory tier — and give every
misuse its E0xxx and its `compile_fail` sample.

- @docs/internal/overview/philosophy.md — the founding contract, stated once, in the words the rest of the tree assumes.
- @.claude/rules/CONVENTIONS.md — the constitution, with the enforcement mechanism of each rule.
- @.claude/roadmap/README.md — where open work goes, and what a `§N.M` id means.
