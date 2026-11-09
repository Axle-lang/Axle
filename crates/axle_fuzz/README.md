# axle-fuzz

Coverage-guided fuzz harnesses for the Axle front-end (lexer → parser →
sema → codegen) **and** the runtime (arena / refcount / exception).
Excluded from the parent workspace because `libfuzzer-sys` is
nightly-only.

## One-time setup

```bash
rustup install nightly
cargo install cargo-fuzz
```

LLVM 21 + lld are already required by the main build; nothing extra
beyond the nightly toolchain.

## Seed the corpus

The targets converge orders of magnitude faster when bootstrapped
from inputs that already exercise diverse pipeline paths. Seed once
from the existing samples (idempotent):

```bash
bash seed_corpus.sh
```

This populates `corpus/<target>/` with every `.axle` file under
`tests/samples/{compile_pass,compile_fail}/`. cargo-fuzz dedupes by
hash, so re-running is safe.

## Run

From this directory (`crates/axle_fuzz/`):

```bash
cargo +nightly fuzz run fuzz_lexer              # tokenize only — fastest, ~10x throughput vs parse
cargo +nightly fuzz run fuzz_parse              # lex + parse, panics / stack overflow
cargo +nightly fuzz run fuzz_sema               # lex + parse + sema, panics in analysis
cargo +nightly fuzz run fuzz_codegen            # full pipeline + module.verify()
cargo +nightly fuzz run fuzz_hir_meta_roundtrip # bincode roundtrip for StdlibMetadata
cargo +nightly fuzz run fuzz_runtime_arena      # arena allocator API sequences
cargo +nightly fuzz run fuzz_runtime_refcount   # refcount inc/dec/upgrade sequences
cargo +nightly fuzz run fuzz_runtime_exception  # exception slot + class-registry calls
```

The runner stays in the foreground; press `Ctrl-C` to stop. Corpus
and reproducers land under `corpus/<target>/` and `artifacts/<target>/`
(both gitignored).

## Targets

| target                    | gates on                             | exercises                          |
|---------------------------|--------------------------------------|------------------------------------|
| `fuzz_lexer`              | utf-8 bytes                          | `tokenize` + span-validity asserts |
| `fuzz_parse`              | utf-8 bytes                          | lexer + parser                     |
| `fuzz_sema`               | utf-8 + lex ok + parse ok            | full sema pipeline                 |
| `fuzz_codegen`            | utf-8 + lex + parse + sema all clean | full codegen + `module.verify()`   |
| `fuzz_hir_meta_roundtrip` | raw bytes                            | `StdlibMetadata` bincode roundtrip |
| `fuzz_runtime_arena`      | raw bytes → op script                | `axle_runtime::arena` alloc/reset  |
| `fuzz_runtime_refcount`   | raw bytes → op script                | `axle_runtime::refcount` counters  |
| `fuzz_runtime_exception`  | raw bytes → op script                | `axle_runtime::exception` slot     |

The first five targets walk the front-end pipeline; the three
`fuzz_runtime_*` targets drive the runtime C-ABI directly, decoding the
raw input into a sequence of allocator / refcount / exception calls to
surface a panic crossing the FFI boundary (CONV-021/023).

`fuzz_codegen` is the harshest contract: a *sema-clean* HIR that
codegen refuses, or that emits LLVM IR failing `module.verify()`, is a
missing sema check or a backend bug — `axle check` accepted the program
and the first build rejects it. The target panics on either so cargo-fuzz
captures the input as a reproducer, and `intensive_fuzz` reports both as
`CODEGEN FINDING`.

`intensive_fuzz` writes each input to `intensive_fuzz.last` in the working directory
before it runs it. A parser that overflows its stack aborts the whole process, and
that file is then the reproducer.

`fuzz_hir_meta_roundtrip` seeds from `target/**/build/*/out/*_meta.bin`
— run `cargo build --workspace` once before the seed script to have
real metadata blobs to mutate.

## Adding a target

1. `fuzz_targets/<name>.rs` with a `fuzz_target!(…)` body.
2. A `[[bin]]` entry in `Cargo.toml`.
3. A row in the table above saying what it **gates on** and what its oracle is —
   a target whose only assertion is "it did not panic" finds only panics.

## Stable-side smoke test

`crates/1-frontend/axle_parser/tests/fuzz_smoke.rs` runs a 1k-iteration
deterministic random-bytes loop through `tokenize` + `parse_program`
on every `cargo test --workspace`. Same panic contract as the
libfuzzer targets, no nightly required, ~500 ms. Catches the easiest
regressions on every PR. The libfuzzer targets above are the
heavy-duty coverage-guided complement.

## CI

`.gitlab/ci/fuzz.yml` defines five jobs for the front-end targets
(`fuzz:lexer`, `fuzz:parse`, `fuzz:sema`, `fuzz:codegen`,
`fuzz:hir_meta_roundtrip`) gated on
`$CI_PIPELINE_SOURCE == "schedule"` or `$RUN_FUZZ == "true"`. The three
`fuzz_runtime_*` targets are buildable locally but not wired into a CI
job yet. Each
gets `FUZZ_MAX_TOTAL_TIME` seconds of libfuzzer time (default 180s)
plus a 20-minute hard CI timeout.

Set up the recurring run from **Settings → CI/CD → Schedules** in
the GitLab UI; the schedule provides the `CI_PIPELINE_SOURCE`
condition. For a one-shot run, hit **Build → Pipelines → Run
pipeline** and add `RUN_FUZZ=true` as a variable (with optional
`FUZZ_MAX_TOTAL_TIME` override).

Artifacts (the failing input under `artifacts/<target>/`) are
uploaded on failure with a 30-day retention.

## Reproducing a crash

`cargo fuzz run` writes the failing input to
`artifacts/<target>/crash-<sha>`. Replay it deterministically:

```bash
cargo +nightly fuzz run fuzz_parse artifacts/fuzz_parse/crash-XXXX
```

Or minimise:

```bash
cargo +nightly fuzz tmin fuzz_parse artifacts/fuzz_parse/crash-XXXX
```
