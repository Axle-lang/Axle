---
name: axle-docs-sema
description: "Sema internals (`axle_sema_lowering`, `axle_sema_passes`, `axle_sema_core`, `axle_sema`) — the AST→HIR pipeline and every pass that stamps a decision codegen later reads: lowering stamps, value-range / div-guard / dominance bounds elision, relational bounds-check elision, shape / effects / object-layout / tail-call analyses, the transform passes (const-fold, array idioms, LICM, CSE, TRE, escape promote, factory inline, async lowering, array spread-concat), the checks (ownership, flow, exceptions, closeable, visibility, unsafe gate), typing (assignability, narrowing, traits/generics/monomorphisation) and the `LowerCtx` lowering surface. Load when the question is what sema decides, which pass stamps which field, or when adding or changing a sema pass."
---

# Axle — sema (AST → HIR)

Sema is where every semantic decision is made. Codegen only reads what sema
stamped — so a fact codegen needs but cannot find is a sema gap, never a codegen
workaround.

## Read first

- @docs/internal/sema/README.md — the public surface (`analyze_with_opts`, `analyze_workspace`), the `AnalyzeOptions` presets (`for_user`, `for_stdlib`, `for_lsp`, …) and the directory map.
- @docs/internal/sema/tree.md — factual inventory: every module, its size and the pipeline stage it belongs to. Answers *where* a decision lives before *why*.
- @docs/internal/sema/analyses/lowering-stamps.md — the central page: the family of analyses whose only job is to stamp a field so codegen need not re-derive it.

## Pipeline

- @docs/internal/sema/pipeline/overview.md — `SemaPipeline` staged orchestration: what runs before lowering, before checks, after checks.
- @docs/internal/sema/pipeline/pre-passes.md — the seven sequential AST walkers (preregister + lower-declarations) that remove declaration-order constraints.
- @docs/internal/sema/pipeline/config.md — `TransformsToggle` / `PipelineConfig`, and which caller (CLI vs LSP vs opt level) gets which set.

## Lowering (AST → HIR)

- @docs/internal/sema/lowering/ast-to-hir-contract.md — what sema guarantees when it hands a `HirProgram` to codegen.
- @docs/internal/sema/lowering/lower-ctx.md — `LowerCtx`: the shared state of the AST → HIR walk and why its fields are what they are.
- @docs/internal/sema/lowering/type-resolution.md — `AxleType` → `HirType`: the lookup tables, scope env, and the freeze.
- @docs/internal/sema/lowering/match-lowering.md — how `match value { … }` becomes `HirExprKind::Match`, and each AST `Pattern` a `HirPattern`.
- @docs/internal/sema/lowering/int-eval.md — the compile-time integer evaluator (folding, overflow reporting, its limits).
- @docs/internal/sema/lowering/value-gestures.md — `copy a` and `own a` on a struct: the per-struct functions they lower to, the copy shape of each field type, and where a missing gesture is found.
- @docs/internal/sema/lowering/stdlib-class-synthesis.md — synthesising `HirType` for stdlib classes referenced without an explicit `use`.
- @docs/internal/sema/lowering/stdlib-generic-monomorphisation.md — how a pure-Axle generic stdlib class is instantiated inside the *user's* compilation.

## Lowering stamps (the fields codegen reads)

- @docs/internal/sema/analyses/lowering-stamps/abi.md — calling-convention attributes and call-site behaviour facts.
- @docs/internal/sema/analyses/lowering-stamps/allocation.md — allocation tier decisions and the fill-value shortcut.
- @docs/internal/sema/analyses/lowering-stamps/bounds-and-length.md — `len_source`, `field_len`, and the bounds-check guards.
- @docs/internal/sema/analyses/lowering-stamps/layout-and-dispatch.md — object layout, class hierarchy, RTTI headers and refcounting behaviour.
- @docs/internal/sema/analyses/lowering-stamps/loops-and-calls.md — loop optimisation facts and tail-expression handling.
- @docs/internal/sema/analyses/lowering-stamps/signedness.md — signed vs unsigned instruction selection, and interprocedural narrowing.

## Analyses

- @docs/internal/sema/analyses/shape.md — the six structural analyses (`arena_usage`, `ctor_init`, `loop_shape`, `main_signature`, `template_body`, `hash_key_usage`).
- @docs/internal/sema/analyses/effects.md — `may_throw`, purity and termination, and how each result is keyed.
- @docs/internal/sema/analyses/object-layout.md — `field_inline` + `field_layout`: which owned children sit inside their parent, and the order of the rest.
- @docs/internal/sema/analyses/tail-call-inline.md — `tail_call` + `inline_decision`.
- @docs/internal/sema/analyses/slot-preserving.md — can running a function change which storage a previously-obtained slot index designates.
- @docs/internal/sema/analyses/decision-journal.md — the record of what a pass concluded *and what it refused*; what the introspection tools read.

## Guard elision (proving a runtime check dead)

