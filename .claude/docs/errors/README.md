# Errors — non-negotiable rules + style

How Axle renders its error messages.

## Five non-negotiable rules

1. **No jargon.** "type mismatch" → "the variable expects an `i32`, but you gave it a `string`"
2. **Always a hint.** Every error says **what to do** to fix it
3. **Always the source.** Rendered via `ariadne` with contextual snippet + arrows on the spans
4. **One message = one problem.** No cascade where a root cause spawns 10 downstream errors
5. **Human language.** Not "expected expression, got SemicolonToken" — "missing value before the `;`"

## Wire format

Rendered via `ariadne` (spans + coloured labels). Each phase carries its own error type — `SemanticError`, `CodegenError`, `ParseError` — and every one of them is an error: there is no separate severity value, and `axle_cli` renders each report as `ReportKind::Error`. Editor lints (`axle.unused`, `axle.unused-mut`) are computed by the LSP itself (`axle_lsp::lints`) directly from the HIR, outside the sema diagnostic stream.

## Implementation

- Sema: `SemanticError::*` factories (e.g. `SemanticError::type_mismatch(message, span)`)
- Codegen: `axle_codegen::error::msg::*` constants

No multi-line `format!(` inline at diagnostic sites. `grep` must return zero results.

## Machine-readable surface (for tooling)

The rendered `message` is the human-facing text; two fields carry the
same facts in a form tools (the LSP) can act on without parsing prose:

- **`ErrorCode::stable_id() -> &'static str`** — the stable wire spelling
  (`"E0002"`). It is the single source of truth for encoding the code
  across a boundary, decoupled from `Debug`/`Display` so a derive change
  can't shift it; `from_stable_id` is the inverse. `Display` delegates to
  it. The mapping is defined once via the `error_code_wire!` macro, whose
  `stable_id` match is exhaustive — a new `ErrorCode` variant that isn't
  listed fails to compile.
- **`SemanticError.data: SemanticErrorData`** — an optional structured
  payload (serde). Defaults to `None`; factories with an actionable fix
  set it via `with_data` (today `UndefinedName` and `StdlibTypeNeedsUse`
  for E0002). The LSP serialises it into `Diagnostic.data` and its
  `code_actions` provider reads the typed fields instead of pattern-
  matching the message.

## Style guide

- **No capital at the start** (ariadne rendering)
- **Concrete type or name**, not "this thing"
- **Hint on the next line** (ariadne separator)
- **Multi-span when relevant**: if the error concerns two locations, put two spans with labels

## See also

- [`failure-transport.md`](failure-transport.md) — **SPEC ONLY**: what should carry a failure between two functions, and how a handler is chosen (the transport in force is polling, below)
- [`catalogue.md`](catalogue.md) — the master index: every `ErrorCode` with its condition, status (live / reserved / retired) and mint site, generated against the enum
- [`codes/`](codes/) — per-family detail: [types & members](codes/types-and-members.md), [ownership & bounds](codes/ownership-and-bounds.md), [concurrency](codes/concurrency.md), [closures & arrays](codes/closures-and-arrays.md), [SIMD](codes/simd.md), [unimplemented](codes/unimplemented.md), [internal & codegen](codes/internal-and-codegen.md)
- `.claude/docs/sema/checks/` — emitting checks
- `.claude/docs/codegen/README.md` — `CodegenError` variants
