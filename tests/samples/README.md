# Axle Compiler — Test Sample Corpus

`.axle` source programs consumed by the integration test harnesses of
`axle_lexer`, `axle_parser`, `axle_sema`, `axle_codegen`, and `axle_cli`.

## Layout

```
tests/samples/
├── compile_pass/       Programs that must lex, parse, type-check, and lower to IR.
├── compile_fail/       Programs that must be rejected with a specific error code.
└── pending_features/   Programs that exercise features not yet implemented end-to-end.
```

### `compile_pass/`

Every file here is exercised by the full pipeline. Sub-directories group
by language area (`arrays/`, `control_flow/`, `imports/`, `integers/`,
`oop/`, `operators/`, `ownership/`, `strings/`, `structs/`,
`concurrency/`, `variables/`). Root-level files like `hello.axle`,
`variables.axle`, `return_value.axle`, `exit_code.axle` cover the basics.

### `compile_fail/`

Each file asserts that a specific diagnostic is produced. The test
harness verifies failure, and the *error code* must stay stable
across refactors — a sample that used to emit `E0280` must keep
emitting `E0280`.

### `pending_features/`

Kept as live documentation of features tracked but not yet fully
implemented (destructuring in for-of, type operations, nested classes,
local multi-file import resolution, a throw out of a
`synchronized` body in a spawned task). These files are
skipped by sema/codegen tests but still lex + parse — they ensure the
surface syntax remains parseable while the backends catch up.

## Executable samples

A `compile_pass/` sample whose header carries `// EXPECTED_EXIT: N` is not only
analysed: the harness compiles it to a binary, runs it, and asserts the exit
code. `// EXPECTED_STDERR: <text>` additionally asserts the program wrote that
text, for the samples whose exit code another guard shares.
`// EXPECTED_STDOUT: <line>`, one per line printed, asserts the whole output in
order: a sample that prints its results and returns 0 proves nothing without it.
A header spelled any other way (`EXPECT_EXIT`, `EXPECTED_OUTPUT`) fails the suite,
since no runner would read it.

**Such a sample must be a function of its inputs**, and the harness holds that
requirement as far as a green run can be held to it. It re-runs a sample that
missed its expectation and reports a disagreement between the runs as a defect
in the sample, not as a compiler failure: one run cannot tell a program that is
wrong from a program that is a coin flip, and charging the second to the
compiler is the one mistake this corpus is shaped to make. "The same answer"
means the exit code and the output together, since either half moving says the
same thing.

What the harness cannot see is a race that lands right the first time: a sample
answering what it declared is not re-run, so the repetition proves the rule only
on the path where it was broken. A sample is therefore written to *be* a
function of its inputs — by asserting an invariant, or by arranging the order it
needs — and not merely to have answered correctly once.

A concurrent sample satisfies this one of two ways, both already practised
under `compile_pass/concurrency/`:

- **assert an invariant** — a total, a sum, a sorted structure, or a counter the
  program guards with `synchronized` or an atomic, so every interleaving reaches
  the same value (`synchronized_shared_counter_threads.axle`,
  `torture_threads_and_shared_state.axle`);
- **force the order** with an explicit rendezvous, when the sample genuinely
  needs one (`thread_run_two_bodies_rendezvous.axle`).

What a sample may not do is *assume* an order it never arranged. `spawn` files
its task on a peer carrier, so which carrier runs what — and whether two tasks
share one at all — follows the width of the pool, which follows the machine.
Unsynchronised concurrent mutation of shared state is the other half of the same
mistake: two tasks of one carrier lose an update across a suspension point, and
nothing in the compiler prevents it.

## Canonical syntax reminders

- Function: `fn name(p : Type) : ReturnType { ... }`
- Variable: `let x : i32 = 42;`  /  `const PI : f64 = 3.14159;`
- Control flow: `for (i of 0..n) { ... }`, `while (cond) { ... }`,
  `match x { 0 => ..., _ => ... }`
- Struct init: `Point { x: 10, y: 20 }` (classes use `new ClassName(...)`)
- Methods: declared inside the `class` / `struct` body, the receiver named
  first (`fn area(self) : f64 { ... }`)
- Exceptions: `fn foo() : T ! E`, `catch e : E { ... }`

## Adding a new sample

1. Place it under the matching sub-directory of `compile_pass/` (or
   `compile_fail/` with a self-evident name and an inline comment
   documenting the expected error code).
2. Keep it minimal — one concept per file.
3. Use colon-separated type annotations (`x : i32`, not `x: i32`).
4. `cargo test --workspace` must stay green after the change.
