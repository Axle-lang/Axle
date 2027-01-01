# Project model — `axle_project`

**What it is.** How the language server and the CLI decide which files make up a program. **Why it matters.** A file is analysed as part of its project, so `use crate::…` and cross-file navigation resolve the same way for both. **How to use it.** Read the consumer table first, then the section for the piece you touch.

The crate is `crates/6-tools/axle_project`. It sits at L3, so both drivers can share it without an edge between them. It depends on `axle_common`, `axle_diagnostics`, `axle_ast`, `axle_hir_core`, `axle_lexer` and `axle_parser`. It returns every failure as data (`ResolveError`, `WorkspaceError`), and rendering is the caller's job.

## Two consumers, two shapes

Both consumers render each file separately and keep its spans. They differ in how they find the file set:

| Consumer | Entry point | Why |
|---|---|---|
| **CLI** | Walks from an entry with the build's ports: `unit`, `unit_at`, `workspace_units`. | A build starts from a known entry and the set it reaches. |
| **LSP** | `discover`, then `compilation_unit` (the unit `model::file_set` also enumerates), with the host's ports, through `analysis::analyze_project`. | An editor analyses files nobody has imported yet. |

The LSP serves every open file from its buffer, saved or not, and reads the others from disk.

Both share one **import-discovery graph**, which maps each `use` path to a file:

| `use` path | File |
|---|---|
| `<a>::<b>` | a sibling `<dir>/a/b.axle` |
| `crate::<a>::<b>` | `<root>/a/b.axle`, from the package source root |
| `std::…` | nothing: left for the stdlib |

The graph also reaches the active port's directory. `<root>/a/<port-dir>/b.axle` answers the same path, so a portable file never names a backend. See [`../overview/ports.md`](../overview/ports.md).

## Discovery at a glance

```text
file (an open .axle buffer)
   │
   ▼
model::discover(file)
   │
   ├─ an ancestor holds axle.toml?
   │     ├─ yes, parses   → root = entry's directory, entry and deps from manifest
   │     ├─ yes, malformed → no-deps model on that manifest's src/ layout
   │     └─ no manifest    → nearest ancestor src/ (main.axle if present)
   │                         or, last resort, the file's own directory
   ▼
ProjectModel { root, entry, deps, fmt, ports }
   │
   ▼
compilation_unit(model, extra_roots, read)    dependency-first files, active buffer from `read`
   │
   ▼
analysis::analyze_project                     one SourceId per file, one Program
```

## `layout::` — canonical spellings

The package-layout spellings live once in `axle_project::layout`, so the CLI and the LSP cannot drift:

| Constant | Value | Meaning |
|---|---|---|
| `AXLE_EXT` | `axle` | Source extension, without the dot. |
| `SRC_DIR` | `src` | Package source directory. |
| `ENTRY_FILE` | `main.axle` | Default entry of a `bin` crate. |
| `LIB_ENTRY_FILE` | `lib.axle` | Default entry of a `lib` crate, the public root. |
| `SEG_CRATE` | `crate` | `use` root that resolves from the package root. |
| `SEG_STD` | `std` | `use` root owned by the stdlib. |

## `manifest` — `axle.toml`

`Manifest::load(project_dir)` parses `axle.toml`. The tables it reads:

| Table | Holds |
|---|---|
| `[package]` | `name`; optional `kind` (`bin` or `lib`, read as `CrateKind`); optional `entry` override; `targets`; optional `axle` — the compiler-version requirement `version_req::enforce` checks before any compile. |
| `[link]` | `libs` and search `paths`, threaded to the linker. See [`../codegen/binary/linker.md`](../codegen/binary/linker.md). |
| `[dependencies]` | Path dependencies. |
| `[features]`, `[port.<name>]` | The backends the project has. See [`../overview/ports.md`](../overview/ports.md). |
| `[workspace]`, `[fmt]` | Workspace members, and formatter overrides (`use_sort` included). |
| `[profile.dev]`, `[profile.release]` | `opt-level`, `target-cpu` and `target-features` per build mode: `[profile.dev]` governs a plain build, `[profile.release]` a `--release` one. An explicit `-O`, `--target-cpu` or `--target-features` wins over either. |

The `[fmt]` table is parsed here as plain data and folded into an
`axle_fmt::FmtConfig` by `axle_fmt::config_for_project`. That is the one conversion
the CLI, the LSP and the MCP share, so two drivers cannot disagree about what
"formatted" means.

An unknown `[fmt] use_sort` spelling is that function's error. The CLI prints it, the editor formats nothing for that file, and the MCP answers with it as a failed `E_BAD_MANIFEST`.

The entry file and its kind are inferred from the layout when they are not written:

