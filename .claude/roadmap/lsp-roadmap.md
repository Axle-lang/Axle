# LSP Roadmap — `axle_lsp`

Docs: `docs/internal/lsp/` — `README.md` (architecture), `capabilities.md`
(per-method matrix), `completion.md`, `hover.md`, `lints.md`,
`semantic-tokens.md`, `identifier-spans.md`, `doc-comments.md`,
`project-model.md`, `vscode-extension.md`.

The crate ships every Phase 1-4 handler. Analysis is **project-aware**:
the active file's import closure (sibling modules + `axle.toml`
dependencies) compiles as one unit via `analysis::analyze_project` over
the shared `axle_project` crate, so `use crate::…` resolves and goto /
references / `workspace/symbol` / import completion cross files. Each
`didChange` re-runs the full lex → parse → sema pipeline on a rope
snapshot, debounced per URI (`dispatch::reanalyze`, ~150 ms settle) and
off the async reactor; a generation + version guard drops a stale result
when a newer edit supersedes it. Handlers are panic-trapped
(`with_doc` → `catch_unwind`), so one bad file never kills the server.

This file is the **forward-looking** ledger: what is *not* yet done, each
item scoped to the module that serves it. The shipped surface lives in
`capabilities.md` (the per-method matrix is the source of truth for "what
exists"); it is not duplicated here.

Each item states **Where** (the serving paths), **Docs** (the page that owns
the behaviour), **What blocks** (the missing prerequisite), **Guard** (the
test that holds the fix), **Size** (S / M / L) and **Depends on**.

## Index

| Item | State | Size |
|---|---|---|
| Lambda-capture `definition` | Not built (sema rewrites the read to `EnvCapture`) | M |
| `documentHighlight` write for bare-local assignment | Partial (sema span missing) | S |
| `await all` sugar resolves to `Await`, not `JoinCreate` | Blocked (sema span) | S |
| Persistent `workspace/symbol` index | Not built | L |
| Code actions E0014 / E0015 / E0016 | Not built | M |
| Member completion on a `TypeParam` receiver | Blocked (sema bounds) | M |
| `semanticTokens/full/delta` | Not built | M |
| Lambda return-type inlay hints | Not built | S |
| Allocation-tier surfacing (hover block, `: tier` hints) | Not built (sema stamp exists) | M |
| CodeLens "allocation footprint" | Not built | M |
| Tier modifiers on semantic tokens | Not built (legend change) | S |
| Hover on a `dyn Trait` annotation | To reconfirm | S |
| Context-aware `type` keyword hover | Not built | S |
| `when` / `impl` grammar keywords | Blocked (language decision) | S |
| Salsa incremental layer (5 sub-items) | Not built | L |
| Incremental `didChange` sync | Not built | M |
| `$/progress` for cold-start analyses | Not built | S |
| Marketplace icon | Not built | S |
| Extension smoke-test harness | Not built | M |
| DAP / debug adapter | Not built | L |

---

## 1. Navigation & symbols

- [ ] **Lambda captures do not resolve in `definition`.** `goto.rs` covers
      locals, params, calls, fields, struct literals, scoped paths, casts,
      `is` checks and methods. A read of an enclosing binding inside a
      lambda is rewritten by sema to `EnvCapture(i)`
      (`hir_builder/expr/ctrl/lambda_capture.rs`, `rewrite_body_captures`),
      and the LSP has no arm for it (`EnvCapture` has an arm in `hover/kinds.rs` and in the reference
      collector, none in `navigation/goto.rs`).
      - **Where** `crates/6-tools/axle_lsp/src/navigation/goto.rs`,
        `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/ctrl/lambda_capture.rs`
      - **Docs** `docs/internal/lsp/identifier-spans.md`
      - **What blocks** the `EnvCapture` index names an env field, not the
        outer source span; sema must carry the captured source's span (or the
        capture list must be exposed to the LSP).
      - **Guard** a goto test on a captured identifier that is red without the fix.
      - **Size** M · **Depends on** sema lambda capture stamp.

