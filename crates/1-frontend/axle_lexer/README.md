# axle_lexer

Source bytes → `Vec<SpannedToken>`. A `logos` driver, pure and deterministic.

## What is here

`lexer.rs` is the driver: it runs `logos`, tracks spans, and recovers rather
than stopping — a file with one bad escape still yields the tokens around it, so
the parser can report more than the first error. `token.rs` holds the token set
as one table, a row per spelling: the row is the rule the lexer matches, the text
a diagnostic quotes and, for a word, its place in `KEYWORDS`. A word is added in
that one place. `keywords.rs` says what a name may be.

`literals/` owns the places a byte sequence stops being itself: numbers in four
radixes (`number.rs`), what stands between quotes (`quoted.rs`), the `${…}` holes of
a string (`text.rs`) and escapes (`escape.rs`), with the encoder (`escape_body`, `escape_string_body`) beside the
decoder, so a printer re-quoting a literal and the lexer reading it back share one
table. A rule that refuses what it matched answers a `Refusal` (`refusal.rs`): a
reason and the bytes at fault. `error.rs` holds the words of each reason.
`token_display.rs` renders a token as a diagnostic quotes it.

`brackets.rs` answers bracket questions over a token slice — `matching_close`
(refuses an unclosed or mis-nested stream as a value) and `innermost_open_before`
(tolerates the stray closers of half-typed code). Working on tokens, a bracket
inside a string, a char literal or a comment is never seen, which is why a
consumer asks here instead of scanning text.

`trivia.rs` keeps the comments: the rule that skips one notes down where it is,
so nobody reads the source a second time to find them. The formatter takes them
beside the tokens (`tokenize_with_trivia`). `doc_scan.rs` makes documentation of
them, `/** … */` blocks and runs of `///`, for [`axle_doc`](../../7-dev/axle_doc/),
the stdlib build and the LSP's hover.

## Invariants

- Every token carries a span with its file and byte range; a token with no
  position is a diagnostic that cannot point anywhere.
- **No panic on any input.** Malformed source produces a `LexError` with a span,
  never an abort — the LSP lexes half-typed lines continuously.
- `Token::Eof` terminates every successful tokenisation, so the parser's
  lookahead never runs off the end.
- `//` and `/* … */` give no token; a `///` line gives a `Token::DocComment`.

## See also

- [`docs/internal/overview/pipeline.md`](/docs/internal/overview/pipeline.md) — where the lexer sits
- [`axle_parser`](../axle_parser/) — what consumes the stream
