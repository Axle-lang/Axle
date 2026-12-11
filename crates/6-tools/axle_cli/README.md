# axle_cli

The `axle` command. It owns no compilation logic of its own — it resolves what
to compile, threads the phases, and turns every failure into something a person
can read.

## Commands

```bash
axle new     <NAME> [--lib] [--workspace]   # scaffold a package / workspace
axle build   [SOURCE] [-O LEVEL] [--release] [-o PATH] [--emit KIND] [--target TRIPLE] [--link-lib LIB] [--lib-path DIR] [--incremental] [--timings] [-v]
axle run     [SOURCE] [-O LEVEL] [--release] [--link-lib LIB] [--lib-path DIR] [--pie] [--features NAMES] [-- ARGS]
axle check   [SOURCE] [--target TRIPLE] [--features NAMES] [--deep]   # sema; --deep also lowers to verified LLVM IR (nothing linked or written)
axle ports   [SOURCE] [--target TRIPLE] [--features NAMES]   # which ports a project declares, and what each owes
axle fmt     [FILES...] [--check] [--diff] [--json]          # format in place; the three reporting modes write nothing
axle bench   <SOURCE> [-O LEVEL] [--runs N] [--min-seconds SECS] [--warmup N] [--compare cpp,rust,...] [--format text|json] [--output PATH]
axle profile [SOURCE] [-O LEVEL] [--frequency N] [-o FILE] [--timeout SECS] [--top N] [--features NAMES] [--sample] [-- ARGS]
```

`build` takes the whole cross-cutting flag set; `run`, `check` and `ports`
take the subset that changes what they *analyse* or *execute*, so the port a
build compiles is the port a check analyses and the listing marks:

| Flag | On | Effect |
|---|---|---|
| `--features NAMES` | `build` `run` `check` `ports` | turn features on in the **root** crate (comma-separated or repeated) |
| `--target TRIPLE` | `build` `check` `ports` | cross-compile; an unrecognised triple is rejected before codegen |
| `--target-cpu CPU` | `build` | tune for `znver3`, `skylake`, … or `native`; overrides the portable-baseline default |
| `--target-features F` | `build` | `+avx2,+fma`; names the feature axis, overriding the default |
| `--pie` | `build` `run` | force a position-independent executable, re-enabling ASLR on hardened distros |
| `--codegen-units N` | `build` | object files to build from, concurrently; `1` is the single-module reference, and every non-`binary` emit uses it regardless |
| `--alloc-stats` | `build` | count the *program's* allocations and print the tally to its stderr; costs a call and two atomics each, so measure time without it |
| `--timings` | `build` | per-phase timings on stderr; `-v` is the same plus the rest of the verbose output |
| `--incremental` | `build` | skip codegen + link on a cache hit (below); `run` never uses it, so a binary about to be executed is always built fresh |
| `--optimize` | `build` | legacy bool shortcut for `-O 2` |
| `--release` | `build` `run` | build in release mode: a project's `[profile.release]` governs instead of `[profile.dev]`, and both default to the release level (`3`). An explicit `-O` still wins; a single file, having no profile, compiles at the release level directly |

`new` scaffolds with `--lib` (a `src/lib.axle` library crate) or `--workspace`
(a root binary crate whose manifest carries the `[workspace]` table, plus a
`core` library it depends on) — the two are mutually exclusive.

`-O LEVEL` is `0`..`3`: `0` runs **no** optimisation at all — neither the HIR
transforms nor the LLVM pipeline — and is the level to compile at when the
question is whether an optimisation is responsible for something; `1` runs every
HIR transform with only the canonicalisation pipeline behind them; `2` and `3`
add LLVM's own. A project build that names none follows its `[profile]` table
(`[profile.dev]` or, under `--release`, `[profile.release]`) and falls back to
`1` for a plain build and `3` for a release one; a single file has no profile
and uses the same two defaults. `profile` defaults to `3`. `bench` is the one
command whose absent level means something other than a default value — it
sweeps the whole `0..3` range in a single invocation. `build` keeps
`--optimize` as a bool shortcut for `-O 2`, filling the level in only when the
user named none, so an explicit `-O 1` beside it still means 1.

`--emit KIND` stops the build at an intermediate stage and gives ten kinds:
`ast`, `hir`, `decisions` (the decision journal — what each instrumented pass
concluded and refused), `llvm` (textual IR after the LLVM pass pipeline),
`llvm-raw` (the IR exactly as codegen emitted it, before any LLVM pass),
`bitcode`, `asm`, `object`, `header` (a C header declaring the program's
`extern "C"` exports) and `binary` (the default).

`build`/`run`/`check`/`ports` accept either a single `.axle` file or a package
directory containing `axle.toml` (resolved through `axle_project` — `ports`
especially, since a port is declared in a manifest). `bench` / `profile`
consume `axle_bench` as a library (no separate binary). Exit codes: `0` success,
`1` user error (diagnostics rendered via `ariadne` + `colored` over sema's
span/source info).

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
5. axle_codegen::Compiler::compile_hir_to_binary   HirProgram → object (links axle_stdlib::STDLIB_BITCODE + axle_runtime::RUNTIME_BITCODE)
6. axle_link                      object + the four archives → binary, through in-process lld on Windows and ld.lld elsewhere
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
  allocation-stats, codegen-unit count, target triple / CPU / features, link
  libraries and search paths. Each list is fed length-prefixed, so `["ab"]` and
  `["a", "b"]` cannot collide.

The two key families carry a domain tag apiece, so a single-crate build and a
workspace build can never read one another's stamp.

`axle run` passes the flag as `false` on purpose: a binary that is about to be
*executed* is never served off a cache hit.

## Invariants

- **No `panic!` reaches the user.** An internal failure renders as "internal
  compiler error: …" with a bug-report link — a stack trace is not a diagnostic.
- Imports are resolved *before* sema, so analysis sees one merged `Program` and
  a cross-module name is resolved the same way a local one is.
- The linker is LLD, linked into the compiler on Windows and run as `ld.lld`
  through a `cc` driver elsewhere.

## See also

- [`docs/internal/overview/pipeline.md`](../../../docs/internal/overview/pipeline.md) — the phases this driver threads
- [`docs/internal/codegen/binary/linker.md`](../../../docs/internal/codegen/binary/linker.md) — the link line, and the order it depends on
