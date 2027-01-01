# LSP — JetBrains plugin

**What it is.** The JetBrains client in `editors/jetbrains/`.

**Why it matters.** It adds the file type, the fallback colouring, the settings and the run configurations that the protocol does not carry.

**How to use it.** Read the architecture, then the section for the feature you change.

The plugin is a thin client over LSP4IJ, the Red Hat language-client library that runs in every IDE of the IntelliJ platform, Community editions included. It starts `axle-lsp` over stdio and adds what the protocol cannot express.

## Architecture

```text
IDE
  │
  ├─ plugin.xml            file type, highlighter, commenter, brace matcher,
  │                        settings page, run configuration, LSP4IJ server + mapping
  │
  ├─ lexer/                fallback lexer: colour before / without the server
  ├─ lsp/                  AxleLanguageServerFactory ── stdio ──► axle-lsp
  │      │                 AxleServerLocator   setting > target/release|debug > PATH
  │      └─ client features   semantic colours, inlay hints, code lens, snippets
  ├─ run/                  axle <subcommand> <target> as a run configuration
  └─ actions/              Tools | Axle: new project, toolchain status / install
```

## What each half owns

| Concern | Owner |
|---|---|
| Diagnostics, completion, hover, navigation, rename, code actions, formatting, hierarchies | the server, through LSP4IJ |
| Colour before the server answers | `lexer/AxleLexer.kt` |
| Colour of a semantic token | `lsp/AxleSemanticColors.kt`, from the server's legend to the keys of `AxleColors` |
| Switches the server cannot see (inlay hints, code lens, snippets) | client features in `lsp/AxleLanguageServer.kt` |
| Which `axle-lsp` / `axle` runs | `lsp/AxleServerLocator.kt`: `axle` is the file beside the server when one exists, else found on `PATH` |
| Server path, extra arguments, extra environment, the three switches | `settings/AxleSettings.kt` |
| `///` continuation, comments, brace matching | `editing/` |
| Tools menu: new project, toolchain status and install | `actions/AxleActions.kt` |
| `axle build`, `run`, `check`, `fmt`, `bench`, `profile` | `run/AxleRunConfiguration.kt` |

## Keeping the copies true

Two tables are written by hand and held against the compiler by
`editors/jetbrains/src/test/kotlin/dev/axle/jetbrains/AxleParityTest.kt`: the keyword set (against
the `keywords` and `primitive_types` rows of `crates/1-frontend/axle_lexer/src/token.rs`) and the
subcommand set (against the `Commands` enum of `crates/6-tools/axle_cli/src/cli_args.rs`).

A keyword or subcommand added to the compiler reddens the plugin build until the plugin follows.

## One palette for both editors

The schemes `colorSchemes/AxleDark.xml` and `colorSchemes/AxleLight.xml` are written from `editors/palette.json`, as the VS Code themes are. Change a colour there, run `node tools/scripts/editor-colors.mjs`, and never edit the XML. The table and what it decides are in [`vscode-extension.md`](vscode-extension.md#the-palette).

```text
 AxleLexer ──► AxleSyntaxHighlighter ──┐
   before the server answers           ├──► AxleColors ──► scheme (AXLE_TYPE, AXLE_FIELD, …)
 axle-lsp ──► AxleSemanticColors ──────┘     one key per role
```

**Both ways of painting go through the same keys** (`AxleColors` in `lexer/AxleSyntaxHighlighter.kt`), so a word keeps its colour when the server answers.

The fallback lexer reads the role of a name off the characters around it, by the rules of [`semantic-tokens.md`](semantic-tokens.md#the-role-of-a-name) that need nothing else: `a::` is a module, `.a` a field, `a(` a function, `A::B` a variant, `UPPER_CASE` a constant. It opens the code of a `${…}` and the tags of a documentation comment. What it cannot tell is painted as a variable: a field at its declaration, and a label in a struct literal.

The schemes are attached to the Darcula and Default schemes, so a theme that derives from them shows the same colours.

`AxleColorParityTest.kt` holds the schemes, the themes, the keys of the lexer and the ones of the semantic tokens against the palette, and refuses an underline. `AxleLexerTest.kt` restarts the lexer on every token, which is what the IDE does after an edit.

## Differences from the VS Code extension

| VS Code | JetBrains |
|---|---|
| status-bar badge, restart and log commands | LSP4IJ's Language Servers tool window |
| separate switches for type and parameter-name hints | one switch for inlay hints: the client cannot tell the two kinds apart |
| tasks | run configurations, produced from a `.axle` file or an `axle.toml` |
| `axle.tasks.enable`, `axle.statusBar.enable` | none |

## See also

- [`vscode-extension.md`](vscode-extension.md) — the reference client this plugin mirrors.
- [`capabilities.md`](capabilities.md) — what the server answers, method by method.

## Limits

- The server registers type hierarchy and the `.axle` file watchers dynamically in `initialized`; the plugin relies on LSP4IJ honouring dynamic registration.
- There is no debugger: no debug adapter exists.
- Block-comment continuation on Enter is left to the platform; only `///` is continued by the plugin.
