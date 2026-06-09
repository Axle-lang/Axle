# Axle for VS Code

Language support for the [Axle programming language](https://gitlab.com/axle-lang/axle).

## Features

The extension is a thin client around the `axle-lsp` language server,
plus a TextMate grammar for syntax highlighting when the server
isn't running.

- **Precise semantic highlighting** — distinct colours for classes,
  interfaces, enums, enum members, namespaces, functions, methods,
  properties, parameters, locals, keywords. Highlighting is token-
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
- **Rename** for locals, parameters, and functions — **across every
  project file** the symbol appears in.
- **Folding** of blocks and **expand-selection** by syntax.
- **Project-aware analysis** — `use crate::…` resolves across sibling
  modules and `axle.toml` dependencies, so navigation, completion, and
  workspace symbols span the whole project.
- **Document + workspace symbols** (outline view, Ctrl+T).
- **Inlay hints** for inferred types and parameter names. Each
  category can be toggled independently.
- **Signature help** on calls.
- **Code actions** (quick fixes for the most common diagnostics).
- **Tasks**: `axle build`, `axle run`, `axle check`, `axle bench`
  are exposed as VS Code tasks — hit Ctrl+Shift+B or "Tasks: Run
  Task".
- **Status bar** item showing the language-server state (starting /
  running / stopped). Click to open the log or restart the server.
- **Snippets** for `fn main`, `class`, `try / catch`, `defer`,
  `spawn`/`await`, `synchronized`, `@vectorize` / `@unroll`,
  `native fn`, generic class/fn, struct literal, lambda, multi-arm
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

See the [install guide](https://gitlab.com/axle-lang/axle/-/blob/main/docs/src/install.md)
for macOS / Windows / Docker instructions.

### Build from source

```bash
git clone https://gitlab.com/axle-lang/axle.git
cd axle
cargo build --release -p axle_lsp --bin axle-lsp
# Point the extension at the just-built binary:
#   "axle.server.path": "${workspaceFolder}/target/release/axle-lsp"
```

## Settings

| Setting | Default | Effect |
|---|---|---|
| `axle.server.path` | `axle-lsp` | Path to the language-server binary. Accepts `~`, `${workspaceFolder}`, or a bare name (resolved via `PATH`). |
| `axle.server.extraArgs` | `[]` | Extra arguments passed to `axle-lsp`. |
| `axle.server.env` | `{}` | Extra env vars (e.g. `{ "RUST_LOG": "axle_lsp=debug" }`). |
| `axle.trace.server` | `off` | LSP trace level: `off` / `messages` / `verbose`. Output goes to the "Axle Language Server" channel. |
| `axle.inlayHints.enable` | `true` | Master switch for all inlay hints. |
| `axle.inlayHints.typeAnnotations` | `true` | Inferred-type hints on `let` bindings. |
| `axle.inlayHints.parameterNames` | `true` | Parameter-name hints at call sites. |
| `axle.semanticHighlighting.enable` | `true` | Use the server's semantic tokens. Disable to fall back to the TextMate grammar only. |
| `axle.completion.snippets` | `true` | Include snippet items in completion proposals. |
| `axle.tasks.enable` | `true` | Register `axle build` / `axle run` / `axle check` / `axle bench` as tasks. |
| `axle.statusBar.enable` | `true` | Show the Axle status-bar item. |

## Commands

| Command | Effect |
|---|---|
| `Axle: Restart Language Server` | Stops + restarts `axle-lsp`. Useful after editing settings or upgrading the binary. |
| `Axle: Show Language Server Log` | Reveals the output channel where stderr and LSP traces land. |

## Tasks

The extension contributes four tasks under the `axle` provider:

| Task | Command | Group |
|---|---|---|
| `axle: build` | `axle build ${file}` | Build (Ctrl+Shift+B default) |
| `axle: run` | `axle run ${file}` | Test |
| `axle: check` | `axle check ${file}` | — |
| `axle: bench` | `axle bench ${file}` | — |

Open the command palette → "Tasks: Run Task" → pick one. The `axle`
binary is resolved from the directory of `axle.server.path`
(`axle-lsp` and `axle` ship together), with a PATH fallback.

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

## Color customization

The extension contributes per-type defaults for the built-in Dark+ and
Light+ themes. To override (any theme), add to your `settings.json`:

```jsonc
"editor.semanticTokenColorCustomizations": {
  "rules": {
    "class:axle":      { "foreground": "#FFD580", "bold": true },
    "interface:axle":  { "foreground": "#C9A0DC", "italic": true },
    "enum:axle":       { "foreground": "#A8E6CF" },
    "enumMember:axle": { "foreground": "#FFB6C1" },
    "namespace:axle":  { "foreground": "#87CEEB" }
  }
}
```

Token types you can target (all suffixed by `:axle` to scope to this
language only): `namespace`, `class`, `interface`, `enum`,
`enumMember`, `type`, `function`, `method`, `parameter`, `variable`,
`property`, `keyword`, `string`, `number`.

## Status bar

A status-bar item in the bottom-left shows the language-server
state:

- `$(loading~spin) Axle` — starting.
- `$(check) Axle` — running; tooltip shows the server version.
- `$(error) Axle` — stopped or crashed; click to restart.

The click action opens the output log when the server is healthy
and triggers a restart when it isn't.

## Known limitations

The language server is pre-1.0. Remaining gaps:

- **Rename scope**: cross-file rename covers locals, parameters, and
  functions; method / field / type rename is not yet offered.
- **Incremental re-analysis**: each edit is debounced and re-runs the
  full pipeline (no Salsa layer yet) — comfortable up to a few kLOC.
- **Formatting**: `textDocument/formatting` awaits a dedicated
  `axle_fmt` crate.

Track progress on the
[issue tracker](https://gitlab.com/axle-lang/axle/-/issues).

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

[Same as the parent repository.](https://gitlab.com/axle-lang/axle/-/blob/main/LICENSE)
