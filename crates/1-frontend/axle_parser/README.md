# axle_parser

**Layer L2** — `Vec<SpannedToken>` → `axle_ast::Program`.

Recursive-descent parser with Pratt-style precedence for expressions. Pure, no I/O.

## Public surface

```rust
pub fn parse(tokens: Vec<SpannedToken>) -> Result<Program, Vec<ParseError>>;

pub struct Parser { /* cursor + recovery state — instantiable for streaming use */ }
impl Parser {
    pub fn parse_program(&mut self) -> Result<Program, ParseError>;
}

pub enum ParseError { /* UnexpectedToken / UnterminatedBlock / InvalidPattern / ... — each with a span */ }
```

## Module map

| Dir / file              | Role                                                                                 |
|-------------------------|--------------------------------------------------------------------------------------|
| `parser/`               | Cursor + lookahead + recovery primitives                                             |
| `declarations/`         | `fn`, `class`, `trait`, `enum`, `struct`, `import`, top-level decls              |
| `declarations/structs/` | Struct / class field & method parsing                                                |
| `statements/`           | `let`, `if`, `while`, `for`, `return`, `throw`, `try/catch`, `synchronized`          |
| `expressions/`          | Pratt parser (binary, unary, call, index, member, lambda, ternary)                   |
| `patterns.rs`           | Match patterns (literal, identifier, wildcard, destructuring)                        |
| `types.rs`              | Type expressions (`own<T>`, `shared<T>`, `mut<T>`, generics, arrays, function types) |
| `operator.rs`           | Operator precedence + associativity table                                            |
| `error.rs`              | `ParseError` variants + builders                                                     |
| `messages.rs`           | Centralized error message strings                                                    |

## Invariants

- Every AST node carries a `Span` (from the spanning tokens)
- Error recovery: on a syntax error, sync to next `;` / `}` / decl keyword and continue parsing — accumulate up to N
  errors before bailing
- No semantic validation — type / name / ownership checks belong to `axle_sema`
- No panics on malformed input

## Dependencies

L1: `axle_ast` (which re-exports `axle_common::NodeId` + `axle_diagnostics::Span`). L2: `axle_lexer`. No direct external
deps.

## Tests

```bash
cargo test -p axle_parser
```

Integration tests under `tests/` (`parser_integration.rs`, `samples.rs`, `use_decl.rs`) assert AST shape over fixtures; `fuzz_smoke.rs` runs a deterministic random-bytes loop through `tokenize` + `parse_program` on every run (the stable-side complement to the `axle_fuzz` libfuzzer targets).

## See also

- `.claude/docs/overview/pipeline.md`
- `crates/0-base/axle_ast/` — output node definitions
- `crates/2-sema/axle_sema/` — consumer of the AST
