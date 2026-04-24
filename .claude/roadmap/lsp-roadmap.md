# LSP Roadmap — `axle_lsp`

Reference spec: `.claude/docs/specs/12-TOOLING-LSP.md`.
Depends on the HIR pipeline being reliable — see [`remaining.md`](remaining.md).

---

## Foundation audit

### What the spec doc says vs. current reality

| Spec claim | Actual state | Delta |
|---|---|---|
| Uses `axle_safety` crate | Crate was `axle_memory`; retired entirely (commit `b385bb0`) | Drop import |
| `TypedProgram { program, call_graph, field_resolution, ownership_map, hir }` | `HirProgram` direct (Phase M retirement of `TypedProgram`) | Consume `HirProgram` |
| `stdlib_decls: Vec<axle_ast::Declaration>` hardcoded at startup | Should use `axle_stdlib::STDLIB_METADATA` + `analyze_with_stdlib` | See L.1 |
| `SourceMap::locate` missing | Already exists in `axle_common::source` (1-based `line`, `column`) | Wrap to 0-based |

### Existing foundations (ready to use)

- **`SourceMap::locate(source_id, byte_offset) → Option<Location>`** in
  `crates/axle_common/src/source.rs`. Returns `Location { path, line: u32, column: u32 }`
  (1-based). LSP needs 0-based: `Position { line: loc.line - 1, character: loc.column - 1 }`.

- **`axle_stdlib::STDLIB_METADATA`** (`include_bytes!` of `stdlib_meta.bin`).
  Deserialized via `bincode::deserialize::<StdlibMetadata>(...)`. Contains every exported
  function, class, and type — the only correct dynamic source for stdlib completion.

- **`axle_sema::analyze_with_stdlib(program, StdlibMetadata) → Result<HirProgram, Vec<SemanticError>>`**
  already wires up stdlib names. The LSP must call this, not `analyze()`.

- **HIR node spans**: every `HirExpr`/`HirStmt` carries a `Span { source: SourceId, start: u32, end: u32 }`.
  After L.PRE.3, a `SpanIndex` maps byte ranges to HIR nodes for go-to-definition / hover.

---

## Prerequisites — ✅ ALL DONE

### L.PRE.1 — HIR builder error propagation ✅ DONE (`eefd6f1`)

Flipped to full propagation in Phase G.6.6. `analyze_inner` drops its
code-filter and returns every HIR builder error through `analyze()`'s
`Err` channel.

### L.PRE.2 — `SourceMap::span_to_lsp_range` helper ✅ DONE (`bc7e79a` + `ddbb484`)

Lives in `crates/axle_common/src/source.rs`. Exposes
`LspPosition` + `LspRange` as plain structs (0-based lines and
characters) — no `lsp_types` dep required in `axle_common`. The LSP
adapter converts `LspRange` → `lsp_types::Range` on the way out.

Signature:
```rust
pub fn span_to_lsp_range(&self, span: crate::Span) -> Option<LspRange>
```

**UTF-16 fix (`ddbb484`)** — `character` now counts UTF-16 code
units per LSP 3.17's default encoding, not UTF-8 bytes. Files with
multi-byte characters (accents, emoji, non-ASCII) no longer
mis-render diagnostics one column to the right per multi-byte char
in VS Code. Helper `column_bytes_to_utf16` re-walks the line slice
and sums `char::len_utf16()`. Regression test
`span_to_lsp_range_uses_utf16_characters` covers `é` on line 1.

### L.PRE.3 — `SpanIndex` builder in `axle_sema` ✅ DONE (`a01953a` + `2c2196f`)

Lives in `crates/axle_sema/src/span_index.rs`. Built via `HirVisit`,
records `(SourceId, byte_offset) → HirNodeId` for every `HirExpr`.
Anonymous spans skipped. Query:
```rust
pub fn smallest_enclosing(&self, source: SourceId, offset: u32) -> Option<HirNodeId>
```

Returns the innermost node whose span contains the cursor.
Statement nodes don't carry ids, so only expressions land in the map —
good enough for hover + go-to-def which always anchor on an expression.

**Output-sensitive fix (`7273bee` + `2c2196f`)** — the original
implementation scanned every entry with `start ≤ offset` then
tracked the tightest `(end - start)`, which is O(n) on a cursor
at end-of-file. The current implementation walks the
`BTreeMap::range(..=cursor)` in **reverse** so the outer
iteration visits decreasing `start`; within each same-start
bucket it picks the tightest `end` to pass the
enclosing-span tie-break. Typically visits O(1) entries,
O(depth) for deeply-nested scrutinees.

---

## L.0 — `axle_lsp` crate scaffold

**New crate**: `crates/axle_lsp/`

```toml
# crates/axle_lsp/Cargo.toml
[dependencies]
tower-lsp    = "0.20"
tokio        = { version = "1", features = ["full"] }
ropey        = "1"          # rope data structure for efficient edits
dashmap      = "6"          # concurrent HashMap for document state
lsp-types    = "0.95"
serde_json   = "1"
axle_common  = { path = "../axle_common" }
axle_sema    = { path = "../axle_sema" }
axle_stdlib  = { path = "../axle_stdlib" }
axle_parser  = { path = "../axle_parser" }
axle_hir     = { path = "../axle_hir" }
```

