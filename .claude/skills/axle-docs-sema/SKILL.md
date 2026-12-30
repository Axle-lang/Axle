---
name: axle-docs-sema
description: "Sema internals (`axle_sema_lowering`, `axle_sema_passes`, `axle_sema_core`, `axle_sema`) — the AST→HIR pipeline and every pass that stamps a decision codegen later reads: lowering stamps, value-range / div-guard / dominance bounds elision, relational bounds-check elision, shape / effects / object-layout / tail-call analyses, the transform passes (const-fold, array idioms, LICM, CSE, TRE, escape promote, factory inline, machine lowering, array spread-concat), the checks (ownership, flow, exceptions, closeable, visibility, unsafe gate), typing (assignability, narrowing, traits/generics/monomorphisation) and the `LowerCtx` lowering surface. Load when the question is what sema decides, which pass stamps which field, or when adding or changing a sema pass."
---

# Axle — sema (AST → HIR)

Sema is where every semantic decision is made. Codegen only reads what sema
stamped — so a fact codegen needs but cannot find is a sema gap, never a codegen
workaround.

## Read first

- @docs/internal/sema/README.md — the public surface (`analyze_with_opts`, `analyze_workspace`), the `AnalyzeOptions` presets (`for_user`, `for_stdlib`, `for_lsp`, …) and the directory map.
- @docs/internal/sema/tree.md — factual inventory: every module, its size and the pipeline stage it belongs to. Answers *where* a decision lives before *why*.
- @docs/internal/sema/analyses/lowering-stamps.md — the central page: the family of analyses whose only job is to stamp a field so codegen need not re-derive it.

## Start from the question

| You ask | Open |
|---|---|
| Which pass runs when, and what does it require? | @docs/internal/sema/pipeline/sequence.md, then @docs/internal/sema/transforms/overview.md |
| Which field is stamped by whom? | @docs/internal/sema/analyses/lowering-stamps.md |
| Why was my value released twice, or not at all? | @docs/internal/sema/transforms/drop-insertion/release-owner.md, then @docs/internal/sema/transforms/drop-insertion/withholdings.md |
| Why does a move under an `if` need a run-time flag? | @docs/internal/sema/transforms/drop-insertion/drop-flags.md |
| What happens to the value a store replaces? | @docs/internal/sema/transforms/drop-insertion/reclaim.md, then @docs/internal/sema/transforms/drop-insertion/elements.md |
| Why did this bounds check survive? | @docs/internal/sema/analyses/value-range/range.md, then @docs/internal/sema/analyses/value-range/bounds-redundancy.md |
| Why did the check survive on a container's own storage? | @docs/internal/sema/analyses/relational/invariants.md, then @docs/internal/sema/analyses/relational/arraylist-size-cap.md |
| Why does this `+` still check for overflow? | @docs/internal/sema/analyses/value-range/arith-fit.md |
| Why does a call in a loop block the hoist? | @docs/internal/sema/analyses/effects/stable-callees.md, then @docs/internal/sema/analyses/effects/callee-writes.md |
| Can this function raise, free, or fail to return? | @docs/internal/sema/analyses/effects/may-throw.md, then @docs/internal/sema/analyses/effects/purity.md, then @docs/internal/sema/analyses/effects/termination.md |
| Who frees this `string`? | @docs/internal/sema/analyses/effects/returns-owned-string.md, then @docs/internal/sema/analyses/effects/ffi-string-ownership.md |
| Which lowering does `obj.method(…)` take? | @docs/internal/sema/lowering/method-call-dispatch.md |
| Why is this function missing from the binary? | @docs/internal/sema/transforms/reach.md |

## Pipeline

- @docs/internal/sema/pipeline/overview.md — `SemaPipeline` staged orchestration: what runs before lowering, before checks, after checks.
- @docs/internal/sema/pipeline/sequence.md — every step in execution order, with the codes it may refuse with.
- @docs/internal/sema/pipeline/blocking-checks.md — the rows of the blocking table, their `requires` edges, and which ones rewrite the HIR.
- @docs/internal/sema/pipeline/pre-passes.md — the seven sequential AST walkers (preregister + lower-declarations) that remove declaration-order constraints.
- @docs/internal/sema/pipeline/config.md — `TransformsToggle` / `PipelineConfig`, and which caller (CLI vs LSP vs opt level) gets which set.

## Lowering (AST → HIR)

- @docs/internal/sema/lowering/ast-to-hir-contract.md — what sema guarantees when it hands a `HirProgram` to codegen.
- @docs/internal/sema/lowering/lower-ctx.md — `LowerCtx`: the shared state of the AST → HIR walk and why its fields are what they are.
- @docs/internal/sema/lowering/type-resolution.md — `AxleType` → `HirType`: the lookup tables, scope env, and the freeze.
- @docs/internal/sema/lowering/method-call-dispatch.md — the order in which `obj.method(args)` and `obj.field` pick a lowering.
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
- @docs/internal/sema/analyses/effects/may-throw.md — which exception classes can leave each function.
- @docs/internal/sema/analyses/effects/purity.md — the memory effect, `no_free` and `no_sync`.
- @docs/internal/sema/analyses/effects/termination.md — whether a loop or a call is proved to end.
- @docs/internal/sema/analyses/effects/callee-writes.md — what a call writes in its caller's memory.
- @docs/internal/sema/analyses/effects/stable-callees.md — the call gate of `loop_bounds_hoist`.
- @docs/internal/sema/analyses/effects/cold-fn.md — cold functions and cold `if` arms.
- @docs/internal/sema/analyses/effects/returns-owned-string.md — which functions hand back a fresh `string` buffer.
- @docs/internal/sema/analyses/effects/ffi-string-ownership.md — which locals own a buffer that came from native code.
- @docs/internal/sema/analyses/object-layout.md — `field_inline` + `field_layout`: which owned children sit inside their parent, and the order of the rest.
- @docs/internal/sema/analyses/tail-call-inline.md — `tail_call` + `inline_decision`.
- @docs/internal/sema/analyses/slot-preserving.md — can running a function change which storage a previously-obtained slot index designates.
- @docs/internal/sema/analyses/decision-journal.md — the record of what a pass concluded *and what it refused*; what the introspection tools read.

