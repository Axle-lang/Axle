# 07 — CLI & build pipeline (`axle_cli`)

> **Layer** : L4 — orchestrator over the L1–L3 compiler crates.
> **Crate** : `crates/axle_cli/` (binary `axle`).
> **Source of truth** : `crates/axle_cli/src/{main.rs, pipeline.rs,
> errors.rs}`. This document describes the *shape* of the CLI and
> the build pipeline; for the exact flag list run `axle --help`.

---

## 1. Subcommands

The `axle` binary exposes five top-level subcommands. Each one
runs the same analysis pipeline (lex → parse → sema) and then
diverges on what artefact it produces.

| Command | Purpose | Pipeline stages run |
|---|---|---|
| `axle build <input.axle>` | Produce an artefact (binary by default; `--emit` overrides) | lex + parse + sema + codegen + emit |
| `axle run   <input.axle>`   | Compile to LLVM IR and execute it via `lli` | lex + parse + sema + codegen → `lli` |
| `axle check <input.axle>`   | Run analysis only, no codegen | lex + parse + sema |
| `axle bench <input.axle>`   | Compile + measure runtime perf, optionally vs C++/Rust | full pipeline + repeated execution |
| `axle profile <input.axle>` | Linux + `perf` flamegraph SVG | full pipeline + sampled run |

`axle init`, `axle fmt`, `axle lint` are not implemented today —
do not document them as available. The CLI parser only knows the
five subcommands above.

---

## 2. `axle build` — flags & emit kinds

`axle build` is the canonical entry point. The flags partition
into three groups:

**Output selection** (`crates/axle_cli/src/main.rs::CliEmitKind`,
mirrored in `axle_cli::pipeline::EmitKind`) :

| `--emit=…` | Artefact | Pipeline method |
|---|---|---|
| `binary` (default) | Native exe (`.exe` on Windows) | `compile_hir_to_binary` |
| `llvm`             | Textual LLVM IR (`.ll`)       | `compile_hir_to_ir_str` |
| `bitcode`          | LLVM bitcode (`.bc`)          | `compile_hir_to_bitcode` |
| `asm`              | Native assembly text (`.s`)   | `compile_hir_to_asm` |
| `object`           | Native object (`.o` / `.obj`, pre-link) | `compile_hir_to_object` |
| `hir`              | `{:#?}` debug dump of `HirProgram` | provisional pretty-print |
| `ast`              | `{:#?}` debug dump of `Program`    | runs lex+parse only |

The default output filename is derived from the input stem
(`hello.axle` → `hello.exe` / `hello.ll` / `hello.bc` / …) by
`default_output_for`. `-o` / `--output` overrides it.

**Optimisation** :

- `-O <0..3>` selects the IR optimisation level. `0` (default)
  disables every pass; `1..3` run LLVM's New Pass Manager via
  `Module::run_passes("default<O…>")`.
- `--optimize` is a legacy boolean alias for `-O 2` and is kept
  for backward compatibility.
- The codegen `OptLevel` (`crates/axle_codegen`) decides target-CPU
  selection : `-O 0` keeps `generic` for reproducible CI builds;
  `-O ≥ 1` switches to `host` for native tuning.

**Cross-compilation** :

- `--target <triple>` accepts the six host triples wired in
  `axle_codegen::TargetSpec::from_triple_str` :
  `x86_64-pc-windows-msvc`, `aarch64-pc-windows-msvc`,
  `x86_64-apple-darwin`, `aarch64-apple-darwin`,
  `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`.
- An unknown triple is rejected at the CLI layer before any
  pipeline stage runs. The error message lists the supported set.
- Sema's SIMD-capability check (`@vectorize(width: N)`, E0292) is
  fed the *host* capabilities today; per-triple feature detection
  is queued for when the explicit-target path needs it (see
  comment in `pipeline::run_analysis_pipeline`).

**Diagnostics** :

