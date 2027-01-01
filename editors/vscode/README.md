# Axle for VS Code

Language support for the [Axle programming language](https://github.com/Axle-lang/axle).

## Features

The extension is a thin client around the `axle-lsp` language server,
plus a TextMate grammar for syntax highlighting when the server
isn't running.

- **Precise semantic highlighting** — distinct colours for classes,
  structs, traits, enums, enum members, namespaces, functions, methods,
  properties, parameters, locals, keywords, and two themes made for the
  language (Axle Dark, Axle Light). Highlighting is token-
  scoped: `print("hi")` colours only `print`, not the parens or the
  string argument.
- **Context-aware completion** — after `.`, `::`, `use std::`, `:`
  (type position), and `new`, only the relevant items are proposed
  (members, enum variants, stdlib paths, types, classes). Snippets
  for `fn`, `class`, `for`, `if`, `match`, `let` are surfaced in
  bare-identifier contexts.
- **Diagnostics** with hint lines.
- **Hover** with rendered types and signatures (spelled exactly as the
  compiler's diagnostics).
- **Navigation** — go to definition, type definition, and
  implementations; find references; document highlight.
- **Rename** for locals, parameters, functions, methods, fields, and
  types (class / struct / interface / enum) — **across every project
  file** the symbol appears in. Renaming a type rewrites its declaration,
  every `new T()` / `T { … }` / `x as T` / `x is T` / `T::Variant`, and
  every `: T` annotation; keyword names and stdlib / generated symbols are
  refused.
- **Folding** of blocks and **expand-selection** by syntax.
- **Project-aware analysis** — `use crate::…` resolves across sibling
  modules and `axle.toml` dependencies, so navigation, completion, and
  workspace symbols span the whole project.
- **Document + workspace symbols** (outline view, Ctrl+T).
- **Inlay hints** for inferred types and parameter names. Each
  category can be toggled independently.
- **Signature help** on calls.
- **Code actions** — quick fixes for the most common diagnostics
  (auto-import, typo replacement) plus generative refactors: fill a
  call's missing arguments, generate a constructor for a class / struct,
  and implement an interface's missing methods.
- **Formatting** — full-document `textDocument/formatting`, backed by the
  `axle_fmt` crate. Configurable per project via `[fmt]` in `axle.toml`.
- **Tasks**: `axle build`, `axle run`, `axle check`, `axle bench`
  are exposed as VS Code tasks — hit Ctrl+Shift+B or "Tasks: Run
  Task".
- **Status bar** item showing the language-server state (starting /
  running / stopped). Click to open the log or restart the server.
- **Snippets** for `fn main`, `class`, `try / catch`, `defer`,
  `spawn`/`await`, `synchronized`, `@vectorize` / `@unroll`,
  `extern "C" fn`, generic class/fn, struct literal, lambda, multi-arm
  match, doc comments, and more.

## Requirements

You need the `axle-lsp` binary on your `PATH`. Two ways to get it:

### Pre-built binary (recommended)

`axle-lsp` ships alongside `axle` in the official Debian/Ubuntu
apt repository and Docker image:

```bash
sudo install -m 0755 -d /etc/apt/keyrings
curl -fsSL https://apt.axle-lang.dev/key.asc \
    | sudo gpg --dearmor -o /etc/apt/keyrings/axle.gpg
echo "deb [signed-by=/etc/apt/keyrings/axle.gpg arch=amd64] https://apt.axle-lang.dev stable main" \
    | sudo tee /etc/apt/sources.list.d/axle.list
sudo apt update
sudo apt install axle
which axle-lsp
```

See the [install guide](https://github.com/Axle-lang/axle/blob/main/docs/public/install.md)
for macOS / Windows / Docker instructions.

### Build from source

```bash
git clone https://github.com/Axle-lang/axle.git
cd axle
cargo build --release -p axle_lsp --bin axle-lsp
# Point the extension at the just-built binary:
#   "axle.server.path": "${workspaceFolder}/target/release/axle-lsp"
```

## Language server discovery

With `axle.server.path` left at its default (`axle-lsp`), the extension
resolves the binary in this order:

1. A workspace build — `<workspaceFolder>/target/release/axle-lsp`, then
   `<workspaceFolder>/target/debug/axle-lsp` (the `.exe` variants on
   Windows), across every open workspace folder. The first one found
   wins. This keeps a freshly built server from being shadowed by a
   stale system install on `PATH`.
2. Otherwise `axle-lsp` on `PATH`.

To override discovery, set `axle.server.path` to an explicit path —
absolute, relative, `~/…`, or `${workspaceFolder}/…`; an explicit value
always takes precedence. The resolved binary (and how it was found) is
logged to the "Axle Language Server" output channel.

If the running server is an older `major.minor` than the extension, the
status-bar item turns into a `$(warning) Axle` warning and a one-time
notification offers **Rebuild & Restart**, which runs
`cargo build -p axle_lsp --release` and restarts the server. You can also
rebuild manually:

```bash
cargo build --release -p axle_lsp --bin axle-lsp
```

## Settings

| Setting | Default | Effect |
|---|---|---|
| `axle.server.path` | `axle-lsp` | Path to the language-server binary. At its default it auto-discovers a `target/{release,debug}` workspace build, else falls back to `PATH` (see [Language server discovery](#language-server-discovery)). Accepts `~`, `${workspaceFolder}`, a bare name, or an explicit path. |
| `axle.server.extraArgs` | `[]` | Extra arguments passed to `axle-lsp`. |
| `axle.server.env` | `{}` | Extra env vars (e.g. `{ "RUST_LOG": "axle_lsp=debug" }`). |
| `axle.trace.server` | `off` | LSP trace level: `off` / `messages` / `verbose`. Output goes to the "Axle Language Server" channel. |
| `axle.inlayHints.enable` | `true` | Master switch for all inlay hints. |
| `axle.inlayHints.typeAnnotations` | `true` | Inferred-type hints on `let` bindings. |
| `axle.inlayHints.parameterNames` | `true` | Parameter-name hints at call sites. |
| `axle.semanticHighlighting.enable` | `true` | Declared, but the extension does not read it yet: changing it has no effect. |
| `axle.completion.snippets` | `true` | Include snippet items in completion proposals. |
| `axle.tasks.enable` | `true` | Register `axle build` / `axle run` / `axle check` / `axle bench` as tasks. |
| `axle.statusBar.enable` | `true` | Show the Axle status-bar item. |
| `axle.codeLens.enable` | `true` | Show the server's reference-count code lenses. `Axle: Toggle Code Lens` flips it. |

## Commands

| Command | Effect |
|---|---|
| `Axle: Restart Language Server` | Stops + restarts `axle-lsp`. Useful after editing settings or upgrading the binary. |
| `Axle: Show Language Server Log` | Reveals the output channel where stderr and LSP traces land. |
| `Axle: Rename Symbol` | Renames the symbol under the cursor across the project (delegates to the editor rename action). Also on the `.axle` editor context menu. |
| `Axle: Find References` | Opens the references view for the symbol under the cursor. Also on the `.axle` editor context menu. |
| `Axle: Format Document` | Formats the active `.axle` document via the server's formatter. Also on the `.axle` editor context menu. |
| `Axle: Toggle Code Lens` | Flips `axle.codeLens.enable` to show / hide the reference-count lenses. |

The `axle.codeLens.enable` setting (default `true`) controls whether the
server's reference-count code lenses are shown; the toggle command flips it
at runtime.

## Tasks

The extension contributes five tasks under the `axle` provider:

| Task | Command | Group |
|---|---|---|
| `axle: build` | `axle build ${file}` | Build (Ctrl+Shift+B default) |
| `axle: run` | `axle run ${file}` | Test |
| `axle: check` | `axle check ${file}` | — |
| `axle: bench` | `axle bench ${file}` | — |
| `axle: profile` | `axle profile ${file}` | — |

Open the command palette → "Tasks: Run Task" → pick one. When
`axle.server.path` is a path, the tasks run the `axle` binary beside it
(`axle-lsp` and `axle` ship together). At its default they run `axle`
from `PATH`; they do not use the workspace build the language server
finds (see Known limitations).

You can also write custom tasks in `tasks.json`:

```jsonc
{
  "type": "axle",
  "command": "build",
  "args": ["--release"],
  "file": "${workspaceFolder}/src/main.axle",
  "label": "axle: release build"
}
```

## Formatting

The extension formats Axle source through the language server's
`textDocument/formatting` handler (backed by the `axle_fmt` crate). The
same engine powers the `axle fmt` CLI command:

```bash
axle fmt              # format every .axle file under the current directory
axle fmt src/main.axle
axle fmt --check      # list unformatted files, exit non-zero if any (CI)
axle fmt --diff       # show what would change, write nothing
axle fmt --json       # one entry per file with its status, for editors and CI
```

Enable format-on-save for Axle files in `settings.json`:

```jsonc
"[axle]": {
  "editor.defaultFormatter": "axle-lang.axle-lang",
  "editor.formatOnSave": true
}
```

Formatter behaviour is configured per project with a `[fmt]` table in
`axle.toml`. Every key is optional and falls back to the default:

```toml
[fmt]
max_line_width    = 100    # wrap breakable constructs past this width
indent_width      = 4      # columns per indent level
use_tabs          = false  # indent with spaces (true = hard tabs)
brace_on_same_line = true  # `if (cond) {` on one line (false = brace on its own line)
trailing_comma    = true   # trailing comma on a broken array / struct-literal list
max_blank_lines   = 1      # cap on consecutive blank lines kept between items
```

## Color customization

The extension forces no colour on your theme: every token is mapped to
the scopes themes already colour, so any theme paints Axle. Two themes
made for the language ship with it. Pick **Axle Dark** or **Axle Light**
from `Preferences: Color Theme`. The JetBrains plugin has the same colours.

In both, one kind of thing has one colour wherever it is written: types,
functions, fields, variables, and what is fixed at compile time (constants,
enum variants, numbers). Traits are in italics. Nothing is underlined until
you hold `Ctrl` over a name to follow it. To override a colour
or a style, add to your `settings.json`:

```jsonc
"editor.semanticTokenColorCustomizations": {
  "rules": {
    // by token type
    "struct:axle":        { "foreground": "#FFD580", "bold": true },
    "interface:axle":     { "foreground": "#C9A0DC", "italic": true },
    "enumMember:axle":    { "foreground": "#FFB6C1" },
    // by modifier, on every token type
    "*.mutable:axle":     { "fontStyle": "underline" },
    "keyword.unsafe:axle": { "foreground": "#FF5555" },
    // by type and modifier together
    "variable.readonly:axle": { "foreground": "#4FC1FF" }
  }
}
```

Token types (suffix `:axle` scopes a rule to this language): `type`, `class`, `struct`, `interface`, `enum`, `enumMember`,
`typeParameter`, `builtinType`, `function`, `method`, `parameter`,
`variable`, `property`, `selfKeyword`, `boolean`, `nullLiteral`, `keyword`,
`decorator`, `string`, `number`. `builtinType` falls back to `type`, and
`selfKeyword`, `boolean` and `nullLiteral` fall back to `keyword`, so a theme
that styles only the standard types still colours them.

Modifiers: `declaration`, `definition`, `readonly`, `static`,
`abstract`, `mutable` (written after declaration), `async` and `defaultLibrary`
(reserved: the server emits neither), `controlFlow` (`if`, `match`, `for`, `return`, `try`,
`throw`, `await`, …, so `keyword.controlFlow:axle` targets them) and `unsafe`.

The same colours reach the file before the server answers, through the
TextMate grammar, which uses standard scopes (`keyword.control`,
`storage.type.struct`, `variable.language.self`, `support.type.primitive`,
`meta.decorator`, …) and so follows your theme too.

Document **outline** and **completion** icons show a trait with the
interface glyph: the LSP `SymbolKind` / `CompletionItemKind` enums are fixed
by the protocol and have no `trait` member.

## Status bar

A status-bar item in the bottom-left shows the language-server
state:

- `$(loading~spin) Axle` — starting.
- `$(check) Axle` — running; tooltip shows the server version.
- `$(warning) Axle` — running, but the server is an older `major.minor`
  than the extension; tooltip explains the mismatch. Rebuild or
  reinstall the server to clear it.
- `$(error) Axle` — stopped or crashed; click to restart.

The click action opens the output log when the server is healthy
and triggers a restart when it isn't.

## Known limitations

The language server is pre-1.0. Remaining gaps:

- **Rename scope**: cross-file rename covers locals, parameters,
  functions, methods, fields, and types. Type-annotation rewrites rely on
  the source convention that a type name is PascalCase and a binding name
  camelCase; a binding sharing a type's exact spelling in a scanned
  declaration region is a corner case that may be missed.
- **Incremental re-analysis**: each edit is debounced and re-runs the
  full pipeline (no Salsa layer yet) — comfortable up to a few kLOC.
- **Formatting fidelity**: comments are preserved at leading / standalone
  granularity (a comment is reattached ahead of the next item or
  statement); same-line trailing comments and `@vectorize` / `@unroll`
  loop decorators are not yet round-tripped.
- **Semantic-highlighting toggle**: `axle.semanticHighlighting.enable`
  is declared and not read by the extension yet.
- **Task binary**: tasks resolve `axle` from `PATH` at the default
  `axle.server.path`, not from the workspace build, and they do not expand
  `${workspaceFolder}` in `axle.server.path`.

Track progress on the
[issue tracker](https://github.com/Axle-lang/axle/issues).

## Building the extension locally

```bash
cd editors/vscode
npm install
npm run compile
# Hit F5 in VS Code with this folder open to launch a dev host.
```

Package as a `.vsix`:

```bash
npm run package
# Produces axle-lang.vsix in the current directory.
# Install via: code --install-extension axle-lang.vsix
```

## License

[AGPL-3.0-only](https://github.com/Axle-lang/axle/blob/main/LICENSE), the same as the parent repository.
