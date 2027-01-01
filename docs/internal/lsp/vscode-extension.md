# LSP — VS Code extension

**What it is.** The reference editor client in `editors/vscode/`. **Why it matters.** It adds the grammar, settings, tasks and status bar that the language protocol does not carry. **How to use it.** Read the contribution map, then the section for the setting or task you need.

The extension is a thin **LanguageClient** wrapper. It starts `axle-lsp` over stdio, forwards the editor's requests, and adds what the protocol cannot express: the grammar, the colour scopes, the task definitions, a status bar, and the client-side filters for settings.

## Architecture

```text
VS Code
  │
  ├─ contributes.*  (package.json)          static: language, grammar, scopes,
  │                                          settings schema, commands, tasks, walkthrough
  │
  └─ src/extension.ts  (activate)
        │
        ├─ LanguageClient ── stdio ──► axle-lsp   (textDocument/*, workspace/*)
        │      │
        │      └─ middleware                       client-side filters:
        │           provideInlayHints              inlayHints.enable, InlayHintKind
        │           provideCompletionItem          completion.snippets
        │           provideCodeLenses              codeLens.enable
        │
        ├─ tasks.ts        AxleTaskProvider  ── runs ──► axle <subcommand> ${file}
        ├─ statusBar.ts    Starting / Running / Stopped
        └─ onDidChangeConfiguration
               restart keys ──► stopClient + startClient
```

## Contribution map