- `-v` / `--verbose` (count) and `--timings` both enable per-phase
  timing output to stderr (`[axle] lex …`, `[axle] parse …`,
  `[axle] sema …`).

---

## 3. Pipeline orchestration (`pipeline.rs`)

`PipelineOptions` is the per-invocation knob bundle :

```
opt_level : OptLevel       // -O level, defaults to O0
verbose   : u8             // -v count
timings   : bool           // --timings
target    : Option<TargetSpec>  // --target triple
```

`run_analysis_pipeline` runs lex → parse → sema and returns
`(Program, HirProgram)`. Every typed driver
(`run_pipeline_with_opts`, `compile_to_binary_with_opts`,
`compile_emit_with_opts`, `run_check_pipeline_with_opts`,
`analyze_capturing`) builds on top of it. Each stage prints its
own diagnostics through `axle_cli::errors` and returns
`Result<…, ()>` — the structured error vectors from
`axle_lexer` / `axle_parser` / `axle_sema` / `axle_codegen` are
absorbed at the CLI boundary, never bubbled up to `main`.

`make_compiler` is the single place that wires `PipelineOptions`
into an `axle_codegen::Compiler` (opt level + optional target).
Adding a new codegen knob means editing this one helper, not
every emit branch.

`analyze_capturing` is a test-facing variant that returns the
typed error vectors as `AnalysisOutcome::{Lexer, Parser, Sema}`,
so harnesses can assert on error codes (`EXPECT_ERROR: E0008`)
without parsing stderr.

---

## 4. Stdlib injection

The stdlib is **embedded in the `axle` binary** via two
`include_bytes!` blobs from `crates/axle_stdlib/build.rs` :

- `STDLIB_BITCODE` — pre-compiled LLVM bitcode of every non-native
  Axle function in the stdlib. Linked into the user module by
  `Compiler::link_with_stdlib` at codegen time.
- `STDLIB_METADATA` — `bincode`-serialised `StdlibMetadata`
  (signatures, types, prelude, internal lowered intrinsics).
  Sema reads this through `AnalyzeOptions::with_stdlib(…)` to
  populate the prelude and resolve compiler-lowered intrinsics.

The CLI calls `stdlib_metadata()` (a `OnceLock`) once per process
to deserialise the blob. The deserialiser **panics** if the blob
is corrupt — a corrupt stdlib must not silently degrade to an
inline shim and emit wrong code.

This is a strict R-03 boundary : `axle_sema` does not read files,
does not know where the stdlib lives, and is fed a fully-built
`StdlibMetadata`. The bitcode-and-blob model also removes the
old "load `.axle` files at user-compile time" path — there is
no `AXLE_STDLIB_DIR` lookup, no `read_dir` over a stdlib folder,
nothing on the user's filesystem.

---

## 5. Imports & cross-file resolution

The legacy `import { X } from "std/…"` syntax has been removed.
Cross-file visibility is **file-private** today : every
declaration is reachable within its own file only. The stdlib
exception to this rule is the prelude (defined in
`crates/axle_stdlib/axle/prelude.toml`), which auto-imports a
small set of symbols (`print`, `println`, `exit`, `now`,
`String`, `ArrayList`, the exception hierarchy, …) into every
user file.

A future `pub` / module-visibility design will reintroduce
explicit cross-file exports. The roadmap entry lives in
`.claude/roadmap/remaining.md`.

There is no Axle-level project manifest today (no
`axle.config.json`, no `Axle.toml`); every build is per-file and
all knobs flow through the CLI flags described in §2.

---

## 6. Codegen → binary (`axle_codegen::binary`)

R-05 (rule from `00-SETUP.md`) : every IR-to-binary step lives
inside `axle_codegen`. `axle_cli` never spawns `llc`, `as`, or
`lld` directly. The entry points are the
`Compiler::compile_hir_to_*` family, each of which :

1. Lowers `HirProgram` to an LLVM `Module`.
2. Runs the configured optimisation passes.
3. Either serialises the module (IR / bitcode / asm / object) or
   chains through linking.

