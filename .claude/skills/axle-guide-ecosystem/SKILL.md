---
name: axle-guide-ecosystem
description: "Task-shaped entry into everything around the compiler — the axle binary and its eight subcommands, the axle.toml manifest, projects and path dependencies, the per-target port system and its three refusals, the fmt configuration, the editor server, the benchmark harness, and which crates ship or are merely linked by something that does. Names the user-facing reference pages first and the design pages behind them, plus the crate that owns each question. Load when the change is to a tool, the manifest, the port seam or the project model rather than to the language."
---

# Axle — the ecosystem around the language

Two trees answer these questions and they are not interchangeable: `docs/` is
what a **user** reads, `docs/internal/` is what the **compiler** decided. Start
with the user-facing page (it is shorter and it is the contract), then read the
design page when the question is *why* or *how*.

## The command line

- @docs/public/toolchain/cli.md — the whole surface: one section per subcommand, the nine `--emit` kinds, what `-O 0`…`-O 3` each run, the exit codes, and which subcommands take `--target` / `--features`.
- @crates/6-tools/axle_cli/README.md — the crate behind it: the pipeline it threads, the `--incremental` cache contract (and why one-directional), and the "no `panic!` reaches the user" invariant.
- @crates/6-tools/axle_bench/README.md — the harness `bench` and `profile` reach as a library rather than a separate binary.
- @docs/internal/overview/profiler.md — `axle profile`: the instrumented build versus OS sampling, what the two flamegraphs cover and what they do not (the memory half is a floor; Windows timeouts leave no call tree).
- @docs/internal/overview/introspection.md and `axle-guide-mcp` — the question-and-answer surface (`axle_why`, `axle_matrix`, `axle_trace`) that replaces reading dumps.
- @docs/internal/codegen/binary/linker.md — the link line the driver spawns, and the order it depends on.

## The manifest, the project, the ports

- @docs/public/toolchain/manifest.md — every table and key of `axle.toml` with its default, the kind/entry inference, and the fact that an unrecognised key is ignored rather than reported.
- @docs/public/getting-started/projects.md — the guided version: dependencies, the library/binary inference, ports, and the three refusals in full.
- @crates/6-tools/axle_project/README.md — the crate that owns resolution, shared by the batch build and the editor so module resolution cannot drift between them.
- @docs/internal/overview/ports.md — the port design: why a module path resolves per target, `@target(…)` at a declaration, `target::os` as a value, and the closed axes.
- @docs/internal/overview/crate-layout.md — the layering a new crate has to descend, and the R-01…R-09 rules `check_layers.sh` enforces.

A port is declared in a manifest, so `axle ports` is `axle_project`'s
reading, not the compiler's — that is why the six `6-tools/` crates can be
consulted without touching a lowering.

## Formatting and the editor

- @crates/6-tools/axle_fmt/README.md — the formatter: its configuration, and the `[fmt]` table of the manifest that overrides it.
- @docs/internal/lsp/README.md — the language server: capabilities, tokens, completion, hover, lints, the project model, and the VS Code extension.
- @docs/internal/fmt/README.md — the formatting decisions stated as design rather than as behaviour.

## What ships, and what must stay in lock-step

- @docs/internal/overview/doc-integrity.md — why the crate READMEs are checked by `axle_doccheck` together with everything else: nothing has to agree with them, so an unchecked claim survives.
- @crates/6-tools/axle_stdlib_drift/README.md — whether the stdlib artefacts baked into a driver still describe the stdlib on disk, and why that answer cannot live inside `axle_stdlib`.
- @docs/internal/overview/watchdogs.md — the gates that hold a shipped artefact to its whole set (`check_staticlib_set_is_complete.sh`, `check_staticlib_toolchain_is_pinned.sh`, `check_toolchain_llvm_matches.sh`).

## Manifest keys that are easy to miss

- `[package] axle = "…"` pins the compiler version a package builds against (`0.19`, `>=0.19`, `=0.19.0`); every driver that compiles — `build`, `run`, `check`, the MCP server — stops before parsing and names both the requirement and the running version.
- `[profile]` sets `opt-level` per mode (release defaults to `3`), so a project that ships fast writes it once; an explicit `-O` wins.
- `[fmt]` overrides the formatter for the CLI **and** the editor; `axle fmt` has `--check`, `--diff` and `--json` modes that never write (`axle-docs-fmt`).
- An unrecognised manifest key is **ignored**, not reported — a typo is silent; check a key against @docs/public/toolchain/manifest.md before trusting it.

## Then

`axle-docs-public` for the user-facing toolchain pages (`docs/public/toolchain/`), `axle-hunt-tools` to audit these crates, `axle-guide-findery` to locate where a flag is read.