- [ ] **`documentHighlight` cannot paint a bare-local assignment as `WRITE`.**
      A local or parameter binding is `WRITE` at its declaration, but `x = …`
      on a bare local reads as `READ`, because `HirLValue` carries no source
      span (`hir_builder/expr/access_grp/lvalue.rs`, `identifier_lvalue`).
      - **Where** `crates/6-tools/axle_lsp/src/navigation/highlight.rs`
      - **Docs** `docs/internal/lsp/capabilities.md` (Navigation)
      - **What blocks** the lvalue span stamp in sema.
      - **Guard** a highlight test where an assignment target is `WRITE`.
      - **Size** S · **Depends on** sema `HirLValue` span.

- [ ] **`await all futures` (the sugar spelling) resolves to `Await`, never
      to the nested `JoinCreate`.** Verified by
      `hover.rs::tests::test_hover_at_await_all_sugar_currently_resolves_to_await`.
      `await_all_expr` (`hir_builder/expr/dispatch/concurrency.rs`) gives the
      wrapping `Await`, the `JoinCreate` and its internal `ArrayConcat` one
      identical span; `SpanIndex::smallest_enclosing` then keeps the outermost.
      The `Async::all(xs)` facade spellings are not affected.
      - **Where** `crates/6-tools/axle_lsp/src/hover.rs`
      - **Docs** `docs/internal/lsp/hover.md`, `docs/internal/lsp/identifier-spans.md`
      - **What blocks** not fixable in `axle_lsp`: the span-index tie-break is
        shared infrastructure. The fix is sema stamping `JoinCreate` (and its
        `ArrayConcat`) with a span covering `all futures` only.
      - **Guard** the existing test, flipped to expect `JoinCreate` once sema stamps it.
      - **Size** S (sema) · **Depends on** sema concurrency lowering.

- [ ] **Persistent `workspace/symbol` index.** `workspace_symbols.rs`
      substring-matches only the open project units (200-result cap). A file
      that belongs to no open project is invisible.
      - **Where** `crates/6-tools/axle_lsp/src/outline/workspace_symbols.rs`, project model in `crates/6-tools/axle_project`
      - **Docs** `docs/internal/lsp/project-model.md`, `docs/internal/lsp/capabilities.md` (Symbols)
      - **What blocks** no on-disk or in-memory index exists; it needs a
        cache-invalidation rule on file change (`didChangeWatchedFiles` already
        re-analyses open documents).
      - **Guard** a test where a closed file's symbol is found by query.
      - **Size** L · **Depends on** none on sema; shares invalidation with the salsa layer.

## 2. Editing assistance

- [ ] **Code actions for `E0014` / `E0015` / `E0016`.** `code_actions.rs`
      offers fixes for `E0002` (typo suggestion and stdlib auto-import), the
      never-reassigned `var` and unused-binding lints, and the generative cursor actions. Undefined type (`E0014`), method not found (`E0015`)
      and field not found (`E0016`) have none.
      - **Where** `crates/6-tools/axle_lsp/src/code_actions.rs`
      - **Docs** `docs/internal/lsp/capabilities.md` (Editing), `docs/internal/lsp/completion.md`
      - **What blocks** the fixes must read the structured `SemanticErrorData`
        payload. The sema emitters are `error/msg/types.rs` (E0014) and the
        member-lookup errors. > **To reconfirm:** whether the payload already
        carries the name and the receiver type for E0014–E0016.
      - **Guard** a code-action test in the style of
        `code_action_offers_stdlib_auto_import` (`crates/6-tools/axle_lsp/tests/handlers.rs`).
      - **Size** M.

## 3. Highlighting, hints & memory surfaces

- [ ] **`semanticTokens/full/delta`.** `semantic_tokens/` always sends the full
      vector. Delta responses need the option advertised in `capabilities.rs`
      and a previous result id kept per `Document`, then a diff of the token
      arrays.
      - **Where** `crates/6-tools/axle_lsp/src/semantic_tokens/mod.rs`, `capabilities.rs`, `document.rs`
      - **Docs** `docs/internal/lsp/semantic-tokens.md` (Limits)
      - **What blocks** nothing; the work is LSP-local.
      - **Guard** a test decoding a delta and applying it to the previous vector
        must equal the full vector.
      - **Size** M.

