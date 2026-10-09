# LSP Roadmap — `axle_lsp`

Docs: `.claude/docs/lsp/` — `README.md` (architecture), `capabilities.md`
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

This file is the **forward-looking** ledger: what is *not* yet done, in
priority order, each item scoped to the serving module. The shipped
surface lives in `capabilities.md` (the per-method matrix is the source
of truth for "what exists"); don't duplicate it here.

---

## P0 — Phase 5: Salsa incremental layer

The single largest remaining scope. The per-URI debounce plus
`spawn_blocking` hides most per-keystroke latency, but a file > ~1 kLOC
re-runs the **entire** pipeline on every change (`analysis::analyze_once`
is start-to-finish, no memoisation), and a `didSave` re-analyses every
open document in the project unit. True incremental re-analysis (re-lower
only the functions that changed) needs:

- [ ] **Stable `FunctionId`s across edits.** `HirProgram` already uses
      monotonic `FunctionId`, but a re-parse reassigns them. Salsa's
      interning + dependency tracking gives the cross-edit invariant
      "the same AST input ⇒ the same id".
- [ ] **Parse-tree diff.** Identify which function bodies actually
      changed so only their `HirFunction` slot is re-lowered while
      siblings stay untouched.
- [ ] **Selective re-lowering.** With a salsa-owned `HirProgram`, the
      analysis queries each function's "dirty" flag and skips the clean
      ones; the cached `Analysis` keeps the stale `HirFunction` values.
- [ ] **Salsa database wiring.** Introduce the database type, the query
      groups (parse, lower, analyse per function), and route
      `analyze_project` through it. Keep the non-salsa `analyze_once`
      path as the cold-start / fallback.
