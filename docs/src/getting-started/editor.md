# Editor support

Axle ships a language server (`axle-lsp`) and an official VS Code
extension. Together they give you syntax highlighting, type-aware
hover, goto-definition, find references, rename, contextual
completion, inline diagnostics, code actions, and one-click
`axle build` / `axle run` tasks.

Any editor that speaks the Language Server Protocol can drive
`axle-lsp` directly — VS Code is the one with the polished
client.

## VS Code

### Install

1. Install the `axle` compiler — see [Install the compiler](./install.md).
   The `axle-lsp` binary ships in the same package, next to `axle`.
2. Install the extension from the VS Code Marketplace (search for
   "Axle") or sideload a `.vsix` built from source.

Once both pieces are in place, opening any `.axle` file activates
the extension automatically. The status bar in the bottom-left
shows the server state:

| Badge | Meaning |
|---|---|
| `$(loading~spin) Axle` | The language server is starting. |
| `$(check) Axle` | Running — hover the badge for the version. |
| `$(error) Axle` | Stopped or crashed — click to restart. |

### What you get

| Feature | What it does |
|---|---|
| **Semantic highlighting** | Per-identifier colouring driven by the language server. In `Console.println("hi")` it colours the `Console` namespace and the `println` method, never the parens or the string argument. Classes, interfaces, enums, enum members and namespaces each get their own scope so the theme can colour them distinctly. |
| **Contextual completion** | After `.` you only see fields and methods of the receiver type. After `::` you see enum variants or module exports. After `use std::` you walk the stdlib path tree. In a type position (`let x : `, `fn f(x : `) you only see types — never statement keywords like `if` or `let`. |
| **Hover** | The expression's type plus a kind classification (`local binding`, `parameter`, `call — fn name`, `arithmetic expression`, …). |
| **Goto definition** | Lands on the declaration head — `class Foo`, `fn bar`, the original `let x = …` for a local, the `Variant` in an enum declaration. (Type targets land on the type's first member; aliases and member-less types aren't navigable yet.) |
| **Find references** | Locals, parameters, and free functions. |
| **Rename** | Locals, parameters, and free functions across the current file. |
| **Document outline** | Tree of every class, struct, interface, enum, and free function in the current file — navigable through `Outline:` view and `Ctrl+Shift+O`. |
| **Workspace symbols** | Substring search over currently-open files via `Ctrl+T`; a cross-file/workspace crawl with fuzzy ranking is planned. |
| **Inline diagnostics** | Lexing, parsing, and semantic errors with hint lines. Each error keeps its catalogue code (`E0014`, `E0511`, …) so you can cross-reference [Reading compiler errors](../errors/errors.md). |
| **Signature help** | The current call's parameter list, shown as you type the arguments. |
| **Code actions** | Quick-fix lightbulbs for the most common errors (e.g. "did you mean `printin`?" on `E0002`). |
| **Inlay hints** | Inferred types beside `let` bindings without an explicit type annotation. Toggle them off with `axle.inlayHints.enable` if you find them noisy. |
| **Snippets** | `fn main`, `class`, `try / catch`, `defer`, `spawn` / `await`, `@vectorize`, `native fn`, struct literal, multi-arm `match`, generic class / function, doc-comment template, … |
| **Tasks** | `axle: build`, `axle: run`, `axle: check`, `axle: bench` are surfaced under "Tasks: Run Task". `Ctrl+Shift+B` runs `axle build ${file}` by default. |

### Settings

All keys live under the `axle.*` prefix in your `settings.json`.

Server lifecycle (changes restart the server) :

| Setting | Default | Effect |
|---|---|---|
| `axle.server.path` | `axle-lsp` | Path to the binary. Accepts `~`, `${workspaceFolder}`, or a bare name resolved through `PATH`. |
| `axle.server.extraArgs` | `[]` | Extra CLI args passed when spawning the server. |
| `axle.server.env` | `{}` | Extra environment variables — useful for `RUST_LOG`. |
| `axle.trace.server` | `off` | LSP-trace level (`off` / `messages` / `verbose`). |

Live filters (applied without restart) :

| Setting | Default | Effect |
|---|---|---|
| `axle.inlayHints.enable` | `true` | Master switch for inlay hints. |
| `axle.inlayHints.typeAnnotations` | `true` | Inferred types beside `let`. |
| `axle.inlayHints.parameterNames` | `true` | Parameter names at call sites. |
| `axle.semanticHighlighting.enable` | `true` | Use the server's precise tokens. Disabling falls back to grammar-only highlighting. |
| `axle.completion.snippets` | `true` | Include snippet items in completion proposals. |

