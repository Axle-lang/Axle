# axle_bench

**Layer L4** — Benchmarking + profiling harness for Axle programs.

**Library only** — no own binary. `axle_cli` consumes this crate to back the `axle bench` / `axle profile` subcommands.

## Public API

```rust
pub use lang::Lang;
pub use process::{time_command, RunOutcome};
pub use profile::{profile_program, ProfileReport, ProfileSpec};
pub use report::{BenchReport, LangReport};
pub use runner::{run_benchmark, run_benchmark_with_progress, BenchEvent, BenchSpec};
pub use stats::Stats;
pub use error::BenchError;

pub mod compare { pub use crate::lang::*; }
```

## Invocation (via CLI)

```bash
axle bench   <SOURCE> [--compare cpp,rust,go,...] [--format text|json] [--warmup N] [--iters N]
axle profile <SOURCE> [--frequency N] [--output FILE.svg] [--timeout SECS]
```

Outputs:
- **bench** — wall-clock min/median/p95/max + std dev per (lang × opt-level) variant; optional JSON
- **profile** — perf-based flamegraph SVG (Linux only); samples + capture window configurable

## Module map

| Dir / file   | Role                                                                                                        |
|--------------|-------------------------------------------------------------------------------------------------------------|
| `lib.rs`     | Re-exports + library API for embedding                                                                      |
| `consts.rs`  | Tunables (default iters, warmup, timeout)                                                                   |
| `meta.rs`    | Source metadata extraction (line count, hash)                                                               |
| `process.rs` | Subprocess spawning + I/O capture + timeout enforcement                                                     |
| `runner.rs`  | Bench loop (warmup → measure → aggregate)                                                                   |
| `stats.rs`   | min/median/p95/max/std-dev + outlier rejection                                                              |
| `lang/`      | Per-language adapters (`axle.rs`, `cpp.rs`, `rust.rs`) — for cross-lang comparisons                         |
| `profile/`   | perf-based profiler integration (Linux only) — captures samples + materialises flamegraph SVG via `inferno` |
| `report/`    | Human + JSON + markdown formatting                                                                          |
| `error/`     | Bench-specific error types                                                                                  |

## Invariants

- Warmup iterations are discarded from stats
- Subprocess timeout enforced — runaway programs killed cleanly
- Stats use a stable rng seed when sampling — runs are reproducible
- Never reports "success" if the bench process exited non-zero

## Dependencies

No Axle internal deps (`axle_cli` invokes us, not the reverse — we just spawn `axle` as a subprocess for the actual
build).

External: `serde` + `serde_json` (JSON output), `thiserror` (`BenchError`), `tempfile` (scratch dirs), `inferno` (
flamegraph SVG), `colored` (table rendering).

## See also

- `.claude/docs/codegen/optimization/` — what the bench is measuring against
