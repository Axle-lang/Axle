# Contributing to Axle

Thanks for your interest in Axle. This is a **specification-first, heavily gated** compiler: designs are written down before they are coded, and a suite of CI watchdogs keeps the codebase honest. This guide gets you from a clean checkout to a green pull request.

---

## Prerequisites

- **Rust** (stable) — via [rustup](https://rustup.rs/).
- **LLVM 21** — the backend is built on `inkwell` pinned to LLVM 21.

```bash
# Linux
sudo apt-get install llvm-21 llvm-21-dev lld-21 clang-21 build-essential
export LLVM_SYS_211_PREFIX=/usr/lib/llvm-21

# macOS
brew install llvm@21
export LLVM_SYS_211_PREFIX=$(brew --prefix llvm@21)
```

Windows: see [the Windows setup](docs/public/getting-started/build-windows.md).

```bash
cargo build --release --workspace
```

> **Gotcha:** the compiler passes **four** static archives on every link line — `axle_stdlib`, `axle_runtime`, `axle_tls` and `axle_reactor` — and refuses to run without any of them. A `cargo test` builds rlibs, not staticlibs, so build them explicitly first:
>
> ```bash
> cargo build -p axle_stdlib -p axle_runtime -p axle_tls -p axle_reactor
> ```
>
> A `RuntimeLibNotFound` means one is missing; an `axle_rt_*` link failure on a clean tree means one is stale.

---

## The golden rule: read the spec first

Every area of the compiler has a spec under [`docs/internal/`](docs/internal/README.md), organised by area (`overview/`, `sema/`, `codegen/`, `memory/`, `concurrency/`, …). **Read the matching `README.md` and the relevant sub-page before you touch an area.** The docs are written so the compiler is understood from the `.md` faster than from the `.rs`, and they are kept in sync with the code (a behaviour change updates its doc in the *same* commit).

The one contract everything else protects: **sema decides, codegen transcribes.** Every shape decision is stamped on the HIR by a sema pass; codegen only reads the stamped field. See [ARCHITECTURE.md](ARCHITECTURE.md).

---

## Coding rules

The full coding constitution is [`.claude/rules/CONVENTIONS.md`](.claude/rules/CONVENTIONS.md) (`CONV-001 … CONV-044`). The essentials:

- **Errors are data, never panics.** No `panic!` / `unwrap()` / `todo!` / `unreachable!` in production code. Return a typed, per-phase error enum with a real `Span`.
  - `.expect("<invariant>")` is admissible when the message states the invariant that makes the panic unreachable (CONV-022).
  - `.unwrap()` is fine in tests.
- **Exhaustive matches.** No premature `_` arm on HIR dispatch — adding a variant must break compilation, not silently fall through.
- **Single source of truth.** ABI symbol names, LLVM labels, shared thresholds, and diagnostic messages each live in exactly one place. No inline duplicates.
- **Files ≤ 450 production lines**, one responsibility per file, folders by language taxonomy.
- **Comments explain *why*, not *what*** — and carry no temporal/process markers ("TODO", "for now", "previously", audit tags).
- **Newtype every id** (`TypeId`, `LocalId`, …) — never a bare `u32` in a signature.
- **A mechanism is written once.** A walk, a pairing or a scope stack that a second site would have to get right again belongs in one of the kernels (`axle_sema_kernel`, `axle_codegen_kernel`, `axle_codegen_llvm_kernel`) as an engine that answers or refuses every input; sema and codegen wire it.

---

## Writing tests

Tests are written **as you code**, not after. A test that cannot fail is worse than no test — it certifies broken code.

- **Unit tests** live in-crate (`#[cfg(test)] mod tests`), named `test_<unit>_<scenario>_<expected>`, covering the happy path **and** at least one error case.
- **The language contract** is the sample corpus: [`tests/samples/{compile_pass,compile_fail,pending_features}`](tests/samples/) plus the cross-pass invariants in `crates/2-sema/axle_sema/tests/invariants.rs`. These are authoritative on what compiles and what fails; a change must preserve them.
- **A test must be shown to fail without the fix.** If you add a guard, break the code and watch the test go red before you trust it.
- **A runnable sample releases what it allocates.** Every sample carrying `// EXPECTED_EXIT` is also built with the allocation counter and held to as many releases as allocations (the `alloc_balanced` sweep). A sample that is known to leak says so with `// ALLOC_UNBALANCED: <reason>`; the count of those has a ceiling that only goes down, and a fix removes the markers it made false.
- **A runnable sample is a function of its inputs.** A sample carrying `// EXPECTED_EXIT` is compiled, run, and held to that exit code. Two tasks sharing state, or an assertion on which of them reaches a point first, makes the code depend on a schedule the program does not control. The sample then passes by luck, and a guard reading that luck reports it as a defect of the compiler.
  - Assert something invariant instead: a total a lock makes exact, or a rendezvous that forces the order.
  - The rule stated as a program is [`torture_threads_and_shared_state.axle`](tests/samples/compile_pass/concurrency/torture_threads_and_shared_state.axle).
  - A sample that disagrees with itself is reported as unstable, never as a wrong expectation.
  - Unstable has two causes the harness cannot tell apart: the sample races on a schedule it does not control, or the compiler or runtime does. A double free, a use after free or a scheduler race answers differently from one run to the next, exactly as a racy sample does. Rule out the second before rewriting the sample.
  - One corpus guard repeats a sample that missed before believing the miss. The other runs each optimisation level more than once and names a level that contradicts itself.

---

## Definition of done

A change is ready when **all** of the following are green — this is exactly what CI checks:

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace          # carries axle_doccheck and axle_internal_lint

# the layering + anti-drift watchdogs (one invariant each)
for s in tools/watchdogs/check_*.sh; do bash "$s"; done
bash tools/watchdogs/test_watchdogs.sh          # proves each gate rejects what it must

# the compile-and-run corpus — the anti-double-free tripwire
cargo test -p axle_cli --test integration
# the three whole-corpus sweeps (codegen units, optimisation levels, allocation
# counter): `#[ignore]`d so the line above stays quick, run explicitly here and in CI
cargo test -p axle_cli --test integration -- --ignored
```

If you drive this repository through Claude Code, the three `cargo test` lines
and every `cargo build` run in the **`guard`** agent rather than the main loop
([`CLAUDE.md`](CLAUDE.md) §1, rule 11): the suite's output is long, and it is
paid for in the context that has to keep the design in mind. The agent returns
the exit code and the lines that carry information, and has no `Edit` — it
cannot quietly repair what it is checking, so a red run comes back to be fixed
rather than adjusted away.

```bash
# both also runnable on their own, which is how you read their findings:
cargo run -p axle_doccheck        # every link, anchor, backticked path and
                                  # file.rs:120 citation resolves — across the
                                  # doc trees, CONVENTIONS.md, the top-level
                                  # pages, the crate READMEs and every Rust comment
cargo run -p axle_internal_lint   # the CONV invariants that are properties of code
```

If you touched a watchdog, its fixtures under `tools/watchdogs/fixtures/<gate>/` are part of your change: a gate is tested (it rejects a bad fixture and accepts a good one) or it is decoration.

**And the docs moved with the behaviour.**

| Surface | When it moves |
|---|---|
| The area page under `docs/internal/` | In the same commit (CONV-035) |
| `docs/public/` and the CHANGELOG | Whenever the change is visible from the language |

`cargo run -p axle_doccheck` proves that the references you wrote still land.

Its exception file is `tools/doccheck.toml`, one entry per silenced finding with its justification. An entry that no longer silences anything fails the run, so the allowlist cannot quietly become the list nobody dares touch.

---

## Pull request workflow

1. **Branch** off `main`.
2. Read the area spec, implement + test together, keep files small and matches exhaustive.
3. Run the full definition-of-done suite locally.
4. Open the PR with a clear description of *what* changed and *why*. Link any relevant item in [`.claude/roadmap/README.md`](.claude/roadmap/README.md).
5. Keep the area doc under `docs/internal/` updated in the same commit as the behaviour.

By contributing, you agree that your contributions are licensed under the [GNU Affero General Public License, version 3](LICENSE) (`AGPL-3.0-only`) — with the [Runtime Library Exception](LICENSE-RUNTIME-EXCEPTION) for the runtime and the standard library — and you agree to abide by our [Code of Conduct](CODE_OF_CONDUCT.md).