| Manifest key | What it adds |
|---|---|
| `contributes.languages` | Registers the `.axle` extension under the language id `axle`, with `language-configuration.json` (brackets, comments, indentation, on-enter rules for doc comments). |
| `contributes.grammars` | The TextMate grammar, `syntaxes/axle.tmLanguage.json`. It colours the file before semantic tokens arrive, and it is the only syntax layer when no language client is running. |
| *(snippets, served by the server)* | Snippets come from `textDocument/completion`, in bare-identifier position only (`axle_lsp::completion::snippets`). They never appear after `.`, `::` or `:`. The extension ships no `contributes.snippets` file. |
| `contributes.semanticTokenTypes` | Registers the four custom token types the server's legend carries: `builtinType` (superType `type`), `selfKeyword`, `boolean` and `nullLiteral` (superType `keyword`). A theme that styles only `type` or `keyword` still colours them. |
| `contributes.semanticTokenModifiers` | Registers the four custom modifiers: `mutable`, `controlFlow`, `unsafe` and `ownership`. |
| `contributes.semanticTokenScopes` | Maps all 21 semantic-token types, and the useful `type.modifier` pairs, onto standard TextMate scopes, so any theme colours Axle without per-theme rules. See [Colouring](#colouring). |
| `contributes.themes` | Two themes, `Axle Dark` (`vs-dark`) and `Axle Light` (`vs`), in `themes/`, written from [the palette](#the-palette). |
| `contributes.configurationDefaults` | The `[axle]` editor defaults (semantic highlighting on, parameter hints, inlay hints, snippets sorted last). It forces no colour and no style. |
| `contributes.taskDefinitions` | Declares the `axle` task type, with `command` (required), `args` and `file`. |
| `contributes.configuration` | 12 settings, listed below. |
| `contributes.commands` | `axle.restartServer`, `axle.showServerLog`, `axle.rename`, `axle.findReferences`, `axle.formatDocument`, `axle.toggleCodeLens`. |
| `contributes.menus` | Rename, find references and format on the `.axle` editor context menu. |
| `contributes.walkthroughs` | A get-started walkthrough with four steps. |

## Settings

The `extension.ts` file decides when each setting takes effect, and the table groups them by that timing.

**Restart-required.** A change restarts the server (`stopClient` then `startClient`):

| Key | Default | Effect |
|---|---|---|
| `axle.server.path` | `axle-lsp` | Path to the binary. `~` and `${workspaceFolder}` are expanded. At the default, a workspace build (`target/release/axle-lsp`, then `target/debug/axle-lsp`) is used when present, otherwise a bare name goes through `PATH`. An explicit path always overrides that discovery. |
| `axle.server.extraArgs` | `[]` | Extra arguments passed when the server starts. |
| `axle.server.env` | `{}` | Extra environment variables, for example `{ "RUST_LOG": "axle_lsp=debug" }`. |
| `axle.trace.server` | `off` | LSP trace level: `off`, `messages` or `verbose`. |

**Read per request.** A middleware reads these at each request, so a change applies at once:

| Key | Default | Effect |
|---|---|---|
| `axle.inlayHints.enable` | `true` | Master switch for inlay hints. When off, the middleware returns no hints. |
| `axle.inlayHints.typeAnnotations` | `true` | Keeps or drops `Type` hints on `let` bindings. |
| `axle.inlayHints.parameterNames` | `true` | Keeps or drops `Parameter` hints at call sites. |
| `axle.completion.snippets` | `true` | When off, the middleware strips items of kind `Snippet`. |
| `axle.codeLens.enable` | `true` | Shows or hides the reference-count lenses. The `Axle: Toggle Code Lens` command flips it. |

**Read at extension startup.** These are checked once in `activate`:

| Key | Default | Effect |
|---|---|---|
| `axle.tasks.enable` | `true` | Registers the task provider. |
| `axle.statusBar.enable` | `true` | Shows the status-bar item. |

`axle.semanticHighlighting.enable` is declared in `package.json` and described in
the extension README, but no file under `src/` reads it, so it has no effect
today (see the Limits table).

## Task providers

`src/tasks.ts` registers an `AxleTaskProvider` for the `axle` task type. It provides five default tasks, each running on the active file:

| Label | Command | Group |
|---|---|---|
| `axle: build` | `axle build ${file}` | Build |
| `axle: run` | `axle run ${file}` | Test |
| `axle: check` | `axle check ${file}` | none |
| `axle: bench` | `axle bench ${file}` | none |
| `axle: profile` | `axle profile ${file}` | none |

The `axle` binary is resolved as the **sibling** of `axle.server.path` when that path has a directory part. The packaged `axle` and `axle-lsp` ship together, so the sibling is the right binary.

A bare `axle.server.path` falls back to `axle` on `PATH`. The workspace build the language server finds is not used here (see Limits).

Tasks declared by the user in `tasks.json` are accepted by `resolveTask`. The `args` and `file` fields are appended after the subcommand:

```jsonc
{
  "type": "axle",
  "command": "build",
  "args": ["--release"],
  "file": "${workspaceFolder}/src/main.axle",
  "label": "axle: release build"
}
```

The task list is hand-written. A new subcommand in the CLI's `Commands` enum (`crates/6-tools/axle_cli`) must be mirrored in `src/tasks.ts`.

## Status bar

`src/statusBar.ts` registers one item at the bottom left:

| State | Text | Click | Background |
|---|---|---|---|
| `Starting` | `$(loading~spin) Axle` | Open the log | none |
| `Running` | `$(check) Axle`, tooltip with the version | Open the log | none |
| `Running`, server older than the extension | `$(warning) Axle`, tooltip explaining the mismatch | Open the log | `statusBarItem.warningBackground` |
| `Stopped` | `$(error) Axle`, tooltip with a restart hint | Restart | `statusBarItem.warningBackground` |

The older-server case compares `major.minor` of the server with the extension version. The item's lifecycle subscription is disposed on each restart, so restarts do not leak subscriptions.

The same case raises a warning once per server version (kept in workspace state), offering **Rebuild & Restart** (`cargo build -p axle_lsp --release` in the first workspace folder, then `axle.restartServer`) or **Show Log**.

## Middleware filters

`extension.ts` installs three LanguageClient middlewares:

- **`provideInlayHints`** returns `[]` when `axle.inlayHints.enable` is off. Otherwise it keeps the server's hints whose kind matches the `Type` or `Parameter` sub-flag.
- **`provideCompletionItem`** removes `CompletionItemKind.Snippet` items when `axle.completion.snippets` is off. It keeps the `CompletionItem[]` or `CompletionList` shape the server returned.
- **`provideCodeLenses`** returns `[]` when `axle.codeLens.enable` is off.

## Colouring

Colour is two layers over one set of names. The TextMate grammar paints the file before the server answers, and is the only layer without a client. The server's semantic tokens then repaint each identifier by what sema decided it is.

Both layers name their tokens with the TextMate scopes existing themes already colour, so any theme paints Axle.

```text
 axle.tmLanguage.json ──► scopes (keyword.control.axle, entity.name.type.struct.axle, …)
                                         ▲
 semantic token (type + modifiers) ──► semanticTokenScopes ──┘     → any theme
                                    └─► semanticTokenColors of Axle Dark / Axle Light
```

`configurationDefaults` holds no colour and no font style. One set there wins over the user's theme on every theme. It keeps only what no theme decides: semantic highlighting on for `[axle]`.

### The palette

**One role, one colour, in every editor.** `editors/palette.json` is the only place a colour is chosen. A script writes the four files that carry it:

```text
 editors/palette.json
   │   role ─► dark, light, semantic tokens, scopes
   ▼
 node tools/scripts/editor-colors.mjs        (--check: write nothing, fail on a difference)
   ├─► editors/vscode/themes/axle-{dark,light}-color-theme.json
   └─► editors/jetbrains/src/main/resources/colorSchemes/Axle{Dark,Light}.xml
```

| Role | Paints | Dark | Light |
|---|---|---|---|
| `variable` | a local, a parameter, a captured value | `#CBD3DC` | `#1F2328` |
| `field` | a field: declared, read, assigned, labelled in a literal | `#C3A1DC` | `#871094` |
| `constant` | a `const`, a variant of an enum | `#7DB8EC` | `#1257B8` |
| `number` | a number literal | `#7DB8EC` | `#1257B8` |
| `function` | a function or a method, declared or called | `#FFC66D` | `#7A5900` |
| `type` | a class, a struct, an enum, an alias, a type parameter, a primitive, a vector, `void` | `#62C3BE` | `#0B7285` |
| `trait` | a trait: the colour of a type, in italics | `#62C3BE` | `#0B7285` |
| `namespace` | a module of a path | `#9DB0C4` | `#4A6078` |
| `keyword` | a reserved word, `self`, `true`, `false`, `null` | `#D98E6A` | `#A83B08` |
| `unsafe` | the word `unsafe` | `#F0796F` | `#C2182B` |
| `annotation` | an annotation, its `@` included | `#C6BB4F` | `#656A00` |
| `string` | a string or a character, its escapes included | `#8FBC79` | `#2C7A33` |
| `punctuation` | an operator, a bracket, a separator, the `${` and `}` of a string | `#A9B4C0` | `#4F5963` |
| `comment` | a comment | `#8E959E` | `#6E7781` |
| `doc_comment` | a documentation comment | `#8DAA8C` | `#4F7350` |
| `doc_tag` | a tag of a documentation comment, `@param` | `#AFCBAE` | `#3A5F3B` |

What the table decides:

- **A role is what a thing is**, never what is done to it. A `var`, a `static` function or a declaration has the colour of its kind, and nothing is underlined: the underline belongs to the link under the pointer.
- **Every type has one colour**, a struct as a class and a primitive as both. A trait has it in italics, the only italics of the palette.
- **What is fixed when the program is compiled has one colour**: a number, a constant, a variant.
- **Every reserved word has one colour**, except `unsafe`, which must be seen.
- **The grammar and the server give a word the same role** wherever the text settles it, so a file does not change colour when the server answers. The grammar cannot tell a field from a parameter at its declaration, nor a label in a struct literal; the server paints those.

The script refuses a colour whose contrast is under 4.5:1 on a background it is meant for (`backgrounds` in the palette), and a semantic token or a scope claimed by two roles. A comment is held to 4:1.

### Other themes

The server's token types map to scopes as follows. A modifier pair is listed only where it changes the scope.

| Token | Scope |
|---|---|
| `namespace` | `entity.name.namespace` |
| `type` | `entity.name.type` |
| `class` | `entity.name.type.class` |
| `struct` | `entity.name.type.struct` |
| `interface` | `entity.name.type.interface` |
| `enum` | `entity.name.type.enum` |
| `enumMember` | `variable.other.enummember`, `variable.other.constant` |
| `typeParameter` | `entity.name.type.parameter` |
| `builtinType` | `support.type.primitive` |
| `type`, `class`, `struct`, `interface`, `enum` with `defaultLibrary` (never emitted, see Limits) | `support.type` / `support.class` |
| `function`, `method` | `entity.name.function`, `entity.name.function.member` |
| `function`, `method` with `defaultLibrary` (never emitted, see Limits) | `support.function` |
| `function.static`, `method.static` | `entity.name.function.static` |
| `parameter` | `variable.parameter` |
| `variable` | `variable.other.readwrite` |
| `variable.readonly` | `variable.other.constant` |
| `property` | `variable.other.property` |
| `property.readonly` | `variable.other.constant.property`, `variable.other.constant` |
| `selfKeyword` | `variable.language.self` |
| `boolean` | `constant.language.boolean` |
| `nullLiteral` | `constant.language.null` |
| `keyword` | `keyword.other` |
| `keyword.controlFlow` | `keyword.control` |
| `keyword.unsafe` | `keyword.other.unsafe` |
| `keyword.ownership` | `keyword.other.ownership` |
| `decorator` | `meta.decorator`, `entity.name.function.decorator` |
| `string` | `string.quoted.double` |
| `number` | `constant.numeric` |

`mutable` has no scope: a name written after its declaration is the same name.

The legend itself is defined in [`semantic-tokens.md`](semantic-tokens.md). The custom ids are registered in `package.json` and must stay in step with it.

## Grammar

The grammar describes the current language, and its reserved words come from the token table of `crates/1-frontend/axle_lexer/src/token.rs`.

Words that are not reserved (`extends`, `where`, `when`, `not`, `copy`, `share`, `unshare`, `downgrade`, `upgrade`) are patterns that fire only in their context:

- `extends` before a base type;
- the verbs before an operand, and never after a `.` or a `fn`;
- the `for` of `impl Trait for Type`, by the type and body that follow it.

| Construct | Scopes |
|---|---|
| keyword groups | `keyword.control.*`, `storage.type.*`, `storage.modifier.*`, `keyword.operator.expression.*`, `keyword.other.*` |
| `enum Level as i8` | `storage.type.enum`, `entity.name.type.enum`, `keyword.operator.expression.as`, `support.type.primitive` |
| `i32<0..28>` | `support.type.primitive`, `punctuation.brackets.angle`, `constant.numeric`, `keyword.operator.range` |
| `fn Shape::v` | `storage.type.function`, `entity.name.type`, `punctuation.separator.path`, `entity.name.function` |
| `Color::Red`, `Math::PI` | `variable.other.enummember`, `variable.other.constant` |
| `shapes::Disc` | `entity.name.namespace`, `entity.name.type`: a capitalised name behind a module is a type |
| `void` | `support.type.primitive` |
| `"a ${x} \n"`, `` `a ${x}` `` | `string.quoted.double`, `string.quoted.other.template`, `punctuation.section.embedded`, `constant.character.escape` |
| `@derive` | `meta.decorator`, `entity.name.function.decorator` |

The `operators` patterns list multi-character operators (`===`, `!==`, `==`, `=>`, `<=`, `>=`, `<<`, `>>`, `>>=`, `..=`, `...`, `??`, `?.`) before their single-character prefixes (`=`, `<`, `>`, `&`, `|`, `.`, `?`).

TextMate matches top-down. A lone `=` rule placed first would colour `==` as two assignment tokens, and a `<` rule before `<<` would split every left shift.

## Status

The extension is implemented and packages as a `.vsix` with `npm run package` (`vsce package`). It ships the four-step get-started walkthrough, with its Markdown in `media/`.

Not done:

- **Marketplace icon.** No `icon` key in `package.json`, and no `icon.png` is bundled.
- **Smoke test harness.** `@vscode/test-electron` is not in `package.json`. Smoke validation is manual, in an Extension Development Host (F5).
- **Debugger.** No debug adapter exists.

## See also

- [`README.md`](README.md): LSP architecture.
- [`semantic-tokens.md`](semantic-tokens.md): the token legend that `contributes.semanticTokenScopes` and the two themes map.
- [`capabilities.md`](capabilities.md): which LSP methods the server answers.
- `editors/vscode/README.md`: user-facing setup and customisation.
- [`jetbrains-extension.md`](jetbrains-extension.md) — the other client of the same server, and where the two differ.

## Limits / Uncabled

| Item | State | Evidence |
|---|---|---|
| `axle.semanticHighlighting.enable` toggle | Unwired | `editors/vscode/package.json` declares the setting; no file under `editors/vscode/src/` reads the key (`extension.ts`, `statusBar.ts`, `tasks.ts`). |
| Task binary at the default `axle.server.path` | Unwired | `editors/vscode/src/tasks.ts` `resolveAxleBinary` returns bare `axle` (PATH); the workspace-build discovery lives only in `extension.ts` `resolveServerPath`. |
| `${workspaceFolder}` in `axle.server.path` for tasks | Not finished | `editors/vscode/src/tasks.ts` `resolveAxleBinary` takes `path.dirname(raw)` without expanding the variable. |
| Task list | Not started | `editors/vscode/src/tasks.ts` `provideTasks` lists five hand-written tasks; no generation from the CLI's `Commands` enum. |
| `defaultLibrary` scope keys in `contributes.semanticTokenScopes` | Unwired | `editors/vscode/package.json` (`type.defaultLibrary` … `method.defaultLibrary`); the server never emits the modifier (`crates/6-tools/axle_lsp/src/semantic_tokens/legend.rs`). |
| Marketplace icon | Not started | `editors/vscode/package.json` has no `icon` key. |
| Smoke-test harness | Not started | `editors/vscode/package.json` `devDependencies` has no `@vscode/test-electron`. |
| Debugger | Not started | `editors/vscode/package.json` `contributes` has no `debuggers` key. |

