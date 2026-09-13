# axle_cli

The `axle` command. It owns no compilation logic of its own — it resolves what
to compile, threads the phases, and turns every failure into something a person
can read.

## Commands

```bash
axle new     <NAME> [--lib] [--workspace]   # scaffold a new package / workspace
axle build   [SOURCE] [--opt-level N] [-o PATH] [--emit KIND] [--target TRIPLE] [--link-lib LIB] [--incremental] [--timings] [--verbose]
axle run     [SOURCE] [--opt-level N]
axle check   [SOURCE]                        # sema only, no codegen
axle bench   [SOURCE] [--compare cpp,rust,...] [--format text|json] [--warmup N]
axle profile [SOURCE] [--frequency N] [--output FILE.svg] [--timeout SECS]
```

`build`/`run`/`check` accept either a single `.axle` file or a package directory containing `axle.toml` (resolved through `axle_project`). `--emit` stops the build at an intermediate stage (`ast`, `hir`, `llvm`, `bitcode`, `asm`, `object`, `binary`). `bench` / `profile` consume `axle_bench` as a library (no separate binary). Exit codes: `0` success, `1` user error (diagnostics rendered via `ariadne` + `colored` over sema's span/source info).

## What is here

`main.rs` and `cli_args.rs` are the clap surface, `commands/` one module per
subcommand, and `pipeline/` the end-to-end orchestration with its `--emit`
staging and per-pass profiling. `project.rs` and `manifest.rs` load `axle.toml`
and scaffold what `axle new` writes. `errors.rs` renders diagnostics through
ariadne.

Four modules answer questions the build asks around the compile:
`build_cache.rs` holds the `--incremental` stamp (below), `stdlib_guard.rs`
checks at startup whether the standard library baked into this `axle` still
matches the sources on disk, and `profile_map.rs` plus `profile_dump.rs` join a
run's samples to the function names the build recorded. `port_audit.rs` reports
what a build asks of a crate's ports beyond compiling one of them.

## Pipeline (build path)

```
1. Read source(s) + resolve imports
2. axle_lexer::tokenize           per file
3. axle_parser::parse             per file → Program
4. axle_sema::analyze_with_opts   merged Program → HirProgram
5. axle_codegen::compile          HirProgram → .o (links axle_stdlib::STDLIB_BITCODE + axle_runtime::RUNTIME_BITCODE)
6. lld-link / ld.lld subprocess   .o + libaxle_runtime.a + libaxle_stdlib.a → binary
```

Any phase failure prints all diagnostics with source context and exits `1`.

## Build cache (`--incremental`)

Opt-in and whole-artefact: `axle build --incremental` skips codegen **and** the
link when nothing that determines the output moved since the last successful
build. A 16-hex-digit FNV-1a-64 key is written to `<output dir>/.axle-cache/`,
beside the artefact it describes, and the build is skipped only when the stamp
holds that exact key *and* the artefact is still on disk.

The contract is one-directional: this cache may cost a rebuild that was not
strictly necessary, and may never serve a stale artefact. Every doubt — no
stamp, an unreadable one, a missing artefact — degrades to "rebuild", and
anything that can change the emitted bytes is folded into the key:

- the compiler's own identity: version string, embedded-stdlib source
  fingerprint, and the `axle` executable's mtime, so any relinked compiler
  invalidates every stamp on disk;
- the resolved source. On the single-file and single-crate paths that is one
  merged translation unit. On the **multi-crate** path it is every member
  crate — its position in the dependency order, id, name, kind, dependency
  aliases, source and `[link]` entries — because the same texts in another
  order are a different program, and because the driver's flat union of link
  libraries does not record which manifest declared one;
- the request: input path, output path, emit kind, optimisation level, PIE,
  target triple / CPU / features, link libraries and search paths. Each list is
  fed length-prefixed, so `["ab"]` and `["a", "b"]` cannot collide.

The two key families carry a domain tag apiece, so a single-crate build and a
workspace build can never read one another's stamp.

`axle run` passes the flag as `false` on purpose: a binary that is about to be
*executed* is never served off a cache hit.

## Invariants

- **No `panic!` reaches the user.** An internal failure renders as "internal
  compiler error: …" with a bug-report link — a stack trace is not a diagnostic.
- Imports are resolved *before* sema, so analysis sees one merged `Program` and
  a cross-module name is resolved the same way a local one is.
- The linker is a subprocess, never linked in: `lld-link` on Windows, `ld.lld`
  elsewhere.

## See also

- [`.claude/docs/overview/pipeline.md`](../../../.claude/docs/overview/pipeline.md) — the phases this driver threads
- [`.claude/docs/codegen/binary/linker.md`](../../../.claude/docs/codegen/binary/linker.md) — the link line, and the order it depends on
