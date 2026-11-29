# Perf HIR — Inline & TRE

> Last review: 2026-11-29

**Lens:** perf
**Scope:** `hir_passes/dispatch/inline_trivial/`, `hir_passes/loops/self_tail_call/`,
`hir_analyses/dispatch/inline_decision.rs`

---

## Established facts — HIR inlining no longer has runtime value

**"Shape 4".** `inline_decision::decide` stamps `InlineHint::Always` on every body that `folds_into_caller` accepts: not native, async, arena-using, kept out of line or in the unfoldable set (recursion), with `body_size ≤ 16` or an authored `@inline(always)` (threshold `INLINE_ALWAYS_STMT_THRESHOLD = 16`, `axle_common/src/limits.rs:228`, read at `hir_analyses/dispatch/inline_decision.rs:145` and `:225`).

**The LLVM `AlwaysInliner` is in the pipeline from `-O1`.** The `-O1` spec is `"always-inline,inline,mem2reg,sroa,early-cse,simplifycfg"` (`axle_codegen/src/config.rs:222`); the `-O0` spec is empty (test `pass_pipeline_spec_is_empty_at_o0`). So getters and small helpers are **already inlined into the binary, at `-O1` and above**. What remains of the inline findings is a hypothetical sema-upstream benefit (making the inlined form visible to `licm` / `cse` / `peephole_cleanup`): **to be measured before investing**.

**The LSP mode stays intact.** `PipelineConfig::for_lsp()` (`hir_passes/pipeline.rs`) disables every transform in `SPAN_REWRITING`, which includes `inline_trivial` and `self_tail_call`; the test `lsp_preset_disables_inline_trivial` asserts the first. Removing that would break the hover on inlined identifiers.

---

## Status per finding

| # | Finding | State |
|---|---|---|
| P2-c | Purity gate on the arguments | **OPEN, M** — sema-upstream gain only |
| P3-c | Multi-statement trivial bodies | **OPEN, M** — marginal |
| P3-e | Mutual tail recursion | **OPEN, L** — roadmap |

The expression-bodied TRE is delivered: the helper `single_tail_value(&HirBlock)` (`hir_passes/loops/self_tail_call/eligibility.rs:91`) takes the block's `result` when present, otherwise a trailing `Return(Some)` statement, which LLVM does not catch by itself.

---

## Remaining order of attack

1. **P2-c** then **P3-c** — sema-upstream gain only. **Measure first** (`--emit=llvm` + `axle bench`).
2. **P3-e** — roadmap, effort L, low frequency.

---

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| P2-c purity gate on the arguments | Not started | `hir_passes/dispatch/inline_trivial/` (the argument check) | §930 |
| P3-c multi-statement trivial bodies | Not started | `inline_trivial` accepts `stmts.len() == 1` only (`inline_trivial/mod.rs:258`) | §6.4 |
| P3-e mutual tail recursion | Not started | `hir_passes/loops/self_tail_call/` (self-recursion only; needs an SCC of the call graph) | §5.8 |
