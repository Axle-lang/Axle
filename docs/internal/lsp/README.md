# LSP — Language Server Protocol

**What.** `axle_lsp`, the language server behind editor features.
**Why.** Hover, go-to-definition, completion and diagnostics are answered by the
same compiler a build uses, so they cannot disagree with the build.
**How to read it.** Start from the question, or find the feature in
[`capabilities.md`](capabilities.md) and read the page that owns its handler.

The crate is an L4 handler: it runs the same lex → parse → sema sequence as the
CLI and translates the HIR into LSP wire types. **It does no sema logic of its
own**: every type, scope, overload, ownership and exception decision comes from
`axle_sema`. The LSP is a transcoder.

## Start from the question

| Question | Page |
|---|---|
| Is method `textDocument/…` supported? | [`capabilities.md`](capabilities.md) |
| How are tokens coloured? | [`semantic-tokens.md`](semantic-tokens.md) |
| What does completion propose where? | [`completion.md`](completion.md) |
| Which HIR spans does the server rely on (`callee_span`, `name_span`, `HirTypeDef.span`)? | [`identifier-spans.md`](identifier-spans.md) |
| How are `///` and `/** … */` comments recovered (`axle_lexer::doc_scan`)? | [`doc-comments.md`](doc-comments.md) |
| What does hover print? | [`hover.md`](hover.md) |
| Which warnings and quick fixes does the editor add (unused binding, a `var` never reassigned)? | [`lints.md`](lints.md) |
| How are multi-file projects analysed? | [`project-model.md`](project-model.md), [Analysis is project-aware](#analysis-is-project-aware) |
| What do the VS Code (`editors/vscode/`) and JetBrains (`editors/jetbrains/`, on LSP4IJ) clients add? | [`vscode-extension.md`](vscode-extension.md), [`jetbrains-extension.md`](jetbrains-extension.md) |
| Why did an analysis not run, or run late? | [When an analysis runs](#when-an-analysis-runs) |
| What does the server keep in memory? | [What an open file keeps](#what-an-open-file-keeps) |

## In the code

Paths are under `crates/6-tools/axle_lsp/src/`.

| Question | File | Entry point |
|---|---|---|
| LSP handlers and the document store | `server/server.rs` | `impl LanguageServer` |
| Advertised capabilities | `server/capabilities.rs` | |
| Which analysis runs next | `server/backlog.rs`, `server/reanalysis.rs` | `Backlog`, `Reanalysis` |
| Running an analysis | `session/analysis.rs` | `analyze_once`, `analyze_project`, `options_for` |
| Per-file state | `session/document.rs` | `Document` |
| Which open files keep their program | `server/retention.rs` | `to_release` |
| The tokens of a file, strings opened | `session/code_tokens.rs` | `code_tokens` |
| What a word of a `use` line names | `session/import_word.rs`, `session/use_path.rs` | |
| Where a function is declared | `navigation/declaration_heads.rs` | |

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

## Pipeline integration

```text
keystroke ──► didChange ──► AnalysisReport
                              ├─ source_map      : SourceMap (1 file = 1 SourceId)
                              ├─ lex_errors      : Vec<LexError>
                              ├─ parse_errors    : Vec<ParseError>
                              ├─ semantic_errors : Vec<SemanticError>
                              └─ analysis        : Option<{ hir, span_index }>
```

The pipeline **recovers** at every stage: `tokenize_recovering` /
`parse_recovering` / `analyze_recovering` keep the valid tokens,
declarations, and lowered HIR around a lex / parse / type error, so
`analysis` carries a (partial) HIR even when the file does not
compile.

- Each stage's errors travel in their own vector (`lex_errors`, `parse_errors`,
  `semantic_errors`), independent of the HIR. IDE features (hover, goto,
  completion, semantic tokens) keep working mid-edit.
- `AnalysisReport` is stashed on the per-document `Document`; handlers query the
  cache instead of re-running sema per request.

### Which analysis a query reads

Both producers (`analyze_once` and `analyze_project`) populate `analysis`
unconditionally, including on recovering lowering. A document with no analysis
carries `Document::report == None`, not a report whose `analysis` is `None`. The
`Option` covers the window before the first analysis lands at `didOpen`, when
every handler reports "no info".

A second slot, `last_good_analysis`, keeps the most recent analysis whose byte
offsets were valid (lex and parse both clean). A door on `Document` names which
slot a query may read, so no handler folds `report` and `last_good_analysis`
itself.

| Door | Reads | Used by | Why |
|---|---|---|---|
| `Document::current_analysis()` | the current report's `analysis`, with the report's source map and id | hover, goto-definition, references, rename, scope of locals | a query mapping a byte offset to a node: spans must address the live rope |
| `Document::name_analyses()` | current, then last-good, labelled `Current` / `LastGood` | completion labels, code-action typo matches, signature-help callee | a query resolving by **name**: a name the current report dropped still resolves |
| `Document::before_the_edit` | the document as analysed, and where the word sat | hover, between a keystroke and its analysis | refuses when the edit touches that word |

- **No offset-derived query reads `last_good_analysis`**: a stale HIR's spans do
  not address the edited rope.
- A full-document replacement clears `report` and leaves `last_good_analysis`
  until the next analysis lands, so name queries keep working.
- Signature help tries the current HIR first and the snapshot second.
- An answer that *writes* (a rename, a quick fix) waits for the current analysis.

Recovering lowering keeps the offset-derived queries alive mid-edit: the
recovered HIR answers for what survived, and only a node recovery dropped returns
empty.

## Sema configuration

Every document is analysed with `AnalyzeOptions::for_lsp(stdlib())`
(`session/analysis.rs`, `options_for`), the single source of truth for the preset.
It is defined in `crates/2-sema/axle_sema/src/api.rs` as
`with_stdlib(meta)` with `HirDestination::Editor`, `TrivialInlining::Disabled` and `EntryPoint::Optional`.

A document inside the stdlib crate this server was built from
(`axle_stdlib::STDLIB_SOURCE_DIR`) is analysed with
`AnalyzeOptions::for_lsp_stdlib(stdlib())`: the same preset with
`is_stdlib_module` on. It is held to what the stdlib build holds it to: the
stdlib's annotation vocabulary (`@wait`), `__`-prefixed names, implicit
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

| Option | Effect |
|---|---|
| `TrivialInlining::Disabled` | `driver/orchestrate.rs` picks `PipelineConfig::for_lsp()` (`hir_passes/config.rs`), which turns off every transform in `SPAN_REWRITING` |
| `EntryPoint::Optional` | an in-progress buffer with no entry point still analyses |

**The LSP sees expressions as the user wrote them**, so hover, signature help and
goto-definition land on real source spans rather than on a folded constant or an
inlined body. Per-pass justification:
[`../sema/pipeline/config.md`](../sema/pipeline/config.md).

### Analysis is project-aware

The active file's import closure is compiled as one unit
(`analysis::analyze_unit` over `axle_project`):

- sibling modules resolve like in the compiler (`crate::a::b` →
  `<root>/a/b.axle`), plus `axle.toml` path dependencies;
- so `use crate::…` resolves, goto, references and `workspace/symbol` cross files,
  and `use crate::…::|` completion lists local modules;
- every open file is read from its buffer, saved or not; the others from disk.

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

### What an open file keeps

A program is by far the largest thing the server holds. The files the entry of a
project reaches share one. A file it does not reach is a unit of its own, and that
unit holds the whole project again.

`server/retention.rs` therefore bounds how many programs the open files keep between
them (`KEPT_PROGRAMS`):

```text
 after each analysis
        │
        ▼
 open files, the one asked about last first
        │
        ├─ its programs fit in the bound ──► it keeps them
        └─ they do not ────────────────────► it gives them up
                                                 │
                     its errors and its colours stay; the next question
                     asked inside it files an analysis
```

Two programs that hold the same address are one. The first file keeps what it holds
whatever that is, since it is the one on screen.

What is derived from a program (call sites, known names, declaration index) is built
at the first question and freed with it.

**To measure**: `node tools/scripts/measure-lsp.mjs <axle-lsp> unreached` writes a
project, opens files its entry does not reach, edits one, and prints the memory and
the delays. Run it on two servers to compare them.

## What's planned (not implemented)

The items the server does not provide are listed, with where each would plug
in, under the limits section at the end of this page.

## Layer

L4. It depends on:

| Dependency | For |
|---|---|
| `axle_common`, `axle_diagnostics`, `axle_ast`, `axle_hir_core`, `axle_hir`, `axle_hir_exports` | vocabulary |
| `axle_lexer`, `axle_parser`, `axle_sema_facts`, `axle_sema` | the front end and sema |
| `axle_project` (L3) | the module resolver `axle_cli` also uses |
| `axle_fmt` | `textDocument/formatting` |
| `axle_stdlib`, `axle_runtime` | the embedded metadata (`RUNTIME_METADATA`) |
| `axle_stdlib_drift` | compares the embedded stdlib with its sources at startup |

The `axle_ast` dependency is the merged multi-file `Program` built in
`analyze_project`. There is no direct dependency on `axle_codegen`.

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

