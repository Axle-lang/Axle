# XX — Benchmarking & Profiling (`axle_bench`)

> Native benchmarking and profiling for the Axle compiler. Powers
> `axle bench` and `axle profile` subcommands with zero external
> dependencies (no `hyperfine`, no `time(1)` shell-out).

## 1. Purpose

`axle_bench` orchestrates the full *compile + measure* loop for an
Axle source file across optimisation levels and (optionally) sibling
implementations in C++ and Rust. It produces a structured report that
the CLI renders either as a coloured terminal table or as machine-
readable JSON for downstream tooling.

The crate intentionally does **not** re-implement the build pipeline:
it spawns `axle build` as a subprocess so the "what does compiling an
Axle file mean" answer stays in `axle_codegen` and `axle_cli`. See
`07-CLI-BUILD.md` for the build pipeline and `06-CODEGEN.md` for the
LLVM lowering.

Layer: **L4** (handlers / orchestration). Depends on `axle_common`
plus the runtime crates it spawns; no L1–L3 invariants flow through it.

---

## 2. Crate Layout

```text
crates/axle_bench/src/
├── lib.rs            Re-exports: BenchSpec, run_benchmark[…], Stats, Lang, …
├── consts.rs         All literal strings (column names, flags, env vars,
│                     schema_version=1, scratch-binary suffixes)
├── runner.rs         Orchestration: BenchSpec, BenchEvent, run_benchmark,
│                     run_benchmark_with_progress, derive_run_count, MAX_AUTO_RUNS
├── process.rs        Cross-platform time_command + RunOutcome
├── stats.rs          Stats struct + from_samples + with_cpu_breakdown + with_peak_rss
├── meta.rs           Snapshot (host OS/arch, CPU count, axle/clang/rustc versions)
├── lang/
│   ├── mod.rs        Lang enum, parse_compare_list, probe_compiler
│   ├── axle.rs       build_axle_build_command  (`axle build … -O N -o …`)
│   ├── cpp.rs        build_cpp_command         (clang++ -std=c++20 -march=native -ON)
│   └── rust.rs       build_rust_command        (rustc --edition=2021 -C target-cpu=native -C opt-level=N)
├── report/
│   ├── mod.rs        BenchReport, LangReport, make_lang_report, to_text/to_json
│   ├── text.rs       Coloured terminal table (header / row / footer split for streaming)
│   └── json.rs       Stable serialisation behind schema_version
├── error/
│   ├── mod.rs        BenchError (thiserror enum)
│   └── msg.rs        Diagnostic factories (canonical-home rule)
└── profile/
    ├── mod.rs        ProfileSpec, ProfileReport, cfg-dispatched profile_program
    ├── linux.rs      perf record + perf script
    ├── windows.rs    blondie ETW + symsrv setup
    └── flamegraph.rs Inferno fold/render shared by both
```

### 2.1 Module Roles

| Module | Responsibility |
|--------|----------------|
| `consts` | Single home for every magic string. `BENCH_BIN_OPT_SEP`, column names, flag tokens, `SCHEMA_VERSION`. |
| `runner` | Drives compile → warmup → measure loops, emits `BenchEvent`s, validates output equivalence across variants, assembles the `BenchReport`. |
| `process` | The only place that talks to the OS scheduler. Captures wall-clock + user/system CPU + peak RSS in one syscall (Windows: handle-based; Unix: `wait4`). |
| `stats` | Pure descriptive statistics. Mean / median / population stddev / min / max + optional CPU and RSS aggregates. Errors with `BenchError::NoSamples` on empty input. |
| `meta` | Best-effort snapshot of the host (OS, arch, CPU count, tool versions). Never fails — falls back to `"unknown"`. |
| `lang/*` | Per-language descriptors + argv builders. One module per supported toolchain (Axle / C++ / Rust). |
| `report/*` | Serialisation. Text formatter is split into `format_header` + `format_variant_row` + `format_footer` so the CLI can stream rows live as each variant finishes. JSON is versioned. |
| `error/*` | `BenchError` (thiserror) + factory functions. No inline `format!` at diagnostic sites — see `CLAUDE.md` §canonical home. |
| `profile/*` | Cfg-dispatched flamegraph generation. Unsupported platforms return `BenchError::ProfilerUnavailable`. |

---

## 3. CLI Surface

