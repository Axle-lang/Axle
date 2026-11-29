# `editor-lsp/` — what the editor could show

> Last review: 2026-11-29

| File | Object | Status |
|---|---|---|
| [`LSP_MEMORY_HOVER_prepared.md`](LSP_MEMORY_HOVER_prepared.md) | memory-tier hover on each allocation + inlay hints (`: stack` / `: arena` / `: heap` / `: shared`) | **not built, premises intact, directly applicable** — the closest to being executed of everything in this folder |

The plan is written to be applied without re-verifying: six small edits in three existing files, one new module, one test file. It requires **no** change to the HIR, to sema or to the server capabilities: the tier is already stamped (`alloc_routing`), and the editor reads it.

## Where it connects elsewhere

It is the **degenerate case** of the resource analysis of [`../resource-audit/`](../resource-audit/README.md): one site, one tier, no range. Delivering it first loses nothing for this plan, which makes it its P3a slice. The day the cost analysis exists, the hover gains a line ("`≤ 8·n + 16` bytes"), without changing its shape.

The extensions deliberately out of scope (CodeLens "N allocations", semantic token modifiers, incremental cache) belong to the LSP roadmap: `.claude/roadmap/lsp-roadmap.md`.
