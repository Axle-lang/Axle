# `TransformsToggle` + `PipelineConfig`

Pipeline configuration depending on the caller (LSP vs CLI vs opt-level).
Both `TransformsToggle` and `PipelineConfig` are `pub(crate)` — they
are the **internal** wiring between `analyze_with_opts` and the
transforms pipeline. Callers shape the pipeline through
[`AnalyzeOptions`](../README.md) (e.g.
`AnalyzeOptions::for_user().with_inline_trivial(false)`), not by
constructing a `PipelineConfig` directly.

## `TransformsToggle`

One `bool` per pipeline transform. `hir_passes::pipeline::run_pre_check`
/ `run_post_check` skip the disabled passes.

```rust
// crates/axle_sema/src/hir_passes/pipeline.rs
#[derive(Debug, Clone, Default)]
pub(crate) struct TransformsToggle {
    // Phase A — scalar simplifications
    pub const_fold:        bool,
    pub const_propagate:   bool,   // unwired
    pub peephole:          bool,   // also covers abs_idiom + array_idioms

    // Phase B — allocation & inlining
    pub escape_promote:    bool,
    pub inline_trivial:    bool,
    pub inline_size_based: bool,   // unwired

    // Phase C — elimination & restructuring
    pub dce:               bool,
    pub strength_reduce:   bool,
    pub reassoc:           bool,   // unwired
    pub cse:               bool,   // unwired
    pub licm:              bool,   // unwired

    // Phase D — analyses-driven elimination
    pub bounds_check_elim: bool,   // unwired
    pub null_check_elim:   bool,   // unwired
    pub refcount_elision:  bool,   // unwired

    // Phase E — control-flow
    pub tail_call_elim:    bool,   // unwired

    // Phase F — final annotations
    pub slot_class:        bool,

    // Allocation peephole — drop the calloc zero-fill when the
    // following loop overwrites every element.
    pub uninit_alloc:      bool,

    // for-of monotonic-flag → early break rewrite
    pub monotonic_break:   bool,
}
```

`abs_idiom` and `array_idioms` are **not** separate toggles — they
are sibling canonicalisation passes that ride on `peephole`.
"Unwired" toggles are the configuration surface for future passes; a
`#[allow(dead_code)]` keeps the dead-code lint quiet until the pass
is implemented.

## `DiagnosticToggle`

```rust
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiagnosticToggle {
    #[default]
    All,
    ErrorsOnly,
}
```

Controls whether warnings are surfaced. LSP / hover paths use
`ErrorsOnly`; CLI / build paths use `All`.

## `PipelineConfig` presets

```rust
pub(crate) struct PipelineConfig {
    pub opt_level:   u8,
    pub transforms:  TransformsToggle,
    pub diagnostics: DiagnosticToggle,
}
```

| Preset | Description |
|---|---|
| `PipelineConfig::for_opt_level(0)` | Enables every shipped transform (`const_fold`, `peephole` + `abs_idiom` + `array_idioms`, `escape_promote`, `inline_trivial`, `strength_reduce`, `dce`, `uninit_alloc`, `monotonic_break`, `slot_class`). `diagnostics = All`. Default for `axle build`. |
| `PipelineConfig::for_opt_level(1..=3)` | Identical to `for_opt_level(0)` today; placeholder for level-gated transforms. |
| `PipelineConfig::for_lsp()` | Starts from `for_opt_level(0)` then disables `inline_trivial`, `dce`, `peephole`, `strength_reduce`, and sets `diagnostics = ErrorsOnly`. |

## Why LSP disables some passes

The LSP needs to see expressions **as the user wrote them** for
hover / signature-help / goto-def. Transforms that rewrite or remove
user expressions break the `HirNodeId` → source-span mapping:

- `inline_trivial` substitutes the callee's body; the original `Call`
  shape vanishes from the index.
- `dce` removes unused bindings.
- `peephole` rewrites expression shapes (`a + 0` → `a`, etc.).
- `strength_reduce` rewrites operators (`x * 2` → `x << 1`).

`for_lsp()` flips all four off. `diagnostics = ErrorsOnly` suppresses
warning-class diagnostics that would clutter an editor's "problems"
view during incremental edits.

## See also

- [`overview.md`](overview.md) — full pipeline
- [`../transforms/overview.md`](../transforms/overview.md) — each transform detail
- [`../../lsp/README.md`](../../lsp/README.md) — LSP-side architecture + how the preset selection happens via `with_inline_trivial(false)`
- `crates/axle_lsp/README.md` — module map
