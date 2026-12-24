# LSP — Language Server Protocol

**What it is.** The `axle_lsp` crate, the language server behind editor features. **Why it matters.** Hover, go-to-definition, completion and diagnostics in an editor are answered by the same compiler a build uses, so they cannot disagree with the build. **How to use it.** Find the feature in [`capabilities.md`](capabilities.md), then read the page that owns its handler.

The `axle_lsp` crate is an L4 handler that runs the same lex → parse →
sema sequence as the CLI and translates the resulting HIR into LSP
wire types. It does **no** sema logic of its own — every type, scope,
overload, ownership, exception decision originates in `axle_sema`. The
LSP is a transcoder.

## Public surface

```rust
pub struct AxleLanguageServer { /* ... */ }

impl AxleLanguageServer {
    pub fn new(client: tower_lsp::Client) -> Self;
}

impl tower_lsp::LanguageServer for AxleLanguageServer { /* ... */ }
```

Binary: `axle-lsp` (`crates/6-tools/axle_lsp/src/bin/axle-lsp.rs`). Speaks
stdio JSON-RPC via `tower-lsp`. Editors launch the binary; the
extension in `editors/vscode/` is the reference client.

## Navigation

- [`capabilities.md`](capabilities.md) — full LSP method matrix with
  per-method status (implemented / partial / planned / not planned).
- [`semantic-tokens.md`](semantic-tokens.md) — token legend, span
  selection rules, theme integration.
- [`completion.md`](completion.md) — context detection + per-context
  dispatch (member, scoped, import, type position, bare).
- [`identifier-spans.md`](identifier-spans.md) — the HIR
  `callee_span` / `name_span` / `HirTypeDef.span` contract sema
  guarantees and the LSP consumes.
- [`doc-comments.md`](doc-comments.md) — `/** … */` recovery: the shared
  `axle_lexer::doc_scan` primitive, build-time stdlib doc indexing (doc
  fields on the metadata exports, `schema_version`-gated), and hover /
  completion surfacing.
- [`hover.md`](hover.md) — expression + declaration hover, the shared
  signature render, and the memory-behaviour block.
- [`lints.md`](lints.md) — LSP-side editor lints (unused binding,
  unused-`mut`) and their quick fixes.
- [`project-model.md`](project-model.md) — multi-file projects via
  `axle_project` (manifest, import graph, per-file model).
- [`vscode-extension.md`](vscode-extension.md) — what the bundled
  `editors/vscode/` extension contributes on top of the protocol.
- [`jetbrains-extension.md`](jetbrains-extension.md) — the
  `editors/jetbrains/` plugin for the IntelliJ platform IDEs, built on LSP4IJ.

## Pipeline integration

```
keystroke → didChange → AnalysisReport
                          │
                          ├─ source_map  : SourceMap (1 file = 1 SourceId)
                          ├─ lex_errors  : Vec<LexError>
                          ├─ parse_errors: Vec<ParseError>
                          ├─ semantic_errors: Vec<SemanticError>
                          └─ analysis    : Option<{ hir, span_index }>
```

The pipeline **recovers** at every stage: `tokenize_recovering` /
`parse_recovering` / `analyze_recovering` keep the valid tokens,
declarations, and lowered HIR around a lex / parse / type error, so
`analysis` carries a (partial) HIR even when the file does not
compile.

Each stage's errors travel in their own vector
(`lex_errors` / `parse_errors` / `semantic_errors`) for diagnostics,
independent of the HIR — so IDE features (hover, goto, completion,
semantic tokens) keep working mid-edit instead of blanking the moment a
keystroke breaks the parse.

`AnalysisReport` is stashed on the
per-document `Document` so handlers query the cache instead of
re-running sema per request.

Both producers populate `analysis` unconditionally (`analyze_once` and
`analyze_project` in `session/analysis.rs`), including on recovering lowering; a
document with no analysis at all carries `Document::report == None`, not an
`AnalysisReport` whose `analysis` is `None`. The `Option` survives for the
brief window before the first analysis lands at `didOpen`, when every
handler reports "no info".

A second slot, `last_good_analysis`, retains the most recent analysis whose
byte offsets were valid (lex and parse both clean). Which slot a query may read
is named once by a two-method door on `Document`, so a handler reads the policy
rather than folding `report` and `last_good_analysis` itself:

- `Document::current_analysis()` returns the current report's `analysis`
  together with the report carrying its source map and source id. Every query
  that maps a byte offset to a node — hover, goto-definition, references,
  rename, the scope of locals — reads this policy: the HIR's spans address the
  live rope. It is `None` only before the first analysis lands, and the caller
  then reports "no info" rather than resolving an offset against a stale HIR.
- `Document::name_analyses()` returns the current analysis followed by the
  last-good one, each labelled `Current` / `LastGood`. A query that resolves a
  symbol by **name** — completion labels, code-action typo matches,
  signature-help callee resolution — reads this policy, so a name the current
  report dropped still resolves, *including* across a full-document
  replacement (which clears `report` and leaves `last_good_analysis` in place
  until the next analysis lands). The ordered list lets signature help try the
  current HIR first and the snapshot second.

No offset-derived query reads `last_good_analysis`: a stale HIR's spans do not
address the edited rope.

Hover has a third door, `Document::before_the_edit`, for the moment between a
keystroke and the analysis of it. It gives back the document as it was analysed,
and where the word under the cursor sat in it. It refuses when the edit touches
that word. An answer that *writes* (a rename, a quick fix) must wait for the
current analysis instead.

Recovering lowering is what keeps the offset-derived queries alive mid-edit: the
recovered HIR answers for the parts that survived, and only a node recovery
dropped returns empty.

