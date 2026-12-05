# axle_lexer

Source bytes → `Vec<SpannedToken>`. A `logos` driver, pure and deterministic.

## What is here

`lexer.rs` is the driver: it runs `logos`, tracks spans, and recovers rather
than stopping — a file with one bad escape still yields the tokens around it, so
the parser can report more than the first error. `token.rs` holds the token set
and `keywords.rs` the keyword table, the two kept in lock-step by a completeness
gate: a keyword added to one and not the other would lex as an identifier and
parse as a name.

`literals.rs` owns the two places a byte sequence stops being itself — string
escapes (`\n`, `\u{…}`, raw `r"…"`) and numeric forms (binary, hex, octal,
decimal, `_` separators). `error.rs` gives every failure a span.
`token_display.rs` renders a token back to the spelling a diagnostic quotes.

`doc_scan.rs` is the odd one and deliberately separate: `/** … */` blocks are
skipped by the lexer proper, and recovered here for [`axle_doc`](../../7-dev/axle_doc/)
and for the LSP's hover. A doc comment is not a token, so it does not belong in
the token stream — but it does belong to the position it was written at.

## Invariants

- Every token carries a span with its file and byte range; a token with no
  position is a diagnostic that cannot point anywhere.
- **No panic on any input.** Malformed source produces a `LexError` with a span,
  never an abort — the LSP lexes half-typed lines continuously.
- `Token::Eof` terminates every successful tokenisation, so the parser's
  lookahead never runs off the end.
- Comments are skipped, not emitted.

## See also

- [`docs/internal/overview/pipeline.md`](../../../docs/internal/overview/pipeline.md) — where the lexer sits
- [`axle_parser`](../axle_parser/) — what consumes the stream