Linking uses **lld** through three platform-specific drivers
inside `axle_codegen::binary` :

- Windows MSVC : `lld-link.exe` directly.
- ELF / Mach-O : `cc -fuse-ld=lld` (clang/gcc as the driver),
  with a fallback on `ld.lld-NN` if needed.

Library lookup (`axle_runtime`, platform deps such as `pthread`,
`m`, `dl`, `ws2_32`, `userenv`) is handled by
`binary/lib_lookup.rs` and passed to the driver as a flat list.

`axle_run` uses a different code path: it asks for `--emit=llvm`
internally and pipes the result to `lli` for JIT execution.
This bypasses linking entirely, at the cost of needing `lli`
installed.

---

## 7. Error rendering

Diagnostics are rendered by `axle_diagnostics` + the `colored`
crate — **not** by `ariadne` (which is not a workspace
dependency). Every error carries `(code, severity, span,
message, hint)` and is keyed by a phase-specific code :

- Sema : `crates/axle_sema/src/error/code.rs` (`E0001`, `E0005`,
  `E0008`, `E0009`, `E0013`, `E0014`, `E028x`, `E050x`, `E0517`,
  `E0700`-`E0705`, `E0292`, …).
- Codegen : `crates/axle_codegen/src/error/code.rs`.
- Lexer / Parser : their own `ErrorCode` enums.

No-color output is selected automatically when stderr is not a
TTY. The legacy `--no-color` global flag is not wired today.

---

## 8. `axle bench` and `axle profile` (perf tooling)

`axle bench` lives in `crates/axle_bench` and is invoked through
`axle bench`. It :

1. Compiles the input at the requested `-O` level (or sweeps
   `O0..O3` if `-O` is omitted).
2. Optionally compiles the same program in C++ and/or Rust if
   `--compare cpp,rust` is passed and `<stem>.cpp` / `<stem>.rs`
   sit next to the `.axle` source.
3. Runs each variant `--runs` times after `--warmup` warmups.
   `--min-seconds` auto-sizes the run count.
4. Emits either a coloured live table (`--format text`, default,
   streams variant rows as they finish on a TTY) or structured
   JSON (`--format json`, written to `--output` or stdout).

`axle profile` is **Linux + `perf` only**. It compiles at the
chosen `-O`, runs the binary under `perf record` at the requested
`--frequency Hz`, then folds the samples into a flamegraph SVG.
A `--timeout` guards against runaway profiled processes.

Both subcommands embed a host snapshot (CPU, RAM, governor, axle
version) so reports are reproducible.

---

## 9. Validation checklist

- [ ] `axle build hello.axle && ./hello` prints "Hello, Axle!"
- [ ] `axle run hello.axle` JIT-executes via `lli`
- [ ] `axle check main.axle` runs sema, no artefact written
- [ ] `axle build --emit=llvm` produces a `.ll` file
- [ ] `axle build --emit=object` produces a `.o`/`.obj` file
- [ ] `axle build -O 3` runs LLVM's `default<O3>` pipeline
- [ ] `axle build --target x86_64-unknown-linux-gnu` cross-compiles
- [ ] An unknown `--target` triple is rejected before sema runs
- [ ] Files without `.axle` extension → clear error
- [ ] Diagnostics carry codes (`E0001`, `E0005`, …) and source
      spans rendered with `colored` on a TTY
- [ ] Stdlib is loaded from the embedded `STDLIB_METADATA` /
      `STDLIB_BITCODE` blobs — no stdlib folder lookup on disk
- [ ] No `Command::new("llc")` / `Command::new("lld")` in
      `axle_cli` (the `lli` invocation in `axle run` is the
      single allowed exception)
- [ ] `axle bench --compare cpp,rust --format json` writes a
      well-formed report with host snapshot

**Next** → [08-STDLIB.md](08-STDLIB.md)