```text
axle bench <input.axle>
    [--runs N]                 # samples per variant; default = 10
    [--warmup K]                # discarded warmup runs; default = 3
    [--min-seconds S]           # auto-inflate runs to hit budget S
    [--compare cpp,rust]        # add sibling-source variants
    [--format json|text]        # default text
    [--output PATH]             # default stdout
    [-O N]                      # restrict to one opt level (else 0..=3)

axle profile <input.axle>
    [-O N]                      # opt level for the profiled binary
    [--frequency HZ]            # sampler rate
    [--output PATH.svg]         # flamegraph destination
    [--timeout SECS]            # hard cap on the profiled run
```

The CLI translates these flags into `BenchSpec` / `ProfileSpec` and
calls `run_benchmark_with_progress` (or `profile_program`). Streaming
event handling is done via the `BenchEvent` enum:

| Variant | When |
|---------|------|
| `VariantStarted { lang, opt_level }` | Before compile of one `(lang, opt)` pair. |
| `VariantFinished(&LangReport)` | After measurement, before the next variant. |
| `VariantSkipped { lang, reason }` | Compiler missing, sibling source missing, or compile/runtime error in a comparison source. The Axle baseline never skips. |

A localised failure on a comparison variant (missing toolchain,
compile error in `.cpp` / `.rs`, runtime exit ≠ 0) downgrades to a
warning in `BenchReport.warnings`; the rest of the matrix continues.
Genuine I/O failures still bubble up as `BenchError::Io`.

---

## 4. Cross-Platform Timing

`process::time_command` is the only place that measures CPU. It
returns `RunOutcome { elapsed_ms, user_ms, system_ms, max_rss_kb,
status, stdout, stderr }`.

| Host | Implementation |
|------|----------------|
| **Windows** | `GetProcessTimes(handle, …)` after `wait()` returns, against the still-live child handle. Peak working-set comes from `GetProcessMemoryInfo().PeakWorkingSetSize`, converted bytes → KB to match the Linux `ru_maxrss` unit. |
| **Linux** | `wait4(pid, &mut status, 0, &mut rusage)` — wall-clock around the spawn/wait, `ru_utime` / `ru_stime` for CPU, `ru_maxrss` (already KB) for peak RSS. |
| **macOS / iOS** | Same `wait4` path; `ru_maxrss` is in **bytes** on Darwin (BSD heritage), so we `div_ceil(1024)` to KB. Selected by `target_os`, not feature detection. |
| **Other targets** | Wall-clock only via `cmd.output()`; CPU + RSS slots return `None`. |

`unsafe` blocks each carry a `// SAFETY:` comment naming the specific
invariant (handle lifetime, struct write-on-success).

---

## 5. Statistical Model

`Stats::from_samples(Vec<f64>)` computes:

| Field | Formula |
|-------|---------|
| `mean_ms` | arithmetic mean |
| `median_ms` | middle element (or mean of two middles for even *n*) |
| `stddev_ms` | population stddev: √( Σ(xᵢ − μ)² / n ) |
| `min_ms` / `max_ms` | extremes from the sorted samples |
| `samples_ms` | the raw vector (kept so JSON consumers can re-aggregate) |

Two opt-in builder methods layer on per-run aggregates:

- `with_cpu_breakdown(&[Option<f64>], &[Option<f64>])` →
  `mean_user_ms` / `mean_system_ms` as the **mean of present values**
  (None entries skipped, not coerced to 0). The slot stays `None`
  when every run reported `None`.
- `with_peak_rss(&[Option<u64>])` → `peak_max_rss_kb` as the **max
  of present values**. Max — not mean — because the user wants the
  worst-case footprint surfaced; averaging would hide a one-off
  spike.

### 5.1 Run-Count Auto-Inflation

When `--min-seconds S` is set, `derive_run_count` estimates per-run
cost from the **median** of the warmup samples (not the mean: cold
first runs skew arithmetic averages high, leading to under-counting)
and sizes the measurement loop to hit the budget. Clamped to
`[runs, MAX_AUTO_RUNS]` where `MAX_AUTO_RUNS = 5000` — even a 1 µs
program would otherwise demand 30M runs at `--min-seconds 30`.

When `--min-seconds` is unset, `runs` is honoured verbatim.

---

## 6. Output Formats

### 6.1 Terminal Table

`BenchReport::to_text()` renders a coloured table. Columns:

