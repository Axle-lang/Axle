# axle_diagnostics

Where a node came from: `Span`, the source map, and the offset-to-position
machinery.

A crate of its own so every phase produces and consumes the *same* `Span`. Two
phases with two span types cannot render one error list, and the conversion
between them is where a position quietly shifts.
[`axle_common`](../axle_common/) re-exports none of it: a consumer depends on
this crate directly, or not at all.

## What is here

`span.rs` carries the load. `Span` is a three-variant enum, **not** a struct
with a `dummy()` sentinel:

| variant | what the node's position means |
|---|---|
| `Source(SourceSpan)` | real bytes of a real file |
| `Inherited { from, reason }` | synthesised from another node — a strength-reduce rewrite, an inlined body |
| `RuntimeSynth { function }` | no source origin at all; the compiler invented it |

The variant *encodes why* a node carries the position it does, which is what
lets a diagnostic point somewhere a reader recognises. A wrong variant points it
somewhere real and wrong, and nothing goes red.

`Span::contains(source, offset)` is the one answer to "is this byte inside this
node": same file, `start <= offset < end`, read from the primary span so a
synthesised node answers for the source it points at.

Around it: `source.rs` holds the `SourceMap` and the LSP position conversions,
colocated so position arithmetic has one home.

## Invariants

- **No `Span::dummy()` in production.** Every diagnostic carries a real typed
  `Span` (`Source` for source bytes, `Inherited` / `RuntimeSynth` for synthesised
  nodes). `dummy()` is reserved for tests (CONV-024, enforced by
  `axle_internal_lint`'s `no-dummy-span`).
- Pure data. No I/O beyond the `SourceMap` it is handed, no `inkwell`, no phase
  logic — rendering is `axle_cli`'s; the byte-to-UTF-16 position arithmetic is here,
  the LSP wire types are `axle_lsp`'s.

## See also

- [`docs/internal/errors/README.md`](../../../docs/internal/errors/README.md) — the diagnostic style guide and the ariadne rendering
- [`docs/internal/overview/crate-layout.md`](../../../docs/internal/overview/crate-layout.md) — the layering and R-01…R-09