- [ ] **Allocation tier surfaced in hover and inlay hints.** The hover memory
      block (`crates/6-tools/axle_lsp/src/session/memory.rs`) takes its storage label
      from the declared type, not from the verdict sema stamped on the
      allocation node (`HirAllocStrategy`, set by
      `hir_analyses::alloc_routing`). No `alloc_tier` module exists in the
      crate yet. The phase-1 spec (an Allocation block on `new` / `malloc` /
      array literals, and `: tier` inlay hints) is in
      [`../audit/proposals/editor-lsp/LSP_MEMORY_HOVER_prepared.md`](../audit/proposals/editor-lsp/LSP_MEMORY_HOVER_prepared.md).
      - **Where** `crates/6-tools/axle_lsp/src/session/memory.rs`, `hover.rs`, `inlay_hints.rs`
      - **Docs** `docs/internal/lsp/hover.md`, `docs/internal/memory/tiers/overview.md`
      - **What blocks** nothing on the sema side; the transcoding module must be written.
      - **Guard** `crates/6-tools/axle_lsp/tests/alloc_tier.rs` (to write): a stack `new` reports the stack tier.
      - **Size** M.

- [ ] **CodeLens "allocation footprint" on a function.** `code_lens.rs`
      emits only the references and implementors lenses.
      - **Where** `crates/6-tools/axle_lsp/src/outline/code_lens.rs`
      - **Docs** `docs/internal/lsp/capabilities.md` (Misc)
      - **What blocks** a per-function aggregate of the allocation verdicts;
        the aggregate must be read off stamped sites, not re-derived in the LSP.
      - **Guard** a lens test on a function with one stack and one heap site.
      - **Size** M · **Depends on** the allocation-tier item above.

- [ ] **Tier modifiers on semantic tokens.** Adding one changes the legend, and
      the modifier bit indices are a wire contract (new entries append at the end).
      - **Where** `crates/6-tools/axle_lsp/src/semantic_tokens/legend.rs`
      - **Docs** `docs/internal/lsp/semantic-tokens.md`
      - **What blocks** the allocation-tier item above.
      - **Guard** a legend test that the new modifier index is appended, not inserted.
      - **Size** S · **Depends on** allocation-tier item.

- [ ] **Lambda return-type inlay hints.** Annotate an inferred lambda return type.
      - **Where** `crates/6-tools/axle_lsp/src/inlay_hints.rs`
      - **Docs** `docs/internal/lsp/capabilities.md` (Highlighting + hints)
      - **What blocks** > **To reconfirm:** whether the lambda's inferred
        return type is stamped on the HIR node or only on its type.
      - **Guard** an inlay test on a lambda without an annotated return.
      - **Size** S.

## 4. Types & generics surface

These items wait on sema or on a language decision. `completion/type_ref.rs`
renders `TypeParam(idx)` as `T{idx}`, and nothing offers members for it.

- [ ] **Hover on a `dyn Trait` annotation.** The type has its HIR variant
      (`HirType::TraitObject`, rendered by `pretty_type`).
      **To reconfirm:** that hover on `dyn Printable` shows the `dyn` form and
      not the inner trait name; if it does, this item goes.
      - **Where** `crates/6-tools/axle_lsp/src/hover.rs`
      - **Docs** `docs/internal/lsp/hover.md`
      - **Guard** a hover test on a `dyn` annotation that is red on the inner-name rendering.
      - **Size** S.

- [ ] **Member completion on a `TypeParam` receiver.** `completion/members.rs`
      returns nothing for `TypeParam(n)`: `HirFunction.type_params` stores
      names only, not the bounds (`T : Trait`).
      - **Where** `crates/6-tools/axle_lsp/src/completion/members.rs`
      - **Docs** `docs/internal/lsp/completion.md`
      - **What blocks** a per-TypeParam bound list stamped on the HIR.
      - **Guard** a completion test on `x.` with `x: T` where `T : Trait`.
      - **Size** M · **Depends on** sema generic bounds.

- [ ] **Context-aware `type` keyword hover.** Inside `match type T { … }` the
      `type` keyword shows the generic type-alias doc entry. The keyword
      fallback (`hover_keyword.rs`) has no HIR context to tell the two apart.
      - **Where** `crates/6-tools/axle_lsp/src/hover/hover_keyword.rs`, `crates/6-tools/axle_lsp/src/hover.rs`
      - **Docs** `docs/internal/lsp/hover.md`
      - **What blocks** the hover path must carry the enclosing expression kind per token.
      - **Guard** a hover test on `type` inside `match type`.
      - **Size** S.

