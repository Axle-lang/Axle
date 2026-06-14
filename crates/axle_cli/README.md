# axle_cli

**Layer L4** — `axle` command-line driver.

Orchestrates the full pipeline: source files → lexer → parser → sema → codegen → object → linker → binary.

## Public surface

```bash
axle build   [SOURCE] [--opt-level N] [--out PATH]
axle run     [SOURCE] [--opt-level N]
axle check   [SOURCE]                 # sema only, no codegen
axle bench   [SOURCE] [--compare cpp,rust,...] [--format text|json] [--warmup N]
axle profile [SOURCE] [--frequency N] [--output FILE.svg] [--timeout SECS]
```

`bench` / `profile` consume `axle_bench` as a library (no separate binary). Exit codes: `0` success, `1` user error (
diagnostics rendered via `colored` + sema's span/source info).

## Module map

| File          | Role                                                                                    |
|---------------|-----------------------------------------------------------------------------------------|
| `main.rs`     | clap entrypoint + subcommand dispatch (`Build` / `Run` / `Check` / `Bench` / `Profile`) |
| `lib.rs`      | Re-exports for integration tests                                                        |
| `pipeline.rs` | End-to-end orchestration                                                                |
| `errors.rs`   | CLI-side error wrapping + ariadne rendering                                             |

### Library API (`pipeline.rs`)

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

## Invariants

- No `panic!` reaches the user — internal errors render as "internal compiler error: …" with bug-report link
- Imports are resolved before sema (single merged `Program`)
- Linker selection: `lld-link` on Windows, `ld.lld` elsewhere — invoked as a subprocess, not linked in

## Dependencies

L1-L3: `axle_diagnostics`, `axle_lexer`, `axle_parser`, `axle_ast`, `axle_sema`, `axle_hir`, `axle_codegen`,
`axle_stdlib` (embedded bitcode + metadata), `axle_runtime` (runtime bitcode), `axle_bench` (library backing `bench` /
`profile` subcommands).

External: `clap`, `colored`, `bincode`.

## See also

- `.claude/docs/overview/pipeline.md`
- `.claude/docs/codegen/binary/linker.md`
