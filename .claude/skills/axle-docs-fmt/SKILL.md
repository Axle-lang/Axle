---
name: axle-docs-fmt
description: "The Axle source formatter (`axle_fmt`) — the Wadler/Prettier-style Doc IR, the width-aware layout pass, comment/trivia handling, `FmtConfig`, and the rule that formatting stops at the parser (a lex or parse error leaves the file untouched). Load when changing formatting behaviour, adding a construct to the formatter, or answering what `axle fmt` does to a given shape."
---

# Axle — formatter

An L3 driver-shared tool: both `axle_cli` (`axle fmt`) and `axle_lsp`
(`textDocument/formatting`) call into it. It depends only on `axle_common`,
`axle_ast`, `axle_lexer` and `axle_parser` — it never reaches sema or codegen.

## Read first

- @.claude/docs/fmt/README.md — the whole crate on one page: pipeline role, the Doc IR algebra and why lowering produces documents rather than text, the single width-aware layout pass, trivia/comment scanning, the `FmtConfig` surface, and the error contract (`Err(Vec<FmtError>)` → the caller leaves the file alone).

## Related

- @.claude/docs/lsp/capabilities.md — the `textDocument/formatting` handler on the client side.
- @.claude/docs/language.md — the surface the formatter must round-trip.
