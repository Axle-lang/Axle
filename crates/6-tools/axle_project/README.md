# axle_project

How a `.axle` entry file and its imports become a compilation unit — the single
source of truth for it, shared by both drivers so module resolution cannot
drift between a batch build and the editor.

That sharing is the reason the crate sits below them: everything it depends on
is L1 or L2, so `axle_cli` and `axle_lsp` both reach it without either becoming
the other's dependency. It returns its failures as data (`ResolveError`,
`WorkspaceError`) and renders none of them — that is the caller's job, and the
two callers render differently.

## Two consumers, two shapes

Both render a file separately, imports blanked to equal-length spaces so
spans stay aligned ([`unit`]). They differ in how the file set is found:

- **CLI** walks from an entry with the build's ports.
- **LSP** uses [`model`] to enumerate the project with the host's ports,
  because an editor analyses files nobody imported yet.

Both share the import-discovery [`graph`].

## Path resolution

`use` paths resolve against the package file structure:

| Path root | Resolves to |
|---|---|
| `<a>::<b>` | a sibling `<dir>/a/b.axle` |
| `crate::<a>::<b>` | `<root>/a/b.axle` |
| `std::…` | left for the stdlib (never a local file) |

The canonical layout spellings (`src/`, `main.axle`, `lib.axle`, the
`crate` / `std` path roots, the `axle` extension) live in the
[`layout`] module so the CLI and the LSP can't disagree on them.

## Module map

| Module | Role |
|---|---|
| `graph` | import-discovery graph + path canonicalisation (`ResolveError`) |
| `use_paths` | the classifier beneath it: which file a `use` path names, or none |
| `use_sig` | the canonical signature a kept `use` de-duplicates on |
| `qualifiers` | module-alias qualifier rewriting |
| `manifest` | `axle.toml` parsing (`CrateKind`, `Manifest`, the `[profile]` table, and the `[package] axle` version requirement) |
| `version_req` | whether the running compiler satisfies that requirement (`enforce`, `satisfied`) |
| `model` | project discovery and file enumeration for the LSP (`ProjectModel`) |
| `unit` | per-file compilation unit with preserved spans (`UnitFile`, `CrateUnit`) |
| `workspace` | `[workspace] members` graph, cycle-detected and topo-ordered |
| `ports` | a named, declared, checkable backend — see [`docs/internal/overview/ports.md`](../../../docs/internal/overview/ports.md) |
| `pathutil` | the path and source-slice helpers the graph and the merge share |
| `layout` | the canonical spellings, inline in `lib.rs` |

## Entry points

- `compilation_unit` — build a span-preserving unit for one file.
- `unit` / `unit_at` — the unit reachable from one entry.
- `workspace_units` — every crate of a workspace, dependency-first.
- `discover` / `file_set` — enumerate a project's files (LSP).
- `load_workspace` — load a multi-crate workspace graph.

[`layout`]: src/lib.rs
[`graph`]: src/graph.rs
[`unit`]: src/unit.rs
[`model`]: src/model.rs
