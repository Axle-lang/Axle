---
name: axle-region-tools
description: "Home page of the tools region (`axle_cli` and its integration corpus, `axle_project`, `axle_fmt`, `axle_lsp`, `axle_bench`, `axle_mcp`, `axle_doccheck`, `axle_internal_lint`, the watchdogs). Standing missions: no panic reaches a user, positions converted once, a complete cache key, gates that are seen red, sweeps over the whole corpus (allocation balance, codegen units, optimisation floors), a measured and pinned bench harness. Load first for a CLI, manifest, formatter, editor, benchmark, gate or test-harness change."
---

# Region: the drivers and tools

**Owns** `crates/6-tools/` (`axle_cli`, `axle_project`, `axle_fmt`, `axle_lsp`, `axle_bench`, `axle_stdlib_drift`) and `crates/7-dev/` (`axle_doccheck`, `axle_internal_lint`, `axle_doc`, `axle_mcp`), with `tools/watchdogs/`.

**Contract.** No language semantics live here. The bugs are about the world around the compiler: paths, encodings, processes, caches, staleness, and the promise that no internal panic reaches a user.

This page is the region's home: it holds no design content. It says where the knowledge is,
what the region is working towards, and how to tell that a change here is right.

## Knowledge — load in this order

| Load | For |
|---|---|
| `axle-guide-ecosystem` | what each tool owns |
| `axle-docs-overview` → `test-suite.md`, `watchdogs.md`, `doc-integrity.md`, `introspection.md` | the proof surfaces and the gates |
| `axle-docs-fmt`, `axle-docs-lsp` | the formatter and the editor server |
| `axle-hunt-tools` | one position conversion, trapped panics, the cache key, the release binary of MCP |
| `axle-guide-tests`, `axle-guide-build` | which suite holds which contract; building and releasing |

Locate anything with `axle-guide-findery` first: the semantic index answers "where is it",
the source answers "is it true". The index does not hold the `.axle` samples: check a sample
by its exact path.

## What is true here

- Every run sample is held to allocation balance; a known leak opts out with `// ALLOC_UNBALANCED: <reason>`, and the opt-outs have a ceiling that only goes down.
- A gate never seen to fail is decoration: a new watchdog ships a fixture it rejects and one it accepts.
- A property of code is a lint pass; a property of text is a watchdog.
- The MCP server runs the release binary: a debug build leaves it answering with the old compiler.
- A missing row in the IR floor table fails the corpus: a new benchmark arrives with its row.

## Missions

| Mission | What the region is held to |
|---|---|
| **Correctness** | Every internal error becomes a diagnostic. Every path and encoding is handled once, in the crate that owns it. A typo in a manifest is reported, not ignored. |
| **Performance** | Compile and link time: codegen units, the in-process linker, the build cache. The bench harness pins, interleaves and reports a median with its deviation. |
| **Consolidation** | One project model for the batch build and the editor. Text gates that guard code become lint passes. One harness helper per kind of run. |
| **Proof** | The integration corpus and its ignored sweeps, a fixture pair per gate, the doc check on every reference, the lint over the whole workspace. |

## Open work

The ledger is the list of what is open; this page never copies it. Each ledger file under
`.claude/roadmap/` opens with an index table whose last column names a zone. This region's
zones: `tooling`, `cli`, `lsp`, `fmt`, `bench`, `docs`, `Tests, fuzzing et CI`. Read the rows, then the entries (`axle-guide-roadmap`).
Fixing a listed entry deletes it; finding something and not fixing it adds one, with a repro
and the guard that would keep it fixed.

## Working here

| Job | Load with this page |
|---|---|
| One bug | `axle-guide-debug`, then the hunt map above |
| A sweep for bugs | `axle-guide-bug-hunt`, then the hunt map above |
| A cost question | `axle-guide-perf-hunt` for the method; this region's cost is compile time |
| Moving a mechanism into an engine | `axle-guide-kernel`, `axle-region-kernels` |
| Writing the change | `axle-guide-code`, `axle-guide-clean-code`, `axle-guide-tests`, `axle-guide-commit` |

## Verify

- `cargo test -p axle_cli --test integration` and `-- --ignored` (through `guard`)
- `for s in tools/watchdogs/check_*.sh; do bash "$s"; done; bash tools/watchdogs/test_watchdogs.sh`
- `cargo run -p axle_doccheck`; `cargo run -p axle_internal_lint`

A change here is done when its test was seen red without it, the area page says what the
code now does, the ledger entry it closes is deleted, and the definition of done in
`CLAUDE.md` is green.
