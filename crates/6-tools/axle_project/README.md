# axle_project

**Layer L3** — Project & module resolution for the Axle compiler: the
single source of truth for how a `.axle` entry file and its imports become
a compilation unit. Shared by both drivers (`axle_cli` and `axle_lsp`) so
module resolution can never drift between batch builds and the editor.

## Dependencies

Internal: `axle_lexer`, `axle_parser`, `axle_ast`, `axle_hir` (`CrateId`),
`axle_diagnostics` — all L1/L2, so both L4 drivers can use it without an
L4→L4 edge. External: `serde` + `toml` (`axle.toml` parsing). Returns
diagnostics as data (`ResolveError` / `WorkspaceError`); rendering them is
the caller's job.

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
| `manifest` | `axle.toml` parsing (`CrateKind`, `Manifest`) |
| `model` | project discovery + file enumeration for the LSP (`ProjectModel`) |
| `unit` | per-file compilation unit with preserved spans (`UnitFile`, `CrateUnit`) |
| `workspace` | `[workspace] members` graph, cycle-detected + topo-ordered |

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
