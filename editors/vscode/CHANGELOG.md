# Changelog

All notable changes to the Axle VS Code extension.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/);
the extension follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.2.0] — unreleased

### Added

- **Get-started walkthrough** (`contributes.walkthroughs`): a four-step
  guide — install the server, open a file, navigate/refactor, work across
  a project — shown on the VS Code Welcome page.
- **New navigation/structure features** (server-side; the generic LSP
  client surfaces them automatically): go-to-type-definition,
  go-to-implementation, document highlight, folding ranges, and
  selection ranges.
- **Semantic token type mapping**: themes now colour classes,
  interfaces, enums, enum members, and namespaces distinctly via
  `contributes.semanticTokenScopes`. Per-type defaults shipped for
  the built-in Dark+ and Light+ themes.
- **Task providers**: `axle build`, `axle run`, `axle check`,
  `axle bench` are exposed under the `axle` task type. Ctrl+Shift+B
  runs `axle build ${file}` by default.
- **Status-bar indicator** showing language-server state
  (starting / running / stopped). Click opens the log; on
  stopped state, click restarts the server.
- **Client-side filter settings**:
  - `axle.inlayHints.enable`, `axle.inlayHints.typeAnnotations`,
    `axle.inlayHints.parameterNames`
  - `axle.semanticHighlighting.enable`
  - `axle.completion.snippets`
  - `axle.tasks.enable`, `axle.statusBar.enable`
- **Snippets**: `struct`, `slit` (struct literal), `lam` / `lamb`
  (lambdas), `matchm` (multi-arm match), `gfn` / `gclass` (generic
  function / class), `doc` (doc comment), `enum` (enum with three
  variants).

### Changed

- **TextMate grammar**: removed the hardcoded stdlib-class list
  (semantic tokens cover them now and the list went stale on every
  stdlib addition); added string interpolation (`${expr}`) and a
  scope for generic parameters; distinguish match arrow `=>` from
  return arrow `->`.
- **`package.json` metadata**: refreshed description, added
  `compiler` / `systems-programming` / `llvm` keywords.

### Fixed (server-side; surfaces here automatically)

- Function-call colouring no longer spills onto arguments
  (`f("hi")` paints only `f`). Requires `axle-lsp` ≥ 0.2.5 with
  the `callee_span` plumbing.
- Completion is now context-aware after `.`, `::`, `use`, `:`,
  and `new`.
- Struct-literal colouring paints only the type identifier, not
  the whole `Foo { x: 1 }`.
- **Project-aware analysis**: `use crate::…` to a sibling module no
  longer shows a false "undefined" error; goto-definition,
  find-references, and `workspace/symbol` now cross project files, and
  `use crate::…` completion lists the project's local modules. Saving a
  file refreshes cross-file diagnostics in the other open documents.
- **prepareRename** now offers a rename range + placeholder (the editor's
  rename box pre-fills the identifier), and **signature help** highlights
  the parameter under the cursor.
- **Correct positions on non-ASCII lines** (UTF-16 columns), so hover /
  goto / completion land on the right token past accented characters.
- Hover type spelling now matches compiler diagnostics exactly
  (`Point*`, `Array<T>`, `null`) — a deliberate alignment, not a
  regression, from routing hover through the shared type renderer.

## [0.1.0] — initial release

### Added

- Language registration for `*.axle` files.
- TextMate grammar with keywords, primitives, SIMD lane types,
  declarations (`fn` / `class` / `interface` / `enum`), control
  flow, exceptions, ownership keywords, annotations, doc comments.
- LSP client wiring to `axle-lsp` (stdio).
- Snippets for the common shapes (`fn main`, `class`,
  `try / catch`, `defer`, `spawn`/`await`, `synchronized`,
  `@vectorize`, `@unroll`, `native fn`, …).
- `axle.server.path` / `extraArgs` / `env` / `trace.server`
  settings.
- `Axle: Restart Language Server` and `Axle: Show Language Server
  Log` commands.
