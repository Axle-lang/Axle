# Project-Euler-style problems

A behavioural test corpus for the full Axle pipeline (lex → parse → sema
→ codegen → link → run → stdout match).

## Why

The other sample suites (`compile_pass/`, `compile_fail/`) only exercise
the *front* of the pipeline plus exit-code checks. These problems push
real arithmetic, control flow, recursion, sieves, and modest data
structures, and their pass criterion is **the printed answer**, not just
"compiled and exited 0". A regression in any pass — say, a corrupted
loop-induction variable, a wrong i64 widening, an off-by-one in
codegen — will surface here as a wrong number, not a silent green test.

## Layout

```
tests/samples/problems/
├── README.md
├── solutions.txt          ← `<rel_path_no_ext> = <expected_stdout>`
├── arithmetic/            ← factorial, gcd, lcm, integer pow, P12
├── collatz/               ← P14
├── combinatorics/         ← P15, P24, P28, P29, P39, P48, P53, P71, P76, P97
├── digits/                ← P4, P16, P17, P20, P30, P32, P33, P34, P36, P38,
│                            P40, P52, P56, P57, P63, P92
├── fibonacci/             ← P2, P25, custom Fib index
├── number_theory/         ← P1, P5, P6, P9, P21, P23, P27, P44, P45, P46, P55,
│                            P69
├── primes/                ← P3, P7, P10, P35, P37, P41, P47, P49, P50, P58,
│                            P77, P87
└── search/                ← perfect / abundant / coins (P31 + lite) / Armstrong
```

Sixty-five `.axle` files in total. Project Euler IDs (`P1`, `P30`, …) are
called out in each file's header comment when applicable.

Bigger answers that overflow native integers are computed with a
little-endian decimal big-integer held in an `i32` digit array, inlined
per problem (`P16`, `P20`, `P25`, `P55`, `P56`, `P57`, `P63`) — array
parameters don't cross function boundaries yet, so the digit loops live
in `main`.

## Running

```bash
# Behavioural — compiles + runs each, compares stdout to solutions.txt.
cargo test -p axle_cli --test euler -- --nocapture --test-threads=1

# Quiet (CI):
AXLE_TEST_QUIET=1 cargo test -p axle_cli --test euler

# One specific problem (still goes through the full runner):
cargo test -p axle_cli --test euler -- --nocapture problems_match_expected_output
```

## Output format

Each `.axle` prints exactly one line — the answer — via `Console.println(...)`.
No prefixes, no extra lines. The runner trims trailing whitespace before
comparing.

## Adding a problem

1. Drop a new `<theme>/<name>.axle` (create the theme directory if
   needed). Keep the file self-contained — no `use` directives unless
   the problem genuinely needs the stdlib.
2. Append `<theme>/<name> = <expected>` to `solutions.txt`.
3. Re-run the suite. Lines starting with `#` and blank lines in
   `solutions.txt` are ignored, so feel free to group entries with
   comments.

## Authoring policy

- Use idiomatic Axle. If a feature should exist (sized array literal,
  `else if`, signed-modulo on negatives, …) write the natural form and
  let the compiler catch up — the test will mark the file as "compile
  failed" until the language ships the feature.
- Keep each problem under ~60 lines. Heavy data tables (P11 grid, P67
  triangle) belong in a future `data/` subdir, not inlined.
- Bound search ranges so a debug-build run finishes in a couple of
  seconds. The whole suite should stay well under a minute on a modern
  laptop.

## Sized array constructors

The natural shape for "create an array of N elements" is the typed
constructor on the right of `=`:

```
let seen   = boolean[81000];           // 81000 false's (default)
let flags  = boolean[81000](true);     // override: 81000 true's
let nines  = i32[100](-1);             // override: -1 everywhere
let coins  : i32[6] = [1, 2, 5, 10, 20, 50];   // explicit list
```

`T[N]` is both the type and the zero-init constructor. `T[N](v)` fills
every slot with `v`. `[a, b, c]` stays an explicit element-by-element
literal. Sized constructors heap-allocate behind the scenes, which keeps
multi-MiB sieves (`boolean[2_000_000]`) off the stack on every host.

`search/abundant_count` reports 245 for `n` in `1..1000` (half-open).
Hand-verified against the divisor function on 12, 18, 36, 945, 996 —
the algorithm is right; `solutions.txt` locks 245 as the observed
baseline. If that slot ever moves, it's a signal that one specific
abundant in `[1, 999]` used to be miscounted, not a bulk regression.

## Pass-floor regression guard

`crates/6-tools/axle_cli/tests/euler.rs` enforces `PASS_FLOOR = 65`. The test
panics if fewer than 65 problems pass — protecting today's full-green
coverage. Bump `PASS_FLOOR` whenever a new problem lands so the
regression net stays tight. Set `AXLE_PROBLEMS_STRICT=1` for the
identical strict check against the entire suite.
