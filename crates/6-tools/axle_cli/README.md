# axle_cli

**Layer L4** — `axle` command-line driver.

Orchestrates the full pipeline: source files → lexer → parser → sema → codegen → object → linker → binary.

## Public surface

```bash
axle new     <NAME> [--lib] [--workspace]   # scaffold a new package / workspace
axle build   [SOURCE] [--opt-level N] [-o PATH] [--emit KIND] [--target TRIPLE] [--link-lib LIB] [--incremental] [--timings] [--verbose]
axle run     [SOURCE] [--opt-level N]
axle check   [SOURCE]                        # sema only, no codegen
axle bench   [SOURCE] [--compare cpp,rust,...] [--format text|json] [--warmup N]
axle profile [SOURCE] [--frequency N] [--output FILE.svg] [--timeout SECS]
```

`build`/`run`/`check` accept either a single `.axle` file or a package directory containing `axle.toml` (resolved through `axle_project`). `--emit` stops the build at an intermediate stage (`ast`, `hir`, `llvm`, `bitcode`, `asm`, `object`, `binary`). `bench` / `profile` consume `axle_bench` as a library (no separate binary). Exit codes: `0` success, `1` user error (diagnostics rendered via `ariadne` + `colored` over sema's span/source info).

## Module map

| File / dir      | Role                                                                                      |
|-----------------|-------------------------------------------------------------------------------------------|
| `main.rs`       | clap entrypoint + subcommand dispatch (`New` / `Build` / `Run` / `Check` / `Bench` / `Profile`) |
| `cli_args.rs`   | clap argument structs (`Cli`, `Commands`, `EmitKind`)                                      |
| `lib.rs`        | Public module surface for integration tests                                               |
| `commands/`     | One module per subcommand (`new`, `build`, `run`, `check`, `bench`, `profile`)             |
| `pipeline/`     | End-to-end orchestration + `--emit` staging + per-pass profiling                          |
| `project.rs` + `manifest.rs` | `axle.toml` loading + package/workspace scaffolding for `axle new`            |
| `build_cache.rs` | The `--incremental` stamp: the build key, the skip decision, the post-build record |
| `errors.rs`     | CLI-side error wrapping + ariadne rendering                                               |

### Library API (`pipeline/`)

```rust
pub struct PipelineOptions { /* opt-level, sema toggles, output paths */ }

pub fn run_pipeline           (source: &str, path: &str) -> Result<String, ()>;
pub fn run_pipeline_with_opts (source: &str, path: &str, opts: PipelineOptions) -> Result<String, ()>;
pub fn run_check_pipeline     (source: &str, path: &str) -> Result<(), ()>;
pub fn run_check_pipeline_with_opts(source: &str, path: &str, opts: PipelineOptions) -> Result<(), ()>;
pub fn analyze_capturing      (source: &str, path: &str) -> AnalysisOutcome;
pub fn compile_to_binary      (source: &str, path: &str, output: &str) -> Result<(), ()>;
pub fn compile_to_binary_with_opts(/* ... */) -> Result<(), ()>;
pub fn compile_emit_with_opts (/* ... */) -> Result<(), ()>;
```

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

- No `panic!` reaches the user — internal errors render as "internal compiler error: …" with bug-report link
- Imports are resolved before sema (single merged `Program`)
- Linker selection: `lld-link` on Windows, `ld.lld` elsewhere — invoked as a subprocess, not linked in

## Dependencies

L1-L3: `axle_common`, `axle_diagnostics`, `axle_lexer`, `axle_parser`, `axle_ast`, `axle_sema`, `axle_hir`,
`axle_project` (manifest + import resolution), `axle_codegen`, `axle_stdlib` (embedded bitcode + metadata),
`axle_runtime` (runtime bitcode), `axle_bench` (library backing `bench` / `profile` subcommands).

External: `clap`, `colored`, `ariadne`, `bincode` (+ `windows-sys` for the RSS probe on Windows).

## See also

- `.claude/docs/overview/pipeline.md`
- `.claude/docs/codegen/binary/linker.md`
