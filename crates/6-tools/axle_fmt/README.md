# axle_fmt

The Axle source formatter. Both `axle fmt` and the LSP's
`textDocument/formatting` call into it.

## Where it stops

**At the parser.** It tokenises and parses exactly as the front end does, lowers
the AST to a Wadler/Prettier document algebra, and lays that out under an
`FmtConfig`. It never reaches sema or codegen, and it depends on nothing that
does.

That boundary is the design, not an omission: a formatter that consulted
semantic facts would be a formatter that produces different text once a type is
resolved differently, and reformatting is meant to be a function of the source
alone.

## What it refuses

A lex or parse failure returns `Err(Vec<FmtError>)` carrying the upstream
phases' own typed errors, and the caller **leaves the file untouched**. A
formatter must never rewrite source it could not read — the one failure mode a
user cannot recover from is a tool that mangled a broken buffer while they were
still typing in it.

## What it must not change

It rewrites the file in place, so a construct the lowering forgets to print is
a construct deleted from the user's source — and nothing goes red, because the
output still parses and still means something. `tests/preserves_the_program.rs`
holds the line: each modifier the AST carries survives a round trip, and over
the repository's own corpus the count of `static` / `dyn` / `extern` / `fn`
must not drop while the output re-parses and formats to itself.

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
by language taxonomy, `doc/` holds the algebra and the width-aware layout pass,
`config.rs` the resolved settings and `error.rs` the typed failures.

## See also

- [`.claude/docs/fmt/README.md`](../../../.claude/docs/fmt/README.md) — the `Doc` variants, the `fits` lookahead, and the lowering rules per construct
