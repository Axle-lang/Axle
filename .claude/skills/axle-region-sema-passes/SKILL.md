---
name: axle-region-sema-passes
description: "Home page of the sema passes region (`hir_passes`: drop insertion and the release ledger, escape and stack promotion, refcount balance, machine lowering, loop and idiom rewrites, dispatch): where leaks and double frees are made or prevented. Standing missions: the ledger holds at most one release and refuses an unreleased acquisition, every exit asks the kernel exit frames, the inventory of unbalanced samples goes to zero family by family, per-site hand logic moves into kernel engines. Load first for a leak, a double free, a wrong tier, a rewrite that fires wrongly, or any memory work."
---

# Region: the sema passes

**Owns** `crates/2-sema/axle_sema_passes/src/hir_passes/`: `memory/` (`drop_insertion`, `escape`, `refcount_balance`, `string_acquire`, `synth_destructors`, `string_array_release`), `loops/`, `idioms/`, `dispatch/`, `concurrency/machine_lowering`, numeric and redundancy rewrites.

**Contract.** A pass **rewrites** the program. Memory management is decided here: every storage gets exactly one release on every way out, and codegen transcribes the statements.

This page is the region's home: it holds no design content. It says where the knowledge is,
what the region is working towards, and how to tell that a change here is right.

## Knowledge — load in this order

| Load | For |
|---|---|
| `axle-docs-sema` → `transforms/` (`drop-insertion/` is one page per question) | ledger, exits, reclaim, elements, unwind, off-ledger releases |
| `axle-docs-memory` | tiers, ownership, teardown (`memory/runtime/` is one page per question) |
| `axle-hunt-sema-passes` | forgotten exits, id-keyed maps, order and idempotence |
| `axle-guide-memory` | diagnosing a leak or a double free |

Locate anything with `axle-guide-findery` first: the semantic index answers "where is it",
the source answers "is it true". The index does not hold the `.axle` samples: check a sample
by its exact path.

## What is true here

- The ceiling is structural: the release ledger grants one release per backing. The floor has three parts: the exit frames list what each way out runs, `release_audit::unreleased` refuses storage acquired and never decided, and the allocation-balance sweep sees a release decided but never emitted.
- A raising site carries one withheld level per enclosing `try`, innermost first, replayed at that `try`'s rethrow tail.
- What an exit keeps alive is one question: `Walker::kept_at_exit` and `Walker::read_at_exit`, closed through the reach relation.
- A leak is the conservative direction, and each conservative default is a leak somebody will meet: write down which family it feeds.
- A machine moves its locals into the frame after this pass; a list naming them must be rewritten or left empty.

## Missions

| Mission | What the region is held to |
|---|---|
| **Correctness** | Exactly one release per storage per path, including throw, early return, loop jump, a refused launch and an abandoned task. A new exit kind is a new question to the exit frames, never a hand-made slice. |
| **Performance** | Reclaim what a reassignment supersedes, promote what does not escape, hoist what is invariant: each with the proof that licenses it. |
| **Consolidation** | Shrink the walker: file the releases of a coroutine frame and of class fields in the ledger, read the caller/callee transfer from one stamp, keep moving alias and retention sets into the reach relation. |
| **Proof** | Lower `UNBALANCED_CEILING` family by family (a value behind a trait, the exception path, the http client, tasks and results, strings shared with containers). A unit test per exit kind and owned kind, paired with a run sample. |

## Open work

The ledger is the list of what is open; this page never copies it. Each ledger file under
`.claude/roadmap/` opens with an index table whose last column names a zone. This region's
zones: `sema · drop_insertion`, `sema · escape`, `sema · refcount`, `generics × unwind`, `concurrency`, `loops`, `idioms`. Read the rows, then the entries (`axle-guide-roadmap`).
Fixing a listed entry deletes it; finding something and not fixing it adds one, with a repro
and the guard that would keep it fixed.

## Working here

| Job | Load with this page |
|---|---|
| One bug | `axle-guide-debug`, then the hunt map above |
| A sweep for bugs | `axle-guide-bug-hunt`, then the hunt map above |
| One slow program | `axle-guide-optimize`, then `axle-perf-sema` |
| A sweep for pessimisations | `axle-guide-perf-hunt`, then `axle-perf-sema` |
| Moving a mechanism into an engine | `axle-guide-kernel`, `axle-region-kernels` |
| Writing the change | `axle-guide-code`, `axle-guide-clean-code`, `axle-guide-tests`, `axle-guide-commit` |

## Verify

- `cargo test -p axle_sema_passes --lib drop_insertion` for the unit tests, `cargo test -p axle_sema --test pipeline` for the source-driven ones (through `guard`)
- `axle build file.axle -O 0 --alloc-stats -o p.exe`, then run it: allocations against releases
- `AXLE_OWNERSHIP_AUDIT=1 axle check file.axle`: what each body left open; MCP `axle_own`
- `cargo test -p axle_cli --test integration alloc_balanced -- --ignored`: the whole run corpus

A change here is done when its test was seen red without it, the area page says what the
code now does, the ledger entry it closes is deleted, and the definition of done in
`CLAUDE.md` is green.
