# Project model — `axle_project`

Multi-file projects are resolved by the `crates/6-tools/axle_project` crate
(L3 front-end support; depends only on `axle_diagnostics` /
`axle_ast` / `axle_hir` / `axle_lexer` / `axle_parser`, so the CLI and
the LSP share it with no L4→L4 edge). Diagnostics are returned as data
(`ResolveError`); rendering is the caller's job.

## Two consumers, two shapes

- **CLI** — compiles **one source string**, so it uses
  `merge::resolve` / `resolve_project` to concatenate the import
  closure into a single translation unit.
- **LSP** — needs **per-file spans** for cross-file navigation, so it
  uses `model::discover` + `model::file_set` to enumerate the
  project's files, then lexes/parses each one itself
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
override), `[link]` (`libs` + search `paths` threaded to the linker —
see [`../codegen/binary/linker.md`](../codegen/binary/linker.md)), and
path `[dependencies]`. `entry_path` defaults to `src/main.axle` for a
`bin` crate and `src/lib.axle` for a `lib` crate (inferred from the
`src/` layout when `kind` is absent); `dependency_roots` yields
`(name, src-root)` pairs.

## `workspace` — the crate graph

`workspace.rs` resolves a root `axle.toml` into a `Workspace` of
`CrateNode`s (id, name, manifest dir, root, entry, kind, dependency
aliases, link libs), following `[dependencies]` edges in
dependency-first topological order with a cycle guard. The CLI build
walks this graph; `merge::resolve_workspace` folds it into the single
translation unit below.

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

## `merge` — the CLI's single translation unit

`resolve(entry)` parses the entry's local `use` closure, orders it
**dependencies-first** (DFS with a cycle guard), and concatenates the
sources: local `use` lines are stripped, stdlib imports are
de-duplicated, module qualifiers (`mod::sym`) are rewritten via the
per-file alias table (`qualifiers`), and each chunk is prefixed with a
`// ==== module: <path> ====` marker so spans remain attributable. An
entry with no local imports passes through **byte-for-byte**.
`resolve_project(entry, deps)` folds path dependencies in first
(deps-first; a dependency's own `main.axle` is skipped so it can't
collide with the project's `main`); only `std::…` imports survive
into the output.

## `unit` — per-file enumeration

`compilation_unit` / `UnitFile` give the LSP the same closure as a
list of files (with their roles), which `analyze_project` lexes and
parses per file so every diagnostic and navigation target keeps its
own `SourceId` and real spans.

Tests: `crates/6-tools/axle_lsp/tests/project.rs` (LSP side), plus the crate's
own unit tests.

## See also

- [`README.md`](README.md) — pipeline integration
- [`../overview/crate-layout.md`](../overview/crate-layout.md) — where `axle_project` sits
- [`../overview/pipeline.md`](../overview/pipeline.md) — the CLI orchestration step