Toggled at extension start :

| Setting | Default | Effect |
|---|---|---|
| `axle.tasks.enable` | `true` | Register the `axle build` / `run` / `check` / `bench` tasks. |
| `axle.statusBar.enable` | `true` | Show the Axle status-bar item. |

### Customising colours

The extension ships defaults that work with VS Code's built-in
Dark+ and Light+ themes. To override the colour of any token type
(in any theme), add to your `settings.json`:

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

Every token type you can target, scoped to Axle with `:axle` :
`namespace`, `class`, `interface`, `enum`, `enumMember`, `type`,
`function`, `method`, `parameter`, `variable`, `property`,
`keyword`, `string`, `number`.

### Tasks

`Ctrl+Shift+P → "Tasks: Run Task"` lists four tasks under the
`axle` provider:

| Task | Command |
|---|---|
| `axle: build` | `axle build ${file}` |
| `axle: run` | `axle run ${file}` |
| `axle: check` | `axle check ${file}` |
| `axle: bench` | `axle bench ${file}` |

You can also write project-local tasks in `tasks.json`:

```jsonc
{
    "type": "axle",
    "command": "build",
    "args": ["-O", "3"],
    "file": "${workspaceFolder}/src/main.axle",
    "label": "axle: release build"
}
```

The `axle` binary is resolved as the sibling of
`axle.server.path` (the apt / Docker packaging ships them
together) or falls back to bare `axle` on `PATH`.

### Snippets

Type the prefix and hit Tab. The most-used ones:

| Prefix | Expands to |
|---|---|
| `main` | `fn main() : i32 { … return 0; }` |
| `fn` | `fn name(args) : void { … }` |
| `class` | Class with one field + constructor |
| `gclass` | Generic class skeleton |
| `struct` | Struct declaration |
| `slit` | Struct literal `Type { field: value }` |
| `if` / `ife` | `if (cond) { … }` / `if … else …` |
| `for` | `for (i of 0..n) { … }` |
| `match` / `matchm` | Two-arm / multi-arm `match` |
| `try` | `try { … } catch e : Exception { … }` |
| `defer` | `defer cleanup();` |
| `spawn` | `Future<T>` spawn + await pair |
| `doc` | Doc-comment skeleton |
| `native` | `@link_name(…)` + `native fn` |
| `use` | `use std::…;` |
| `println` | `Console.println(value);` |

## Other editors

Any LSP-aware editor can drive `axle-lsp` directly. The general
recipe is:

1. Make sure `axle-lsp` is on your `PATH` (it ships with `axle`).
2. Configure the editor to launch `axle-lsp` on stdio for files
   whose extension is `.axle` or whose language id is `axle`.

The protocol speaks plain LSP — no custom extensions, no proprietary
methods. Semantic-token rendering depends on the editor mapping the
14 token types the server advertises (`namespace`, `class`,
`interface`, `enum`, `enumMember`, `type`, `function`, `method`,
`parameter`, `variable`, `property`, `keyword`, `string`, `number`)
to its theme. The VS Code extension does this through
`semanticTokenScopes`; other editors typically need a few lines of
configuration to point each token type at the right theme colour.

A TextMate grammar ships with the VS Code extension as a
syntax-only fallback for editors without an LSP client; it can be
copied into any editor that consumes the TextMate format.

## Known limitations

The language server is pre-1.0. A few rough edges :

- **Non-ASCII source files.** Cursor positions may drift on files
  with non-ASCII characters before the cursor on the same line.
- **`prepareRename`.** Some editors show "rename not available"
  on valid targets; clicking "Rename Symbol" anyway usually works
  for the supported targets (locals, parameters, free functions).
- **`signatureHelp` active parameter.** The highlighted parameter
  in the call-signature popup may not match the cursor position
  exactly.
- **Cross-file resolution.** Each open file is analysed in
  isolation today. `use` paths to user modules and cross-file
  goto / references / workspace-symbol crawl are planned but not
  yet wired.

## See also

- [Install the compiler](./install.md) — get `axle` + `axle-lsp`
  on your machine.
- [Reading compiler errors](../errors/errors.md) — what the
  inline diagnostics map to.
- [Concept index](../language/concept-index.md) — every keyword / type /
  annotation on one page.
