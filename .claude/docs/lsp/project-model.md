# Project model — `axle_project`

Multi-file projects are resolved by the `crates/6-tools/axle_project` crate
(L3 front-end support; depends only on `axle_diagnostics` /
`axle_ast` / `axle_hir` / `axle_lexer` / `axle_parser`, so the CLI and
the LSP share it with no L4→L4 edge). Diagnostics are returned as data
(`ResolveError`); rendering is the caller's job.

## Two consumers, two shapes

Both render each file separately and keep its spans. They differ in how
the file set is found:

- **CLI** — walks from an entry with the build's ports (`unit` /
  `unit_at` / `workspace_units`).
- **LSP** — uses `model::discover` + `model::file_set` to enumerate the
  project with the host's ports, because an editor analyses files nobody
  imported yet
  (`analysis::analyze_project`). The active buffer is served unsaved;
  siblings are read from disk and refreshed on `didSave`.

Both share the import-discovery `graph`: `<a>::<b>` → a sibling
`<dir>/a/b.axle`, `crate::<a>::<b>` → `<root>/a/b.axle`, `std::…` left
for the stdlib.

## `layout::` — canonical spellings

The package-layout spellings live once in `axle_project::layout`
(`AXLE_EXT`, `SRC_DIR` = `src`, `ENTRY_FILE` = `main.axle`,
`SEG_CRATE`, `SEG_STD`) so CLI and LSP module resolution can never
drift.

## `manifest` — `axle.toml`

`Manifest::load(project_dir)` parses `axle.toml`: `[package]` (name,
optional `kind = "bin" | "lib"` → `CrateKind`, optional `entry`
override, and `targets`), `[link]` (`libs` + search `paths` threaded to
the linker — see
[`../codegen/binary/linker.md`](../codegen/binary/linker.md)), path
`[dependencies]`, the `[features]` and `[port.<name>]` tables
[`../overview/ports.md`](../overview/ports.md) documents, and the
`[workspace]` / `[fmt]` tables.
`entry_path` defaults to `src/main.axle` for a
`bin` crate and `src/lib.axle` for a `lib` crate (inferred from the
`src/` layout when `kind` is absent); `dependency_roots` yields
`(name, src-root)` pairs.

## `workspace` — the crate graph

`workspace.rs` resolves a root `axle.toml` into a `Workspace` of
`CrateNode`s (id, name, manifest dir, root, entry, kind, dependency
aliases, link libs), following `[dependencies]` edges in
dependency-first topological order with a cycle guard. The CLI build
walks this graph; `unit::workspace_units` renders each member's files.

## `model::discover` — who owns this file

Walks the file's ancestors for an `axle.toml`. On a hit, the manifest
dictates entry + deps and the crate root is the entry's directory.
**A malformed manifest degrades in place** — the nearest manifest
still owns the file with a no-deps model on its package layout,
instead of re-rooting at some other ancestor (the CLI surfaces the
manifest error for that same directory). With no manifest, the
fallback is the nearest ancestor `src/` (entry = its `main.axle` when
present), or last resort the file's own directory with the file
itself as entry — a loose folder still gets sibling-import
resolution. `ProjectModel { root, entry, deps }` is cheap to clone
and cached by the LSP.

## `unit` — the compilation unit, one file at a time

A `UnitFile` carries the file's `original` text and a `sema_source` of
**identical byte length**, with local `use` lines, duplicate stdlib
imports and module-alias qualifiers blanked to spaces (newlines kept).
Preserving every offset is what keeps a token's span aligned with the
text on disk.

`unit` / `unit_at` walk from an entry; `workspace_units` does it per
crate, keeping `use <dep>::…` for sema to resolve across the crate
boundary. `compilation_unit` serves the LSP from a `ProjectModel`, with
the active buffer's unsaved text supplied through the caller's `read`.

The driver lexes and parses each `sema_source` under its own `SourceId`
and appends the declarations into one `Program`: one namespace, real
per-file spans. Parsing stays the driver's — a build wants the first
failure, an editor wants to recover.

Tests: `crates/6-tools/axle_lsp/tests/project.rs` (LSP side), plus the crate's
own unit tests.

## See also

- [`README.md`](README.md) — pipeline integration
- [`../overview/crate-layout.md`](../overview/crate-layout.md) — where `axle_project` sits
- [`../overview/pipeline.md`](../overview/pipeline.md) — the CLI orchestration step
