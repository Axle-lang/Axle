# Trivia and extents in the AST — the facts the formatter reads

**What.** How `axle_fmt` gets the layout facts the AST does not hold: comments,
blank lines, declaration extents and `// fmt:` directive ranges. The page also
records the part of the design that is not built: trivia carried by the AST.

**Why.** Every heuristic that walks bytes to recover what the parse already knew
is a place where the formatter can disagree with the parser.

**How to read it.** Start from the question:

| Question | Section |
|---|---|
| Where is each fact read from? | [Where each fact comes from](#where-each-fact-comes-from) |
| What did the parser record on the AST? | [Extents and member spans](#extents-and-member-spans) |
| What is left to build? | [Trivia on the program](#trivia-on-the-program-not-built) |
| What must hold? | [Invariants](#invariants) |

## In the code

| Step | File | Entry point |
|---|---|---|
| Comment spans, from the lexer | `crates/1-frontend/axle_lexer/src/trivia.rs` | `tokenize_with_trivia`, `CommentSpan` |
| Lex, then parse, then lower | `crates/6-tools/axle_fmt/src/lib.rs` | `render` |
| The comment cursor | `crates/6-tools/axle_fmt/src/comments/cursor.rs` | `Trivia::from_spans` |
| One comment as re-emitted | `crates/6-tools/axle_fmt/src/comments/comment.rs` | `Comment::read` |
| The block sitting above a construct | `crates/6-tools/axle_fmt/src/comments/neighbourhood.rs` | `leading_block_start` |
| Blank-line count | `crates/6-tools/axle_fmt/src/files/source.rs` | `blank_lines_before` |
| Declaration extent | `crates/0-base/axle_ast/src/declaration/mod.rs` | `Declaration::extent` |

## Where each fact comes from

```text
source ──▶ tokenize_with_trivia ──┬──▶ tokens   ──▶ parser ──▶ Program (extent, member spans)
                                  └──▶ comments ──▶ Trivia::from_spans
                                                        │
                        lowering reads Program, Trivia and the source text
```

| Fact | Source | State |
|---|---|---|
| Comment spans | the lexer, one reading of the source | built |
| Comment text and the blank line under it | `Comment::read` slices the source; `Comment::blank_after` | built |
| `// fmt: off` regions | `FmtOffRegion::lift` over the comments | built |
| A member's start | the member's own `span` (`lower/decls/member_span.rs`) | built |
| A verbatim item's extent | `Declaration::extent`, sliced by `lower/layout/verbatim.rs` | built |
| Blank lines before a construct | `blank_lines_before` walks bytes back from a position | byte walk |
| The comment or annotation block above a construct | `leading_block_start` reads the lines above | byte walk |
| Trivia on the AST | `Program` has no trivia field | not built |

The compiler reads none of this: the lexer reports comments beside the tokens,
and `parse` receives the tokens alone.

## Extents and member spans

`Declaration` carries `extent` beside its `span` marker. The extent runs from the
first token of the declaration to its end.

Every aggregate member carries its own `span`, opened at its first token:
annotations, then modifiers, then the keyword. This covers `FunctionDecl`,
`ConstructorDecl` and `DestructorDecl`.

`lower/decls/member_span.rs` is three accessors returning `node.span.start()`:
`struct_item_start`, `enum_item_start` and `member_start`. A member's modifiers
and annotations are therefore not mistaken for the end of the previous member.

## Trivia on the program (not built)

The design moves the comment stream and the blank-line counts into the parse.

1. The parser attaches the stream to the program as `Program.trivia`.
2. It holds one entry per comment, in source order: the kind, the byte range, the
   blank lines before and after, and the item it precedes.
3. `Trivia` reads that field, and the two byte walks become table lookups.

A lossless tree (whitespace and comments as nodes) would carry every fact the
formatter needs. It is the larger endpoint: every walker and every AST consumer
would see the new nodes.

## Invariants

| Invariant | Meaning |
|---|---|
| The compiler does not read trivia | Sema, lowering and codegen never see comments; the stdlib metadata blob does not carry them |
| One reading for comments | Comments are collected by the lexer's own rules, so a string holding `//` cannot disagree |
| The formatter is a function of the text alone | Formatting a file never needs a resolved type or symbol |
| A source that does not lex or parse is refused | `render` returns the errors; no partial formatting |

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Trivia on the AST | Not built | `Program`, filled by `axle_parser` |
| Blank lines and leading blocks | Recovered by byte walks | The same trivia entries |

## See also

- [`README.md`](README.md) — the formatter and the extents it consumes
- [`../frontend/README.md`](../frontend/README.md) — the front end that carries them
