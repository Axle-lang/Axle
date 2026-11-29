# The language-server crates — module inventory

**What it is.** The module inventory of the language-server crates. **Why it matters.** It shows what the server rebuilds itself and what it borrows from sema. **How to use it.** Read the frontier section first, then the full tree.

Every file of the editor surface — the server itself and the project model it
resolves against — with its production lines, so the size of each is read
rather than guessed.

[`README.md`](README.md) says what the server answers and how it drives sema;
this page states the trees it describes, counted. The project crate is
inventoried beside it because the server's goto-definition and hover read the
manifest and the crate graph it builds, and a file that grows there is a file
the editor pays for on every request.

## The frontier with sema

The server is a transcoder, not a second type checker: it runs the same
lex → parse → sema sequence as the CLI and turns the resulting HIR into LSP wire
types, and no type, scope, overload, ownership or exception decision originates
here. Two properties make that a mechanism rather than a resolution to be
honoured by hand.

- **It calls sema.** `analysis.rs` drives `tokenize_recovering` /
  `parse_recovering` / `analyze_recovering`, so a mid-edit lex, parse or type
  error never blanks navigation: each stage keeps the valid tokens,
  declarations and lowered HIR and reports its errors in its own vector. Every
  rendered type goes through `axle_sema::pretty` — `render.rs` is the LSP's thin
  entry onto it — so the editor and the compiler spell a type identically.
- **It reads sema's stamps, not the HIR's shape.** The identifier-only spans
  (`HirCallExpr.callee_span`, `HirStructInit.name_span`,
  `HirProgram::type_def_span`), the memory-behaviour block
  (`HirType::type_tier`, `slot_class`, ownership), the skip of the synthetic
  `self` receiver and the filter of synthetic ctors/dtors are all read off
  fields sema stamped. The span contract is sema's; it is stated in
  [`identifier-spans.md`](identifier-spans.md).

**The one deliberate divergence** is `AnalyzeOptions::for_lsp`. The preset turns
`trivial_inlining` **disabled** (and the entry point optional): inlining rewrites a body so an
identifier does not sit where the user typed it, and hover, goto-definition
and signature help all resolve by position. Removing the toggle breaks hover on
every inlined identifier, which is why
`crates/6-tools/axle_lsp/tests/hover_kinds.rs` pins the LSP side of it. A
document inside the stdlib's own source tree gets `AnalyzeOptions::for_lsp_stdlib`
instead — the same preset held to the stdlib's annotation vocabulary
(`@wait`) — and `analysis::options_for` is the one place the choice is made.

## What the server rebuilds

Everything above sema is the server's. A **full-pipeline re-analysis** runs on
every change — no Salsa-style memoisation — behind a debounce with generation
and version guards, so a result superseded by a newer edit is dropped before it
lands (`dispatch.rs`). The unit it analyses is **project-aware**: the active
file's import closure, `axle.toml` path dependencies, the active buffer served
unsaved and siblings read from disk. That unit is assembled by `axle_project`,
the same L3 crate the CLI uses, so `use crate::…` resolves and navigation
crosses files with no L4→L4 edge. Per-document state keeps two analysis slots
(`document.rs`): the current `report`, which carries the recovered HIR even
mid-error, and `last_good_analysis`, the most recent lex-and-parse-clean
snapshot. Position-sensitive handlers read only the current report; code actions
and the name-level completion paths fall back to the last good one across a
whole-document replacement.

## What this crate does not hold

- **No lowering.** `axle_codegen` is not in the dependency graph; the LSP never
  reaches LLVM. It *does* read `axle_runtime::RUNTIME_METADATA` (a
  `&'static [u8]`) to fold the runtime classes into its completion and hover
  surface, the same read the CLI makes.
- **No formatting logic.** `textDocument/formatting` delegates to `axle_fmt`
  ([`../fmt/README.md`](../fmt/README.md)).
- **No settings.** Client preferences (`axle.inlayHints.*`, …) are applied
  client-side; the server has none to receive.
- **No persistent index.** `workspace/symbol` sees the files of a project one
  of whose buffers is open; a file belonging to no open project is not indexed.

## What is held by convention, not by a mechanism

- **stdout carries LSP frames and nothing else.** A stray `println!`
  desynchronises the protocol and the editor goes silent. The tracing subscriber
  writes to stderr (`logging.rs`), but nothing forbids a second writer: the rule
  rests on review.
- **A handler reads an identifier span, never the enclosing expression span.**
  Reading `expr.span` would paint and rename the whole expression. The
  identifier spans exist and are documented, but which one a handler reads is a
  convention of that handler.
