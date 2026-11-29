# 01 — Finding: what we already know, what is missing

> Last review: 2026-11-29

## What exists, by layer

| Layer | Piece | What it gives |
|---|---|---|
| sema | `alloc_routing`, `escape_promote`, `drop_insertion`, `buf_count` / `len_source` / `field_len` | the tier of each allocation, its size or its count when it is constant, where the block is released |
| sema | `range` (`hir_analyses::bounds::range`), `relational` (+ interprocedural, entry facts), `loop_bounds_hoist`, induction kernel (`Poly`, `Recurrence`) | intervals, relations `i < n ≤ size`, **affine forms of the indices and of the iteration counts** |
| sema | decision journal | for each refusal, the missing premise and what would lift it |
| codegen | attribution IR → HIR node | which node produced which SSA value (`-O0`) |
| MCP | `axle_why`, `axle_own`, `axle_facts`, `axle_hir why:`, `axle_llvm`, `axle_matrix`, `axle_trace` | the decisions, the declared leaks, the IR and HIR counts per cell |
| runtime | `profile/`: tree per thread, `calls`, `self_ns`, `alloc`, `live`, `peak` per call path | the execution measurement per call path |
| runtime | `--alloc-stats`: tally + histogram of sizes | the global distribution of requested sizes |
| CLI | `axle profile`: coloured report + `<n>.cpu.svg` / `<n>.ram.svg` | the human reading |

## What is missing

### A. For memory

1. **No range.** The compiler knows that a site is `heap` and that its count is `n`, but nobody multiplies it by a loop bound, nor adds it across calls. The LSP tier hover (ready, not built) stops at the label.
2. **No "peak" / "retained" / "total allocated" distinction on the static side**, whereas the dynamic side already distinguishes them (`peak`, `live`, `alloc`). Comparing them requires the same three columns.
3. **The dynamic side is blind to half of the allocations** (§42, §493.1): arenas, `Shared<T>`, coroutine frames, task stacks. A "where did the RAM go" that forgets `Shared<T>` lies about the most interesting programs.
4. **No time.** No "live memory as a function of time" series: one sees neither the monotone climb of a leak, nor the instant of the peak, nor who held what at that instant.
5. **No site.** The attribution stops at the **function**. "`hot()` allocates 400 MB" does not say which of its six `new`.

### B. For CPU

1. **Only wall time**, hence noisy and not reproducible. Nothing exact to quote in a review: "12 %" changes from one run to the next.
2. **No execution count per line.** One does not know how many times an inner loop ran, nor whether the remaining bounds guard is crossed a million times.
3. **No stack at an instant.** Neither "the stack when memory crossed 512 MB", nor the maximum recursion depth, nor the native stack bytes consumed.
4. **No link to the optimiser.** Nothing says "this site cost N instructions at `-O0` and M at `-O3`": one reads two dumps by hand (§307 witnesses it).

### C. For an agent

1. **No tool.** §492: `axle_mcp` has nothing that runs to measure; `axle_run` does not carry the hooks.
2. **Output made for a human**: colours, columns aligned on a terminal, SVG. No machine output on the CLI (§93), no bounded and deterministic ASCII.
3. **No sweep.** No way to ask "how does it evolve as `n` grows", nor to analyse a body alone with chosen inputs.
4. **No cross-check.** An unsafe static cost analysis would be caught by nothing; nor would a measurement that undercounts.

## What an agent does instead today

It runs `axle build --emit=llvm`, reads a few hundred lines of IR, counts `call @malloc` by hand, runs `axle build --alloc-stats` and compares two tallies (valid only differentially, §42), or browses `axle profile` in a terminal. Each step is unbounded, non-deterministic text, and the agent draws from it **hypotheses**, not facts.

## What the IR gives, and what a listing must give **in addition**

The IR answers well to: "which exact instruction is emitted", "is the loop vectorised", "what form the call has". The listing must cover these by **counts** (instructions, remaining guards, `vector.body` present) and add what the IR does not have:

| Column | IR | Annotated listing |
|---|---|---|
| source line and column | no | yes, primary key |
| HIR node and its kind | no | yes |
| tier, byte range, block lifetime | no | yes |
| reason for a refusal ("guard kept because…") | no | yes, from the journal |
| number of executions | no | yes, with the profile |
| instructions emitted at `-O0` / `-O3` | yes, to count | yes, per node |
| stable from one optimisation level to the next | no | yes, key = node |
