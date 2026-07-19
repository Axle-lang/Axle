# axle_diagnostics

**Layer L1** — Single source of truth for everything diagnostic-shaped: source
positions, the source map, and the phase-agnostic `Diagnostic` type.

Pure data. These primitives live in their own L1 crate so every phase produces
and consumes the *same* `Span` and `Diagnostic` types. `axle_common` re-exports
nothing from here — consumers depend on `axle_diagnostics` directly.

## Public surface

```rust
pub use code::ErrorCode;
pub use diagnostic::{DiagResult, Diagnostic, Severity};
pub use source::{Location, LspPosition, LspRange, SourceFile, SourceId, SourceMap};
pub use span::{SourceSpan, Span, SyntheticReason};
```

## Module map

| File            | Role                                                                                                                                                                                                                                                                                                                                            |
|-----------------|-------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| `span.rs`       | `Span` — a three-variant enum, **not** a struct with a `dummy()` sentinel: `Source(SourceSpan)` (real source bytes), `Inherited { from, reason }` (a node synthesised from another, e.g. a strength-reduce rewrite), `RuntimeSynth { function }` (a node with no source origin). The variant *encodes why* a HIR node carries the span it does. |
| `source.rs`     | `SourceMap` / `SourceId` / `SourceFile` + LSP position/range conversions — colocated with the renderer so position math has one home.                                                                                                                                                                                                           |
| `diagnostic.rs` | `Diagnostic` / `Severity` / `DiagResult` — the phase-agnostic diagnostic shape (message + primary span + optional labelled secondary spans + hint).                                                                                                                                                                                             |
| `code.rs`       | `ErrorCode` — the `E0xxx` newtype.                                                                                                                                                                                                                                                                                                              |

## Invariants

- **No `Span::dummy()` in production.** Every diagnostic carries a real typed
  `Span` (`Source` for source bytes, `Inherited` / `RuntimeSynth` for synthesised
  nodes). `dummy()` is reserved for tests (CONV-024, enforced by
  `tools/watchdogs/check_no_dummy_span.sh`).
- The `Span` variant is load-bearing: it tells a reader (and ariadne) where to
  point — a wrong variant points the diagnostic at the wrong place.
- Pure: no I/O beyond reading the `SourceMap` it is handed; no `inkwell`.

## Dependencies

L1 only. No `inkwell`, no compiler-phase crates.

## Consumers

Every phase: lexer / parser / sema emit `Diagnostic`s; codegen carries `Span` on
synthesised nodes; `axle_cli` renders them via `ariadne`; `axle_lsp` converts
`Span` ↔ LSP ranges.

## See also

- `.claude/docs/errors/README.md` — diagnostic style guide + ariadne rendering
- `.claude/docs/overview/crate-layout.md` — the L1–L4 layering
- `crates/0-base/axle_common/` — the non-diagnostic L1 sibling
