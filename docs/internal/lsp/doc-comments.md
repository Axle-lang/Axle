# Doc comments — source-recovery pipeline

**What it is.** How `/** … */` and `///` comments reach hover and completion, for user code and for the shipped stdlib. **Why it matters.** The stdlib docs are read at build time, so the editor shows them without parsing the stdlib at run time. **How to use it.** Read the shared primitive first, then the consumer that matches your case.

| Step | File | Entry point |
|---|---|---|
| Recover blocks from a source | `crates/1-frontend/axle_lexer/src/doc_scan.rs` | `scan_doc_blocks` |
| Bind and render for the open document | `crates/6-tools/axle_lsp/src/hover/doc_comments.rs` | `DocComments`, `render_doc_text` |
| Tag vocabulary | `crates/6-tools/axle_lsp/src/hover/doc_tags.rs` | `DOC_TAGS` |
| Bind for the shipped stdlib | `crates/5-stdlib/axle_stdlib/build_modules/doc_index.rs` | `doc_before`, `ModuleDocs` |

The lexer does not carry documentation to the HIR:

- A `/** … */` block is skipped as an ordinary block comment, so it never reaches the token stream.
- A `///` run survives as a `Token::DocComment` token, and the parser does not carry it onto declarations for the LSP.

So any consumer that wants to show documentation must **re-read the raw source** and recover the comment itself. The LSP does this for both forms. The API-reference generator reads `///` from the token stream and `/** … */` from the source.

## Request flow

```text
user code (open buffer)                       shipped stdlib (build time)
        │                                              │
        ▼                                              ▼
Document::doc_comments()                     build_modules/doc_index.rs
  DocComments::scan(source)                    scan_doc_blocks + tokenize
  (both forms, sorted by start)                bind each block to its decl
        │                                              │
        ▼                                              ▼
markdown_for(source, decl.start)           ModuleDocs → HirFunctionExport.doc,
  closest block whose gap attaches           HirClassExport.method_docs, …
        │                                              │
        ▼                                              ▼  (stored in stdlib_meta.bin)
hover: appended after a `---` rule       completion::resolve / doc_markup
                       └──── render_markdown / render_doc_text ────┘
                              the same renderer for both sources
```

## The shared primitive: `axle_lexer::scan_doc_blocks`

It returns the documentation of a source in source order. The comments are the ones the lexer itself met, so a `/**` or a `///` inside a string is never one of them, and a buffer with an error keeps the documentation around it.

| Form | One block is | Taken off each line |
|---|---|---|
| `CommentForm::Block` | one `/** … */` | the leading ` * ` |
| `CommentForm::Doc` | a run of `///` lines with nothing between them, not even a blank line | the `///` and one space |

```rust
pub struct DocBlock {
    pub form: CommentForm,   // Block or Doc
    pub start: usize,        // byte offset of the opening `/`
    pub end: usize,          // byte offset just past the block's last text
    pub lines: Vec<String>,  // framing-stripped lines
}
```

Dropped: plain `/* */`, the empty `/**/`, normal `//` comments, and any block with no prose. The `lines` feed a `@param` / `@return` / `@throws` tag parser.

The tag vocabulary is one table, `DOC_TAGS` in `crates/6-tools/axle_lsp/src/hover/doc_tags.rs`. Each row gives the tag's spelling, its usage line, its role in the rendered block (parameter, return, throws, informational) and whether `@` completion proposes it. `exception` is read as a `throws` alias and never proposed.

The renderer and the completion read it, so a tag one understands is a tag the other knows.

### The binding rule

A block binds to the declaration that follows it when the text between them (the **gap**) passes a test. The test is negative: the gap must **not** contain `{`, `}`, `;` or another `*/`. A gap holding one of these means the block documents something else.

Three consumers apply the rule, and they differ:

| Consumer | Gap test |
|---|---|
| LSP user docs, `gap_attaches` | The negative test above. |
| Stdlib build, `doc_before` | The same negative test. |
| API generator, `seed_block_doc` | Whitespace only: the gap must be blank. Annotations are handled separately by its walker. |

