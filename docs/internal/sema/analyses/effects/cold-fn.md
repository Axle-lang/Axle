# Effects — cold functions and cold arms

Two advisory layout facts: whether a user function is cold, and which arm of a user `if` is always cold. Both are LLVM layout hints. A miss forgoes a hint and never changes a result.

**Why.** An error-reporting helper that never returns normally, and an `if` arm that always throws, belong on the unlikely side of the branch layout.

**How to read it.** The function half is purely syntactic and needs no fixpoint. The arm half runs after the cold set is finished, so transitive coldness is visible to it.

Index: [`../effects.md`](../effects.md). Sibling pages: [may-throw](may-throw.md), [purity](purity.md).

## `hir_analyses/effects/cold_fn.rs`

Computes two advisory layout facts.

**Function coldness.** A user function is cold when either of these holds:

- it was declared `@heat(cold)` (`HirFunction::heat`, set by the builder from the
  annotation);
- its body leaves via `throw` on **every** path (an error-reporting helper that never
  returns normally).

It is stored on `HirProgram::cold_functions: HashSet<FunctionId>`.

The classifier scans statements for the first guaranteed exit:

- a `throw` is cold;
- a `return` or any non-throw divergence is not cold;
- fall-through is not cold.

An `if`/`else` is cold only when both arms are. This is computed with an **empty** cold
set (purely syntactic `throw`), so this half needs no fixpoint. Codegen files the LLVM
`cold` attribute into the declaration's attribute plan (`functions/declare.rs`,
`DeclaredAttrs::with_cold`).

**Per-`if` cold-arm hints.** For every user `if`, the page records which single arm is
provably always-cold. An arm is always-cold when, on every path, it leaves via `throw`
**or** unconditionally calls a `cold_functions` member. The transitive case includes a
branch whose tail expression is a bare `fail(...)`.

It is stored on `HirProgram::cold_if_arms: HashMap<HirNodeId, ColdArm>`, keyed by the
condition node. Codegen's `stmt::if_stmt` lowering reads it to attach a `!prof`
`branch_weights` node (`BranchProfile::UserColdArm`).

This is computed *after* the cold set is finished, so the transitive rule sees it.
`Neither` (both or no arm cold) stamps nothing.

Both stamps are advisory — a miss only forgoes a layout hint, never
affects correctness.

**Not recomputed after the analyses-phase rewrites.** Both run before
`fault_lower`, `accessor_coalesce` and `narrowing_roundtrip`, and nothing checks
them against the rewritten bodies, by design: a stale verdict misplaces a layout
hint and changes no result. The facts computed in the same window that a
miscompile rides on are held instead — `tail_call_post_fault` recomputes the tail
sites, and `axle_sema/tests/stamp_freshness.rs` holds `ctor_inits_all` and
`no_free` to the final bodies.

## The journal: what is cold, and what nearly was

`cold_fn` files to [the decision journal](../decision-journal.md)
(`crates/2-sema/axle_sema_passes/src/hir_analyses/effects/cold_fn/verdict.rs` and
`crates/2-sema/axle_sema_passes/src/hir_analyses/effects/cold_fn/journal.rs`). The classifier
returns one value per function (`Coldness`) and per `if` (`ArmVerdict`), the stamp and the line
both read it, and a site that was never a candidate files nothing.

| Subject | Verdict | Filed as |
|---|---|---|
| `ColdFunction` | declared `@heat(cold)` | applied: `SourceAnnotationDecides` |
| `ColdFunction` | every path throws | applied: `EveryPathThrows` |
| `ColdFunction` | holds a literal `throw` on some path, returns or falls through on another | declined: `SomePathLeavesNormally`; the detail says which |
| `ColdFunction` | holds no literal `throw` | nothing: not a candidate |
| `ColdBranchArm` | the leading fault guard | applied: `LeadingFaultGuardArm` |
| `ColdBranchArm` | one arm throws, or calls a cold function, on every path | applied: `ArmAlwaysLeavesByThrow`, naming the arm |
| `ColdBranchArm` | both arms throw | declined: `BothArmsLeaveColdly` |
| `ColdBranchArm` | no arm is cold | nothing: not a candidate |

An `if` is filed under its condition node, the key of `HirProgram::cold_if_arms`.
A branch that throws on some paths only is not recognised as a near miss: only a
function is. The function near miss is a literal `throw` anywhere in the body; a
call to a cold function on some path does not file.

Guards: the `test_journal_*` tests in
`crates/2-sema/axle_sema_passes/src/hir_analyses/effects/cold_fn/journal_tests.rs`, among them
`test_journal_stamps_are_unchanged_by_recording`.

## See also

- [`may-throw.md`](may-throw.md): the throw sites a cold function is made of.
- [`../effects.md`](../effects.md): the index of the effects pages.
