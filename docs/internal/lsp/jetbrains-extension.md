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
| Colour of a semantic token | `lsp/AxleSemanticColors.kt`, from the server's legend |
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

The VS Code themes (`editors/vscode/themes/`) are the palette, modelled on the Rust plugin of the JetBrains IDEs.

The palette assigns one colour per role:

- one colour for everything the language defines (keywords, control flow, `self`, `true`, `false`, `null`, escapes), a soft salmon in the dark scheme;
- yellow for functions and methods, plain text for variables and parameters;
- purple for fields, and for constants and enum members (italic, so a constant is told from a field);
- teal for types, primitive types included (italic for interfaces and type parameters);
- a second green for structs;
- pink for the words that say who owns a value or may write it (`own`, `mut`, `var`, `drop`);
- gold for decorators, red for `unsafe`;
- the usual green, blue and grey for strings, numbers and comments.

The dark values follow the Darcula editor scheme, the light values the default scheme. The IDE schemes `colorSchemes/AxleDark.xml` and `colorSchemes/AxleLight.xml` carry the same values for the plugin's colour keys, attached to the Darcula and Default schemes, so a theme that derives from them shows the same colours.

As in VS Code, a `mutable` binding is underlined, and an `abstract` class or method and a `static` function are italic.

`AxleColorParityTest.kt` binds every IDE key to the VS Code role it must equal and compares colour, italic and underline, so a colour changed on one side reddens the build until the other follows.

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