- [ ] **`when` / `impl` grammar keywords.** `Token::When` and `Token::Impl` do
      not exist in the lexer, so they cannot join `hover_keyword.rs` (the
      `keyword_docs_keys_lex` test would fail) nor a keyword TextMate pattern
      without mis-colouring user identifiers.
      - **Where** `crates/1-frontend/axle_lexer/`, `crates/6-tools/axle_lsp/src/hover/hover_keyword.rs`
      - **Docs** `docs/internal/language.md`
      - **What blocks** the language has not settled their reserved status.
      - **Guard** `keyword_docs_keys_lex`.
      - **Size** S, once the language decides.

## 5. Project model & performance

- [ ] **Salsa incremental layer.** A file over ~1 kLOC re-runs the whole
      pipeline on every change (`analysis::analyze_once` is start-to-finish,
      no memoisation), and `didSave` re-analyses every open document in the
      unit. Work in `crates/6-tools/axle_lsp/src/session/analysis.rs`, `dispatch.rs`
      and `document.rs`; the project model is `crates/6-tools/axle_project`.
      - **Docs** `docs/internal/lsp/project-model.md`, `docs/internal/lsp/README.md`
      - **What blocks** no salsa database and no query groups exist; the
        non-salsa `analyze_once` path stays as the cold-start fallback.
      - **Guard** editing one function in a multi-function file re-lowers that
        one function only (a counter-based test, red on the current full re-run).
      - **Size** L.

  Sub-items, in order:
  - [ ] **Stable `FunctionId`s across edits.** `HirProgram` uses monotonic
        `FunctionId`, but a re-parse reassigns them; the cross-edit invariant
        "same AST input ⇒ same id" needs interning. Taille M.
  - [ ] **Parse-tree diff.** Identify which function bodies changed, so only
        their `HirFunction` slot is re-lowered. Taille M.
  - [ ] **Selective re-lowering.** A salsa-owned `HirProgram` with a dirty flag
        per function; the cached `Analysis` keeps stale clean values. Taille L.
  - [ ] **Salsa database wiring.** The database type, the query groups (parse,
        lower, analyse per function), `analyze_project` routed through it. Taille L.
  - [ ] **Cross-file invalidation.** A `didSave` on a sibling invalidates only the
        queries that depend on the changed module. Taille M.

  Acceptance: editing one function in a 5 kLOC file re-lowers one function;
  `cargo test -p axle_lsp` stays green; `last_good_analysis` fallback semantics
  preserved (see Invariants).

- [ ] **Incremental `didChange` sync.** The sync kind is `FULL` (`capabilities.rs`,
      `TextDocumentSyncKind::FULL`), and the rope is rebuilt from the whole text
      on each change (`document.rs`, `replace_all`). Ranged edits applied to the
      rope cut the per-keystroke copy; the payoff in analysis waits on the salsa layer.
      - **Where** `crates/6-tools/axle_lsp/src/server/capabilities.rs`, `document.rs`, `server.rs`
      - **Docs** `docs/internal/lsp/capabilities.md` (Text synchronisation, Limits)
      - **What blocks** nothing for the rope itself; `last_good_analysis` keeps
        names across the edit, so offsets must be re-mapped for the stale HIR.
      - **Guard** a test that a ranged edit and the full text give the same rope
        and the same diagnostics.
      - **Size** M · **Depends on** salsa layer for the payoff.

- [ ] **`$/progress` reporting** for long cold-start analyses of large projects.
      - **Where** `crates/6-tools/axle_lsp/src/server/server.rs`, `dispatch.rs` (`reanalyze`)
      - **Docs** `docs/internal/lsp/README.md`
      - **What blocks** nothing; it is a server-to-client notification around
        the existing analysis call. Useful until salsa makes cold starts cheap.
      - **Guard** a test that a progress begin and end pair is sent around a cold analysis.
      - **Size** S.

## 6. Editor integration

The extension is `editors/vscode/` (LSP client, TextMate grammar, 15-type
semantic-token theming, inlay-hint and completion middleware toggles, four
task providers, status bar, get-started walkthrough). Its manifest is
`editors/vscode/package.json`.

