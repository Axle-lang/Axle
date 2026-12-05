# axle_fmt

The Axle source formatter. `axle fmt`, the LSP's
`textDocument/formatting` and the MCP's `axle_fmt` tool all call into it.

| | |
|---|---|
| Layer | L3 — driver-shared tool |
| Depends on | `axle_common`, `axle_ast`, `axle_lexer`, `axle_parser`, `axle_project` |
| Depended on by | `axle_cli`, `axle_lsp`, `axle_mcp` |
| `unsafe` | none |
| Design pages | [`docs/internal/fmt/README.md`](../../../docs/internal/fmt/README.md) |

## Where it stops

**At the parser.** It tokenises and parses exactly as the front end does, lowers
the AST to a Wadler/Prettier document algebra, and lays that out under an
`FmtConfig`. It never reaches sema or codegen, and it depends on nothing that
does. Its one dependency that reads the tree around a file is `axle_project`:
the project model is what resolves the `[fmt]` table and the `use`-layer names
for the crate being formatted (`config_for_project`).

That boundary is the design, not an omission: a formatter that consulted
semantic facts would be a formatter that produces different text once a type is
resolved differently, and reformatting is meant to be a function of the source
alone.

## Invariants

- **Never rewrite unreadable source.** A lex or parse failure returns
  `Err(Vec<FmtError>)` carrying the upstream phases' own typed errors, and the
  caller **leaves the file untouched**. The one failure mode a user cannot
  recover from is a tool that mangled a broken buffer while they were still
  typing in it.
- **Never lose a token.** The formatter rewrites the file in place, so a
  construct the lowering forgets to print is a construct deleted from the
  user's source — and nothing goes red, because the output still parses and
  still means something. `tests/preserves_the_program.rs` holds the line: each
  modifier the AST carries survives a round trip, and over the repository's own
  corpus the count of `static` / `extern` / `fn` must not drop while
  the output re-parses and formats to itself.
- **Never invent syntax.** A form the grammar cannot read back
  (`MethodCall::generic_args`, an async/variadic function type) is not
  printed, however tempting — a form the parser cannot read leaves the formatted
  function type unparseable.
- **Never make a decision the renderer owns.** Lowering emits `Doc`
  algebra; only `doc::layout` looks at width — except the two column
  questions asked before it runs (`LowerCtx::indent_cols`, and the
  alignment runs in `lower/layout/align.rs`), both documented where they live.
- **Fixed point.** Formatting formatted output changes nothing; idempotency
  is what `--check` rests on.

## Comments

The lexer discards comments and the parser stores none on the AST, so
`comments.rs` re-scans the raw source and the lowering re-attaches each comment
ahead of the nearest following item or statement.

A comment on the **same line** as code takes the other road: the sequence pass
takes it from the trivia beside the item it follows, and aligns every trailing
comment of a block into one column, so a run of them reads as a table rather
than a ragged edge.

Loop decorators are not comments and are recovered the same way —
`hinted` re-emits `@vectorize` / `@unroll` in front of the loop it annotates. A
class member is lowered straight to its own kind rather than through the
declaration path, so `method_doc` puts its annotations and visibility back
there; losing either is silent, and differently so. A formatter that drops `pub`
rewrites a public surface into a private one, and one that drops `@upsert`
removes a directive the compiler acts on, leaving source that compiles and says
something else.

## Layout

`comments.rs` recovers the trivia, `lower/` turns the AST into `Doc` nodes split
by language taxonomy (`lower/layout/` holds the rules shared by every sequence
and every compound form: `align.rs`, `braces.rs`, `punct.rs`, `sequence.rs`, and
`verbatim.rs` for the constructs sliced back from source), `doc/` holds the
algebra and the width-aware layout pass, `config/` the resolved settings, their
validation and the project conversion, `gate/` the checked door (`checked.rs`,
`identity.rs`, `budget.rs`), `edits/` the line diff, the minimal edit script and
line endings, `files/` the directory walk and byte-offset queries, and
`error.rs` the typed failures.

## See also

- [`docs/internal/fmt/README.md`](../../../docs/internal/fmt/README.md) — the `Doc` variants, the `fits` lookahead, and the lowering rules per construct
