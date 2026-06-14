# axle_lexer

**Layer L2** — Source bytes → `Vec<SpannedToken>`.

Logos-based tokenizer. Pure, deterministic, no I/O.

## Public surface

```rust
pub fn tokenize(source: &str) -> Result<Vec<SpannedToken>, Vec<LexError>>;
pub fn tokenize_with_source(source: &str, file: SourceId)
    -> Result<Vec<SpannedToken>, Vec<LexError>>;
pub fn offset_to_line_col(source: &str, offset: usize) -> (u32, u32);

pub struct SpannedToken { pub token: Token, pub span: Span }
pub enum Token { /* 80+ variants */ }
pub enum LexError { /* with span + reason */ }
```

## Module map

| File          | Role                                                                                              |
|---------------|---------------------------------------------------------------------------------------------------|
| `lib.rs`      | Re-exports + `tokenize` entry point                                                               |
| `lexer.rs`    | Logos driver + span tracking + error recovery                                                     |
| `token.rs`    | `Token` enum (keywords, operators, delimiters, literals)                                          |
| `literals.rs` | String escapes (`\n`, `\u{...}`, raw `r"..."`), numeric parsing (bin/hex/oct/dec, `_` separators) |

## Invariants

- Every `SpannedToken` carries a `Span` with file_id + byte range
- No panics on invalid input — always returns `LexError` with a span
- `Token::Eof` is the final element of every successful tokenization
- Comments (`//`, `/* */`) are skipped, not emitted

## Dependencies

L1: `axle_diagnostics` (Span / SourceId). External: `logos`.

## Tests

```bash
cargo test -p axle_lexer
```

Covers all 80+ tokens, escape sequences, numeric edge cases, error recovery, span correctness. Performance target: ≥100K
tokens/sec.

## See also

- `.claude/docs/overview/pipeline.md` — where the lexer sits in the pipeline
- `crates/axle_parser/` — consumer of `Vec<SpannedToken>`