| Layout | Kind | Entry |
|---|---|---|
| `src/main.axle` present | `bin` | `src/main.axle` |
| only `src/lib.axle` | `lib` | `src/lib.axle` |

`entry_path` returns an explicit `entry` if there is one, or the default for the kind.

A dependency's root is asked in two ways:

| Caller | Function | Root |
|---|---|---|
| CLI workspace builder | `Manifest::dependency_root` | `src/lib.axle` when present, so a dependency is read as a library |
| LSP discovery | `Manifest::dependency_roots` | `(name, <dep>/src)` for each path dependency |

## `workspace` — the crate graph

`crates/6-tools/axle_project/src/workspace/` resolves a root `axle.toml` into a `Workspace`. It holds a list of `CrateNode`s, each carrying its id, name, manifest directory, root, entry, kind, dependency aliases, link libraries, ports, targets and features.

The builder follows `[dependencies]` edges and the `[workspace]` members. It loads each manifest once, rejects a cycle, and refuses a chain deeper than the depth guard. Crates come out in **dependency-first** order: a crate's `CrateId` is its position in that list, so every dependency has a smaller id than its dependents. The CLI build walks this graph, and `unit::workspace_units` renders each member's files.

## `model::discover` — who owns this file

`discover` walks the file's ancestors for an `axle.toml`. The rule that matters most: **a malformed manifest degrades in place**. The nearest manifest still owns the file, with a no-deps model on its package layout. The walk does not continue to an outer ancestor, because that would re-root the project somewhere else. The CLI reports the manifest error for the same directory.

With no manifest at all, `fallback` takes the nearest ancestor `src/` as the root, and its `main.axle` as the entry when that file exists. If there is no `src/` ancestor, the file's own directory becomes the root and the file itself the entry. A loose folder still resolves its sibling imports this way.

`ProjectModel { root, entry, deps, fmt, ports }` is cheap to clone. The LSP rediscovers it on every re-analysis inside `server/reanalysis.rs`; nothing caches it across edits (see [Limits](#limits--uncabled)).

A save, and a watched-file change on disk, ask for a new analysis of every open
document (`Reanalysis::disk_changed`), so a sibling edited outside the editor
reaches the open files. The documents of one project share one analysis.

## An import that leads nowhere

The compiler goes on after a `use` it cannot follow, and refuses every place that says the name. In a file outside its package, or one whose manifest lacks a dependency, each line then shows an error and none shows the cause.

```text
 session/unresolved_import.rs        diagnostics/explained.rs
 the `use` lines that reach no  ──►  an error that quotes the name of one
 module, and why                     is left out; the import is shown instead
```

| The path starts with | The message says |
|---|---|
| `crate` | which module is missing, and under which root it was looked for |
| another name | that no package of this name is declared, and in which `axle.toml` to declare it |

`model::manifest_above` finds that manifest. An unresolved import that explains no error is not shown: the compiler accepts the program, and the editor refuses nothing the compiler accepts.

Tests: `crates/6-tools/axle_lsp/tests/unresolved_imports.rs`.

## `unit` — the compilation unit, one file at a time

A `UnitFile` carries two texts for one file:

| Field | Content | Used by |
|---|---|---|
| `original` | The exact text on disk, or the unsaved buffer. | The `SourceMap`, so ranges and diagnostics read the author's text. |
| `sema_source` | The same byte length, with local `use` lines, duplicate stdlib `use` lines and module-alias qualifiers blanked to spaces. Newlines are kept. | The lexer and parser that feed sema. |

Keeping every byte offset is what keeps a token's span aligned with `original`. The blanking itself, in `blank_qualifiers`, skips string literals and comments, so a `config::` inside text is untouched.

`unit` and `unit_at` walk from an entry. `workspace_units` does it per crate, keeping `use <dep>::…` for sema to resolve across the crate boundary. `compilation_unit` serves the LSP from a `ProjectModel`, and takes the active buffer's unsaved text through the caller's `read` closure.

The driver lexes and parses each `sema_source` under its own `SourceId` and appends the declarations into one `Program`. The namespace is single, and each declaration keeps the real span of its own file. Parsing stays with the driver: a build wants the first failure, and an editor wants recovery.

Tests: `crates/6-tools/axle_lsp/tests/project.rs` (LSP side), plus the crate's own unit tests.

## See also

- [`README.md`](README.md): pipeline integration.
- [`../overview/crate-layout.md`](../overview/crate-layout.md): where `axle_project` sits.
- [`../overview/pipeline.md`](../overview/pipeline.md): the CLI orchestration step.
- [`../overview/ports.md`](../overview/ports.md): the port seam that the graph reaches.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `ProjectModel` caching | Not cached across edits. Discovery reruns on each re-analysis. | `reports_covering` in `server/reanalysis.rs`, where `axle_project::model::discover` is called. |