- [ ] **Cross-file invalidation.** A `didSave` on a sibling must
      invalidate only the queries that depend on the changed module, not
      re-analyse the whole unit (today's behaviour).

Acceptance: editing one function in a 5 kLOC file re-lowers one function,
not the file; `cargo test -p axle_lsp` stays green; `last_good_analysis`
fallback semantics preserved (see Invariants).

---

## P1 — Navigation completeness

The resolver covers locals, params, functions, methods, fields, and
types. Three gaps remain:

- [ ] **`await all futures` (the sugar spelling) resolves to `Await`, never
      to the nested `JoinCreate`.** Verified via
      `hover.rs::tests::test_hover_at_await_all_sugar_currently_resolves_to_await`.
      Root cause: `hir_builder::expr::dispatch::concurrency::await_all_expr`
      threads the sugar's own `expr.span` straight through to both the
      wrapping `Await` node *and* `calls::intrinsics::async_call::build_join_create`'s
      `JoinCreate` (plus its internal single-spread `ArrayConcat`) — all
      three end up with byte-for-byte identical spans.
      `SpanIndex::smallest_enclosing` breaks a same-span tie in favour of
      whichever node its DFS recorded first (`visit_expr` records the node
      itself before descending into children), which is always the
      outermost one — so `Await` permanently shadows `JoinCreate` for this
      spelling. Hover (and, transitively, goto / any future semantic-token
      emission keyed on the node) can never show "join of futures
      (Async::all)" for `let r = await all xs;`, only for the
      `Async::all(xs)` / `await Async::all(xs)` facade spellings (their
      call span is naturally narrower than the wrapping `await`, verified
      by the two passing sibling tests in the same file). **Not fixable in
      `axle_lsp` alone** — the span-index tie-break is generic
      infrastructure other constructs may legitimately rely on; the real
      fix is sema stamping `JoinCreate` (and its internal `ArrayConcat`)
      with a span scoped to `all futures` (excluding the leading `await`),
      distinguishing it from the wrapping `Await`. Escalate to
      `@arch` / `@dev`.
- [ ] **`definition` for lambda captures.** `goto.rs` resolves locals,
      params, calls, fields, struct literals, scoped paths, casts, `is`
      checks, and methods. A captured variable inside a lambda body does
      not yet resolve to its outer binding.
- [ ] **`documentHighlight` write-split for bare-local assignment.**
      `highlight.rs` reports a bare-local assignment as `READ` because
      `HirLValue` carries no source span. Stamp an lvalue span in sema so
      the write can be painted `WRITE`.

---

## P1 — Editing: rename + code actions

- [ ] **Code actions for `E0014` / `E0015` / `E0016`.** `code_actions.rs`
      fixes `E0002` (undefined variable: "did you mean" + stdlib
      auto-import) and the prefer-const lint. Undefined type (`E0014`),
      method-not-found (`E0015`), field-not-found (`E0016`) have no quick
      fix — add typo-suggestion + import fixes reading the structured
      `SemanticErrorData` payload.

---

## P2 — Highlighting + hints

- [ ] **`semanticTokens/full/delta`.** `semantic_tokens.rs` always sends
      the full vector. Add delta responses (advertise the delta option,
      keep a per-document previous-result id, diff the token arrays).
- [ ] **`NAMESPACE` token emission.** Token index 13 is published in the
      advertised legend but never emitted. Paint `use std::…` path
      segments — the module paths `documentLink` already makes clickable.
- [ ] **Inlay hints: lambda return types.** Annotate an inferred lambda
      return type.
- [ ] **Surfacer le tier d'allocation.** Le hover porte déjà un bloc
      mémoire (`memory.rs::render` — Ownership / Storage / Mutation / Slot),
      mais son étiquette de stockage vient du **type déclaré**
      (`ty.type_tier()`), pas du verdict stampé sur le nœud d'allocation
      (`HirAllocStrategy`, posé par `hir_analyses::alloc_routing`). La phase 1
      — bloc « Allocation » sur un `new` / `malloc` / littéral de tableau, plus
      des inlay hints `: tier` — est spécifiée et applicable telle quelle dans
      [`../audit/design/tooling/LSP_MEMORY_HOVER_prepared.md`](../audit/design/tooling/LSP_MEMORY_HOVER_prepared.md).
- [ ] **CodeLens « empreinte d'allocation »** sur une fonction, et
      **modificateurs de tier sur les jetons sémantiques** — les deux items de
      phase 2 que rien d'autre ne porte. Le second coûte un changement de
      légende, donc casse les index de bits de modificateur (contrat de fil,
      cf. §Invariants).

---

## P2 — Text sync + workspace

- [ ] **Incremental `didChange` sync** (`TextDocumentSyncKind::INCREMENTAL`).
      Sync kind is `FULL` today — the rope is rebuilt from the whole text
      on each change. Apply ranged edits to the rope instead. Pairs
      naturally with the salsa work (P0) since both reduce per-keystroke
      cost.
- [ ] **Persistent `workspace/symbol` index.** `workspace_symbols.rs`
      substring-matches only across **open** project units (200-result
      cap); a file belonging to no open project is invisible. Build a
      persistent on-disk-or-memory symbol index so closed files are
      searchable.
- [ ] **`$/progress` reporting** for long cold-start analyses of large
      projects (until salsa makes them cheap).

---

## P3 — VS Code extension polish

The extension is shipped and `.vsix`-packageable (`editors/vscode/`):
LSP client, TextMate grammar, 15-type semantic-token theming, inlay-hint
/ completion middleware toggles, four task providers, status bar,
get-started walkthrough. Remaining:

- [ ] **Marketplace icon** (`icon.png`) — not bundled; published without
      one.
- [ ] **Smoke-test harness** (`@vscode/test-electron`) — validation is
      manual (Extension Development Host, F5) today.
- [ ] **DAP / debug adapter** — no debugger today.

---

## Trait / generics surface — deferred items

- **`HirType::Dyn` variant** (`dyn Trait` existential at the HIR level). Hover on
  a `dyn Printable` type annotation currently shows the inner trait name via
  `HirType::User`. A proper `HirType::Dyn(TypeId)` variant would let the LSP
  surface the `dyn` prefix and enable `dyn`-receiver member completion. Blocked
  on a sema change (new HIR type variant + substitution update); too invasive to
  add in the LSP alone. Track in sema roadmap.

- **Context-aware `type` keyword hover.** Hover on the `type` keyword inside
  `match type T { … }` shows the generic type-alias doc entry. The keyword handler
  has no HIR context to distinguish alias declaration from `match type`; fixing
  it requires passing the enclosing expression kind down to the keyword fallback.
  Deferred until the hover path carries per-token HIR context.

- **`HirType::TypeParam` arm in member completion.** `completion/members.rs`
  returns nothing for a receiver whose type is `TypeParam(n)` — the bound
  information (`T : Trait`) is not stored on `HirFunction.type_params` (names
  only). Offering the bound's methods requires new sema infrastructure: a
  per-TypeParam bound list stamped on the HIR. Deferred until sema tracks
  generic bounds in the type table.

- **`when` / `impl` grammar keywords.** These contextual keywords are not in the
  Axle lexer's reserved-word list (`Token::When` / `Token::Impl` do not exist),
  so they cannot be added to `hover_keyword.rs` (the `keyword_docs_keys_lex` test
  would fail) or to a keyword-class TextMate pattern without mis-coloring user
  identifiers named `when` or `impl`. Deferred until the language finalises their
  reserved status.

- **`TypeParameter` semantic-token emission.** The legend now advertises
  `typeParameter` (index 14), but no site emits tokens with it — `HirFunction.type_params`
  carries names but no source spans for the `<T>` clause tokens. Emitting them
  requires sema to stamp a span per type-param declaration. Deferred until sema
  provides those spans.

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
