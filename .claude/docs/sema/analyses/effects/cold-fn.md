# Effects — cold functions and cold arms

Two advisory layout facts: whether a user function is cold, and which arm of a user `if` is always cold. Both are LLVM layout hints. A miss forgoes a hint and never changes a result.

**Why.** An error-reporting helper that never returns normally, and an `if` arm that always throws, belong on the unlikely side of the branch layout.

**How to read it.** The function half is purely syntactic and needs no fixpoint. The arm half runs after the cold set is finished, so transitive coldness is visible to it.

Index: [`../effects.md`](../effects.md). Sibling pages: [may-throw](may-throw.md), [purity](purity.md).

## `hir_analyses/effects/cold_fn.rs`

Computes two advisory layout facts.

**Function coldness** — whether a user function was declared `@heat(cold)`
(`HirFunction::heat`, set by the builder from the annotation), or its body
leaves via `throw` on **every** path (an error-reporting helper that never
returns normally).
Stored on `HirProgram::cold_functions: HashSet<FunctionId>`. The classifier
scans statements for the first guaranteed exit: a `throw` (cold), a
`return` / any non-throw divergence (not cold), or fall-through (not cold);
an `if`/`else` is cold only when both arms are. Computed with an **empty**
cold set (purely syntactic `throw`), so this half needs no fixpoint.
Codegen files the LLVM `cold` attribute into the declaration's attribute
plan (`functions/declare.rs`, `DeclaredAttrs::with_cold`).

**Per-`if` cold-arm hints** — for every user `if`, which single arm is
provably always-cold: it leaves via `throw`, **or** unconditionally calls
a `cold_functions` member (transitive coldness, including a branch whose
tail expression is a bare `fail(...)`), on every path. Stored on
`HirProgram::cold_if_arms: HashMap<HirNodeId, ColdArm>`, keyed by the
condition node, and read by codegen's `stmt::if_stmt` lowering to attach a
`!prof` `branch_weights` node (`BranchProfile::UserColdArm`). Computed
*after* the cold set is finished, so the transitive rule sees it. `Neither`
(both or no arm cold) stamps nothing.

Both stamps are advisory — a miss only forgoes a layout hint, never
affects correctness.

**Not recomputed after the analyses-phase rewrites.** Both run before
`fault_lower`, `accessor_coalesce` and `narrowing_roundtrip`, and nothing checks
them against the rewritten bodies, by design: a stale verdict misplaces a layout
hint and changes no result. The facts computed in the same window that a
miscompile rides on are held instead — `tail_call_post_fault` recomputes the tail
sites, and `axle_sema/tests/stamp_freshness.rs` holds `ctor_inits_all` and
`no_free` to the final bodies.

## See also

- [`may-throw.md`](may-throw.md): the throw sites a cold function is made of.
- [`../effects.md`](../effects.md): the index of the effects pages.