**Module tree**:
```
crates/axle_lsp/src/
├── lib.rs          re-exports + AxleLanguageServer struct
├── server.rs       tower-lsp LanguageServer impl (dispatch only)
├── document.rs     per-file rope + version + last-good HirProgram
├── analysis.rs     re-analysis loop (debounce + full pipeline)
├── diagnostics.rs  SemanticError → lsp_types::Diagnostic
├── hover.rs        SpanIndex lookup → markdown description
├── goto.rs         SpanIndex lookup → target Span → lsp_types::Location
├── completion.rs   cursor context → CompletionItem list
└── stdlib.rs       StdlibMetadata → completion + hover items (L.1)
```

**Deliverable**: an `axle-lsp` binary that responds to `initialize` and
`textDocument/didOpen` with an empty diagnostic list. All other handlers
return `Ok(None)`. CI green.

---

## L.1 — Stdlib integration (dynamic, not hardcoded)

**This is the critical correctness requirement** — the spec doc's
`stdlib_decls: Vec<axle_ast::Declaration>` approach is wrong.

### Correct pattern

```rust
// crates/axle_lsp/src/stdlib.rs

use axle_stdlib::STDLIB_METADATA;
use axle_hir::stdlib_metadata::StdlibMetadata;

static STDLIB: std::sync::OnceLock<StdlibMetadata> = std::sync::OnceLock::new();

pub fn stdlib() -> &'static StdlibMetadata {
    STDLIB.get_or_init(|| {
        bincode::deserialize::<StdlibMetadata>(STDLIB_METADATA)
            .expect("stdlib_meta.bin in axle_lsp is corrupted — reinstall")
    })
}
```

The `StdlibMetadata` contains every exported name, function signature,
and type — sufficient to:

1. **Populate completion items** without parsing any `.axle` stdlib source.
2. **Hover docs** — surface the function signature + doc string.
3. **Pass to `analyze_with_stdlib`** for correct type resolution.

```rust
// crates/axle_lsp/src/analysis.rs

pub fn reanalyze(source: &str, source_map: &mut SourceMap) -> AnalysisResult {
    let program = match axle_parser::parse(source) {
        Ok(p)  => p,
        Err(e) => return AnalysisResult::ParseError(e),
    };
    match axle_sema::analyze_with_stdlib(&program, stdlib().clone()) {
        Ok(hir)   => AnalysisResult::Ok(hir),
        Err(errs) => AnalysisResult::SemanticErrors(errs),
    }
}
```

**Never** load `.axle` source files or build an AST declaration list manually.
`StdlibMetadata` is the single source of truth.

### Completion items from StdlibMetadata

`StdlibMetadata` exports a map of `name → FunctionSignature`. Turn each into
a `CompletionItem { label, kind: Function, detail: signature_string, ... }`.
This gives stdlib completion for free, updating automatically when
`stdlib_meta.bin` is rebuilt.

---

## L.2 — P0 features (diagnostics, go-to-definition, hover)

### Diagnostics

`textDocument/publishDiagnostics` after every `didOpen` / `didChange` (debounced 150 ms).

```rust
// diagnostics.rs
fn semantic_error_to_diagnostic(
    e: &SemanticError,
    source_map: &SourceMap,
) -> Option<Diagnostic> {
    let range = source_map.span_to_lsp_range(&e.span)?;
    Some(Diagnostic {
        range,
        severity: Some(DiagnosticSeverity::ERROR),
        code: e.code.map(|c| NumberOrString::String(format!("E{:04}", c as u32))),
        message: e.message.clone(),
        ..Default::default()
    })
}
```

Even if `hir` is `None` (parse or sema error), `SemanticError` carries a `Span` —
diagnostics still work.

### Go-to-definition

`textDocument/definition`: cursor offset → `SpanIndex::lookup` → `HirNodeRef` →
definition `Span` → `lsp_types::Location`.

For stdlib symbols, look up in `StdlibMetadata` and return `None` (no source file to
navigate to) until stdlib sources are shipped alongside the binary.

### Hover

`textDocument/hover`: same `SpanIndex::lookup` → `HirNodeRef` → format type string as markdown.

For `HirNodeRef::Function(id)`, render:
```
fn name(param: Type, ...) : ReturnType
```
For `HirNodeRef::Param { fn_id, index }`, render the param name + type.

---

## L.3 — P1 features (completion, find references, rename)

### Completion

`textDocument/completion`:

1. Parse partial source (tolerant parser — see below).
2. If cursor is after `object.`, look up `object` type in HIR → field + method names.
3. If cursor is after `Namespace::`, look up enum/class in `StdlibMetadata` or HIR types.
4. Always include global stdlib completions from `stdlib()`.

**Tolerant parsing** (error recovery): the spec doc describes an `ErrorNode` AST variant.
This is a prerequisite for completion in partially-typed code. Until error recovery lands,
completion works only on syntactically-valid files.

