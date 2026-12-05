# axle_bench

Benchmarking and profiling for Axle programs. **Library only, no binary of its
own** — `axle_cli` consumes it to back the `axle bench` and `axle profile`
subcommands, and spawns `axle` as a subprocess for the builds it measures. The
dependency runs one way only.

## Invocation (via CLI)

```bash
axle bench   <SOURCE> [-O LEVEL] [--runs N] [--warmup N] [--min-seconds S]
             [--compare cpp,rust] [--cpp-source FILE] [--rust-source FILE]
             [--baseline AXLE] [--build-once | --no-compile-timing] [--pin]
             [--target-cpu CPU]
             [--format text|json] [--output FILE]
axle profile <SOURCE> [--frequency N] [--output FILE.svg] [--timeout SECS]
```

Outputs:
- **bench** — per `(program × opt level)` variant, compile and run time as
  median ± median absolute deviation, user / system CPU, peak memory, binary
  size; with `--baseline`, the speed ratio of the two compilers and whether it
  is significant; optional JSON carrying the full samples, means, standard
  deviations and 95 % intervals
- **profile** — CPU and memory flamegraph SVGs

## How a benchmark is measured

Every variant is built first, then all of them are run **in interleaved
rounds** — each round runs every variant once, the start rotating round by
round — never one variant to completion before the next. A machine drifts
while it is measured (boost states, heat, background work); interleaving
spreads that drift over every variant instead of handing it to whichever ran
during it, where it would read as a difference between the variants.

| Phase | Rounds |
|---|---|
| build | `--runs` (every build timed), 1 with `--build-once`, 1 untimed with `--no-compile-timing` |
| warmup | `--warmup`, discarded; their medians size `--min-seconds` |
| measure | `--runs`, or as many as `--min-seconds` per variant allows (at least `--runs`, at most 5000) |

`--pin` applies between the build and the warmup, so only the measured runs
inherit the single core and raised priority. `--baseline` measures the same
input built by another `axle` binary, in the same rounds: the verdict is the
median of the per-round ratios, with a bootstrap 95 % interval, and "not
significant" when that interval contains 1.

## Module map

| Dir / file     | Role                                                                                         |
|----------------|----------------------------------------------------------------------------------------------|
| `lib.rs`       | Re-exports + library API for embedding                                                       |
| `consts.rs`    | Tunables and every literal the reports print                                                 |
| `meta.rs`      | Host and tool-version snapshot                                                               |
| `process.rs`   | Subprocess spawning + I/O capture + wall / user / system / peak-memory timing                |
| `variants.rs`  | What is measured: the Axle input, the `--baseline` build, each comparison source             |
| `schedule.rs`  | The interleaved round order, the round driver, the `--min-seconds` round count                |
| `runner.rs`    | The three phases — build, warmup, measure — over the variants still standing                 |
| `stats.rs`     | median / MAD / mean / stddev / min / max per series                                          |
| `resample.rs`  | Deterministic bootstrap intervals — of a median, of a paired ratio                          |
| `pin.rs`       | `--pin`: one core, raised priority, inherited by the measured runs                           |
| `lang/`        | Per-language adapters (`axle.rs`, `cpp.rs`, `rust.rs`) — the build command of each          |
| `profile/`     | Sampling and instrumented profilers, flamegraph rendering                                    |
| `report/`      | Text table, JSON, and the `--baseline` verdicts                                              |
| `error/`       | Bench-specific error types and their messages                                                |

## Invariants

- Every variant is measured once per round; no variant runs its series alone.
- Warmup rounds are discarded from the statistics.
- The bootstrap uses a fixed seed: the same samples always give the same
  interval.
- A comparison (`cpp`, `rust`) that cannot build or run is dropped with a
  warning and the others carry on; the Axle input and the `--baseline` build
  failing fails the benchmark.
- **A non-zero exit is never reported as success.** A benchmark that measures a
  program which crashed measures the crash, and the number looks excellent.

## See also

- `docs/internal/codegen/optimization/` — what the bench is measuring against
- `docs/public/toolchain/cli.md` — the user-facing flag reference
