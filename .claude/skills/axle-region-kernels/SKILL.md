---
name: axle-region-kernels
description: "Home page of the kernel region (`axle_interval`, `axle_sema_kernel`, `axle_codegen_kernel`, `axle_codegen_llvm_kernel`): what each engine owns — pass scheduler, fixpoint engines, CFG and dominance, interval and relational domains, the release ledger, the exit frames, the reach relation, the sharing ledger, the guarded IR builder — and the standing missions: total and panic-free for any input, verdicts that cannot be dropped, algorithmic cost, moving every repeated mechanism of sema or codegen into an engine, and property tests seen red. Load first when a fix belongs in an engine or a new engine is being designed."
---

# Region: the kernels

**Owns** `crates/0-base/axle_interval/`, `crates/2-sema/axle_sema_kernel/`, `crates/3-codegen/axle_codegen_kernel/` and `crates/3-codegen/axle_codegen_llvm_kernel/`.

**Contract.** **Mechanism with no Axle type.** The kernel owns termination, the algebra and the guarded construction; the consumer owns soundness. Every operation is total: a question it cannot answer is refused with a value, and the structure is left unchanged.

This page is the region's home: it holds no design content. It says where the knowledge is,
what the region is working towards, and how to tell that a change here is right.

## Knowledge — load in this order

| Load | For |
|---|---|
| `axle-docs-overview` → `overview/kernels.md` and `overview/kernels/*` | one page per engine, with what it guarantees and what the caller must |
| `axle-hunt-kernels` | non-termination, truncated ascents, algebra overflow, IR-builder holes |
| `axle-guide-kernel` | the rule for what moves into a kernel, and the proof contract |

Locate anything with `axle-guide-findery` first: the semantic index answers "where is it",
the source answers "is it true". The index does not hold the `.axle` samples: check a sample
by its exact path.

## What is true here

- Ownership lives in `axle_sema_ownership` (sema, not a kernel; see `docs/internal/sema/ownership-engine.md`). It has four structures: `Backings` (identity), `ReleaseLedger` (at most one release, and what was acquired and never released), `ExitFrames` (which entries each way out runs), `Reach` (what a name may point into), plus `SharingLedger` (multiplicity).
- A verdict a caller could ignore is `#[must_use]` (`Claim`, `Displaced`, `Repointed`, `Closed`).
- A fixpoint that ran out of budget returns no trusted state.
- A kernel reads no policy constant: `check_l0_purity.sh` holds it.
- A door must refuse something. A helper that renames a call and answers the same thing is not an engine.

## Missions

| Mission | What the region is held to |
|---|---|
| **Correctness** | Total for every input: bounds checked, overflow checked or saturating with the wrap argument written down, an error value for a malformed question, no state change on a refusal. |
| **Performance** | Enqueue-once worklists, no quadratic closure, no allocation per query on a hot path. This is compile time for every consumer at once. |
| **Consolidation** | A slice, a closure, a scope stack or a pairing written by hand in `axle_sema` or `axle_codegen` is a candidate engine. Known candidates: the releases of a coroutine frame and of class fields filed in the release ledger; the two-sided caller/callee agreements read from one stamp. |
| **Proof** | Exhaustive small-domain properties with a non-vacuity assertion, toy graphs for every CFG shape, each test seen red against a broken engine. |

## Open work

The ledger is the list of what is open; this page never copies it. Each ledger file under
`.claude/roadmap/` opens with an index table whose last column names a zone. This region's
zones: `kernel`, `sema_kernel`, `codegen_kernel`. Read the rows, then the entries (`axle-guide-roadmap`).
Fixing a listed entry deletes it; finding something and not fixing it adds one, with a repro
and the guard that would keep it fixed.

## Working here

| Job | Load with this page |
|---|---|
| One bug | `axle-guide-debug`, then the hunt map above |
| A sweep for bugs | `axle-guide-bug-hunt`, then the hunt map above |
| A cost question | `axle-guide-perf-hunt` for the method; this region's cost is compile time |
| Moving a mechanism into an engine | `axle-guide-kernel`, `axle-region-kernels` |
| Writing the change | `axle-guide-code`, `axle-guide-clean-code`, `axle-guide-tests`, `axle-guide-commit` |

## Verify

- `cargo test -p axle_interval -p axle_sema_kernel -p axle_codegen_kernel -p axle_codegen_llvm_kernel` (through `guard`)
- `bash tools/watchdogs/check_l0_purity.sh`

A change here is done when its test was seen red without it, the area page says what the
code now does, the ledger entry it closes is deleted, and the definition of done in
`CLAUDE.md` is green.
