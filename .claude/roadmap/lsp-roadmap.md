# LSP Roadmap — `axle_lsp`

Reference spec: `.claude/docs/specs/12-TOOLING-LSP.md`.
Depends on the HIR pipeline being reliable — see [`remaining.md`](remaining.md).

---

## Foundation audit

### What the spec doc says vs. current reality

| Spec claim | Actual state | Delta |
|---|---|---|
| Uses `axle_safety` crate | Crate is `axle_memory` | Rename import |
| `TypedProgram { program, call_graph, field_resolution, ownership_map, hir }` | `TypedProgram { program, hir }` (D-04 done) | Simplify struct usage |
| `stdlib_decls: Vec<axle_ast::Declaration>` hardcoded at startup | Should use `axle_stdlib::STDLIB_METADATA` + `analyze_with_stdlib` | See L.1 |
| `SourceMap::locate` missing | Already exists in `axle_common::source` (1-based `line`, `column`) | Wrap to 0-based |

### Existing foundations (ready to use)

- **`SourceMap::locate(source_id, byte_offset) → Option<Location>`** in
  `crates/axle_common/src/source.rs`. Returns `Location { path, line: u32, column: u32 }`
  (1-based). LSP needs 0-based: `Position { line: loc.line - 1, character: loc.column - 1 }`.

- **`axle_stdlib::STDLIB_METADATA`** (`include_bytes!` of `stdlib_meta.bin`).
  Deserialized via `bincode::deserialize::<StdlibMetadata>(...)`. Contains every exported
  function, class, and type — the only correct dynamic source for stdlib completion.

- **`axle_sema::analyze_with_stdlib(program, StdlibMetadata) → Result<TypedProgram, Vec<SemanticError>>`**
  already wires up stdlib names. The LSP must call this, not `analyze()`.

- **HIR node spans**: every `HirExpr`/`HirStmt` carries a `Span { source: SourceId, start: u32, end: u32 }`.
  After L.PRE.3, a `SpanIndex` maps byte ranges to HIR nodes for go-to-definition / hover.

---

## Prerequisites (must land before `axle_lsp` is written)

### L.PRE.1 — HIR builder error propagation 🔴 **BLOCKING**

Defined in `remaining.md` §Priority 1. Until this lands, any HIR build failure
silently produces `hir: None` and the LSP will show "internal error" instead of the
real diagnostic.

**One commit** (`axle_sema/src/analyzer.rs`). See `remaining.md` for the exact fix.

### L.PRE.2 — `SourceMap::span_to_lsp_range` helper

**File**: `crates/axle_common/src/source.rs`

```rust
/// Convert an Axle `Span` to an LSP `lsp_types::Range` (0-based lines and characters).
/// Returns `None` if either endpoint is out of bounds.
pub fn span_to_lsp_range(&self, span: &Span) -> Option<lsp_types::Range> {
    let start = self.locate(span.source, span.start)?;
    let end   = self.locate(span.source, span.end)?;
    Some(lsp_types::Range {
        start: lsp_types::Position {
            line:      start.line.saturating_sub(1),
            character: start.column.saturating_sub(1),
        },
        end: lsp_types::Position {
            line:      end.line.saturating_sub(1),
            character: end.column.saturating_sub(1),
        },
    })
}
```

Add `lsp_types` as an optional (feature-gated) dependency in `axle_common/Cargo.toml`
or expose raw `(line, col)` pairs and let `axle_lsp` build the `lsp_types::Position`.
Either is fine — pick the one with fewer cross-crate deps.

One commit. No behaviour change, pure addition.

### L.PRE.3 — `SpanIndex` builder in `axle_sema`

After analysis succeeds, build a reverse map from `(SourceId, byte_offset)` to
an `HirNodeRef` enum so the LSP can answer "what is at cursor position X?".

**File**: `crates/axle_sema/src/span_index.rs` (new)

```rust
pub enum HirNodeRef {
    Expr(/* index into HirProgram.exprs or the expr itself */),
    Stmt(/* ... */),
    Function(FunctionId),
    Class(TypeId),
    Param { fn_id: FunctionId, index: usize },
}

/// Immutable reverse index: (SourceId, byte_offset) → HirNodeRef.
/// Built once after `analyze_with_stdlib` succeeds.
pub struct SpanIndex {
    // BTreeMap for efficient range queries (predecessor search).
    inner: std::collections::BTreeMap<(SourceId, u32), HirNodeRef>,
}

impl SpanIndex {
    pub fn build(hir: &HirProgram) -> Self { ... }
    /// Return the innermost node whose span contains `offset`.
    pub fn lookup(&self, source: SourceId, offset: u32) -> Option<&HirNodeRef> { ... }
}
```

Attach to `TypedProgram` or keep separate in `axle_lsp` — either works.
One commit (no public API change outside `axle_sema`).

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
use axle_sema::StdlibMetadata;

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
    match axle_sema::analyze_with_stdlib(program, stdlib().clone()) {
        Ok(typed)  => AnalysisResult::Ok(typed),
        Err(errs)  => AnalysisResult::SemanticErrors(errs),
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

| Phase | Blocker | What it delivers |
|---|---|---|
| **L.PRE.1** | — | HIR builder errors bubble up; LSP won't show `"TypedProgram without hir"` |
| **L.PRE.2** | L.PRE.1 | `span_to_lsp_range` in `axle_common` |
| **L.PRE.3** | L.PRE.1 | `SpanIndex` built after analysis |
| **L.0** | L.PRE.1–3 | `axle_lsp` crate compiles; `initialize` + empty diagnostics |
| **L.1** | L.0 | Dynamic stdlib via `StdlibMetadata`; stdlib completion + hover |
| **L.2** | L.1 | Diagnostics, go-to-def, hover on user code |
| **L.3** | L.2 | Completion (user code + stdlib), find refs, rename |
| **L.4** | L.3 | Signature help, code actions, formatter (blocked on `axle_fmt`) |

---

## Files to create / modify

| Path | Change |
|---|---|
| `crates/axle_lsp/` | New crate (L.0) |
| `crates/axle_common/src/source.rs` | `span_to_lsp_range` helper (L.PRE.2) |
| `crates/axle_sema/src/span_index.rs` | New `SpanIndex` type (L.PRE.3) |
| `crates/axle_sema/src/analyzer.rs` | Propagate HIR errors (L.PRE.1) |
| `Cargo.toml` | Add `axle_lsp` to `[workspace.members]` |

---

## Spec doc corrections (for future spec update)

These claims in `12-TOOLING-LSP.md` are now wrong:

| Spec | Correct |
|---|---|
| `use axle_safety` | `use axle_memory` |
| `TypedProgram { call_graph, field_resolution, ownership_map, hir, program }` | `TypedProgram { program, hir }` |
| `stdlib_decls: Vec<axle_ast::Declaration>` loaded at startup | Use `axle_stdlib::STDLIB_METADATA` + `bincode::deserialize` + `analyze_with_stdlib` |
| `SourceMap::locate` described as missing | Already implemented in `axle_common::source` |
