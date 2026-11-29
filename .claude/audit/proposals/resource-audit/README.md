# Total CPU / memory audit — reading a program without reading its IR

> Last review: 2026-11-29

> **Status: proposal, nothing is built.** What exists: `axle profile`
> (instrumented call tree, two SVG flamegraphs), `--alloc-stats` (global tally),
> `axle_trace` / `axle_why` / `axle_own` / `axle_facts` / `axle_matrix` (static, on the
> compiler side), the IR → HIR node attribution (`-O0`). What is missing is said in
> [01-constat.md](01-constat.md). The measurement defects that must fall **before** (§493 and §494 of the ledger) are phase 0 of [06-phases-et-risques.md](06-phases-et-risques.md).

## The request, in one sentence

That an agent can know **everything** a program does with its memory and its CPU, either by **analysing** it (byte ranges per site, with symbolic variables for the dynamic side), or by **running** it on generated inputs as a fuzzer would; that it has the call stack and the instruction ↔ source correspondence; that it reads it in **ASCII**, without SVG; that it gets it from the MCP server, up to `axle_matrix` — and that this be at least as useful as reading LLVM IR.

## The thesis

An agent that reads IR pays bytes to **rebuild** facts the compiler already has: which tier, how many bytes, which loop, which guard remains. IR is a poor vehicle for this: its names do not survive `-O3` (`why ir:` is `-O0` by construction), and it has neither a source line, nor a reason, nor an execution count. The right vehicle is an **annotated listing per line**: for each line and each node, what the compiler decided (tier, bounds, reason for a refusal), what it costs (bytes, work, calls) and, when one has run, what it really cost.

Two sources, which **check each other**:

```text
          statique (sema)                         dynamique (hooks + compteurs)
   plages symboliques par site                   mesures exactes pour CES entrées
   vraies pour TOUTES les entrées                vraies pour UNE exécution
   sûres mais larges                             étroites mais locales
             └──────────────  l'oracle  ──────────────┘
        mesuré ∈ plage statique, sinon l'une des deux ment
```

This cross-check is the central idea. It turns each execution into a test of the static analysis, and each static range into an explanation of what the execution saw. A gap is never "noise": it is a leak, an allocation out of reach of the counter (§42), an unsafe analysis, or an LLVM optimisation — and the report can say which.

## The five principles

1. **Sema decides, the report transcribes.** The cost facts are stamped by a sema analysis, read by the MCP, the CLI and the LSP. No tool derives a cost from the shape of the HIR (CONV-001). The bytes go through `AbiLayout`, the only source of `sizeof`.
2. **Two clocks.** A **logical** clock (execution counts, calls, allocations, bytes): deterministic, identical from one machine to the next, quotable in a review. A **wall** clock (ns): noisy, labelled `empirical_estimate`. An agent reasons on the first and calibrates with the second.
3. **One promises only what one proves.** Each quantity is `exact`, `range`, `poly` or `unknown(reason)`; the reason is a typed enum with its `what_would_unblock()`, like the refusals of `axle_why`. Never an asserted Big-O: an empirical fit is given as such, with its validity range.
4. **The report is a function of a `Report`.** One computation, three renderings (ASCII, JSON, SVG). This is the shape of §X1: the rendering computes nothing.
5. **Measuring must not lie.** The hooks perturb the optimiser; the report says when (`perturbation`), and counter measurement can be restricted to named functions.

## Reading plan

| File | Content |
|---|---|
| [01-constat.md](01-constat.md) | what exists, what is missing, what an agent does today instead |
| [02-mesure-dynamique.md](02-mesure-dynamique.md) | what to measure in addition, how without lying, the `axle-profile 2` format, call stack and instruction |
| [03-analyse-statique.md](03-analyse-statique.md) | the resource analysis: symbolic byte and work ranges per site, per function, per call; its safety |
| [04-surface-mcp-et-ascii.md](04-surface-mcp-et-ascii.md) | the tools, the modes, the extended `axle_matrix`, the annotated listing, the ASCII renderings |
| [05-entrees-et-oracle.md](05-entrees-et-oracle.md) | running a body on generated inputs, size sweep, worst-case search, the static ↔ dynamic oracle |
| [06-phases-et-risques.md](06-phases-et-risques.md) | the build order, the guards, the crates, the risks, the open decisions, the acceptance criterion on the agent side |

Reading order: **this page → 03 → 02 → 04 → 05 → 06** (01 if context is missing).

## What this plan overlaps, and must not rebuild

| Ledger entry | Report |
|---|---|
| §X12 cost and complexity exposed to agents | **this plan is its plan.** Its "first step" (storage tier per symbol) is slice P3a. Its `static_fact` / `empirical_estimate` label is taken over as is. |
| §X25 value-flow summaries | the **same** store of interprocedural summaries: one summary per function, indexed by the canonical interface keys. One infrastructure, two consumers. |
| §X28 performance detectors | they read the cost facts; they do not compute them. |
| §492 no profile MCP tool | absorbed: `axle_profile` is the tool of [04](04-surface-mcp-et-ascii.md). |
| §42 / §493 blind spot of the staticlib | **prerequisite**: a measurement that ignores half of the allocations falsifies the oracle. |
| §X1 / §93 / §234 one registry, two façades | the `Report` is the first concrete use case; this plan does not decide §234 but gives it a case. |
| [`../editor-lsp/LSP_MEMORY_HOVER_prepared.md`](../editor-lsp/LSP_MEMORY_HOVER_prepared.md) | the tier hover is the **degenerate** case of the analysis (one site, one tier, no range). To be delivered first; it loses nothing. |