- **The advertised capability set and the documented matrix agree.**
  `capabilities.rs` is the answer to "is X on?"; [`capabilities.md`](capabilities.md)
  explains why, and nothing mechanically ties the code to the prose.

An embedded stdlib whose blob is corrupt or whose schema is stale does **not**
crash the server: `stdlib.rs` degrades to an empty table, sets a flag and tells
the client once, because a server has no command to refuse.

## Full tree

Generated by `axle_doccheck --write`, and gated by the same run: a file added
or a body grown cannot leave a block behind. A number is a file's production
lines — its total minus every `#[cfg(test)]` module. `[test]` marks a file its
parent declares under `#[cfg(test)] mod …`, listed with its raw lines so its
size is visible without being counted. Files come first in name order, then
subdirectories. One block per crate, in the order the registry declares them.

`axle_lsp`:

```
src/
  analysis.rs                                187
  call_hierarchy.rs                          190
  capabilities.rs                            107
  code_actions.rs                            345
  code_actions_gen.rs                        388
  code_lens.rs                               245
  conversions.rs                              57
  diagnostics.rs                             215
  dispatch.rs                                134
  doc_comments.rs                            205
  document.rs                                150
  document_link.rs                           109
  document_symbols.rs                        218
  folding.rs                                  72
  goto.rs                                    171
  highlight.rs                                71
  hover.rs                                   335
  hover_docs.rs                              199
  hover_keyword.rs                           154
  imports.rs                                  77
  inlay_hints.rs                             368
  lib.rs                                      95
  lints.rs                                   169
  logging.rs                                  26
  memory.rs                                  137
  references.rs                              428
  rename.rs                                  218
  render.rs                                  169
  requests.rs                                434
  requests_nav.rs                             85
  selection.rs                                83
  server.rs                                  440
  stdlib.rs                                   93
  type_hierarchy.rs                          186
  type_nav.rs                                105
  type_refs.rs                               291
  workspace_symbols.rs                       143
  bin/                                        22  (1 fichiers)
    axle-lsp.rs                               22
  code_actions/                              160  (1 fichiers)
    unused.rs                                160
  completion/                               1974  (9 fichiers)
    context.rs                               211
    doc_tags.rs                               70
    import.rs                                242
    members.rs                               337
    mod.rs                                   258
    scope.rs                                 431
    scoped.rs                                163
    snippets.rs                              207
    type_ref.rs                               55
  hover/                                     214  (2 fichiers)
    arguments.rs                              84
    kinds.rs                                 130
  inlay_hints/                               156  (1 fichiers)
    anchors.rs                               156
  semantic_tokens/                          1285  (8 fichiers)
    bindings.rs                               77
    collector.rs                             222
    decls.rs                                 319
    encode.rs                                 78
    exprs.rs                                  55
    legend.rs                                230
    lexical.rs                               222
    mod.rs                                    82
  signature_help/                           1104  (4 fichiers)
    export.rs                                243
    lexical.rs                               337
    mod.rs                                   435
    trait_method.rs                           89
```

`axle_project`:

```
src/
  graph.rs                                   332
  lib.rs                                      71
  manifest.rs                                449
  model.rs                                   324
  pathutil.rs                                 39
  qualifiers.rs                              150
  unit.rs                                    244
  use_paths.rs                               280
  use_sig.rs                                  53
  version_req.rs                             138
  ports/                                    1126  (7 fichiers)
    audit.rs                                 179
    mod.rs                                    67
    resolve.rs                               167
    select.rs                                185
    surface.rs                               260
    table.rs                                 268
    testing.rs                                35  [test]
  workspace/                                 512  (3 fichiers)
    builder.rs                               355
    mod.rs                                    61
    model.rs                                  96
```

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Stdout discipline | Held by review. No rule in `axle_internal_lint` forbids a stdout write from `axle_lsp`. | A rule in `crates/7-dev/axle_internal_lint`, or a watchdog under `tools/watchdogs/`. |
| Identifier-span choice per handler | A convention of each handler: a handler that reads `expr.span` compiles and paints the whole expression. | An `axle_internal_lint` rule over the span fields the handlers read. |
| Capability set and matrix agreement | Not tied mechanically: `capabilities.rs` and `capabilities.md` are maintained separately. | A `axle_doccheck` entry that compares the two. |
| Persistent `workspace/symbol` index | Not built. Only open project units are searched. | `crates/6-tools/axle_lsp/src/workspace_symbols.rs`, with a file index in `axle_project`. |