## Guard elision (proving a runtime check dead)

- @docs/internal/sema/analyses/value-range.md — the shared idea behind the range and div-guard analyses: a safety guard is dead when sema can prove the fact it checks.
- @docs/internal/sema/analyses/value-range/interval-domain.md — the L0 interval lattice the interpreter runs over.
- @docs/internal/sema/analyses/value-range/range.md — the forward abstract interpreter that elides array bounds checks.
- @docs/internal/sema/analyses/value-range/sealed-tables.md — the element interval of a table only its own name reaches.
- @docs/internal/sema/analyses/value-range/return-summaries.md — the bound a function publishes for its callers.
- @docs/internal/sema/analyses/value-range/nonneg-values.md — the non-negative values codegen turns into `assume`s and unsigned divisions.
- @docs/internal/sema/analyses/value-range/bounds-dom.md — `bounds_dom`: the same field written from a dominance proof rather than a value proof.
- @docs/internal/sema/analyses/value-range/bounds-redundancy.md — an earlier, wider guard that covers a later one.
- @docs/internal/sema/analyses/value-range/arith-fit.md — whether an integer operation stays inside its type.
- @docs/internal/sema/analyses/value-range/div-guard.md — the signed div/mod guard elision and the set of nodes it marks safe.
- @docs/internal/sema/analyses/relational.md — guard elision that reasons **between variables** rather than per value.
- @docs/internal/sema/analyses/relational/domain.md — the kernel difference-bound domain.
- @docs/internal/sema/analyses/relational/dataflow.md — the CFG and the forward must-dataflow with polarised assume-nodes.
- @docs/internal/sema/analyses/relational/interprocedural.md — entry facts and the whole-program fixpoint.
- @docs/internal/sema/analyses/relational/invariants.md — class invariants and the two-stage engine that computes them.
- @docs/internal/sema/analyses/relational/positivity.md — the `cap >= 1` floor of a container.
- @docs/internal/sema/analyses/relational/arraylist-size-cap.md — `len <= cap` of a growing `ArrayList`.
- @docs/internal/sema/analyses/relational/limits.md — measured limits of the sweep and the remaining gap.
- @docs/internal/sema/analyses/conditional-fault-elision.md — the general mechanism: eliding `null` / `throw` / bounds cost via a relational proof.

## Transforms

- @docs/internal/sema/transforms/overview.md — pre-check vs post-check halves, the schedule tables, and where the driver calls each.
- @docs/internal/sema/transforms/arithmetic-folds.md — `const_fold`, `peephole`, `strength_reduce`, `abs_idiom`.
- @docs/internal/sema/transforms/array-idioms.md — recognising canonical fill / copy loops and rewriting them as array statements.
- @docs/internal/sema/transforms/array-spread-concat.md — spread elements, concatenation, runtime-sized array literals.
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
- @docs/internal/sema/transforms/drop-insertion.md — where every release comes from; the entry to the pages below.
- @docs/internal/sema/transforms/drop-insertion/ledger.md — which releases exist, and how a storage gets exactly one.
- @docs/internal/sema/transforms/drop-insertion/release-owner.md — who owes the release of each allocation and each store.
- @docs/internal/sema/transforms/drop-insertion/withholdings.md — the six reasons a binding does not own what it names.
- @docs/internal/sema/transforms/drop-insertion/exits.md — which releases run when control leaves a block, a loop or a function.
- @docs/internal/sema/transforms/drop-insertion/unwind.md — what a raising site must release, and what waits for an outer `try`.
- @docs/internal/sema/transforms/drop-insertion/drop-flags.md — a release that depends on the path taken.
- @docs/internal/sema/transforms/drop-insertion/reclaim.md — the value a store replaces in a field or a local.
- @docs/internal/sema/transforms/drop-insertion/elements.md — the value a store replaces in an array.
- @docs/internal/sema/transforms/drop-insertion/match-and-value-blocks.md — `match` arms, value blocks and payload binders.
- @docs/internal/sema/transforms/drop-insertion/off-ledger.md — `Shared<T>` and `Future<T>` handles, decided apart.
- @docs/internal/sema/transforms/own-arg-temps.md — naming an owned temporary so a release can be filed.
- @docs/internal/sema/transforms/owning-tuples.md — a tuple that owns something becomes a struct.
- @docs/internal/sema/transforms/local-nullability.md — which bindings may hold a null their type denies.
- @docs/internal/sema/transforms/reach.md — the bodies a program cannot reach, dropped before the passes walk them.
- @docs/internal/sema/transforms/machine-lowering.md — a machine clone → coroutine state machine (normalise, frame, rewrite, segments).
- @docs/internal/sema/transforms/machine-frame-arguments.md — who releases an argument a coroutine frame holds.
- @docs/internal/sema/transforms/launch-checks.md — the launches refused before the machine is built (E0729, E0769).
- @docs/internal/sema/transforms/machine-exceptions.md — `try` / `catch` across a suspension point, and the single exception channel.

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
