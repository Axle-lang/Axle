---
name: axle-guide-frontend
description: "How to change the front end — lexer tokens, the recursive-descent parser, the AST, and the diagnostics a syntax error earns. Covers adding a keyword or a form (when a word is contextual rather than reserved), speculation and recovery, hinted 'signposted' errors that name the wrong word, the exhaustive AST visitor, the formatter and LSP arms a new node needs, and where each guard lives. Use when a syntax change, a parse error with a bad span, a new AST field, or a formatter or hover arm for a new construct is the task."
---

# Axle — the front end (source → AST)

`axle_lexer` turns text into tokens, `axle_parser` turns tokens into an
`axle_ast::program::Program`, and **nothing else decides anything**: no name resolution, no
types, no ownership. What the parser emits is the shape that was written, right
or wrong; sema judges it. A parser that starts answering semantic questions has to
be re-run whenever an answer changes.

## Read first

- @crates/1-frontend/axle_parser/README.md — the cursor, one directory per syntactic family, the Pratt table, the shape/wording split of errors.
- @crates/1-frontend/axle_lexer/README.md — tokens, the keyword table, doc-comment recovery.
- @crates/0-base/axle_ast/README.md — the node set, the visitor, extents.
- @docs/internal/frontend/README.md — entry/exit, speculation, recovery, contextual words; @docs/internal/frontend/parse-errors.md — what an error carries, signposted against "did not fit", the constructs of other languages refused by name.
- @docs/internal/language.md — the surface the grammar must accept; @docs/internal/fmt/README.md — what the formatter does with it.
- @.claude/skills/axle-guide-feature/SKILL.md — the twelve-step order; the front end is steps 1–3.

## Where things live

| Question | Place |
|---|---|
| A token or keyword | one row of `token_rules!` in `axle_lexer`'s `token.rs` — and the keyword tests |
| A declaration / statement / expression form | `axle_parser/src/{declarations,statements,expressions,types}/` |
| Precedence and associativity | `axle_parser/src/operator.rs`, one table |
| An error's shape vs its wording | `error.rs` vs `messages.rs`; wording is a constant there, never an inline string |
| The node | `axle_ast/src/{expression,statement,declaration,…}` — and `visitor/` |
| Shared language enums | `axle_common::lang` (`Mutability`, `OwnershipKind`, `DataInit`) — one type through AST, HIR and codegen |

## Adding or changing syntax

1. **Reserved or contextual?** Reserve a word only when it can never be a name. A modifier that is a word only where a type follows (`new unzeroed T[n]`) or a verb that is a word only where an operand follows (`share x`, `drop p;`) stays an ordinary identifier elsewhere: a class or variable of that name must keep working. Pin that with a *negative* test.
2. **Decide by speculation, not by lookahead guessing.** `with_speculation` tries a head and returns `Fit` / `Refused` / `NoFit`; `new Box<i32>(8)` stays a class allocation because the array head does not fit. A refusal carries its own error.
3. **Add the AST field with the right type.** A semantic flag is a two-variant enum, never a positional `bool` (CONV-015); share an existing enum rather than minting a second one for the same idea.
4. **Make every walker break.** `walk_*` in `axle_ast/src/visitor/` is exhaustive on purpose: adding a node or field must stop compilation in each consumer (CONV-003, CONV-028). Do not add a `_ =>` arm to make it compile.
5. **Update the consumers a new node needs**: the formatter arm (`axle_fmt`, with a round-trip test — the repository corpus must stay a fixed point), the hover kind label (`axle_lsp`), the sema lowering (`hir_builder`) and the debug dump.
6. **Tests at three levels**: a parser unit test for the shape and the negative case; a formatter test; and a sample under `tests/samples/` (pass and `compile_fail` with its `E0xxx` or parse-error header).
7. **Docs in the same commit**: `docs/internal/language*`, the public page that teaches it (`axle-docs-public`), the CHANGELOG, and `docs/public/language/concept-index.md`.

## Diagnostics from the parser

- **Recovery returns all errors.** `parse_recovering` yields the program *and* every `ParseError`; one mistake must earn **one** error, not a cascade. A refusal therefore **consumes the construct it refused** (`skip_head_and_block`) so parsing resumes after it, not inside it.
- **Signpost the fault.** A hinted `ParseError` names the wrong *word* — the span sits on exactly that token and the hint says the form to write. Constructs of another language (`loop`, `switch`, `elif`, `function`, `->`, `and`/`or`, `println!`) are refused where they begin, in a shape that cannot be anything else, so a function named `switch` still works.
- A guard for each: the error count is one, the span covers exactly the word, the hint names the correct form, and the lookalike identifier still parses.

## Traps

- A literal is **read back from its span**, not re-printed from a float or integer (the formatter keeps `1.0e30`); never re-derive text from a parsed value.
- The formatter rewrites only what it can re-break; a construct without a break point is left as the author wrote it. A new node needs its layout rule *and* a decision about trivia (comments) — see @docs/internal/fmt/ast-trivia.md.
- Declaration and member **extents** are carried on the AST so tools can address a node; a new declaration form must carry them or the formatter and the LSP lose it.
- Two `Span` types exist in the workspace; spell the crate when a leaf is ambiguous.

## Related

- `axle-docs-fmt`, `axle-docs-lsp` — the two consumers of every new node.
- `axle-hunt-frontend` — the bug-hunt map of this region.
- `axle-guide-diagnostic` — for a diagnostic that belongs to sema, not the parser.
