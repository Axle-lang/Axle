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
  diagnostics.rs                             191
  hover.rs                                    84
  inlay_hints.rs                             313
  lib.rs                                      78
  bin/                                        22  (1 files)
    axle-lsp.rs                               22
  code_actions/                             1234  (8 files)
    binding_site.rs                          174
    diagnostic_code.rs                        49
    edit.rs                                  109
    generate.rs                              388
    local_scope.rs                            42
    undefined_name.rs                        247
    unused.rs                                180
    var_let.rs                                45
  completion/                               2311  (12 files)
    context.rs                               274
    doc_tags.rs                               58
    enclosing.rs                             116
    import.rs                                244
    lexical_state.rs                          45
    members.rs                               324
    mod.rs                                   271
    receiver.rs                              111
    scope.rs                                 431
    scoped.rs                                166
    snippets.rs                              216
    type_ref.rs                               55
  diagnostics/                               258  (2 files)
    explained.rs                              66
    lints.rs                                 192
  formatting/                                519  (6 files)
    config.rs                                 28
    edits.rs                                 128
    handler.rs                               112
    mod.rs                                    26
    request.rs                               177
    run.rs                                    48
  hover/                                    2836  (19 files)
    arguments.rs                              63
    card.rs                                   54
    declaration.rs                           315
    declared_doc.rs                          129
    doc_comments.rs                          244
    doc_tags.rs                              125
    hover_docs.rs                            221
    hover_import.rs                          193
    hover_keyword.rs                         151
    kinds.rs                                 124
    memory.rs                                118
    render.rs                                181
    value.rs                                 136
    waiting.rs                               198
    operations/                              584  (5 files)
      compiler_call.rs                        96
      lowered_call.rs                         79
      mod.rs                                  53
      vector.rs                              294
      word_access.rs                          62
  inlay_hints/                               115  (1 files)
    anchors.rs                               115
  navigation/                               2544  (18 files)
    call_hierarchy.rs                        179
    call_sites.rs                             71
    declaration_heads.rs                     124
    declaration_index.rs                      80
    goto.rs                                  226
    highlight.rs                              73
    identifier_at.rs                          71
    mod.rs                                    20
    name_window.rs                            46
    ref_target_name.rs                       165
    reference_collector.rs                   291
    references.rs                            246
    rename.rs                                244
    rename_plan.rs                           205
    type_hierarchy.rs                        140
    type_nav.rs                               93
    type_refs.rs                             203
    unit_view.rs                              67
  outline/                                   661  (7 files)
    code_lens.rs                             175
    document_symbols.rs                      144
    folding.rs                                73
    mod.rs                                     8
    selection.rs                              90
    symbol_kind.rs                            17
    workspace_symbols.rs                     154
  semantic_tokens/                          1675  (11 files)
    code.rs                                  205
    encode.rs                                127
    imports.rs                                56
    keywords.rs                               79
    legend.rs                                237
    mod.rs                                    77
    name_role.rs                             355
    names.rs                                 127
    painter.rs                               182
    role.rs                                   45
    scopes.rs                                185
  server/                                   1635  (11 files)
    backlog.rs                               153
    capabilities.rs                          105
    client_refresh.rs                         76
    dispatch.rs                               47
    logging.rs                                26
    mod.rs                                    19
    reanalysis.rs                            327
    requests.rs                              353
    requests_nav.rs                           70
    retention.rs                              55
    server.rs                                404
  session/                                  1734  (13 files)
    analysis.rs                              361
    code_tokens.rs                            96
    conversions.rs                           134
    declared_item.rs                         101
    document.rs                              317
    import_word.rs                           167
    imports.rs                                78
    mod.rs                                    15
    stdlib.rs                                115
    text_change.rs                            59
    unresolved_import.rs                     140
    use_path.rs                              134
    word.rs                                   17
  signature_help/                           1257  (5 files)
    call_site.rs                             225
    export.rs                                262
    lexical.rs                               344
    mod.rs                                   380
    trait_method.rs                           46
```

`axle_project`:

```
src/
  graph.rs                                   332
  lib.rs                                      64
  manifest.rs                                449
  model.rs                                   388
  module_places.rs                            87
  pathutil.rs                                 82
  qualifiers.rs                              150
  unit.rs                                    244
  use_paths.rs                               279
  use_sig.rs                                  53
  version_req.rs                             138
  ports/                                    1192  (7 files)
    audit.rs                                 179
    mod.rs                                    67
    resolve.rs                               167
    select.rs                                209
    surface.rs                               262
    table.rs                                 308
    testing.rs                                38  [test]
  workspace/                                 512  (3 files)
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
