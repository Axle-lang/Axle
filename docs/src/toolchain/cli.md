---
title: "Command-line reference"
description: "Every axle subcommand and flag: build, run, check, ports, fmt, bench, profile and new — what each takes, what -O levels mean, the ten --emit kinds, and the exit codes."
tags: ["cli", "reference", "build", "tooling"]
---

# Command-line reference

The `axle` binary is the whole toolchain. This page is the surface: one
section per subcommand, then the flags that cut across them.

```bash
axle new     <NAME> [--lib | --workspace]
axle build   [SOURCE] [-O LEVEL] [-o PATH] [--emit KIND]
axle run     [SOURCE] [-O LEVEL] [-- ARGS]
axle check   [SOURCE] [--target TRIPLE]
axle ports   [SOURCE] [--target TRIPLE]
axle fmt     [FILES...] [--check]
axle bench   <SOURCE> [-O LEVEL]
axle profile [SOURCE] [-O LEVEL] [-- ARGS]
```

`SOURCE` is a `.axle` file or a directory holding an `axle.toml`. Omit it
and `build`, `run`, `check` and `ports` use the current directory —
[Projects and dependencies](../getting-started/projects.md) covers what a
project is.

## `new`

```bash
axle new hello               # hello/axle.toml + hello/src/main.axle
axle new mathx --lib         # hello/src/lib.axle instead — a library crate
axle new studio --workspace  # studio/ (bin, the root) and studio/core (lib)
```

`NAME` is the package name and the directory: letters, digits, `_` and `-`,
starting with a letter or `_`. Anything else is refused before a file is
written, and a scaffold that fails midway removes the tree it started.

`--lib` and `--workspace` are mutually exclusive. `--workspace` writes a
binary crate at the root, whose `axle.toml` also carries the `[workspace]`
table, and a `core` library that it depends on — a working cross-crate
build out of the box. Build it from the root: `axle build studio`.

## `build`

Compiles and links. A **project** build writes `target/<name>` (`<name>.exe`
on Windows), where `<name>` is `[package] name`; a **single-file** build
writes the artefact beside you, named after the file's stem. `-o` overrides
either, and `--emit` swaps the extension — `target/<name>.ll`, `<stem>.o`,
and so on.

```bash
axle build                    # the project in the current directory
axle build hello              # … or at a path
axle build hello.axle         # a single file
axle build -O 3 -o hello      # optimised, named output
axle build --emit llvm        # stop after the LLVM pass pipeline, write the IR
axle build --incremental      # skip codegen + link when nothing moved
```

| Flag | Effect |
|---|---|
| `-o`, `--output PATH` | where the artefact goes |
| `-O LEVEL` | optimisation level (`0`…`3`, below) |
| `--optimize` | legacy bool shortcut for `-O 2`; an explicit `-O` beside it still wins |
| `--emit KIND` | stop at an intermediate stage (below) |
| `--incremental` | skip codegen and the link on a cache hit |
| `--link-lib LIB` | link a native library |
| `--lib-path DIR` | add a directory to the native-library search path |
| `--target TRIPLE` | cross-compile |
| `--target-cpu CPU` | tune for a named CPU (`znver3`, `skylake`, …) or `native` for the building machine |
| `--target-features F` | `+avx2,+fma` |
| `--pie` | force a position-independent executable |
| `--codegen-units N` | how many object files to build from, concurrently; the default follows the program's size and the machine's cores, and `N` is a ceiling (lowered to 8, and to the number of function bodies there are to split) |
| `--alloc-stats` | print the program's allocation tally to its stderr |
| `--timings` | per-phase timings on stderr |
| `--features NAMES` | turn features on in the **root** crate |
| `-v`, `--verbose` | per-phase detail |

`--codegen-units 1` is the single-module reference. A non-`binary`
`--emit` uses one unit regardless, because an intermediate artefact is a
whole-program artefact by definition.

