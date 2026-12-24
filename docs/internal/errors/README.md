# Errors — non-negotiable rules + style

**What this page covers.** How Axle words its diagnostics, carries them from the
phase that finds them to the user's terminal or editor, and keeps each code's
wire spelling stable. The code-by-code detail is in
[`catalogue.md`](catalogue.md) and [`codes/`](codes/).

## Five non-negotiable rules

1. **No jargon.** "type mismatch" → "the variable expects an `i32`, but you gave it a `string`"
2. **Always a hint.** Every error says **what to do** to fix it
3. **Always the source.** Rendered via `ariadne` with a contextual snippet and arrows on the spans
4. **One message = one problem.** No cascade where a root cause spawns ten downstream errors
5. **Human language.** Not "expected expression, got SemicolonToken" — "missing value before the `;`"

## Wire format

The CLI renders through `ariadne` (spans and coloured labels). Each phase carries
its own error type — `LexError`, `ParseError`, `SemanticError`, `CodegenError` —
and every one of them is an error.

There is no separate severity value: `axle_cli` renders each report as
`ReportKind::Error`.

Editor lints (`axle.unused`, `axle.unused-var`) are computed by the LSP itself
(`axle_lsp::lints`) directly from the HIR. They sit outside the sema diagnostic
stream.

| Phase | Error type | Span | Hint | LSP `code` |
|---|---|---|---|---|
| lexer | `LexError` | yes, plus labels | — | `lex` |
| parser | `ParseError` | yes, plus labels | optional | `parse` |
| sema | `SemanticError` | yes, plus labels | optional | `stable_id()`, e.g. `E0002` |
| codegen | `CodegenError` | none (`span()` is always `None`) | none | — (a compiler fault, not a user error) |

A codegen error therefore prints as the header-only `error[CODEGEN]: …` line,
without a source frame.

### Path of a diagnostic

```text
phase      typed error                       rendered by                  seen by
-----      -----------                       -----------                  -------
lexer,     LexError / ParseError /           axle_cli/src/errors.rs       terminal (ariadne)
parser,    SemanticError / CodegenError      (ariadne, ReportKind::Error)
sema,      (factory in error/msg/<topic>.rs)
codegen
                                             axle_lsp/src/diagnostics.rs  editor (Diagnostic)
                                             message + "hint:" line,      code_actions read
                                             code = stable_id(),          SemanticErrorData
                                             data = SemanticErrorData     from Diagnostic.data
```

## Implementation

| Phase | Where the wording lives | Shape |
|---|---|---|
| sema | `SemanticError::*` factories in `crates/2-sema/axle_sema_core/src/error/msg/<topic>.rs`, minted by the `def_error!` macro in `crates/2-sema/axle_sema_core/src/error/diag.rs` | `def_error!(name(args) = E0xxx, "message", label = "note", hint = "hint")`; `label` and `hint` are each optional, the span is appended as the last parameter |
| codegen | `axle_codegen_lowering::error::msg::*` constants and factories, next to the `CodegenError` enum | a `String` handed to `CodegenError::Internal` / `Unsupported` |

A factory that needs prose built at run time (a pretty-printed type, a list) stays
hand-written in its `msg/*.rs` module, and is always one chain in the same order:

```rust
SemanticError::new(ErrorCode::E0011, message, span)
    .with_primary_label("not a known annotation")
    .with_hint(hint)
```

## What one report says

```text
[E0501] Error: `buf` is used after it was given away to an `own` parameter
   ╭─[ prog.axle:7:12 ]
 7 │     return buf[0] as i32;
   │            ─┬─
   │             ╰─── used here, after it was given away
   │ Help: Use `buf` before that call, or make a copy first and give the copy away.
```

| Part | Says | Written |
|---|---|---|
| message (header) | the problem, once | one sentence, sentence case, no final period, code and names in backticks |
| label (under the span) | what that piece of source is or did, never the message again | 2 to 8 words, lower case, no final period; an error without one shows `here` |
| help (hint) | what to do | an imperative sentence, with the fix spelled in code where there is one |

The label is `SemanticError::primary_label`; the CLI reads it and prints the message only in the header.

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
  (serde). It defaults to `None`.
  - Factories with an actionable fix set it through `with_data`: `UndefinedName`
    (E0002, `undefined_variable`) and `StdlibTypeNeedsUse` (E0002,
    `stdlib_type_needs_use`).
  - The LSP serialises it into `Diagnostic.data`. Its `code_actions` provider
    reads the typed fields first, and falls back to the message only when `data`
    is absent.

## Style guide

- **One case per phase**: a sema message is a sentence with a capital, a lexer or
  parser message starts in lower case. Neither ends with a period; a hint does
  in sema.
- **Say the reason, once.** A hint gives the fix in code, then why the rule holds
  when that is not obvious. A short hint that hides the reason is not clearer.
- **Name what the reader wrote.** A type is shown as the source writes it (`Point`,
  never `Point*`), a type parameter by its own name, and a count of arguments
  leaves the receiver out.
- **Offer what exists.** A name nothing answers to goes through a door of
  [`ctx/known_names.rs`](/crates/2-sema/axle_sema_lowering/src/hir_builder/ctx/known_names.rs):
  the near name if there is one, otherwise the members that can be used from here.
- **Count with the noun.** `1 argument`, `2 arguments`, through `counted`
  ([`error/msg/access.rs`](/crates/2-sema/axle_sema_core/src/error/msg/access.rs)),
  never `argument(s)`.
- **Never advise a form that is refused.** Compile the hint before writing it.
- **Concrete type or name**, not "this thing"
- **Hint on the next line** (ariadne separator). The LSP renders the same hint as
  a `hint:` line after the message.
- **Multi-span when relevant**: if the error concerns two locations, put two spans with labels

## See also

- [`failure-transport.md`](failure-transport.md) — what carries a failure between two functions, and how a handler is chosen. Partly built: the transport in force is the one in [`../codegen/lowering/exceptions.md`](../codegen/lowering/exceptions.md).
- [`catalogue.md`](catalogue.md) — the master index: every `ErrorCode` with its condition, status (live / reserved / retired) and mint site, kept by hand against the enum
- [`codes/`](codes/) — per-family detail: [types & members](codes/types-and-members.md), [ownership & bounds](codes/ownership-and-bounds.md), [concurrency](codes/concurrency.md), [closures & arrays](codes/closures-and-arrays.md), [SIMD](codes/simd.md), [unimplemented](codes/unimplemented.md), [internal & codegen](codes/internal-and-codegen.md)
- [`../sema/checks/`](../sema/checks/) — the checks that emit the sema codes
- [`../codegen/README.md`](../codegen/README.md) — the `CodegenError` variants
- [`../frontend/parse-errors.md`](../frontend/parse-errors.md) — the diagnostics raised before a HIR exists.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Structured `data` on other codes | Set for E0002 only. Every other factory carries the message and the span. | `with_data` on the factory of a code whose quick fix needs a typed field. |
| The `hint:` line is joined into the LSP message text | Done in `semantic_diagnostic`, so a client that reads only `message` sees the hint inline. | A separate `Diagnostic` field for the hint, if a client needs it apart from the message. |
