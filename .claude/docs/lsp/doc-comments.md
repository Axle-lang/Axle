# Doc comments — source-recovery pipeline

Both documentation syntaxes are **recovered from source**, not carried on
the HIR. `/** … */` blocks are dropped by the lexer (treated as ordinary
block comments); `///` runs survive only as
`axle_lexer::Token::DocComment` tokens the parser doesn't attach to
declarations. So any consumer that wants to surface documentation — the
LSP on hover / completion, the API-reference generator — must **re-read
the raw source** and recover both forms. Two shared primitives do the
recovery; two consumers bind the recovered blocks to declarations on each
side of the compile boundary (user code vs shipped stdlib).

## The shared primitives — `axle_lexer::doc_scan`

Two light scanners track string / char / line-comment state (so a `/*`
inside a `"…"`, or a `///` inside a string, is not mistaken for doc) and
return blocks in source order:

- `scan_doc_blocks(source) -> Vec<DocBlock>` — every `/** … */` block.
- `scan_line_doc_blocks(source) -> Vec<DocBlock>` — every maximal run of
  consecutive `///` lines, collapsed into one block (`///` and one
  following space stripped per line).

```rust
pub struct DocBlock {
    pub start: usize,   // byte offset of the opening `/`
    pub end: usize,     // byte offset just past the block's last text
    pub lines: Vec<String>,  // framing-stripped lines
}
```

Plain `/* */`, the empty `/**/`, normal `//` comments, and prose-less
blocks are dropped. The `lines` are ready to feed a
`@param` / `@return` / `@throws` tag parser.
**Binding rule** (shared by both consumers): a block attaches to the
declaration that immediately follows it when the gap between them holds
only whitespace, annotations (`@link_name(…)`), and modifier keywords —
a `{`, `}`, `;`, or another `*/` means the block belongs to something
else.

## Consumer 1 — the open document (user code), live

`axle_lsp::doc_comments::DocComments` scans the open document source and,
per request, binds a block to the hovered / completed declaration by byte
adjacency:

- `DocComments::scan(source)` → all blocks of both kinds (`/** … */`
  and `///` runs), merged and sorted by start offset.
- `markdown_for(source, decl_start)` → Markdown for the declaration
  starting at byte `decl_start` (a `HirFunction` / field / type span),
  or `None`. `lines_for` picks the closest preceding block whose gap
  `gap_attaches`.

`hover.rs` calls `markdown_for(source, span.start())` and appends the
result after a `---` separator below the type signature. The scan is
cached on the `Document` (`doc.doc_comments()` — recomputed per edit,
not per request). User-doc binding is **hover-only**; completion items
carry stdlib docs from the metadata (`completion::doc_markup`), not a
user-source re-scan. No sema involvement — it is a pure source scan
keyed by the HIR span sema already produced.

## Consumer 2 — the shipped stdlib, build-time

The stdlib is compiled to a metadata blob; doc comments would be lost
the same way. `axle_stdlib`'s `build_modules/doc_index.rs` recovers them
at **build time**: it re-reads each module's `.axle` source, runs
`scan_doc_blocks` + `tokenize` to track class bodies, and binds each
block to its declaration — keying a method's doc by `(class, method)`.
The first block in a file is the module header and is not bound. The raw
doc text (description + `@tag` lines, `\n`-joined) is stored on the
metadata exports:

| `StdlibMetadata` export | Doc field(s) |
|---|---|
| `HirFunctionExport` | `doc: Option<String>` |
| `HirTypeExport` | `doc: Option<String>` |
| `HirClassExport` | `doc: Option<String>` + `method_docs: Vec<Option<String>>` (index-aligned with `methods`) |

`method_docs` is keyed by position, so a method's doc lives at the same
index as its name in `methods`. The `doc` fields carry `#[serde(default)]`,
so a blob that predates them (or any additive field) still decodes with
`None`. The blob's `schema_version` is the hard gate: every metadata
shape change bumps `CURRENT_SCHEMA_VERSION`
(`axle_hir::stdlib_metadata::types`) in lock-step, and
`StdlibMetadata::decode_checked` rejects any blob whose version does not
match the running compiler's — surfaced as a "reinstall / rebuild the
stdlib" error rather than a bincode panic.

At LSP request time, `doc_comments::render_doc_text(raw)` turns the
stored raw text back into hover / completion Markdown — the same renderer
`DocComments` uses for live source, so stdlib and user docs render
identically.

## Gotcha — method export naming

A function export name is bare (`println`) for a free function but
mangled `Class.method` for a method; `ModuleDocs::for_function` splits on
the first `.` to route the lookup to `by_method` vs `by_name`. A consumer
that forgets the mangling will silently find no doc for methods.

## See also

- [`capabilities.md`](capabilities.md) — `textDocument/hover` surfaces
  the doc comment after a `---` separator
- [`completion.md`](completion.md) — completion items carry the rendered
  doc as `documentation`
- `crates/1-frontend/axle_lexer/src/doc_scan.rs` — the shared recovery primitive
- `crates/5-stdlib/axle_stdlib/build_modules/doc_index.rs` — build-time stdlib
  binding
- `crates/6-tools/axle_doc/README.md` — the standalone API-reference generator,
  the other `scan_doc_blocks` consumer (renders HTML apidoc)
