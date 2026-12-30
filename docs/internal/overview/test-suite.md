# The test suite — which surface holds which contract

**What.** The map of every place the compiler is proven, and what a red in each one means. **Why.** A green
check is a claim, not a fact: each surface below exists because a bug passed the one before it, and knowing which
surface carries a property is what lets a change add the *one* test that fails without the fix. **How.** The
surfaces are layered from the cheapest to the widest; a property belongs at the **lowest** layer that can see it.

## The layers

| Layer | Where | Holds | A red means |
|---|---|---|---|
| Unit tests | `#[cfg(test)]` beside the code, `crates/*/tests/` | one function or module, over hand-built input; the kernels over toy lattices and toy graphs | the unit disagrees with its own contract |
| Cross-pass invariants | `crates/2-sema/axle_sema/tests/invariants.rs`, `transform_independence.rs`, `node_id_uniqueness.rs`, and the `*_agreement.rs` tests beside them | the pass ordering, that every `Optimise` transform is removable with no diagnostic change, node-id uniqueness | a pass reads what another no longer writes, or a "optional" pass is mandatory |
| The sample corpus | `tests/samples/{compile_pass, compile_fail, pending_features}` | the end-to-end **language contract**; in `compile_fail` the error code is part of it | the language changed — never adjust a sample to make it green without an explicit reason |
| Compile-and-run | `crates/6-tools/axle_cli/tests/integration.rs` via `integration/samples.rs` | every `compile_pass` sample is compiled **and run**, and its exit code asserted | a miscompile or a double free (it shows as a wrong exit code or a SIGSEGV) |
| IR guards | `integration/*_ir.rs`, and `codegen_emission_guards.rs` beside `integration.rs` | a property of the emitted IR text: a guard present or absent, an attribute, a call and its operand, a count | codegen emitted something other than what sema stamped |
| The IR floor | `integration/bench_ir_floor.rs`, `ir_floor_table.rs` | per shipped benchmark and level (O1, O2): bounds traps and instruction count, in **both** directions | a proof stopped holding (slower) or a gain was not ratcheted (stale row) |
| The whole-corpus sweeps | `integration/{codegen_unit_equivalence, opt_floor_equivalence, alloc_balanced, check_build_agreement}.rs`, run with `-- --ignored` | the corpus rebuilt at several codegen-unit counts, optimisation floors, and allocation counting; and a generated type-shape × construct matrix lowered at `-O0` and `-O2` for every program `check` accepts, with a known-divergence table that fails when stale as well as when short | a result that changes with the build configuration, a leak, or a program `check` accepts and a build refuses |
| Doc blocks | `integration/doc_blocks.rs` | every fenced `axle` block of `docs/public` that is a complete program compiles, and every block marked `✗ E0NNN` fails with that code | a public page teaches code that no longer compiles |
| Gates | `tools/watchdogs/check_*.sh` with fixtures, `axle_internal_lint`, `axle_doccheck` | a property of text or of the tree (a file length, a layering edge, a comment's wording, a link) | a rule of the constitution is broken |
| Fuzzing | `crates/7-dev/axle_fuzz/`, `crates/7-dev/axle_fuzz_kernel/` | lexer, parser, sema, codegen → `module.verify()`, the runtime's arena, refcount and exception paths, and the two kernels | a panic, a sema-clean program codegen refuses, or verifier-rejected IR the real build would ship |

## Samples and their headers

- `compile_pass/` samples that carry `// EXPECTED_EXIT: N` are compiled and **run**. `// EXPECTED_STDERR: <text>` also asserts the program wrote that text, and `// EXPECTED_STDOUT: <line>`, repeated, gives the exact lines it prints, in order.
- Every `compile_pass` sample is also held to **allocation balance**. The counting sweep (`crates/6-tools/axle_cli/tests/integration/alloc_balanced.rs`) builds it with the allocation counter and requires as many releases as allocations.
  - A sample that leaks for a known reason opts out on a line of its own, `// ALLOC_UNBALANCED: <reason>`.
  - The reason is mandatory, and the number of opt-outs has a ceiling that only goes down.
  - An opt-out whose counters meet fails the sweep, so a fix removes its markers.
  - `// ALLOC_BALANCED` may still be written to say that balance is what the sample is about.
- `compile_pass/memory/programs/` holds whole programs that mix many shapes of ownership (arrays, classes, structs, enums, raises, loops). A sample that pins one rule lives beside the folder, in `compile_pass/memory/`.
- What a value owns and the route it takes are crossed by `crates/6-tools/axle_cli/tests/integration/ownership_journeys/`, one test a pair, counted at `-O0`. A pair that leaks says by how many blocks (`Journey::leaked`), so a second release hidden behind the leak is still seen. A destination that cannot hold a kind of value has no test for it.
- `crates/6-tools/axle_cli/tests/integration/loop_turns/` does the same for loops that store one owner into another, run for zero to four turns.
- `compile_fail/` samples carry `// EXPECT_ERROR: Exxxx` (the code is the contract).
- `pending_features/` samples are kept as live documentation of what is tracked but unbuilt: skipped by sema and codegen, still lexed and parsed.
- `tests/samples/problems/` is the Euler-style set: each program prints one line compared with a solutions file, with a pass floor that only ratchets up.
- One concept per file, named for the behaviour it locks, under the folder of its area.

## How the integration suite runs

The harness fans samples out across a worker pool derived from the core count, bounded by a process-wide permit ceiling. Each sample spawns a compile and a link, so the number of live processes is what has to be bounded.

Each test exe is owned by an RAII scratch object that removes it on every exit path, panics included.

The four whole-corpus sweeps are `#[ignore]`d so the default run stays quick. CI and the definition of done run them explicitly.

Readers over the emitted IR (a basic block, a function body, a symbol's call sites) live in `integration/ir_text.rs` and are reached through `support`. An IR guard reads the module **raw** when the point is what codegen emitted, and **optimised** when the point is what survived.

## Choosing the layer for a new test

1. A rule about one function → a unit test beside it, with its error case (CONV-033).
2. A fact sema stamps → a unit test **and** a real front-end sample, because hand-built HIR only proves agreement with your model of sema.
3. A refusal → a `compile_fail` sample with its code, and the catalogue row.
4. A property of emitted code → an IR guard, with a non-vacuity half (a twin the guard must reject).
5. A release or ownership property → a runnable sample. Its allocation balance is checked by default, so a leak in it is seen without a marker; `// ALLOC_BALANCED` states that the balance is the sample's subject.
6. A rule about the text or the tree → a lint pass if it is about code, a watchdog with an accepting and a rejecting fixture if it is about text.
7. A speed property → an IR-floor row ratcheted in the same change.

A test is not trusted until it has been **seen red** without the fix; [`doctrine.md`](doctrine.md) gives the bug behind that rule and its neighbours.

## Prerequisites that make a green run meaningful

- The four static archives (`axle_stdlib`, `axle_runtime`, `axle_tls`, `axle_reactor`) are separate targets that nothing builds for you: `cargo build -p axle_stdlib -p axle_runtime -p axle_tls -p axle_reactor`. `RuntimeLibNotFound` means they are missing; a stale one links old behaviour.
- The CLI embeds the stdlib bitcode and metadata at its own build time: rebuild `-p axle_cli` after a stdlib edit.
- LLVM 21 must be on the path (`LLVM_SYS_211_PREFIX`).

## The definition of done

`cargo fmt --check`; `cargo clippy --workspace --all-targets -- -D warnings`; `cargo test --workspace` (which includes
`axle_doccheck` and `axle_internal_lint`); every `tools/watchdogs/check_*.sh` and `test_watchdogs.sh`;
`cargo test -p axle_cli --test integration`; and the same with `-- --ignored`. The advisory `Stop` hook
(`tools/hooks/before_done.sh`) reports format, lint and the allocation balance of changed samples after a turn that touched Rust; it replaces nothing above.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Each commit of a series builds alone | not run by any gate; a manual `git rebase --exec` | a CI job running `cargo check` per commit of a PR (see [`commits.md`](commits.md)) |
| Test-name convention `test_<unit>_<scenario>_<expected>` | reviewer judgement only | a lint pass over `#[test]` names |

## See also

- [`watchdogs.md`](watchdogs.md) — the gates and their fixture harness
- [`doc-integrity.md`](doc-integrity.md) — what `axle_doccheck` resolves
- [`commits.md`](commits.md) — verifying a series
- [`../../rules/CONVENTIONS.md`](/.claude/rules/CONVENTIONS.md) — CONV-032…034 and the doctrine
