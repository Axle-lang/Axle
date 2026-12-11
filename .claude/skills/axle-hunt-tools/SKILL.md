---
name: axle-hunt-tools
description: "Bug-hunt map of the drivers and developer tools — `axle_cli` (commands, pipeline, the whole-artefact build cache, exit codes), `axle_project` (manifest, dependency and port resolution), `axle_fmt` (the formatter and its fixed-point contract), `axle_lsp` (positions, cached HIR, panic trapping), `axle_mcp` (bounded execution, sandbox, the release binary), `axle_bench`, and the dev crates (`axle_doccheck`, `axle_internal_lint`, `axle_doc`). Where paths, encodings, subprocesses, caches and panics fail. Use when auditing or changing a driver or tool."
---

# Hunting in the drivers and tools

Part of `axle-guide-bug-hunt`. These crates own **no language semantics**, so their bugs are about
the world around the compiler: paths and encodings, processes and timeouts, caches and staleness,
and the promise that no internal panic reaches a user.

## The region

`axle_cli` (`commands/{new,build,run,check,ports,fmt,bench,profile}`, `pipeline/`, `build_cache.rs`), `axle_project`,
`axle_fmt`, `axle_lsp`, `axle_mcp` (`compile/`, `introspect/`, `tools/`), `axle_bench`, `axle_doc`,
`axle_doccheck`, `axle_internal_lint`.

## Read first

- @crates/6-tools/axle_cli/README.md (the pipeline it threads, the cache contract, the "no `panic!` reaches the user" invariant), @crates/6-tools/axle_project/README.md, @crates/6-tools/axle_fmt/README.md, @crates/7-dev/axle_mcp/README.md
- @docs/internal/fmt/README.md and @docs/internal/fmt/ast-trivia.md, @docs/internal/lsp/README.md, @docs/internal/lsp/project-model.md, @docs/internal/overview/ports.md, @docs/internal/overview/doc-integrity.md
- `axle-guide-ecosystem` — what each tool owns.

## Relations worth knowing (discovered, not assumed)

- **One diagnostics → wire conversion**: spans become LSP ranges in `axle_diagnostics::SourceMap` (`span_to_lsp_range`, `column_bytes_to_utf16`, `column_utf16_to_bytes`) and the reverse in `axle_lsp::session::conversions::position_to_offset`. Everything position-dependent must go through them; an addition of a raw column drifts every hint after the first multi-byte character on a line.
- **The LSP traps handler panics** (`with_doc` runs the closure under `catch_unwind` and returns a fallback). That keeps the server alive and also **masks** the bug: a trapped panic must be logged with its location, and the fallback must be a safe, visibly degraded answer, never a plausible wrong one.
- **`axle_project` is shared by the batch build and the editor** so module resolution cannot drift between them; an unrecognised manifest key is *ignored* rather than reported — a typo is silent.
- **The build cache is whole-artefact and opt-in** (`--incremental`): a 64-bit FNV-1a key of everything that determines the output is stamped beside the artefact. Audit what is *in* the key (compiler version, flags, target, features, every source and dependency, the linked archives, the stdlib bitcode), that it is verified against the artefact, and that a cache hit can never survive a changed input; FNV is not collision-resistant, so the key must not be the only guard where an attacker or a rename can choose inputs.
- **`axle_mcp` runs the RELEASE binary**, bounded by a hard timeout and a 256 KiB output cap; sandbox writes are confined to `<tmp>/axle-mcp/` and reject separators and `..`.
- **The formatter's contract is a fixed point and semantic identity**: formatting a formatted file changes nothing, and the program re-parses to the same AST; on a lex or parse error the file is left untouched. `preserves_the_program` holds the repository corpus.

## How a bug is born here

- **Paths**: Windows UNC and `\\?\` prefixes, drive letters, mixed separators, case-insensitivity, a symlink loop, a path with spaces or non-UTF-8; canonicalisation that differs between the cache key and the build.
- **Text**: CRLF vs LF in a rewritten file (a formatter or `--write` that normalises line endings changes the diff), a BOM, a final-newline policy, tabs, a non-ASCII identifier.
- **Processes**: the linker or the compiled program hanging, an unread pipe deadlocking, a signal exit mapped to the wrong code, temp files left behind or raced (two builds into the same output), a child inheriting a handle.
- **Panics as UX**: an internal panic rendered raw; `unwrap` on `current_dir`, an environment variable, a metadata read.
- **Staleness**: a cache hit after a changed dependency, an LSP answering from a cached HIR older than the buffer, an MCP tool answering from an old compiler.
- **Exit codes and flags**: a subcommand whose success/failure disagrees with its output; a flag documented in `docs/public/toolchain/cli.md` and not implemented, or the reverse.

## Census

- `Grep` `unwrap\(\)|expect\(|panic!|unreachable!|process::exit` in `src/` of each tool.
- `Grep` `to_string_lossy|to_str\(\)` on paths; `Grep` `\\\\\\\\|"/"|'/'` literal separators.
- `Grep` `catch_unwind|AssertUnwindSafe` — each trap: is it logged, is the fallback honest?
- `Grep` `Command::new|spawn\(|wait\(|wait_with_output` — timeouts and pipe draining.
- `Grep` `fs::(write|rename|remove)` — atomicity and cleanup.
- `Grep` `as (u16|u32|i32)` on columns and offsets.

## Tests to grow

CLI integration tests per subcommand and exit code (including the no-panic invariant on a deliberately corrupt input); cache tests that change *each* input class and assert a rebuild; path tests with spaces, UNC prefixes and non-ASCII; fmt idempotence and semantic-identity properties over the whole sample corpus; LSP position round-trip tests over multi-byte lines and surrogate pairs; MCP tests for the timeout, the output cap and the sandbox escape attempts; a lint-pass test per rule with both an accepting and a rejecting fixture (`axle_internal_lint`, `tools/watchdogs/fixtures/`).

## Reports

`.claude/audit/tools/TOOLS_<crate>_<subfolder>_<subject>_<date>.md` (`cli_commands`, `cli_build_cache`, `project`, `fmt`, `lsp`, `mcp`, `bench`, `doccheck`, `internal_lint`).
