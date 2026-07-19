# axle_project

**Layer L3** — Project & module resolution for the Axle compiler: the
single source of truth for how a `.axle` entry file and its imports become
a compilation unit. Shared by both drivers (`axle_cli` and `axle_lsp`) so
module resolution can never drift between batch builds and the editor.

## Layer

L3 (front-end support). Internal deps: `axle_lexer`, `axle_parser`,
`axle_ast`, `axle_hir` (`CrateId`), `axle_diagnostics` — all L1/L2, so
both L4 drivers can use it without an L4→L4 edge. External: `serde` +
`toml` (`axle.toml` parsing). Returns diagnostics as data
(`ResolveError` / `WorkspaceError`); rendering them is the caller's job.

## Two consumers, two shapes

- **CLI** compiles one source string, so it uses [`merge`] to concatenate
  the import closure into a single translation unit.
- **LSP** keeps per-file spans for cross-file navigation, so it uses
  [`model`] to discover the project and enumerate its files, then
  lexes/parses each one itself.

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
| `merge` | import-closure → single translation unit (`resolve_workspace`) |
| `model` | project discovery + file enumeration for the LSP (`ProjectModel`) |
| `unit` | per-file compilation unit with preserved spans (`UnitFile`) |
| `workspace` | `[workspace] members` graph, cycle-detected + topo-ordered |

## Entry points

- `compilation_unit` — build a span-preserving unit for one file.
- `resolve_workspace` — merge a crate's import closure into one source.
- `discover` / `file_set` — enumerate a project's files (LSP).
- `load_workspace` — load a multi-crate workspace graph.

[`layout`]: src/lib.rs
[`graph`]: src/graph.rs
[`merge`]: src/merge.rs
[`model`]: src/model.rs