## Sema configuration

Every document is analysed with `AnalyzeOptions::for_lsp(stdlib())`
(`session/analysis.rs`, `options_for`), the single source of truth for the preset.
It is defined in `crates/2-sema/axle_sema/src/api.rs` as
`with_stdlib(meta)` with `HirDestination::Editor`, `TrivialInlining::Disabled` and `EntryPoint::Optional`.

A document inside the stdlib crate this server was built from
(`axle_stdlib::STDLIB_SOURCE_DIR`) is analysed with
`AnalyzeOptions::for_lsp_stdlib(stdlib())` instead — the same preset with
`is_stdlib_module` on — so it is held to what the stdlib build holds it to:
the stdlib's annotation vocabulary (`@wait`), `__`-prefixed names, implicit
exception classes.

`analysis::options_for` is the one place the choice is
made, and `@` completion asks the same options for the annotation names it
proposes. An installed server has no such tree on disk, and every document is
then a program.

The stdlib metadata is deserialised once (via
`StdlibMetadata::decode_checked`, which verifies the blob's
`schema_version` against `CURRENT_SCHEMA_VERSION`) and borrowed per
analysis. A corrupt blob *or* a stale schema degrades to an empty table
(logged, `stdlib_load_failed()` flag set, surfaced once to the client)
instead of panicking the server.

Disabling trivial inlining makes
`driver/orchestrate.rs` choose `PipelineConfig::for_lsp()`
(defined in `hir_passes/config.rs`), which turns off every transform in
`SPAN_REWRITING`, the ones that reshape the HIR. `EntryPoint::Optional` lets an in-progress
buffer with no entry point still analyse.

The LSP must see expressions as
the user wrote them so hover, signature help, and goto-def land on real
source spans rather than a folded constant or an inlined body.

See [`../sema/pipeline/config.md`](../sema/pipeline/config.md) for
the full per-pass justification.

Analysis is **project-aware**: the active file's import closure
(sibling modules resolved like the compiler — `crate::a::b` →
`<root>/a/b.axle` — plus `axle.toml` path dependencies) is compiled as
one unit (`analysis::analyze_unit` over `axle_project`), so
`use crate::…` resolves, goto / references / `workspace/symbol` cross
files, and `use crate::…::|` completion lists local modules. Every open file is
read from its buffer, saved or not; the others are read from disk.

## Server architecture

`server/server.rs` owns the `tower_lsp::LanguageServer` impl and the
document store; `server/capabilities.rs` declares the advertised capability
set in one place.

### When an analysis runs

An analysis covers a whole project. It costs far more than any request, in time
and in memory, so three rules bound how many run and how many are kept.

**One analysis serves every open file it covers.** Its program and its source map
are shared: two files of one project hold two handles on the same `Analysis`.

**A notification only files a request.** The server handles a few messages at
once, so a handler that waited for an analysis would hold a place a hover needs.
`server/reanalysis.rs` owns the workers, and `server/backlog.rs` decides what they
do next, without a clock or a thread of its own:

| Request | Filed by | Starts |
|---|---|---|
| edited | `didChange` | once the typing pauses, before anything else |
| refreshed | `didOpen`, `didSave`, a watched file changed on disk | when nothing runs, since the running analysis may answer it |

An analysis answers the requests made before it read the buffers, and no later
one. A save with ten files open therefore reads the project once.

**A late result is dropped.** `Document::install` is the one door into a document.
It refuses a report that describes another version of the text, or one that read
the files before the report in place. What it replaces is handed back and dropped
once the document is unlocked, because freeing a program is long.

A document whose URI is not a `file:` path (an
untitled buffer) is analysed alone, never against a project: a relative path made
from the URI would resolve against the server's working directory.

Formatting (`formatting/`) follows the same discipline: the handler copies a
snapshot out of the document store, formats on a blocking thread with no lock
held, and fails the request with `ContentModified` if the document moved on.

## What's planned (not implemented)

The items the server does not provide are listed, with where each would plug
in, under the limits section at the end of this page.

## Layer

L4. Depends on L0–L3 (`axle_common`, `axle_diagnostics`, `axle_ast`,
`axle_lexer`, `axle_parser`, `axle_hir_core`, `axle_hir`, `axle_sema_facts`, `axle_sema`, `axle_project`,
`axle_fmt` for `textDocument/formatting`, `axle_stdlib`, and
`axle_stdlib_drift`, which compares the embedded stdlib with its sources at
startup).
The `axle_ast` dep is the merged multi-file `Program` built in
`analyze_project`; `axle_project` (L3) is the shared module resolver,
also used by `axle_cli`. No direct dep on `axle_codegen`; it does depend on
`axle_runtime` for `RUNTIME_METADATA`.

## See also

- [`../sema/README.md`](../sema/README.md) — the layer the LSP
  drives
- [`../sema/pipeline/config.md`](../sema/pipeline/config.md) —
  `for_lsp()` preset
- [`../sema/lowering/ast-to-hir-contract.md`](../sema/lowering/ast-to-hir-contract.md)
  — guarantees the LSP relies on (notably identifier spans)
- `crates/6-tools/axle_lsp/README.md` — module map
- `editors/vscode/README.md` — reference client

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Incremental, memoised re-analysis (a Salsa-style layer) | Not built. Each re-analysis runs the full pipeline on a rope snapshot, so its cost grows with the project unit. | `session/analysis.rs` and the workers in `server/reanalysis.rs`. |
| `textDocument/semanticTokens/full/delta` | Not built. The full token vector is always sent. | `semantic_tokens/`. |