- @docs/internal/sema/analyses/value-range.md — the shared idea behind the range and div-guard analyses: a safety guard is dead when sema can prove the fact it checks.
- @docs/internal/sema/analyses/value-range/interval-domain.md — the L0 interval lattice the interpreter runs over.
- @docs/internal/sema/analyses/value-range/range.md — the forward abstract interpreter that elides array bounds checks.
- @docs/internal/sema/analyses/value-range/bounds-dom.md — `bounds_dom`: the same field written from a dominance proof rather than a value proof.
- @docs/internal/sema/analyses/value-range/div-guard.md — the signed div/mod guard elision and the set of nodes it marks safe.
- @docs/internal/sema/analyses/relational.md — guard elision that reasons **between variables** rather than per value.
- @docs/internal/sema/analyses/relational/domain.md — the kernel difference-bound domain.
- @docs/internal/sema/analyses/relational/dataflow.md — the CFG and the forward must-dataflow with polarised assume-nodes.
- @docs/internal/sema/analyses/relational/interprocedural.md — entry facts and the whole-program fixpoint.
- @docs/internal/sema/analyses/relational/invariants.md — class invariants (e.g. container positivity) and the two-stage engine that computes them.
- @docs/internal/sema/analyses/relational/limits.md — measured limits of the sweep and the remaining gap.
- @docs/internal/sema/analyses/conditional-fault-elision.md — the general mechanism: eliding `null` / `throw` / bounds cost via a relational proof.

## Transforms

- @docs/internal/sema/transforms/overview.md — pre-check vs post-check halves, the schedule tables, and where the driver calls each.
- @docs/internal/sema/transforms/arithmetic-folds.md — `const_fold`, `peephole`, `strength_reduce`, `abs_idiom`.
- @docs/internal/sema/transforms/array-idioms.md — recognising canonical fill / copy loops and rewriting them as array statements.
- @docs/internal/sema/transforms/array-spread-concat.md — spread elements, concatenation, runtime-sized array literals (Phase A of the array/async work).
- @docs/internal/sema/transforms/array-spread-concat/semantics.md — the semantics those new literal forms give.
- @docs/internal/sema/transforms/array-spread-concat/lowering.md — the pipeline the feature runs through, forms → sema → analyses → codegen.
- @docs/internal/sema/transforms/array-spread-concat/ownership.md — the element copy-ownership contract and the stamped `copy_inc`.
- @docs/internal/sema/transforms/escape-promote.md — the pass that decides which `new T(...)` can live on the stack.
- @docs/internal/sema/transforms/factory-inline.md — the interprocedural companion: an allocation behind a call.
- @docs/internal/sema/transforms/licm.md — hoisting top-level loop-invariant bindings.
- @docs/internal/sema/transforms/cse.md — intra-block common-subexpression elimination, its key and its write analysis.
- @docs/internal/sema/transforms/structural.md — `dce`, `inline_trivial`, `unzeroed_alloc`.
- @docs/internal/sema/transforms/tail-call-tre.md — direct self-recursive tail calls rewritten into a loop.
- @docs/internal/sema/transforms/branch-outline.md — a small function's heavy branch moved into `<name>$tail`, kept out of line.
- @docs/internal/sema/transforms/monotonic-break.md — the early-exit rewrite `for { if (!flag) … }` → `for { if (flag) break; … }`.
- @docs/internal/sema/transforms/gather-prefetch.md — anticipating the one load the hardware cannot.
- @docs/internal/sema/transforms/slot-class.md — annotating each parameter and local with its final `SlotClass`.
- @docs/internal/sema/transforms/async-lowering.md — `async fn` → coroutine state machine (normalise, frame, rewrite, segments).
- @docs/internal/sema/transforms/async-exceptions.md — `try` / `catch` across a suspension point, and the single exception channel.

## Checks (diagnostics)

- @docs/internal/sema/checks/ownership.md — the ownership walkers and the codes they emit.
- @docs/internal/sema/checks/flow-reachability.md — reachability, missing return/value, definite assignment, `break` / `continue` placement (E0001, E0008–E0013).
- @docs/internal/sema/checks/exception-and-return.md — thrown-type coverage at call sites, and return-type compatibility.
- @docs/internal/sema/checks/range-and-double-await.md — iterable shape checks and one-shot handle consumption (E0510, E0517/E0518).
- @docs/internal/sema/checks/closeable.md — a `Closeable` resource some path leaves open, checked path by path (E0511).
- @docs/internal/sema/checks/borrow-escape.md — borrows are second-class: closing the dangling-borrow hole with no region inference (E0513).
- @docs/internal/sema/checks/visibility.md — which code may reach a class member, and the one place the rule is applied.
- @docs/internal/sema/checks/unsafe-gate.md — confining raw pointers and the unchecked array intrinsics to an `unsafe { … }` block (E0707/E0708).
- @docs/internal/sema/checks/unsupported-features.md — HIR shapes codegen cannot lower, rejected with a span instead of a spanless codegen error.

## Typing

- @docs/internal/sema/typing/assignability.md — is `T` assignable to `U`, and what coercion is emitted.
- @docs/internal/sema/typing/type-narrowing.md — `is` smart-cast: narrowing a binding to the subclass an `is` test proves (flow-sensitive).
- @docs/internal/sema/typing/nullable-narrowing.md — narrowing `T | null` to `T` where the flow proves it.
- @docs/internal/sema/typing/bounds-analysis.md — `bounds/infer` + `bounds/propagate`: inferred `[lo, hi]` ranges through the flow.
- @docs/internal/sema/typing/traits-and-generics.md — how the shipped trait / generics / `match type` / `@derive` surface lowers.
- @docs/internal/sema/typing/traits-and-generics/traits.md — `HirTypeDef::Trait` as the one representation of a capability contract.
- @docs/internal/sema/typing/traits-and-generics/generics.md — the template/instantiation model for generic classes and bounds.
- @docs/internal/sema/typing/traits-and-generics/dispatch.md — `match type`, trait-typed values, and `@derive` dispatch.
