---
name: axle-docs-fmt
description: "The Axle source formatter (`axle_fmt`) — the Doc IR and width-aware layout, lowering split by language taxonomy, layout rules (chains, literals, hugging, `use` layers), the 'rewrite only what it can re-break' contract, comment and trivia preservation, `// fmt: off` / `fmt-ignore`, the `[fmt]` manifest table and the reporting modes (`--check`, `--diff`, `--json`, MCP `axle_fmt`). Use when changing formatting behaviour, adding a construct to the formatter, debugging a layout, or answering what `axle fmt` does to a given shape."
---

# Axle — formatter

An L3 tool shared by `axle_cli` (`axle fmt`), `axle_lsp` (`textDocument/formatting`) and `axle_mcp`
(`axle_fmt`). It depends only on `axle_common`, `axle_ast`, `axle_lexer` and `axle_parser` — never
sema or codegen — so a lex or parse error leaves the file **untouched**.

## The contract

1. **Semantic identity.** A source re-parses to the same program after formatting.
2. **A fixed point.** Formatting formatted text changes nothing; the repository corpus is held at one (`preserves_the_program`, `round_trip`).
3. **Rewrite only what it can re-break.** A construct with no break point keeps the author's layout; a literal keeps the author's shape (stacked stays stacked; a float keeps its spelling, read back from its span); a comment keeps its blank line.
4. **Directives win.** A `// fmt: off` … `// fmt: on` region, or one `// fmt-ignore`d item, is re-emitted **byte for byte** at item granularity.

## Read first

- @docs/internal/fmt/README.md — pipeline role, the Doc IR, lowering by taxonomy, the configuration surface, the layout rules, what the formatter is not allowed to change, verbatim re-emission, comment preservation, directives, `use` layers, the drivers, and **Limits / Uncabled**.
- @docs/internal/fmt/ast-trivia.md — the AST facts the formatter needed: declaration extents, trivia, and why a lossless tree was not required.
- @crates/6-tools/axle_fmt/README.md — the crate.

## Where things live

| Question | Place |
|---|---|
| The document algebra and the single width-aware layout pass | `axle_fmt/src/doc/` |
| Lowering AST → documents, by construct | `lower/{decls,exprs,stmts}`, `lower/decls/types.rs` (type syntax), `lower/decls/uses.rs` (ordering), `lower/layout/` (`punct.rs` delimiter breaking, `braces.rs` brace attachment, `align.rs` field alignment runs, `sequence.rs` gaps a member sequence preserves, `verbatim.rs`) |
| Byte-offset questions and the line diff | `files/source.rs`, `edits/diff.rs` |
| The checked door and its proofs | `gate/` (`checked.rs`, `identity.rs`, `budget.rs`), `edits/` (`edit.rs`, `line_ending.rs`), `files/walk.rs` |
| Comments and trivia | `comments.rs`, `comments/` |
| Configuration and the project-model conversion | `config/config.rs`, `config/project.rs` (`config_for_project` is the one conversion), `config/config_check.rs` |
| The error contract | `error.rs` — `Err(Vec<FmtError>)`, caller leaves the file alone |
| Tests | `tests/format_{decls,exprs,stmts,uses,directives}.rs` (one shape each), `round_trip.rs`, `preserves_the_program.rs` |

## Adding or changing a layout rule

1. State the rule from what the **author's text implies** (a binary expression breaks before its operator so an author's `||` wrap survives; a member chain breaks only before its call links; a sole trailing literal is hugged by its call).
2. Add the **failing shape first** to the right `format_*` test with its expected output, plus the neighbour that must *not* change.
3. Implement it in the owning `lower/` module; a new AST node needs its arm there (the visitor is exhaustive — see `axle-guide-frontend`).
4. Run the corpus: `cargo test -p axle_fmt` (including `preserves_the_program`) — a rule that moves already-formatted code is a regression, not a style choice.
5. Update `docs/internal/fmt/README.md` (the rule and its why) and, for a user-visible change, `docs/public/toolchain/cli.md`; mention it in the CHANGELOG.

## The user-facing surface

- **CLI** — `axle fmt [paths]` (in place), `--check` (list, non-zero exit, write nothing), `--diff` (coloured diff), `--json` (one stable report: `schema_version` first, per-file status `formatted` / `would_reformat` / `error`; `--json --diff` adds each file's diff). Documented in @docs/public/toolchain/cli.md.
- **Manifest** — the `[fmt]` table of `axle.toml` (`max_line_width`, `indent_width`, `use_tabs`, `brace_on_same_line`, `trailing_comma`, `max_blank_lines`, `single_line_if_max_width`, `use_sort`, …), documented in @docs/public/toolchain/manifest.md; the same config feeds the editor.
- **MCP** — `axle_fmt` with `check` / `diff` / `full` (`axle-guide-mcp`); **LSP** — document formatting via @docs/internal/lsp/capabilities.md.
- A `use` run that the author's comments touch is never reordered.

## Traps

- Formatting that changes line endings (CRLF ↔ LF) is a diff the author did not ask for.
- A refusal that leaves a half-formatted file is worse than leaving it untouched: the contract is all or nothing per file.
- Do not read a value back from its parsed form when its span holds the spelling (floats, integer radix, string escapes).

## Related

- `axle-guide-frontend` (new syntax), `axle-docs-lsp` (the editor driver), `axle-guide-ecosystem` (the CLI and manifest), `axle-hunt-tools` (idempotence and encoding properties), `axle-docs-public` (the public toolchain pages).
