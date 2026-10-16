# Errors — non-negotiable rules + style

How Axle words its diagnostics, carries them from the phase that finds them to
the user's terminal or editor, and keeps each code's wire spelling stable.

## Five non-negotiable rules

1. **No jargon.** "type mismatch" → "the variable expects an `i32`, but you gave it a `string`"
2. **Always a hint.** Every error says **what to do** to fix it
3. **Always the source.** Rendered via `ariadne` with a contextual snippet and arrows on the spans
4. **One message = one problem.** No cascade where a root cause spawns ten downstream errors
5. **Human language.** Not "expected expression, got SemicolonToken" — "missing value before the `;`"

## Wire format

Rendered via `ariadne` (spans and coloured labels). Each phase carries its own
error type — `SemanticError`, `CodegenError`, `ParseError` — and every one of them
is an error. There is no separate severity value: `axle_cli` renders each report
as `ReportKind::Error`. Editor lints (`axle.unused`, `axle.unused-mut`) are
computed by the LSP itself (`axle_lsp::lints`) directly from the HIR, outside the
sema diagnostic stream.

### Path of a diagnostic

```text
phase      typed error                       rendered by                  seen by
-----      -----------                       -----------                  -------
lexer,     ParseError / SemanticError /      axle_cli/src/errors.rs      terminal (ariadne)
parser,    CodegenError (factory in          (ariadne, ReportKind::Error)
sema,      error/msg/<topic>.rs)
codegen
                                             axle_lsp/src/diagnostics.rs  editor (Diagnostic)
                                             message + "hint:" line,      code_actions read
                                             code = stable_id(),          SemanticErrorData
                                             data = SemanticErrorData     from Diagnostic.data
```

## Implementation

- Sema: `SemanticError::*` factories, minted by the `def_error!` macro in
  `crates/2-sema/axle_sema/src/error/diag.rs` (e.g. `SemanticError::type_mismatch(message, span)`).
- Codegen: `axle_codegen::error::msg::*` constants and factories, next to the
  `CodegenError` enum.

No multi-line `format!(` at a diagnostic site. Every message is a factory (CONV-008).

## Machine-readable surface (for tooling)

The rendered `message` is the human-facing text. Two fields carry the same facts in
a form tools (the LSP) can act on without parsing prose:

- **`ErrorCode::stable_id() -> &'static str`** — the stable wire spelling
  (`"E0002"`). It is the single source of truth for encoding the code across a
  boundary, decoupled from `Debug` and `Display`, so a derive change cannot shift
  it. `from_stable_id` is the inverse, and `Display` delegates to it. The mapping
  is defined once by the `error_code_wire!` macro, whose `stable_id` match is
  exhaustive. A new `ErrorCode` variant that is not listed fails to compile.
- **`SemanticError.data: SemanticErrorData`** — an optional structured payload
  (serde). It defaults to `None`. Factories with an actionable fix set it through
  `with_data`: today `UndefinedName` (E0002, `undefined_variable`) and
  `StdlibTypeNeedsUse` (E0002, `stdlib_type_needs_use`). The LSP serialises it
  into `Diagnostic.data`, and its `code_actions` provider reads the typed fields
  instead of pattern-matching the message.

## Style guide

- **No capital at the start** (ariadne rendering)
- **Concrete type or name**, not "this thing"
- **Hint on the next line** (ariadne separator). The LSP renders the same hint as
  a `hint:` line after the message.
- **Multi-span when relevant**: if the error concerns two locations, put two spans with labels

## See also

- [`failure-transport.md`](failure-transport.md) — what carries a failure between two functions, and how a handler is chosen. Partly built: the transport in force is the one in [`../codegen/lowering/exceptions.md`](../codegen/lowering/exceptions.md).
- [`catalogue.md`](catalogue.md) — the master index: every `ErrorCode` with its condition, status (live / reserved / retired) and mint site, generated against the enum
- [`codes/`](codes/) — per-family detail: [types & members](codes/types-and-members.md), [ownership & bounds](codes/ownership-and-bounds.md), [concurrency](codes/concurrency.md), [closures & arrays](codes/closures-and-arrays.md), [SIMD](codes/simd.md), [unimplemented](codes/unimplemented.md), [internal & codegen](codes/internal-and-codegen.md)
- [`../sema/checks/`](../sema/checks/) — the checks that emit the sema codes
- [`../codegen/README.md`](../codegen/README.md) — the `CodegenError` variants

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Structured `data` on other codes | Set for E0002 only. Every other factory carries the message and the span. | `with_data` on the factory of a code whose quick fix needs a typed field. |
| The `hint:` line is joined into the LSP message text | Done in `semantic_to_diagnostic`, so a client that reads only `message` sees the hint inline. | A separate `Diagnostic` field for the hint, if a client needs it apart from the message. |
