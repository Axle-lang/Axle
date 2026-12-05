---
name: axle-guide-debug
description: "Task-shaped entry into diagnosing the Axle compiler itself — a generated binary that misbehaves, a wrong or missing diagnostic, an IR shape that cannot be explained, a pass that fires when it should not, or an optimisation that changed behaviour. Names the stage-bisecting route (--emit dumps and what each one is worth), the introspection surface that answers why a pass refused, the lowering attribution that ties an SSA value back to the HIR node that produced it, and the tripwires that have already cost a real bug. Load when something is wrong and no stage has been named yet, rather than when a subject is already known."
---

# Axle — finding out which stage is wrong

The rule that governs the whole page: **name the stage before proposing a
fix.** A symptom has no owner until a dump puts it in one of sema, codegen
or LLVM, and every guess before that point is a guess about the wrong
file.

## Bisect the pipeline, stage by stage

- @docs/internal/overview/pipeline.md — AST → HIR → LLVM → binary, and what crosses each boundary.
- @docs/internal/codegen/pipeline/dispatch.md — how one HIR variant becomes IR, so a dump can be read as a routing decision.
- @docs/internal/codegen/pipeline/state-carriers.md — the per-function codegen state, and which carrier holds the slot a dump disagrees about.
- @docs/internal/codegen/pipeline/dispatch/contract.md — the invariants a lowerer owes, which is what "codegen is at fault" means concretely.
- @docs/internal/codegen/types/type-mapping.md — how an Axle type becomes an LLVM one; a by-value aggregate that arrives field-swapped is decided here.

`--emit=ast|hir|llvm-raw|llvm` is the bisection. `llvm-raw` is what codegen
emitted, `llvm` what the pipeline made of it: a defect present in `raw` is
Axle's, one that appears only in `llvm` is a missing or wrong attribute.
The `--emit` table itself is @docs/public/toolchain/cli.md.

## Ask the compiler why, instead of reading it

- @docs/internal/overview/introspection.md — `axle_why` (per-site verdicts, refusals grouped by the premise that was missing) and `axle_matrix` (N sources × M configurations, only what differs). Also `--alloc-stats` and `--timings`.
- @docs/internal/codegen/introspection.md — lowering attribution: from an emitted SSA name back to the HIR node that produced it.
- @docs/internal/sema/analyses/decision-journal.md — the passes that report *why* they refused, named rather than counted.
- @docs/internal/sema/tree.md — the pass catalogue and the tier each pass declares, which says whether a result can be re-read as optional.

A refusal is not an access: several passes pose the same obligation about
one site, so a refusal count is an upper bound on guarded sites. `axle_why`
prints `distinct_sites` beside `total` for that reason — read the
distribution, then the site.

## A diagnostic that is wrong, missing or misleading

- @docs/internal/errors/README.md — how a phase returns errors, and what a diagnostic owes the reader.
- @docs/internal/errors/catalogue.md — the E0xxx index: code, phase, trigger, and the sample that holds it.
- @docs/internal/errors/codes/ — the per-family pages: `ownership-and-bounds.md`, `types-and-members.md`, `concurrency.md`, `closures-and-arrays.md`, `simd.md`, `internal-and-codegen.md`, `unimplemented.md`.
- @docs/internal/codegen/optimization/metadata.md — when the question is why LLVM did not act on what codegen emitted.

## The traps, before proposing a fix

- @.claude/roadmap/reference.md — the invariants, tripwires and checklists that are not tasks.
- @.claude/rules/CONVENTIONS.md §7 — "a green check is a claim, not a fact": the doctrine behind every tripwire, with the bug each one was paid for by.
- @docs/internal/overview/watchdogs.md — the gates, one invariant each, and the harness that proves a gate still looks for something.

Two of those are traps a diagnosis walks into: a fact read off a
`HirNodeId`-keyed map is a fact a re-materialised sub-tree can lose
silently, and a guard that has come back is not always the guard that
left — ask *which function emitted the instruction* before asking why a
fact was lost.

## Shortcuts, and when the bug is a sweep

- `axle-guide-mcp` — the same bisection through bounded tools (`axle_check`, `axle_hir fn:`, `axle_llvm grep:`, `axle_why`, `axle_own`, `axle_verify`) instead of re-reading dumps; read the error class first and rebuild the **release** server after a compiler change.
- `axle-guide-findery` — find the code, the page and the test for a symptom before reading files.
- A single symptom is this skill. **Many** suspected bugs across the tree is `axle-guide-bug-hunt`, with one `axle-hunt-*` map per region.
