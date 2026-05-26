# Axle for VS Code

Language support for the [Axle programming language](https://gitlab.com/axle-lang/axle).

## Features

The extension is a thin client around the `axle-lsp` language server,
plus a TextMate grammar for syntax highlighting when the server
isn't running.

- Syntax highlighting (keywords, types, primitives, SIMD shapes,
  annotations, strings, numbers, doc comments)
- Diagnostics with hint lines
- Hover info (types + signatures)
- Go to definition + find references
- Rename (locals, parameters, user functions)
- Document + workspace symbols
- Semantic tokens (semantic highlighting on top of the grammar)
- Inlay hints (inferred types, parameter names)
- Signature help on calls
- Code actions (quick fixes)
- Snippets for `fn main`, `class`, `try / catch`, `defer`, `spawn`,
  `synchronized`, `@vectorize` / `@unroll`, `native fn`, …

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

## Commands

| Command | Effect |
|---|---|
| `Axle: Restart Language Server` | Stops + restarts `axle-lsp`. Useful after editing settings or upgrading the binary. |
| `Axle: Show Language Server Log` | Reveals the output channel where stderr and LSP traces land. |

## Known limitations

The language server is pre-1.0. Some surfaces work partially:

- **Non-ASCII source files**: positions may drift on files with
  non-ASCII characters before the cursor (UTF-16 ↔ byte offset
  fix in progress).
- **`prepareRename`**: VS Code may show "rename not available" on
  valid targets; click "Rename Symbol" anyway and it usually works.
- **Completion**: not yet context-aware after `.` / `::`. Expect
  more proposals than necessary until contextual filtering lands.
- **Semantic tokens**: `f(a, b)` may be coloured across the
  parentheses + arguments, not just the function name.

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