`--alloc-stats` instruments the program rather than the compiler: each
allocation costs a call and two atomics, so measure time without it. The
program always prints its tally on exit, zero included; what the runtime
allocates internally is not in it — see
[Memory placement](../optimisations/memory-placement.md#counting-what-actually-ran).

## `run`

```bash
axle run                      # build the project in the current directory, then run it
axle run hello.axle -- a b    # run one file, passing a and b to the program
```

A **project directory** and a single `.axle` **file** take the same road:
`axle run` builds a native binary — through the same link as `axle build`,
so the runtime libraries every program calls into are there — runs it, and
exits with its code. A single file's binary is built in a private temporary
directory and removed afterwards.

`run` takes `-O`, `--link-lib`, `--lib-path`, `--pie`, `--features` and
the `-- ARGS` tail. It never uses the build cache: a binary that is about
to be executed is always built fresh.

## `check`

```bash
axle check                    # analyse the project, generate nothing
axle check --target x86_64-unknown-linux-gnu
```

Lexes, parses and runs sema — no codegen, no link. `--target` selects
which port is active, so this is how the half of your program written for
another platform is found broken without that platform's toolchain. It
takes `--target` and `--features`.

## `ports`

```bash
axle ports                    # which ports the project declares, and what each owes
```

Prints one row per module path that crosses a port boundary, one column
per port, and the file to write for each hole. It is the same reading the
build refuses on, so a listing that shows a port complete is a tree the
build agrees about. It takes `--target` and `--features` — a port whose
`when` names a feature becomes active. See [code that differs by
operating system](../getting-started/projects.md#code-that-differs-by-operating-system).

## `fmt`

```bash
axle fmt src/                 # format in place
axle fmt --check src/         # list what would change, exit non-zero, write nothing
```

Layout comes from the `[fmt]` table of `axle.toml` when there is one —
see the [manifest reference](./manifest.md) — and from the formatter's
defaults otherwise.

## `bench`

```bash
axle bench tests/bench/x.axle
axle bench x.axle --compare cpp,rust --format json --output bench.json
```

Runs the program repeatedly and reports timings. Every variant — each
`-O` level, each comparison — is built first, then all of them run in
**interleaved rounds**: one run of each per round, the start rotating round by
round. A drift of the machine (boost, heat, background work) is therefore
spread over every variant instead of reading as a difference between two of
them. Times are reported as median ± median absolute deviation.

| Flag | Default | Effect |
|---|---|---|
| `-O LEVEL` | sweeps `0`…`3` | a single level instead of the sweep |
| `--runs N` | 30 | measured rounds (and timed builds per variant) |
| `--warmup N` | 10 | untimed rounds first; their medians calibrate `--min-seconds` |
| `--min-seconds S` | — | size the round count so each variant is measured for about `S` seconds, `--runs` becoming the floor |
| `--compare cpp,rust,…` | — | build and run other-language baselines from `<stem>.cpp` / `<stem>.rs` next to the input |
| `--cpp-source FILE` | — | the C++ source to compare against, wherever it is; implies `--compare cpp` |
| `--rust-source FILE` | — | the Rust source to compare against, wherever it is; implies `--compare rust` |
| `--baseline AXLE` | — | also build the input with another `axle` binary and report the speed ratio, with its 95 % interval — "not significant" when the two cannot be told apart |
| `--build-once` | off | build each variant once rather than once per round |
| `--no-compile-timing` | off | build each variant once and leave compile times out |
| `--pin` | off | run the measured programs on one core at raised priority |
| `--target-cpu CPU` | the compiler's baseline | build every Axle variant for `CPU`, as `axle build --target-cpu` does (`native` for this machine). C++ and Rust comparisons are always built for the host, so pass it to compare like with like |
| `--format text\|json` | `text` | report format |
| `--output PATH` | — | write the report to a file (`--format json`; stdout otherwise) |

```bash
# Did a compiler change make this program faster? Old compiler vs this one:
axle bench prog.axle -O 3 --baseline old/axle.exe --build-once --pin
```

`bench` is the one subcommand whose absent `-O` means something other than
a default: it sweeps `0`, `1`, `2` and `3` in a single invocation.

## `profile`

```bash
axle profile game.axle --top 20
axle profile game.axle -- --snap
```

Runs a program and reports where its time and memory went, as two
flamegraphs — `<name>.cpu.svg` and `<name>.ram.svg` — plus the heaviest
functions of each with their file and line.

The default **instruments the build**: the compiler emits entry and exit
hooks, so every frame is named, including the ones the optimiser inlined.
That is also why the result moves with `-O`: a function whose body was
inlined into its caller has its share attributed to where the work ended
up. `--sample`
asks the OS instead (`perf` on Linux, an ETW session on Windows) — no
instrumentation overhead, but only frames that still have a symbol.

| Flag | Default | Effect |
|---|---|---|
| `-O LEVEL` | 3 | optimisation level to build at — a profile of unoptimised code tells you about the compiler, not the program |
| `-o`, `--output PATH` | the program's own name | base path for the flamegraphs: `-o report.svg` writes `report.cpu.svg` and `report.ram.svg` |
| `--timeout SECS` | 30 | how long the program may run before it is asked to stop |
| `--top N` | 15 | how many functions the hot list carries |
| `--frequency HZ` | 999 | sampling frequency, with `--sample` only |
| `--sample` | — | ask the OS to sample instead of instrumenting the build |
| `--features NAMES` | — | features to enable |
| `-- ARGS` | — | passed to the program after `--` |

A program with a main loop is ended by `--timeout` or by `Ctrl-C`, and the
report is written either way — that is how a game is profiled, not a
failure of the run.

## `-O LEVEL`

| Level | What runs |
|---|---|
| `0` | nothing — neither the HIR transforms nor the LLVM pipeline; the module reaches the backend exactly as codegen wrote it |
| `1` | every HIR transform, with the canonicalisation pipeline (inline the stamped thunks, promote the binding allocas, fold the obvious) behind them |
| `2` | … plus LLVM's own pipeline |
| `3` | … plus LLVM's more aggressive passes |

```bash
axle build -O 0                # is an optimisation responsible for this?
```

`0` is the level to build at when the question is whether an optimisation
changed behaviour: it turns off both halves, so a difference between `-O 0`
and `-O 3` is a difference the optimiser made. The default is `1` for
`build` and `run`, and `3` for `profile`.

## `--emit KIND`

Stops the build at an intermediate stage and writes that instead of a
binary.

| Kind | What you get |
|---|---|
| `ast` | the parsed syntax tree |
| `hir` | Axle's typed IR, after the sema transforms |
| `decisions` | the decision journal — what each instrumented pass concluded and refused, with the missing premise on each refusal |
| `llvm` | textual LLVM IR after the LLVM pass pipeline |
| `llvm-raw` | the IR exactly as codegen emitted it, before any LLVM pass |
| `bitcode` | LLVM bitcode |
| `asm` | target assembly |
| `object` | a relocatable object file |
| `header` | a C header declaring the program's `extern "C"` exports |
| `binary` | the default — a linked executable |

`llvm-raw` against `llvm` is the pair to reach for when deciding whether
an oddity is Axle's or LLVM's. `decisions` is the one that answers *why* an
optimisation did not apply: a bounds check kept, a divisor left unhoisted, a
loop left scalar — each with the premise a reader could supply.

## Exit codes

`0` on success. `1` on any user error, with the diagnostics rendered
against the source; an internal failure prints `internal compiler
error: …` rather than a stack trace.

## Limitations

- **`run` never uses the build cache.** A binary about to be executed is
  always built fresh, so `--incremental` buys nothing there.
- **Two flags change the program, not just the build.** `--alloc-stats`
  instruments every allocation and `--profile-hooks` emits the profiler's
  entry / exit hooks; both measure or trace a program that is not the one
  you would ship, which is why the build cache keys on them.
- **`--target-cpu` / `--target-features` override the portable default.** Left
  unset, the compiler tunes for the target triple's baseline (`x86-64-v2` on
  x86-64 — SSE4.2 and POPCNT, which every x86-64 CPU since about 2009 has —
  and `generic` on AArch64) at every `-O` level, so a binary built at `-O3` on
  one machine still runs on another. `--target-cpu x86-64-v3` adds AVX2 and
  FMA for a machine known to have them. `--target-cpu native` is the explicit
  way back: it tunes for the machine compiling, which is what you want for a
  throwaway build and not for one you ship. A feature you name applies to the
  code the `--target` triple describes, whether or not the machine that runs it
  has it. The vector widths the compiler picks for loops and `@vectorize`
  follow the same target: 128-bit by default, 256-bit with AVX2, 512-bit with
  AVX-512 — never the width of the machine doing the compiling unless you asked
  for `native`.

## See also

- [Projects and dependencies](../getting-started/projects.md) — `axle.toml`, local dependencies, ports
- [The manifest](./manifest.md) — every table and key of `axle.toml`
- [Install the compiler](../getting-started/install.md) — putting `axle` and LLVM on `PATH`
- [Reading compiler errors](../errors/errors.md) — what a diagnostic says