### Find references

`textDocument/references`: walk all `SpanIndex` entries matching the same `FunctionId`
or `TypeId` as the cursor node. Return their spans as `lsp_types::Location` list.

### Rename

`textDocument/rename`: find references, then emit `WorkspaceEdit` replacing each span's
text. Only safe for user-defined names (never rename stdlib symbols).

---

## L.4 — P2 features (signature help, code actions, formatter, inlay hints)

### Signature help

`textDocument/signatureHelp`: cursor inside a function call argument list →
`SpanIndex` resolves the call → `FunctionId` → render parameters, highlight active one.

### Code actions

Quick-fix suggestions attached to diagnostics:
- `E0001` (undefined variable) → offer "declare `let x`"
- `E0015` (method not found) → offer "add method stub"

### Formatter

`textDocument/formatting`: pipe source through `axle_fmt` (a future crate, not in scope
for L.4 itself — block on it landing first).

### Inlay hints

`textDocument/inlayHint`: show inferred types on `let` bindings without explicit
annotation. Needs `HirProgram` to carry the resolved type per variable declaration.

---

## Error recovery (cross-cutting concern)

The spec doc proposes `ErrorNode` in the AST for tolerant parsing. This is a separate
effort from LSP feature gating. Until error recovery lands:

- Diagnostics work (sema always returns errors with spans even if partial).
- Hover / go-to-def work only on files that parse cleanly.
- Completion falls back to global stdlib list on parse failure.

Error recovery is **not a prerequisite for L.0–L.2** — it unlocks higher-quality L.3
completion only.

---

## Incremental re-analysis

For files > 1 000 lines, re-running the full pipeline on every keystroke is slow.
The debounce (150 ms) in `analysis.rs` handles most of this. True incremental
re-analysis (only re-lower changed functions) requires:

1. `HirProgram` to be indexable by `FunctionId` with stable IDs across edits.
2. A diff between old and new parse tree to identify which functions changed.
3. Selective re-lowering of changed functions only.

This is **out of scope for L.0–L.3**. The 150 ms debounce is sufficient for files
that compile in < 100 ms (most real-world Axle programs at this stage).

---

## Phase ledger

| Phase | Blocker | Status | What it delivers |
|---|---|---|---|
| **L.PRE.1** | — | ✅ `eefd6f1` | HIR builder errors bubble up |
| **L.PRE.2** | L.PRE.1 | ✅ `bc7e79a` | `span_to_lsp_range` in `axle_common` |
| **L.PRE.3** | L.PRE.1 | ✅ `a01953a` | `SpanIndex` built after analysis |
| **L.0** | L.PRE.1–3 | ✅ scaffolded | `axle_lsp` crate compiles; `initialize` + empty diagnostics on open/change; full analysis pipeline wired through `analyze_once` |
| **L.1** | L.0 | ✅ done | Real diagnostics (lex + parse + sema) rendered via `SourceMap::span_to_lsp_range`; stdlib completion items sourced from `StdlibMetadata` |
| **L.2** | L.1 | ✅ done | Hover (type + kind), goto-definition (locals, params, fns, methods, fields, types), document symbols (nested classes + top-level fns) |
| **L.3** | L.2 | ✅ done | Completion (keywords + stdlib + user), signature help, references, rename + prepareRename. Refs/rename walk the HIR per request — no `ReferenceIndex` yet; acceptable for files <1 kLOC |
| **L.4** | L.3 | ✅ done | Inlay hints, semantic tokens, code actions (quickfix for E0002), workspace symbols (fuzzy across all open docs). Formatter deferred pending `axle_fmt` crate. All handlers re-analyse per request — awaiting the salsa migration in spec §6-10 for incremental performance |

---

## Files to create / modify

| Path | Change | Status |
|---|---|---|
| `crates/axle_lsp/` | New crate (L.0) | ✅ scaffolded |
| `crates/axle_common/src/source.rs` | `span_to_lsp_range` helper (L.PRE.2) | ✅ done |
| `crates/axle_sema/src/span_index.rs` | New `SpanIndex` type (L.PRE.3) | ✅ done |
| `crates/axle_sema/src/analyzer.rs` | Propagate HIR errors (L.PRE.1) | ✅ done |
| `Cargo.toml` | Add `axle_lsp` to `[workspace.members]` | ✅ done |

---

## Spec doc corrections (for future spec update)

These claims in `12-TOOLING-LSP.md` are now wrong:

| Spec | Correct |
|---|---|
| `use axle_safety` / `use axle_memory` | Drop — no dedicated safety crate; HIR walkers live in `axle_sema` |
| `TypedProgram { call_graph, field_resolution, ownership_map, hir, program }` | `HirProgram` (single type returned from `axle_sema::analyze*`) |
| `stdlib_decls: Vec<axle_ast::Declaration>` loaded at startup | Use `axle_stdlib::STDLIB_METADATA` + `bincode::deserialize::<axle_hir::stdlib_metadata::StdlibMetadata>` + `analyze_with_stdlib` |
| `SourceMap::locate` described as missing | Already implemented in `axle_common::source` |
