# Trivia and extents in the AST — the formatter's missing facts

**What it is.** A design for moving the layout facts `axle_fmt` currently
reconstructs from raw bytes — comments, blank lines, declaration extents and
`// fmt:` directive ranges — into the parse, so the formatter reads them
instead of rescanning the source. **Why it matters.** Every heuristic that
walks bytes to recover what the parse already knew is a place where the
formatter can disagree with the parser: the blank line above a `static fn` was
deleted, a field alignment crossed a doc comment, a `use` list could not wrap,
and a file header lost the blank line under it. **How to use it.** Read the gap
table to see which fact you need, then the phase that carries it.

## The gap this design closes

The table names where each fact is read from today and the phase that
replaces it. Phase 1 has landed for the member and extent rows.

| Fact | Read from today | Replaced by |
|---|---|---|
| Comments | `Trivia` re-scans the source for `//`, `/* */`, `///` (`crates/6-tools/axle_fmt/src/comments.rs`) | Phase 2 |
| Blank lines | `blank_lines_before` walks bytes back from a span start (`crates/6-tools/axle_fmt/src/source.rs`) | Phase 2 |
| A member's start (modifiers, annotations) | the member's own `span`, opened at its first token (`crates/6-tools/axle_fmt/src/lower/decls/member_span.rs`) | Phase 1, done |
| A verbatim item's extent | `Declaration::extent`, sliced by `crates/6-tools/axle_fmt/src/lower/verbatim.rs` | Phase 1, done |
| `// fmt: off` regions | byte ranges lifted from the comment scan (`crates/6-tools/axle_fmt/src/comments.rs`) | Phase 2 |
| A comment's gap below it | `Comment::blank_after`, recovered at scan time (`crates/6-tools/axle_fmt/src/comments.rs`) | Phase 2 |

None of this is semantic. The compiler has never needed a comment, a blank
line or a declaration's full extent, so the lexer discards comments and a
`Declaration` span is a *marker* at its first token. The formatter rebuilds
them — correctly, but by guessing at shapes the parse already resolved.

## What the parse should carry

Two facts, in this order: an extent per declaration, and a trivia stream per
program.

### Phase 1 — a declaration carries its extent

**Done.** `Declaration` carries `extent` beside its `span` marker, and every
*aggregate member* carries its own `span`: `FunctionDecl`, `ConstructorDecl`,
`DestructorDecl` (the `ClassMember::Destructor` payload), each set by the
parser from the member's first token — annotations, then modifiers, then the
keyword — through its body.

`crates/6-tools/axle_fmt/src/lower/decls/member_span.rs` is now three
accessors returning `node.span.start()`. `decl_start`, `method_start`,
`prev_boundary`, `lead_start` and their byte scanners are deleted: the
blank-line count anchors on a real AST fact, so a member's modifiers and
annotations are no longer mistaken for the end of the previous member. The
same facts feed the sequencer's blank-line count, measured from the line
start so a field span that opens mid-line (`pub(file) instances`) reads
correctly.

### Phase 2 — the program carries its trivia

**Not built.** `Program` carries no trivia field today, and `Trivia::scan` still
re-reads the source. The design:

The lexer already visits comments to skip them. It records each one — kind,
text, byte range — into a trivia stream, together with the run of newlines
between it and the previous token. The parser attaches the stream to the
program as `Program.trivia`: one entry per comment, in source order, each
carrying `blank_lines_before` and `blank_lines_after`, and the byte range of
the item it precedes.

`axle_fmt::comments::Trivia::scan` is then a read of `Program.trivia` instead
of a second pass over the source, and `leading_block_start` /
`blank_lines_before` become table lookups. `// fmt: off` / `fmt-ignore`
regions are marked on the entries the lexer already sees.

### Phase 3 — a lossless tree, only if Phase 2 is not enough

A full CST (whitespace and comments as nodes, rustfmt/rust-analyzer style)
would carry every fact the formatter needs and delete the whole `Trivia`
apparatus. It is the principled endpoint, and the largest: every walker and
every AST consumer would see the new nodes. Phase 2 is the cheaper 80 %: it
removes the byte scanners without touching a single node the compiler walks.

## Invariants

- **The compiler does not read trivia.** Sema, HIR lowering and codegen ignore
  `Program.trivia`; no walker visits it; the stdlib metadata blob (positional
  bincode) does not carry it.
- **One scan.** The comments are collected once, where the lexer already walks
  the bytes; nothing rescans the source text.
- **The formatter stays a function of the text alone.** Trivia is parse data,
  not semantic data: formatting a file never needs a resolved type or symbol.
- **A cache hit leaves the same trace.** A parser that recovers from an error
  still fills the trivia stream, so a half-typed editor buffer formats with
  the same comment attachment as a clean file.

## Risks

| Risk | Mitigation |
|---|---|
| Comment attachment rules are genuinely ambiguous (a comment between two items belongs to which?) | Keep the rule the formatter has today — leading / standalone granularity, trailing on the same line — and pin it with the existing `format.rs` suite |
| `FunctionDecl` is constructed in tests and visitors | The field is part of every literal; the parser is the only production constructor |
| A declaration's extent and a node's span diverge | The extent is only read by the formatter; the compiler keeps using the inner spans |
| The lexer's error recovery loses trivia | Trivia is collected before an error can stop the parse, from the token stream already produced |

## See also

- [`README.md`](README.md) — the formatter and the extents it consumes
- [`../frontend/README.md`](../frontend/README.md) — the front end that carries them

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| The lexer already visits comments to skip them, and Phase 2 would record each one into a trivia stream | `///` runs are not skipped: the lexer already emits them as `Token::DocComment`, so Phase 2 must read that token instead of recording the comment a second time | missing | `crates/1-frontend/axle_lexer/src/token.rs`, `Token::DocComment` |
