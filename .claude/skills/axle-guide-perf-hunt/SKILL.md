---
name: axle-guide-perf-hunt
description: "How to hunt pessimisations and missed optimisations in Axle's generated code — comparing -O0, -O1 and -O2 IR (`--emit=llvm-raw` vs `llvm`), reading the decision journal for refusals, finding what blocks LLVM (missing alias, range, nonnull/dereferenceable, function attributes, lifetime and loop metadata, redundant guards, allocations, copies, calling convention), hot paths in the runtime and stdlib, and filing one complete OPT-NNN report with the seven required sections. Performance only: no refactor, no feature, no naming; correctness must not regress. Use for a benchmark, an IR-quality audit or a 'why is this slower than C++' question."
---

# Axle — hunting what makes the code slow

Performance is a first-order criterion. This pass looks **only** at runtime performance and the
quality of the generated code. It proposes no architecture change, no new language feature, no
naming or file-shape remark, no centralisation of constants — those belong to other sweeps
(`axle-guide-kernel`, `axle-guide-clean-code`). Every proposal **preserves observable behaviour**,
introduces **no undefined behaviour** (unless the language already guarantees the premise through
sema, stated and documented), and is **measurable or justifiable by reading the `.ll`**.

`axle-guide-optimize` is the single-benchmark workflow ("measure, read the IR, find the missing
fact"). This skill is the **sweep**: breadth, an inventory, and a prioritised plan.

## Read first

- @docs/internal/codegen/optimization/overview.md, `attrs-fn.md`, `attrs-param.md`, `metadata.md`, `tbaa.md`, `branch-weights.md`, `runtime-attrs.md`, `lifetime-fn.md`, `const-div.md` — what is emitted today, and each page's **Limits / Uncabled** table (what is *known* missing).
- @.claude/roadmap/optimisations.md — the catalogue **by missing fact**, with the premise that blocks each, and its section of items explicitly **refused** (read it first so a reason is not rediscovered).
- @docs/public/optimisations/ — what users are told the compiler does; @docs/public/internals/ — loop rewrites, inlining and tail calls, runtime inlining.
- @docs/internal/sema/analyses/ and @docs/internal/sema/transforms/overview.md — the facts and passes that could produce the missing information.
- @crates/6-tools/axle_bench/README.md, @tests/bench/ (algorithms, collections, graphs, memory, numerics, strings, concurrency, euler …), `bench_ir_floor`.
- `axle-guide-optimize` (workflow), `axle-guide-mcp` (the compiler as oracle), `axle-guide-findery` (survey).

## What -O0 / -O1 / -O2 actually mean here

| Level | HIR | LLVM |
|---|---|---|
| `-O 0` | mandatory analyses and `Lower`-tier passes run (so every stamp exists); the optional `Optimise` transforms are off | no pipeline |
| `-O 1` | every HIR transform, plus the canonicalisation pipeline (inline stamped thunks, promote allocas, fold) | — |
| `-O 2` / `-O 3` | as `-O 1` | LLVM's pipeline (more aggressive at 3) |

Differences between `-O 0` and the rest are differences the optimiser made. Build with `-O 0` first
to see whether a behaviour change or a slowdown is the optimiser's.

## The comparison method

```bash
axle build prog.axle -O 0 --emit=llvm       # what codegen wrote (no HIR transform, no LLVM pipeline)
axle build prog.axle -O 2 --emit=llvm-raw   # what codegen wrote for the optimised HIR, before LLVM
axle build prog.axle -O 2 --emit=llvm       # after LLVM's pipeline
axle build prog.axle -O 2 --emit=decisions  # what each pass concluded and REFUSED, with the missing premise
axle build prog.axle -O 3 --emit=hir        # what sema decided
axle bench prog.axle --compare cpp,rust     # the number
```

Or `axle_llvm`, `axle_hir`, `axle_why`, `axle_matrix` through MCP (`axle-guide-mcp`). For each
hot function: put the `-O 0` and `-O 2` IR side by side and ask **what LLVM did on its own and what
it could not**. What it could not do is almost always **information it was not given**, or a **shape
that defeats it**:

- **Forms that block**: an alloca that is never promoted (address escapes), a loop with a call LLVM cannot see through, a guard whose condition LLVM cannot relate to the loop bound, an index computed in a wider type than needed, a select where a branch was provable, a call to an opaque runtime symbol on a hot path, a `memset` over memory about to be overwritten.
- **Information LLVM lacks**: alias (`noalias`, `!alias.scope`, `!tbaa`), range (`!range`, `nsw`/`nuw`), nullness and size (`nonnull`, `dereferenceable`, `align`), purity (`memory(...)`, `readonly`, `readnone`, `willreturn`, `nounwind`, `nofree`, `nosync`), loop facts (`!llvm.loop` vectorise/unroll/trip count, `mustprogress`), lifetimes (`llvm.lifetime.*`), tail position, fast-math flags where the mode allows.
- **Work done at run time that sema could settle**: bounds checks, divisor guards, null checks, overflow checks, constant computations sema did not fold, indirect calls that sema could devirtualise.
- **Allocations and copies**: heap allocations in a hot loop that escape analysis could confine; zeroed buffers a program fully overwrites (`new unzeroed`, `unzeroed_alloc`); string and array copies; boxed nullables across the ABI; an owned value cloned where a move suffices.
- **Layout**: padding, AoS where SoA is what the loop reads, header reads on every access, a hot field behind an indirection.
- **Calling convention**: a heavy value by value where a pointer would do (or the reverse).

## The inventory — what every opportunity records

Number them `OPT-001`, `OPT-002`, … (report-local ids; open work later gets a ledger `§id` — `axle-guide-roadmap`). Be **exhaustive**: do not skip an occurrence of the same pattern; cite every one.

For each: **impact** (High / Medium / Low), **category** (allocation, inlining, vectorisation, alias, LLVM metadata, function attribute, memory layout, constant folding, devirtualisation, bounds-check elision, TCO, calling convention, missing HIR pass …), **location** (`file:line` and function on the Rust side **and** the `.ll` excerpt), **current pattern** (HIR/IR snippet), **target pattern** (IR snippet), **why LLVM does not do it alone**, **the fix** (conceptually, which pass stamps which field, which lowerer reads it — *without changing the architecture*), **expected gain** (instructions saved, allocations removed, vectorisation unblocked, latency).

## The report — one file, seven sections

`.claude/audit/perf/PERF_<scope>_<YYYY-MM-DD>.md`:

1. **Executive summary** — opportunities by impact; the most affected modules (sema / codegen / runtime / stdlib); expected gains in qualitative terms ("removes N allocations in hot loop X", "enables inlining of Y").
2. **-O0 vs -O2 comparison** — for each critical function the two excerpts, what LLVM achieved, what it missed **and why**.
3. **The inventory** — the OPT entries above.
4. **Missing metadata and attributes** — a table: language construct → what should be emitted → what is emitted → impact. Cover at least `noundef`, `nonnull`, `dereferenceable`, `align`, `readonly`, `readnone`, `willreturn`, `nounwind`, `!range`, `!invariant.load`, `!alias.scope`, `!noalias`, `!tbaa`, `!llvm.loop.*`, lifetime markers.
5. **HIR passes that should exist** — only those both absent and non-trivial for LLVM to recover from the IR: HIR before, HIR after, and why sema rather than LLVM.
6. **Runtime and stdlib hot paths** — the functions on hot paths, their IR size, whether inlined at `-O 2`, if not why, whether a leaf fold or an `#[inline]` equivalent is warranted, and the costly patterns to remove.
7. **A prioritised plan** — best return first, with dependencies ("emitting `noalias` unblocks OPT-007"), **how to verify each gain** (expected `.ll` diff, the bench to run, the observable metric — an IR-floor row ratchets down in the same change), and the correctness regression tests to keep or add, including `compile_fail` cases for refusals.

## Hard constraints

- **No correctness regression.** Keep the unit tests, the `.axle` programs that must compile and run, and the samples that expect failure. A fact stamped wrongly is a miscompile, not a slowdown: prove each premise (`axle-hunt-sema-analyses`), including **wrapping** integer arithmetic and `OwnershipKind::Borrowed` not being read-only.
- **No UB for speed.** `dereferenceable(n)` is a proven lower bound; `noalias` on a pointer other things can reach is UB; `!range` that a wrapped value escapes is UB.
- **Measure.** Pin the harness (`axle bench --pin`, interleaved rounds, a median with its deviation), compare against C++/Rust, and use `--baseline` against the previous compiler. A claimed gain without an IR diff or a number is a hypothesis.
- **Ratchet the floors.** `bench_ir_floor` fails in both directions; lower the row in the change that earned it, never raise one without explaining the regression.

## Regions

Load `axle-region-<name>` for what a region owns and its standing performance mission, then the
layer's map:
`axle-perf-sema` (missing facts and HIR passes), `axle-perf-codegen` (attributes, metadata, IR shape),
`axle-perf-runtime` (runtime and stdlib hot paths). When the sweep is split between agents, the
brief rules of `axle-guide-bug-hunt` apply unchanged: narrow lots, the `findery` protocol with
its query log, no citation removed unchecked, and every claimed gain reread by the main loop
against the IR diff. Findings that belong to correctness go to
`axle-guide-bug-hunt`.
