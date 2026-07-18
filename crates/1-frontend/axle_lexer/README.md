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

// Keyword table + doc-comment recovery (the latter feeds `axle_doc`)
pub const KEYWORDS: /* … */;
pub fn is_identifier(s: &str) -> bool;
pub fn scan_doc_blocks(source: &str) -> Vec<DocBlock>;
pub fn clean_block_doc(raw: &str) -> String;
```

## Module map

| File          | Role                                                                                              |
|---------------|---------------------------------------------------------------------------------------------------|
| `lib.rs`      | Re-exports + the `tokenize` / `tokenize_with_source` entry points                                 |
| `lexer.rs`    | Logos driver + span tracking + error recovery + `offset_to_line_col`                              |
| `token.rs`    | `Token` enum (keywords, operators, delimiters, literals)                                          |
| `keywords.rs` | `KEYWORDS` table + `is_identifier` (kept in lock-step with `Token` by a completeness gate)        |
| `doc_scan.rs` | Doc-comment recovery (`scan_doc_blocks`, `clean_block_doc`, `DocBlock`) — feeds `axle_doc`        |
| `error.rs`    | `LexError` (each carries a span + reason)                                                         |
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
- `crates/1-frontend/axle_parser/` — consumer of `Vec<SpannedToken>`