- [ ] **`axle.semanticHighlighting.enable` is declared and read by nothing.**
      `editors/vscode/package.json` contributes the setting and the extension
      README says disabling it falls back to the TextMate grammar; no file under
      `editors/vscode/src` reads it. Either wire it (drop the semantic-token
      capability on the client) or remove the setting and its README row.
      - **Where** `editors/vscode/src/extension.ts`, `editors/vscode/package.json`
      - **Size** S.

- [ ] **Marketplace icon.** No `icon` key is set in `package.json`, and no icon
      file is bundled under `editors/vscode/media/`. The package is published without one.
      - **Where** `editors/vscode/package.json`, `editors/vscode/media/`
      - **Docs** `docs/internal/lsp/vscode-extension.md`
      - **What blocks** an icon asset to be designed.
      - **Guard** a packaging check that fails when `icon` is absent.
      - **Size** S.

- [ ] **Smoke-test harness** (`@vscode/test-electron`). Validation is manual
      (Extension Development Host, F5). No test-electron dependency appears in
      `package.json`. > **To reconfirm:** the dev dependency list before adding one.
      - **Where** `editors/vscode/src/extension.ts`, `editors/vscode/package.json`
      - **Docs** `docs/internal/lsp/vscode-extension.md`
      - **What blocks** nothing; the harness is new.
      - **Guard** a test that activates the extension and starts the server.
      - **Size** M.

- [ ] **DAP / debug adapter.** No debugger is contributed. `package.json` has no
      `debuggers` section.
      - **Where** `editors/vscode/package.json`
      - **Docs** `docs/internal/lsp/vscode-extension.md`
      - **What blocks** source-level debugging needs debug information from
        codegen > **To reconfirm:** whether it is emitted today.
      - **Guard** a launch-and-break test once it exists.
      - **Size** L.

---

## Explicitly not planned

Recorded so they aren't re-proposed (see `capabilities.md` for the
rationale per method):

- `codeAction/resolve`, `inlayHint/resolve` — items ship fully populated;
  nothing to lazily resolve.
- **Formatting beyond the whole document.** `axle_lsp` advertises
  `document_formatting_provider` alone (`capabilities.rs`): `axle_fmt`
  reflows whole declarations, so `textDocument/rangeFormatting` and
  `onTypeFormatting` have no partial unit to serve, and
  `textDocument/willSave` / `willSaveWaitUntil` are not wired — the formatter
  runs on demand through `textDocument/formatting`. Re-opening any of
  them starts from a range-scoped entry point in `axle_fmt`.
- `workspace/didChangeConfiguration` / `configuration` — client settings
  are applied via VS Code middleware filters; the server holds no state.
- `workspace/executeCommand`, `workspace/applyEdit` (server-initiated) —
  no custom commands; rename returns a `WorkspaceEdit` the client applies.
- `linkedEditingRange`, `moniker`, `inlineValue` — out of scope / low
  priority.

---

## Invariants to preserve

- **`Document.last_good_analysis`** survives error states so code actions
  and name-level completion (`completion::names_analysis`) keep working
  while the user types invalid code. Do not key them off the latest
  analysis only. Position-sensitive handlers (hover, goto, signature
  help) read only the current report — they return empty mid-edit rather
  than resolve against stale bytes.
- **Panic-safe handlers** — every tower-lsp entry point catches panics in
  the work function (`with_doc` → `AssertUnwindSafe` + `catch_unwind`) so
  one bad file doesn't kill the server.
- **Tracing → stderr, never stdout** — stdout is reserved for the LSP
  protocol frames.
- **The LSP is a transcoder.** No sema logic lives in `axle_lsp`; every
  type / scope / overload / ownership / exception decision originates in
  `axle_sema`. Analysis runs under `AnalyzeOptions::for_lsp(stdlib())`
  (`inline_trivial` off, `require_main` off) so handlers see expressions
  as written — removing the toggle breaks hover on inlined identifiers.
- **The semantic-token legend is a wire contract.** Re-ordering or
  removing indices 0-14 is breaking; new types append to the end.
- **A corrupt stdlib metadata blob degrades to an empty table**, never a
  server panic.
