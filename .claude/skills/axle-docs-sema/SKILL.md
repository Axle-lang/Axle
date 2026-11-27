---
name: axle-docs-sema
description: "Sema internals (`axle_sema`) — the AST→HIR pipeline and every pass that stamps a decision codegen later reads: lowering stamps, value-range / div-guard / dominance bounds elision, relational bounds-check elision, shape / effects / object-layout / tail-call analyses, the transform passes (const-fold, array idioms, LICM, CSE, TRE, escape promote, factory inline, async lowering, array spread-concat), the checks (ownership, flow, exceptions, closeable, visibility, unsafe gate), typing (assignability, narrowing, traits/generics/monomorphisation) and the `LowerCtx` lowering surface. Load when the question is what sema decides, which pass stamps which field, or when adding or changing a sema pass."
---

# Axle — sema (AST → HIR)

Sema is where every semantic decision is made. Codegen only reads what sema
stamped — so a fact codegen needs but cannot find is a sema gap, never a codegen
workaround.

## Read first

- @.claude/docs/sema/README.md — the public surface (`analyze_with_opts`, `analyze_workspace`), the `AnalyzeOptions` presets (`for_user`, `for_stdlib`, `for_lsp`, …) and the directory map.
- @.claude/docs/sema/tree.md — factual inventory: every module, its size and the pipeline stage it belongs to. Answers *where* a decision lives before *why*.
- @.claude/docs/sema/analyses/lowering-stamps.md — the central page: the family of analyses whose only job is to stamp a field so codegen need not re-derive it.

## Pipeline

- @.claude/docs/sema/pipeline/overview.md — `SemaPipeline` staged orchestration: what runs before lowering, before checks, after checks.
- @.claude/docs/sema/pipeline/pre-passes.md — the six sequential AST walkers (preregister + lower-declarations) that remove declaration-order constraints.
- @.claude/docs/sema/pipeline/config.md — `TransformsToggle` / `PipelineConfig`, and which caller (CLI vs LSP vs opt level) gets which set.

## Lowering (AST → HIR)

- @.claude/docs/sema/lowering/ast-to-hir-contract.md — what sema guarantees when it hands a `HirProgram` to codegen.
- @.claude/docs/sema/lowering/lower-ctx.md — `LowerCtx`: the shared state of the AST → HIR walk and why its fields are what they are.
- @.claude/docs/sema/lowering/type-resolution.md — `AxleType` → `HirType`: the lookup tables, scope env, and the freeze.
- @.claude/docs/sema/lowering/match-lowering.md — how `match value { … }` becomes `HirExprKind::Match`, and each AST `Pattern` a `HirPattern`.
- @.claude/docs/sema/lowering/int-eval.md — the compile-time integer evaluator (folding, overflow reporting, its limits).
- @.claude/docs/sema/lowering/value-gestures.md — `copy a` and `own a` on a struct: the per-struct functions they lower to, the copy shape of each field type, and where a missing gesture is found.
- @.claude/docs/sema/lowering/stdlib-class-synthesis.md — synthesising `HirType` for stdlib classes referenced without an explicit `use`.
- @.claude/docs/sema/lowering/stdlib-generic-monomorphisation.md — how a pure-Axle generic stdlib class is instantiated inside the *user's* compilation.

## Lowering stamps (the fields codegen reads)

- @.claude/docs/sema/analyses/lowering-stamps/abi.md — calling-convention attributes and call-site behaviour facts.
- @.claude/docs/sema/analyses/lowering-stamps/allocation.md — allocation tier decisions and the fill-value shortcut.
- @.claude/docs/sema/analyses/lowering-stamps/bounds-and-length.md — `len_source`, `field_len`, and the bounds-check guards.
- @.claude/docs/sema/analyses/lowering-stamps/layout-and-dispatch.md — object layout, class hierarchy, RTTI headers and refcounting behaviour.
- @.claude/docs/sema/analyses/lowering-stamps/loops-and-calls.md — loop optimisation facts and tail-expression handling.
- @.claude/docs/sema/analyses/lowering-stamps/signedness.md — signed vs unsigned instruction selection, and interprocedural narrowing.

## Analyses

- @.claude/docs/sema/analyses/shape.md — the six structural analyses (`arena_usage`, `ctor_init`, `loop_shape`, `main_signature`, `template_body`, `hash_key_usage`).
- @.claude/docs/sema/analyses/effects.md — `may_throw`, purity and termination, and how each result is keyed.
- @.claude/docs/sema/analyses/object-layout.md — `field_inline` + `field_layout`: which owned children sit inside their parent, and the order of the rest.
- @.claude/docs/sema/analyses/tail-call-inline.md — `tail_call` + `inline_decision`.
- @.claude/docs/sema/analyses/slot-preserving.md — can running a function change which storage a previously-obtained slot index designates.
- @.claude/docs/sema/analyses/decision-journal.md — the record of what a pass concluded *and what it refused*; what the introspection tools read.

## Guard elision (proving a runtime check dead)

