# 06 — Phases, guards, crates, risks, open decisions

> Last review: 2026-11-29

## The order, and why this order

Each phase is **deliverable on its own** and leaves the tree green. The order follows one rule: *a measure that lies poisons everything that reads it*. So one first corrects what falsifies the measure, then makes the measure readable, then adds the analysis that checks it.

| Phase | Content | Prerequisites | Guard (red without the fix) |
|---|---|---|---|
| **P0** | The defects that falsify the measure: the allocations of the staticlib counted (§42, §493.1) | — | `frees == allocs` becomes a gate again on the marked corpus (`ALLOC_BALANCED`) |
| **P1** | `axle_profile` crate: `Report`, reading of the dump and of the table, folding, ASCII and JSON renderings; `axle profile --format`; the MCP tool `axle_profile` in **simple dynamic** mode (build with hooks in process, run under ceilings) | P0 | the renderings are pure functions: one test per view on a frozen `Report`, and a **parity** test CLI ↔ MCP on the same dump (§X1) |
| **P2** | `axle-profile 2` dump: site (M2), series and peak (M3), native stack (M5), `hook_ns` (M6); views `memory`, `timeline`, `peak`, `leaks`, `at=` | P1 | a sample whose peak is known: the `peak` view names the right site; a sample that leaks: `leaks` contains its site and its stack |
| **P3a** | **Minimal static slice**: the tier of each allocation, per site, read from the stamps (no range). It is the first step of §X12 and the degenerate case of the LSP hover | — (independent of P1) | the hover and `axle_cost mode=sites` give the same tier as `alloc_routing` for all the samples of `compile_pass/` |
| **P3b** | The resource analysis: `Poly` counts, loops, `lo/hi` ranges, block lifetimes, per-function summaries, direct calls, `CostBlocker`, `assume`; full `axle_cost` | P3a, bump of the blob (stdlib summaries) | the oracle of P4; a test of each transfer rule, including its refusal |
| **P4** | **The oracle**: confinement of the measure within the range on the marked corpus, non-vacuity (ratchet), mutation of the analysis, invariance of `calls` under `-O0…-O3` | P2, P3b | the mutation (remove the loop factor) must turn the guard red — without it, the guard does not count |
| **P5** | Execution counters (M4) and `axle_listing`; the static work `W`; `axle_matrix stage=cost\|profile` | P2, P3b | a sample where the count of a line is known; the grid shows the delta `-O0` against `-O3` |
| **P6** | Generated inputs: harness, typed generators, sweep, fit; the worst-case search | P1, P4 | a sample of known complexity (linear, `n log n`, quadratic) classified correctly, and the measured value contained in the static range |
| **P7** | Containers and natives: geometric summary of `ArrayList`, cost file of the natives, attribution by `!axle.node` metadata at `-O3` (optional) | P3b | the optimised IR without metadata is instruction for instruction that of the unannotated build |

P3a is deliberately **independent**: it delivers value (the tier hover, already ready) without waiting for the rest, and it costs nothing to the complete analysis, of which it is the first floor.

## The crates and the boundary of the layers

Today the folding of the dump and its rendering live in `axle_cli`; the supervisor in `axle_bench`, which has **by design** no internal Axle dependency; `axle_mcp` links neither. Three façades cannot share code that none of them owns.

**Proposal: an `axle_profile` crate**, in `6-tools/`, which holds:

- the types (`Report`, `Profile`, `FunctionTable`, `Measure`);
- the reading of the dump and of the table;
- the folding and the ranking;
- the renderings (ASCII, JSON, SVG via the existing rendering).

It runs nothing, reads no process, and has no compiler dependency beyond the vocabulary of `axle_common`. `axle_cli`, `axle_bench` (to describe a report) and `axle_mcp` depend on it; no arrow goes up.

Cost of the decision, to be paid knowingly: the repository says "27 crates" in several places (`CLAUDE.md`, `ARCHITECTURE.md`, the page on the crate layout, the README of the docs, watchdogs that enumerate the crates). One more crate moves all these numbers, and the layer check (`check_layers.sh`) must know it. The alternative — putting the code in `axle_cli` and having `axle_mcp` link it — pulls the whole binary into the server, and reverses the rule "nothing of `7-dev/` is a dependency of `6-tools/`" in the wrong direction on the day `axle_cli` wants to depend on it. **Recommendation**: the crate.

The rest follows the existing layers:

| Piece | Crate | Layer |
|---|---|---|
| cost analysis (`hir_analyses/cost/`) | `axle_sema` | L2 |
| cost types (`Poly` reused, `Range`, `CostBlocker` in the decision vocabulary) | `axle_hir` (vocabulary) and `axle_sema_kernel` (algebra) | L1 / L0 |
| `type_sizes` gate, emission of the sites and of the counters | `axle_codegen` (+ the kernel for the raw inkwell mechanics) | L3 |
| shared constants (arena chunk, `Shared` header, default stack, weight model) | `axle_common::limits` and `axle_common::cost_model` | L1 |
| counting doors, dump v2, series, peak | `axle_runtime` | L3 |
| tools `axle_cost`, `axle_profile`, `axle_listing`, extended `axle_matrix` | `axle_mcp` | L4 / 7-dev |

