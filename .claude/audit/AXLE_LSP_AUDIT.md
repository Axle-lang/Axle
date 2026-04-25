# axle_lsp — audit status

> **Status — 2026-04-25**: the three critical bugs (BUG-LSP-01,
> BUG-LSP-02, BUG-LSP-03) are closed. The §4 majeurs and §5 mineurs
> below are still open but non-blocking for production use.
> Salsa incremental layer (Phase 5 of the spec) lives under
> `.claude/roadmap/remaining.md#priority-2`.
>
> Document trimmed to the open-items list + per-bug landing map.
> Per-bug rationale lives in the git log.

## Crate shape

| Capability | File | Notes |
|---|---|---|
| Pipeline | `analysis.rs` | lex + parse + sema → `AnalysisReport` |
| Document state | `document.rs` | rope + cached report + `last_good_analysis` |
| Server | `server.rs` | tower-lsp dispatcher, `catch_unwind` per handler |
| hover | `hover.rs` | type + kind under cursor |
| goto-def | `goto.rs` | locals, params, fns, fields, types |
| docSymbols | `document_symbols.rs` | nested classes ⊃ methods |
| completion | `completion.rs` | keywords + stdlib + user; no `.`/`::` context |
| signatureHelp | `signature_help.rs` | enclosing call's signature |
| references | `references.rs` | HIR walk for `RefTarget` usages |
| rename / prepareRename | `rename.rs` | identifier validation + workspace edit |
| inlayHints | `inlay_hints.rs` | `: T` on `let` in visible range |
| semanticTokens | `semantic_tokens.rs` | classification of HIR exprs |
| codeActions | `code_actions.rs` | quick-fixes for E0002 via Levenshtein |
| workspaceSymbols | `workspace_symbols.rs` | substring search across open docs |

Architecture is sound — no refonte required. Issues below are local
fixes.

## Critical (3/3 closed)

| # | Item | Landed as |
|---|---|---|
| BUG-LSP-01 | `prepareRename` always `None` | `rename::prepare` walks `span_index`, runs `classify_cursor`, returns a `RangeWithPlaceholder` |
| BUG-LSP-02 | `signatureHelp` on method picks `methods.first()` | `signature_help::resolve_callee` indexes by `method.0` into the class's method list |
| BUG-LSP-03 | LSP positions in UTF-8 bytes | `axle_common::source::column_bytes_to_utf16` converts each `character` on `span_to_lsp_range` |

## Majeurs (open)

| # | Where | Issue |
|---|---|---|
| BUG-LSP-04 | `signature_help::active_param_index` | Returns `args.len() - 1` regardless of cursor — VSCode highlights the last parameter always. Fix: count args whose `span.end <= cursor`. |
| BUG-LSP-05 | `server::reanalyze` | No debounce — full pipeline per keystroke. OK at < 1 kLOC, painful past 5 kLOC. Salsa layer is the proper fix; a 50 ms debounce in the meantime is ~10 lines. |
| BUG-LSP-06 | `inlay_hints::build_hint::find('=')` | Matches the `=` inside `=>` in match arms — hint anchors at the wrong column. Fix: scan for `=` that isn't followed by `>`. |
| BUG-LSP-07 | `code_actions` for E0002 | Coupled to the exact wording of the error message — any reword of `undefined_variable` silently breaks the quick-fix. Fix: compare against `ErrorCode::E0002` instead of substring-matching the message. |
| BUG-LSP-08 | `workspace_symbols::MAX_RESULTS` | Applied per-document instead of globally — opening 10 files lets through 10 × MAX results. Fix: track total in the outer loop. |
| BUG-LSP-09 | `workspace_symbols::matches` | Plain substring (case-insensitive). VSCode users expect fuzzy matching (`fbn` matches `fooBarNew`). Add a Levenshtein or subsequence check. |

## Mineurs (open)

| # | Where | Issue |
|---|---|---|
| BUG-LSP-10 | `inlay_hints.rs:104` | `pos` computed and discarded via `let _ = pos;` — one of the two lines is dead. |
| BUG-LSP-11 | `goto::type_span` / `document_symbols::class_span` / `workspace_symbols::first_span` | Types have no primary span; goto-def on a class jumps to its first method. Add `span: Span` on `HirTypeDef::*` and populate at sema time. |
| BUG-LSP-12 | `references.rs:91-98` | Methods, fields, types not navigable via `findAllReferences`. Add `RefTarget::Method` / `Field` / `Type` variants. |
| BUG-LSP-13 | `completion.rs` | No in-scope locals; no `.` / `::` context awareness. Documented as L.3 baseline; ranks below the Salsa work. |
| BUG-LSP-14 | `document.rs` | Comment for `replace_all` says "ropey takes a Range" but the implementation passes a usize index — comment misleads. |
| BUG-LSP-15 | `server::reanalyze` | Theoretical DashMap race — two `didChange` for the same URI could interleave. The window is microseconds and the worst case is recomputing once; fix only if it shows up in practice. |
| BUG-LSP-16 | `semantic_tokens.rs` | Classification dispatch doesn't cover every `HirExprKind` variant — falls through to default for newer additions. Add the missing arms. |

## Reference

- Spec: `.claude/docs/specs/12-TOOLING-LSP.md`
- LSP roadmap: `.claude/roadmap/lsp-roadmap.md`
- Phase 5 (salsa incremental): `.claude/roadmap/remaining.md` Priority 2
