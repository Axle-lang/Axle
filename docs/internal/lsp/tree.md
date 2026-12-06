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

- **It calls sema.** `session/analysis.rs` drives `tokenize_recovering` /
  `parse_recovering` / `analyze_recovering`, so a mid-edit lex, parse or type
  error never blanks navigation: each stage keeps the valid tokens,
  declarations and lowered HIR and reports its errors in its own vector. Every
  rendered type goes through `axle_hir::pretty` — `hover/render.rs` is the LSP's thin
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
lands (`server/dispatch.rs`). The unit it analyses is **project-aware**: the active
file's import closure, `axle.toml` path dependencies, the active buffer served
unsaved and siblings read from disk. That unit is assembled by `axle_project`,
the same L3 crate the CLI uses, so `use crate::…` resolves and navigation
crosses files with no L4→L4 edge. Per-document state keeps two analysis slots
(`session/document.rs`): the current `report`, which carries the recovered HIR even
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
  writes to stderr (`server/logging.rs`), but nothing forbids a second writer: the rule
  rests on review.
- **A handler reads an identifier span, never the enclosing expression span.**
  Reading `expr.span` would paint and rename the whole expression. The
  identifier spans exist and are documented, but which one a handler reads is a
  convention of that handler.
- **The advertised capability set and the documented matrix agree.**
  `server/capabilities.rs` is the answer to "is X on?"; [`capabilities.md`](capabilities.md)
  explains why, and nothing mechanically ties the code to the prose.

An embedded stdlib whose blob is corrupt or whose schema is stale does **not**
crash the server: `session/stdlib.rs` degrades to an empty table, sets a flag and tells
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
  code_actions.rs                             45
  diagnostics.rs                             212
  hover.rs                                   335
  inlay_hints.rs                             360
  lib.rs                                      79
  bin/                                        22  (1 fichiers)
    axle-lsp.rs                               22
  code_actions/                             1206  (8 fichiers)
    binding_site.rs                          174
    diagnostic_code.rs                        49
    edit.rs                                  109
    generate.rs                              368
    local_scope.rs                            39
    undefined_name.rs                        243
    unused.rs                                179
    var_let.rs                                45
  completion/                               2295  (12 fichiers)
    context.rs                               274
    doc_tags.rs                               58
    enclosing.rs                             114
    import.rs                                242
    lexical_state.rs                          45
    members.rs                               319
    mod.rs                                   271
    receiver.rs                              108
    scope.rs                                 430
    scoped.rs                                163
    snippets.rs                              216
    type_ref.rs                               55
  diagnostics/                               169  (1 fichiers)
    lints.rs                                 169
  formatting/                                519  (6 fichiers)
    config.rs                                 28
    edits.rs                                 128
    handler.rs                               112
    mod.rs                                    26
    request.rs                               177
    run.rs                                    48
  hover/                                    1382  (8 fichiers)
    arguments.rs                              85
    doc_comments.rs                          210
    doc_tags.rs                              125
    hover_docs.rs                            227
    hover_import.rs                          275
    hover_keyword.rs                         150
    kinds.rs                                 141
    render.rs                                169
  inlay_hints/                               162  (1 fichiers)
    anchors.rs                               162
  navigation/                               2338  (15 fichiers)
    call_hierarchy.rs                        177
    goto.rs                                  171
    highlight.rs                              73
    identifier_at.rs                          71
    mod.rs                                    17
    name_window.rs                            73
    ref_target_name.rs                       165
    reference_collector.rs                   304
    references.rs                            328
    rename.rs                                242
    rename_plan.rs                           205
    type_hierarchy.rs                        176
    type_nav.rs                               86
    type_refs.rs                             199
    unit_view.rs                              51
  outline/                                   868  (7 fichiers)
    code_lens.rs                             227
    document_link.rs                         112
    document_symbols.rs                      206
    folding.rs                                72
    mod.rs                                     8
    selection.rs                              89
    workspace_symbols.rs                     154
  semantic_tokens/                          1336  (8 fichiers)
    bindings.rs                               77
    collector.rs                             223
    decls.rs                                 319
    encode.rs                                 80
    exprs.rs                                  55
    legend.rs                                237
    lexical.rs                               263
    mod.rs                                    82
  server/                                   1248  (7 fichiers)
    capabilities.rs                          109
    dispatch.rs                              170
    logging.rs                                26
    mod.rs                                    15
    requests.rs                              422
    requests_nav.rs                           86
    server.rs                                420
  session/                                   793  (7 fichiers)
    analysis.rs                              187
    conversions.rs                           134
    document.rs                              150
    imports.rs                                78
    memory.rs                                142
    mod.rs                                     9
    stdlib.rs                                 93
  signature_help/                           1309  (5 fichiers)
    call_site.rs                             225
    export.rs                                255
    lexical.rs                               343
    mod.rs                                   397
    trait_method.rs                           89
```

`axle_project`:

```
src/
  graph.rs                                   332
  lib.rs                                      74
  manifest.rs                                449
  model.rs                                   388
  pathutil.rs                                 39
  qualifiers.rs                              150
  unit.rs                                    244
  use_paths.rs                               280
  use_sig.rs                                  53
  version_req.rs                             138
  ports/                                    1180  (7 fichiers)
    audit.rs                                 179
    mod.rs                                    67
    resolve.rs                               167
    select.rs                                209
    surface.rs                               260
    table.rs                                 298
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
| Capability set and matrix agreement | Not tied mechanically: `server/capabilities.rs` and `capabilities.md` are maintained separately. | A `axle_doccheck` entry that compares the two. |
| Persistent `workspace/symbol` index | Not built. Only open project units are searched. | `crates/6-tools/axle_lsp/src/outline/workspace_symbols.rs`, with a file index in `axle_project`. |