## What to document in the same delivery (CONV-035)

- `.claude/docs/overview/profiler.md` (exists): move from "the instrumented profiler" to the complete chain; its `Limits / Uncabled` rows close one by one with P0.
- `.claude/docs/overview/introspection.md`: the three new tools and the `listing` view.
- `.claude/docs/sema/analyses/`: a page on the resource analysis (its transfer rules, its `CostBlocker`, its safety policy), linked from the index of the analyses.
- `.claude/docs/runtime/modules/memory.md`: the counted doors.
- `docs/src/toolchain/cli.md`: `--format`, the views, the ceilings.
- `CHANGELOG.md`: `Added` for each user-visible surface; `Fixed` for P0.
- The ledger: each entry that a phase closes (§42, §492 to §494, §496) **disappears**; §492 disappears with P1.

## The risks, by order of gravity

| Risk | Why | Parry |
|---|---|---|
| **A false range read with confidence** | an agent trusts the number; a bound too low is worse than no bound | the oracle (P4) in CI; `unknown` rather than an unproven figure; `loose` marked; each transfer is safe or `Top` |
| **The instrument modifies the program** | the counters forbid vectorisation; the hooks change inlining | `perturbation` in the report, counters `off` by default, restriction to named functions |
| **Needlessly wide ranges** | `[0, +∞)` is safe and useless | non-vacuity ratchet on the corpus; the width is a tracked result, not a shame |
| **Drift of `sizeof`** | a second size table diverges from the emitted structure | no size on the sema side; a single door (`AbiLayout`) |
| **Table indexed by `HirNodeId`** | node ids are not a safe index (re-materialisation, id 0) | storage per function; the node is data, not a key |
| **The stdlib blob** | positional bincode: one more field without a bump = bad decoding | bump of `CURRENT_SCHEMA_VERSION`, entry in `METADATA_VERSIONS.md`, `PINNED_SCHEMA_VERSION` |
| **Compile-time cost** | the analysis runs over the whole program | opt-in through `AnalyzeOptions`, never in `axle build` by default; `Optimise` row |
| **Machine frozen by a sweep** | an execution that allocates without bound | mandatory memory ceiling, Job object / `RLIMIT_AS`, low default |
| **Non-determinism** | threads, peak, time | wall-clock fields isolated, `nondeterministic` in the report, oracle on totals only |
| **Three façades that diverge** | §234 | one `Report`, pure renderings, a parity test |
| **LLVM removes allocations** | the optimised measure falls under the low bound | the oracle is measured at `-O0`; the `-O0` / `-O3` gap is reported as LLVM's gain |

## What this plan refuses

- **Asserting a Big-O.** A fit is `empirical_estimate`, with the range where it was made.
- **A verdict on wall time.** It is in the report, never in `verdict`.
- **Correcting automatically.** The tool says where and why (`what_would_unblock`), it rewrites nothing.
- **A size computed in sema.** A single `sizeof`.
- **A second scheduler or an attribute registry.** The passes go through the existing table; the costs of the natives are **data**, not a language annotation.
- **Rebuilding the project index.** The call and dependency graphs belong to the project-intelligence specification; this plan brings to it the `analyze_memory` and `profile` families, which are named there without design.

## The decisions that fall to the user

1. **One more crate `axle_profile` (28), or the code in `axle_cli`?** Recommendation: the crate.
2. **Composition of the harness**: accept for now "the source has no `main`", or open an AST door to remove `main` and inject the harness?
3. **`!axle.node` at `-O3`**: do we accept an inspection compilation whose IR differs from the shipped build (with the guard of P7), or do we stop at the function level?
4. **Cost file of the natives**: one data file per module (recommended), or wait for the annotation engine?
5. **Where the default memory ceiling lives** (1 GiB proposed): in the tool, or in the server configuration?
6. **Families or flat names** for the MCP server: this plan keeps `axle_*`; adopting the families of the project-intelligence specification renames four tools.
7. **The ambition level of `worst`**: limit to the *static* worst case (the most costly chain of the call graph), or include the counter-guided search of P6.

## Acceptance criterion, on the agent side

"As useful as reading IR" is measured. Five questions, each answered by **one call** and less than 2,000 output tokens, on a program that neither of the two has seen:

1. Which sites of this function can allocate more than 1 MiB, and for which value of `n`?
2. Does this function leak, and at most how much?
3. What is the peak of this execution, and who holds it?
4. Why does this hot loop allocate?
5. What did `-O3` remove from this function?

The protocol is that of the agent evaluation suites of §X13: the same questions, once by reading IR and once by the tool, judged on correctness and on token cost. If the tool does not beat reading IR on correctness and on cost, the plan has not reached its goal.
