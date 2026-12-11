---
name: axle-hunt-frontend
description: "Bug-hunt map of the front end — `axle_lexer` and `axle_parser`: where lexing and parsing go wrong (spans and byte offsets, unterminated tokens, literal ranges, deep recursion, speculation that fails to rewind, recovery that loops or cascades, precedence), the landmines already found, the tests that exist and the ones to grow. Use when auditing or hardening the lexer or parser, or when a parse error has a bad span, a cascade, a hang or a panic."
---

# Hunting in the front end (`axle_lexer`, `axle_parser`)

Part of `axle-guide-bug-hunt`; load that first for the mindset and the fix discipline.

## The region

`axle_lexer` (tokens, keyword table, doc-comment recovery, offsets → line/column) and
`axle_parser` (`parser/` cursor and recovery primitives; `declarations/`, `statements/`,
`expressions/` with the Pratt table, `types/`, `patterns.rs`, `operator.rs`, `error.rs` +
`messages.rs`). Contract: the parser decides **shape only**; whatever it emits, right or wrong,
sema judges. Entry: a token stream. Exit: a `Program` plus *every* `ParseError`, never a
panic, never a hang.

## Read first

- @docs/internal/frontend/README.md and @docs/internal/frontend/parse-errors.md (the design: recovery, speculation, signposted errors), @crates/1-frontend/axle_lexer/README.md, @crates/1-frontend/axle_parser/README.md, @docs/internal/language.md
- `axle-guide-frontend` — how syntax is added, and the signposted-error conventions.

## How a bug is born here

- **Offsets and spans.** Byte offsets stored as `u32`, columns computed from bytes where a client expects UTF-16, an end span computed before the last token is consumed, a span that covers the wrong token after a split (`>>` into two `>`, a number glued to an identifier). A wrong span is a wrong diagnostic and a wrong formatter edit.
- **Unterminated and malformed input.** String, char, raw string, block comment, escape, numeric literal at the edge of `i128`, a lone `\r`, a BOM, invalid UTF-8 boundaries, an `Eof` where the parser expects a closer. Does each end in an error token or an error, not an index panic?
- **Unbounded depth.** The parser bounds the depth of the tree it builds in three shapes (`docs/internal/frontend/README.md`, "Bounded depth"): expressions, types and patterns through `with_depth(Nesting::Expression, …)`, statements and `else if` links through `Nesting::Statement`, and the links of a chain through `count_chain_link`. A recursive production that reaches none of those entries is the defect to hunt: a new nesting construct, a loop that folds its result into a deeper node, an `else if`-style self-call. Probe each family with a few thousand levels and require **one** error and no crash (`parser/nesting_tests.rs` holds the families); then ask the same of the readers that come after, which `axle_sema/tests/pipeline/nesting_limits.rs` does on a 1 MiB stack.
- **Speculation that does not rewind.** `with_speculation` must restore the cursor and discard side effects (recorded errors, consumed generics) on `NoFit`; check every exit.
- **Recovery that does not make progress.** A loop that calls a failing production without consuming a token spins forever; a refusal that does not consume the construct it refused cascades into class-member errors.
- **Precedence / associativity** written per call site rather than through `operator.rs`; unary minus and casts; `a < b > c` versus generics; `new T[n]` versus `new T(args)`.
- **Contextual words** (`unzeroed`, `share`, `drop`, `loop`, `in`, `not`): refused only in the shape that cannot be anything else, so a variable of that name still parses.
- **Re-deriving a value from text** (re-printing a float) instead of reading it from its span.

## Census — run these and read every hit

- `Grep` `\[\s*(self\.)?(pos|idx|i)\s*(\+|\-)` and `peek_ahead(` — raw token indexing and lookahead without a bound.
- `Grep` `unwrap\(\)|expect\(|unreachable!|panic!` outside `tests/`.
- `Grep` `as u32|as usize|as i32` in the lexer — narrowing of offsets and widths.
- `Grep` `_ =>` in token and node matches (a new variant must break the build).
- Every `loop`/`while` in `parser/`: what guarantees progress?

## Tests and fuzzing

- Unit tests live in the crates' `tests/` and `src/**/tests.rs`; the formatter's `preserves_the_program` holds the repository corpus at a fixed point through this parser.
- Fuzz targets `crates/7-dev/axle_fuzz/fuzz_targets/fuzz_lexer.rs` and `fuzz_parse.rs`; `bash crates/7-dev/axle_fuzz/seed_corpus.sh` seeds them from the samples; the stable-toolchain `intensive_fuzz` binary runs lex → parse → sema → codegen → `module.verify()`.
- Grow: a test per hostile input class above (nesting depth, every unterminated token, every contextual word as a plain name), each asserting **one** error with the right span and no panic.

## Landmines (verified)

- A one-part construct refused by the parser must also be **consumed** (`skip_head_and_block`), or the rest of the function is read as something else.
- Literals keep the author's spelling by being read back from their span; do not "normalise" them in the AST.
- Two `Span` types exist (`axle_diagnostics::Span`, `axle_ast::Span`); do not mix them in a conversion.

## Reports

`.claude/audit/frontend/LEXER_<subject>_<date>.md`, `.claude/audit/frontend/PARSER_<subfolder>_<subject>_<date>.md` (`declarations`, `statements`, `expressions`, `types`).
