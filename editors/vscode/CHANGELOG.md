# Changelog

All notable changes to the Axle VS Code extension.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/);
the extension follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.2.0] — unreleased

The feature list below reflects what actually ships against the current
language and `axle-lsp`.

### Added

- **Full LSP surface** (server-side; the generic LSP client surfaces
  these automatically): hover, completion (context-aware after `.`,
  `::`, `use`, `:`, `new`), diagnostics, go-to-definition /
  -declaration / -type-definition / -implementation, find-references,
  document highlight, rename (with `prepareRename`), document & workspace
  symbols, signature help, inlay hints, folding ranges, selection ranges,
  code actions, and call hierarchy.
- **Precise semantic highlighting** — the full 15 token types
  (variable, parameter, function, method, property, type, typeParameter,
  string, number, keyword, class, interface, enum, enumMember, namespace)
  × 6 modifiers (declaration, definition, readonly, static, async,
  abstract). The legend advertises exactly the set the server emits —
  generic parameters (`fn id<T>` / `class Box<T>`) now colour as
  `typeParameter`. Every type is mapped to a TextMate scope via
  `contributes.semanticTokenScopes` (so any theme colours it through its
  own rules), with a curated Dark+ / Light+ default palette in
  `configurationDefaults`.
- **Coherent colour scheme** — a TypeScript-flavoured palette with
  Rust-leaning choices: types / classes / enums / traits in teal
  (interfaces and generic parameters italic), functions and methods in
  yellow, variables / properties / parameters in the editor's light blue
  (`#9CDCFE`), constants and enum members in a distinct constant blue
  (`#4FC1FF`) rather than the keyword colour, and the fallback TextMate
  grammar aligned so the look is stable whether or not semantic tokens are
  live.
- **Document formatting** — full-document `textDocument/formatting` backed
  by the `axle_fmt` crate, configurable per project through the `axle.toml`
  `[fmt]` table (line width, indent, brace placement, trailing comma,
  blank-line cap). The same engine ships as the `axle fmt` CLI command.
- **Context-aware snippets**, served by the language server's completion
  so they only appear in the right positions (never polluting member
  `.` / scope `::` / type contexts).
- **Get-started walkthrough** (`contributes.walkthroughs`): install the
  server, open a file, navigate/refactor, work across a project.
- **Task providers** under the `axle` task type — `build`, `run`,
  `check`, `bench`, `profile`. Ctrl+Shift+B runs `axle build ${file}`.
- **Status-bar indicator** of language-server state (starting / running /
  stopped); click opens the log, or restarts the server when stopped.
- **Client settings**: `axle.server.{path,extraArgs,env}`,
  `axle.trace.server`, `axle.inlayHints.{enable,typeAnnotations,parameterNames}`,
  `axle.semanticHighlighting.enable`, `axle.completion.snippets`,
  `axle.tasks.enable`, `axle.statusBar.enable`, `axle.codeLens.enable`.
- **Full rename** — rename now covers methods, fields, and types
  (class / struct / interface / enum) in addition to locals, parameters,
  and functions. A type rename rewrites the declaration, every
  `new T()` / `T { … }` / `x as T` / `x is T` / `T::Variant`, and every
  `: T` annotation; keyword names and stdlib / generated symbols are
  refused.
- **Generative code actions** — fill a call's missing arguments from the
  callee's parameter names, generate a field-initialising constructor for
  a class / struct, and stub an interface's unimplemented methods.
- **Command-palette + context-menu commands**: `Axle: Rename Symbol`,
  `Axle: Find References`, `Axle: Format Document`, and
  `Axle: Toggle Code Lens` (delegating to the editor / LSP actions); the
  first three also appear on the `.axle` editor context menu.
- **Workspace server auto-discovery** — with `axle.server.path` at its
  default, the extension now prefers a `target/release/axle-lsp` (then
  `target/debug/axle-lsp`) build in the workspace over a `PATH` lookup,
  so a stale system install no longer shadows the freshly built server.
  An explicit `axle.server.path` still overrides discovery.
- **Server staleness warning** — when the running server is an older
  `major.minor` than the extension, the status bar shows a `$(warning)`
  state and a one-time notification offers **Rebuild & Restart**
  (`cargo build -p axle_lsp --release`, then restart). The startup-failure
  dialog now also offers **Use workspace build** / **Rebuild** when the
  binary is not found.
- **Editor defaults for `[axle]`** — parameter hints, suggestions on
  trigger characters, inlay hints on, and snippets sorted to the bottom
  of completion lists.

### Fixed

- **Identifiers no longer render white in multi-file projects.** A local
  binding's semantic token used to cover its entire `let` statement,
  overlapping (and whitening) every identifier on the line; it is now
  anchored on the binding name. Cross-module constants and stdlib static
  calls (`Math::sin`) colour correctly.
- **Hover shows source spellings, not internal symbols.** Hovering a
  stdlib symbol now reads `fn sin(x: f64) : f64` instead of the
  FFI-mangled `__axle_stdlib_math_Math_sin(arg0: f64)` — the source name
  and real parameter names are carried through.
- **Grammar accuracy.** The SIMD rule now matches the parser's full set
  (`<i8|i16|i32|i64|f32|f64>x<2|4|8|16|32|64>`); the annotation list is
  the real set (`@vectorize`, `@unroll`, `@noalias`, `@link_name`); the
  negated type test `!is` is highlighted. The reserved-word set is now
  aligned with the lexer `KEYWORDS` source of truth: the receiver keyword
  `self` is highlighted (was mis-set to `this`), and the non-reserved
  words `abstract` / `extends` / `implements` are no longer coloured as
  keywords (inheritance and trait conformance are written with `:`).
- **Project-aware analysis**: `use crate::…` resolves across sibling
  modules; goto / references / `workspace/symbol` cross project files;
  saving refreshes cross-file diagnostics.
- **Correct positions on non-ASCII lines** (UTF-16 columns).
- Function-call colouring covers only the callee (`f("hi")` paints `f`);
  struct-literal colouring paints only the type identifier.
- Hover type spelling matches compiler diagnostics exactly (`Point*`,
  `Array<T>`, `null`) via the shared type renderer.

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