- @.claude/docs/sema/analyses/value-range.md — the shared idea behind the range and div-guard analyses: a safety guard is dead when sema can prove the fact it checks.
- @.claude/docs/sema/analyses/value-range/interval-domain.md — the L0 interval lattice the interpreter runs over.
- @.claude/docs/sema/analyses/value-range/range.md — the forward abstract interpreter that elides array bounds checks.
- @.claude/docs/sema/analyses/value-range/bounds-dom.md — `bounds_dom`: the same field written from a dominance proof rather than a value proof.
- @.claude/docs/sema/analyses/value-range/div-guard.md — the signed div/mod guard elision and the set of nodes it marks safe.
- @.claude/docs/sema/analyses/relational.md — guard elision that reasons **between variables** rather than per value.
- @.claude/docs/sema/analyses/relational/domain.md — the kernel difference-bound domain.
- @.claude/docs/sema/analyses/relational/dataflow.md — the CFG and the forward must-dataflow with polarised assume-nodes.
- @.claude/docs/sema/analyses/relational/interprocedural.md — entry facts and the whole-program fixpoint.
- @.claude/docs/sema/analyses/relational/invariants.md — class invariants (e.g. container positivity) and the two-stage engine that computes them.
- @.claude/docs/sema/analyses/relational/limits.md — measured limits of the sweep and the remaining gap.
- @.claude/docs/sema/analyses/conditional-fault-elision.md — the general mechanism: eliding `null` / `throw` / bounds cost via a relational proof.

## Transforms

- @.claude/docs/sema/transforms/overview.md — pre-check vs post-check halves, the schedule tables, and where the driver calls each.
- @.claude/docs/sema/transforms/arithmetic-folds.md — `const_fold`, `peephole`, `strength_reduce`, `abs_idiom`.
- @.claude/docs/sema/transforms/array-idioms.md — recognising canonical fill / copy loops and rewriting them as array statements.
- @.claude/docs/sema/transforms/array-spread-concat.md — spread elements, concatenation, runtime-sized array literals (Phase A of the array/async work).
- @.claude/docs/sema/transforms/array-spread-concat/semantics.md — the semantics those new literal forms give.
- @.claude/docs/sema/transforms/array-spread-concat/lowering.md — the pipeline the feature runs through, forms → sema → analyses → codegen.
- @.claude/docs/sema/transforms/array-spread-concat/ownership.md — the element copy-ownership contract and the stamped `copy_inc`.
- @.claude/docs/sema/transforms/escape-promote.md — the pass that decides which `new T(...)` can live on the stack.
- @.claude/docs/sema/transforms/factory-inline.md — the interprocedural companion: an allocation behind a call.
- @.claude/docs/sema/transforms/licm.md — hoisting top-level loop-invariant bindings.
- @.claude/docs/sema/transforms/cse.md — intra-block common-subexpression elimination, its key and its write analysis.
- @.claude/docs/sema/transforms/structural.md — `dce`, `inline_trivial`, `unzeroed_alloc`.
- @.claude/docs/sema/transforms/tail-call-tre.md — direct self-recursive tail calls rewritten into a loop.
- @.claude/docs/sema/transforms/branch-outline.md — a small function's heavy branch moved into `<name>$tail`, kept out of line.
- @.claude/docs/sema/transforms/monotonic-break.md — the early-exit rewrite `for { if (!flag) … }` → `for { if (flag) break; … }`.
- @.claude/docs/sema/transforms/gather-prefetch.md — anticipating the one load the hardware cannot.
- @.claude/docs/sema/transforms/slot-class.md — annotating each parameter and local with its final `SlotClass`.
- @.claude/docs/sema/transforms/async-lowering.md — `async fn` → coroutine state machine (normalise, frame, rewrite, segments).
- @.claude/docs/sema/transforms/async-exceptions.md — `try` / `catch` across a suspension point, and the single exception channel.

## Checks (diagnostics)

- @.claude/docs/sema/checks/ownership.md — the ownership walkers and the codes they emit.
- @.claude/docs/sema/checks/flow-reachability.md — reachability, missing return/value, definite assignment, `break` / `continue` placement (E0001, E0008–E0013).
- @.claude/docs/sema/checks/exception-and-return.md — thrown-type coverage at call sites, and return-type compatibility.
- @.claude/docs/sema/checks/range-and-double-await.md — iterable shape checks and one-shot handle consumption (E0510, E0517/E0518).
- @.claude/docs/sema/checks/closeable.md — a `Closeable` resource some path leaves open, checked path by path (E0511).
- @.claude/docs/sema/checks/borrow-escape.md — borrows are second-class: closing the dangling-borrow hole with no region inference (E0513).
- @.claude/docs/sema/checks/visibility.md — which code may reach a class member, and the one place the rule is applied.
- @.claude/docs/sema/checks/unsafe-gate.md — confining raw pointers and the unchecked array intrinsics to an `unsafe { … }` block (E0707/E0708).
- @.claude/docs/sema/checks/unsupported-features.md — HIR shapes codegen cannot lower, rejected with a span instead of a spanless codegen error.

## Typing

- @.claude/docs/sema/typing/assignability.md — is `T` assignable to `U`, and what coercion is emitted.
- @.claude/docs/sema/typing/type-narrowing.md — `is` smart-cast: narrowing a binding to the subclass an `is` test proves (flow-sensitive).
- @.claude/docs/sema/typing/nullable-narrowing.md — narrowing `T | null` to `T` where the flow proves it.
- @.claude/docs/sema/typing/bounds-analysis.md — `bounds/infer` + `bounds/propagate`: inferred `[lo, hi]` ranges through the flow.
- @.claude/docs/sema/typing/traits-and-generics.md — how the shipped trait / generics / `match type` / `@derive` surface lowers.
- @.claude/docs/sema/typing/traits-and-generics/traits.md — `HirTypeDef::Trait` as the one representation of a capability contract.
- @.claude/docs/sema/typing/traits-and-generics/generics.md — the template/instantiation model for generic classes and bounds.
- @.claude/docs/sema/typing/traits-and-generics/dispatch.md — `match type`, trait-typed values, and `@derive` dispatch.
