# `TransformsToggle` + `PipelineConfig`

Pipeline configuration depending on the caller (LSP vs CLI vs opt-level).

## `TransformsToggle`

Toggle bit for each pipeline transform. Each pass is `enabled: bool`; `transforms::pipeline::run` skips disabled passes.

```rust
pub struct TransformsToggle {
    pub const_fold: bool,
    pub peephole: bool,
    pub abs_idiom: bool,
    pub array_idioms: bool,
    pub escape_promote: bool,
    pub inline_trivial: bool,
    pub strength_reduce: bool,
    pub dce: bool,
    pub uninit_alloc: bool,
    pub monotonic_break: bool,
    pub slot_class: bool,
}
```

## `PipelineConfig` presets

| Preset | Description |
|---|---|
| `PipelineConfig::for_opt_level(0)` | Enables all shipped transforms. Default for `axle build`. |
| `PipelineConfig::for_opt_level(1..3)` | Identical to `for_opt_level(0)` today; placeholder for level-gated transforms. |
| `PipelineConfig::for_lsp()` | **Disables** `inline_trivial`, `dce`, `peephole`, `strength_reduce`. |

## Why LSP disables some passes

The LSP needs to see expressions **as the user wrote them** for hover / signature-help / goto-def. Transforms that rewrite by substituting an inlined body or folding an expression break the `HirNodeId` → source span mapping.

LSP's sema default is `analyze_with_opts(_, AnalyzeOptions::for_user().with_inline_trivial(false))`. The other passes can also be explicitly disabled via `PipelineConfig::for_lsp()` for analyses that need it.

## See also

- [`overview.md`](overview.md) — full pipeline
- [`../transforms/overview.md`](../transforms/overview.md) — each transform detail
- `crates/axle_lsp/README.md` — LSP-side usage