| Column | Source | Format |
|--------|--------|--------|
| `lang` | `LangReport.language` | `"axle"`, `"cpp"`, `"rust"` |
| `opt` | `LangReport.opt_level` | `-O0` … `-O3` |
| `compile (ms)` | `compile.mean_ms ± compile.stddev_ms` | `7.2 ± 5.2` |
| `exec (ms)` | `exec.mean_ms ± exec.stddev_ms` | `7.2 ± 5.2` |
| `user` | `exec.mean_user_ms` | `XX.XXms` or `n/a` |
| `system` | `exec.mean_system_ms` | `XX.XXms` or `n/a` |
| `max ram` | `exec.peak_max_rss_kb` | `NNNN KB` or `n/a` |
| `size` | `LangReport.binary_size_bytes` | bytes |

Header / row / footer factories are exposed independently
(`format_header`, `format_variant_row`, `format_footer`) so
`run_benchmark_with_progress` can stream a row to the terminal as
each variant lands without buffering the whole sweep.

The footer surfaces `BenchReport.warnings` (skipped variants) and a
banner when `outputs_match == false` — the runner CRLF→LF normalises
and trims trailing whitespace before the byte-equality check, so
end-of-line differences alone don't trip the banner.

### 6.2 JSON

`BenchReport::to_json()` serialises through `serde_json` with stable
field names. Top-level shape:

```text
schema_version: 1                         // bump on breaking changes
input: "<path>"
variants: [LangReport, …]                 // one per (lang, opt)
outputs_match: bool
warnings: [String, …]
meta: Snapshot                            // host OS/arch, CPU count,
                                          // axle/clang/rustc versions,
                                          // unix timestamp
```

Each `LangReport` carries its own `compile` and `exec` `Stats` plus
`binary_size_bytes` and `first_stdout`. `Stats` fields with `None`
are omitted (`#[serde(skip_serializing_if = "Option::is_none")]`).

Bumping `consts::SCHEMA_VERSION` is the contract with external
consumers — every externally-visible payload change must bump it.

---

## 7. Profile Subcommand

`axle profile` compiles a program then samples its execution and
emits a flamegraph SVG. Cfg-dispatched:

| Platform | Backend | Notes |
|----------|---------|-------|
| Linux | `perf record` + `perf script` + Inferno | DWARF call-graph (`--call-graph dwarf`). Requires `perf` on PATH and CAP_PERFMON / `kernel.perf_event_paranoid` permissive enough for the sampler. |
| Windows | `blondie` (ETW) + Inferno | Sets up `_NT_SYMBOL_PATH` against the Microsoft symbol server (`srv*<localappdata>/axle/symbols*https://msdl.microsoft.com/...`) so external DLLs resolve. PDB emission is gated by `AXLE_DEBUG_INFO=1` in `axle_codegen::binary::linker`. |
| Other | — | `BenchError::ProfilerUnavailable` with an actionable message. No panic, no half-baked output. |

`flamegraph.rs` is the only place that touches Inferno. Both backends
fold their sample stream into the format Inferno expects, then hand
it to the renderer with the `FLAMEGRAPH_TITLE` constant. Failures
from Inferno surface as `BenchError::FlamegraphFailed`.

`ProfileReport` is JSON-serialisable with the same `schema_version`
discipline as `BenchReport`.

---

## 8. Error Surface

```text
BenchError::CompileFailed     { lang, code, stderr }
BenchError::ExecFailed        { lang, code, stderr }
BenchError::Io(io::Error)
BenchError::MissingComparisonSource { lang, path }
BenchError::CompilerNotFound  (String)
BenchError::ProfilerUnavailable (String)
BenchError::NoSamples         (String)
BenchError::UnknownLang       (String)
BenchError::FlamegraphFailed  (String)
```

Every diagnostic string is constructed by a function in
`error::msg::*`. Inline multi-line `format!(` at the diagnostic
site is forbidden (CLAUDE.md §canonical home).

---

## 9. Validation

- [ ] `cargo build -p axle_bench` clean.
- [ ] `cargo test -p axle_bench` green on Windows + Linux + macOS.
- [ ] `axle bench tests/debug/intensive.axle --compare cpp,rust --format json` produces parseable JSON with `schema_version == 1`.
- [ ] `axle profile tests/debug/intensive.axle -o flame.svg` produces a non-empty SVG on Linux + Windows; returns `ProfilerUnavailable` cleanly on macOS.
- [ ] `--min-seconds` honours the floor (`runs`) and the cap (`MAX_AUTO_RUNS`).
- [ ] `outputs_match == false` surfaces in both text footer and JSON when one variant prints a different stdout.
- [ ] Streaming: `run_benchmark_with_progress` emits `VariantStarted` / `VariantFinished` / `VariantSkipped` in order, exactly once per variant.
