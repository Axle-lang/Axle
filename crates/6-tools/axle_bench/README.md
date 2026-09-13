# axle_bench

Benchmarking and profiling for Axle programs. **Library only, no binary of its
own** — `axle_cli` consumes it to back the `axle bench` and `axle profile`
subcommands, and spawns `axle` as a subprocess for the builds it measures. The
dependency runs one way only.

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

- Warmup iterations are discarded from the statistics.
- The subprocess timeout is enforced, so a runaway program is killed rather than
  hanging the run.
- Sampling uses a fixed seed: two runs of the same program compare.
- **A non-zero exit is never reported as success.** A benchmark that measures a
  program which crashed measures the crash, and the number looks excellent.

## See also

- `.claude/docs/codegen/optimization/` — what the bench is measuring against