See [Limits](#limits--uncabled) for what this means for a gap that holds a keyword.

## Consumer 1 — the open document (user code), live

`axle_lsp::doc_comments::DocComments` scans the open document source and binds a block to the hovered declaration by byte adjacency:

- `DocComments::scan(source)` keeps the blocks of both forms, in source order.
- `markdown_for(source, decl_start)` returns the Markdown for the declaration starting at byte `decl_start` (a `HirFunction`, field or type span), or `None`. It uses `lines_for`, which picks the closest preceding block whose gap passes the binding rule.

`hover.rs` appends the result after a `---` separator, below the type signature.

`signature_help::callee_docs` reads the same scan for a callee declared in the open document. A declaration in another file of the unit is read from the `SourceMap` and scanned on demand (`DocCtx::doc_for_span`).

`Document::doc_comments()` caches the scan per edit, not per request.

User docs appear in hover and signature help, not in completion. Completion items carry stdlib docs from the metadata (`completion::doc_markup`), and user symbols in completion carry no documentation. The scan uses no sema data: it is a pure source scan, keyed by the span sema already produced.

## Consumer 2 — the shipped stdlib, build-time

The stdlib is compiled to a metadata blob, and the doc comments would be lost in that compilation. `axle_stdlib`'s `build_modules/doc_index.rs` recovers them **at build time**:

1. It re-reads each module's `.axle` source and runs `scan_doc_blocks` plus `tokenize`. The tokens let it track class bodies.
2. It binds each block to the declaration that follows it, by the binding rule above. A method's doc is keyed by `(class, method)`. A constructor's doc binds under the reserved `CTOR_KEY`, which backs the `new ClassName(` signature popup.
3. The first block in a file is the module header, and it is never bound.

The raw doc text (description plus `@tag` lines, joined with `\n`) is stored on the metadata exports:

| `StdlibMetadata` export | Doc field(s) |
|---|---|
| `HirFunctionExport` | `doc: Option<String>` |
| `HirTypeExport` | `doc: Option<String>` |
| `HirClassExport` | `doc: Option<String>`, `method_docs: Vec<Option<String>>` (index-aligned with `methods`), and `ctor_doc` |

`method_docs` is keyed by position, so a method's doc sits at the same index as its name in `methods`.

### The version gate

The blob's `schema_version` is the hard gate, and the encoding is positional, so a field's `#[serde(default)]` does not let an older blob decode. Every change to a metadata shape bumps `CURRENT_SCHEMA_VERSION` (defined in `axle_hir_exports::types`), and `StdlibMetadata::decode_checked` rejects any blob whose version differs from the running compiler's. The rejection is a typed `SchemaMismatch`, which a loader reports as a corrupt-binary, reinstall error. It is not a bincode panic.

At request time, `doc_comments::render_doc_text(raw)` turns the stored text back into Markdown. It is the same renderer `DocComments` uses for live source, so stdlib and user docs render alike.

## Gotcha — method export naming

A function export name is bare (`println`) for a free function, but mangled `Class.method` for a method. `ModuleDocs::for_function` splits the name on the first `.` to route the lookup to `by_method` or `by_name`. A consumer that forgets the mangling finds no doc for methods, and nothing reports the miss.

## See also

- [`capabilities.md`](capabilities.md): `textDocument/hover` surfaces the doc comment after a `---` separator.
- [`completion.md`](completion.md): completion items carry the rendered doc as `documentation`.
- [`hover.md`](hover.md): the hover payload the user doc is appended to.
- `crates/1-frontend/axle_lexer/src/doc_scan.rs`: the shared recovery primitive.
- `crates/5-stdlib/axle_stdlib/build_modules/doc_index.rs`: build-time stdlib binding.
- `crates/7-dev/axle_doc/README.md`: the standalone API-reference generator, the other consumer of `scan_doc_blocks`.
- [`../fmt/ast-trivia.md`](../fmt/ast-trivia.md) — how the formatter recovers the same comments from the source.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Gap test is negative only | The code accepts any gap that holds no `{`, `}`, `;` or `*/`. The "whitespace, annotations and modifiers" wording in the code comment is not enforced: a gap holding a keyword such as `let` is accepted. The API generator uses a stricter whitespace-only test. | `gap_attaches` in `crates/6-tools/axle_lsp/src/hover/doc_comments.rs`, `doc_before` in `build_modules/doc_index.rs`. |
| User symbols in completion carry no doc | `append_user_symbols` sets no `documentation`. Only stdlib items get docs. | `completion/scope.rs`, through `Document::doc_comments`. |
| Parser attachment of `///` | Not wired: the parser skips a leading `///` run (`skip_doc_comments`) and stores it on no declaration; the LSP re-reads the source instead. | `axle_parser`, if the AST ever needs to carry a doc. |

