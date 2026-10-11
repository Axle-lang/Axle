---
name: axle-guide-tests
description: "Task-shaped entry into proving a change on the Axle compiler — which suite holds which contract, where a new sample belongs, when a rule wants a watchdog instead of a test, how the fixtures prove a gate still looks for something, and the definition of done CI runs. Names the sample corpus and its three tiers, the cross-pass invariants, the compile-and-run corpus that is the anti-double-free tripwire, the gate suite and its acceptance/rejection fixtures, and the prerequisites without which a green run is meaningless (the four staticlibs, the LLVM pin). Load when adding or reading a test, a sample or a gate, or before claiming a change is done."
---

# Axle — proving the change

The governing doctrine is **a green check is a claim, not a fact**, and it is
not a slogan: every clause below was paid for by a bug a green gate hid.

## Which surface holds which contract

- @CONTRIBUTING.md — `## Writing tests` and `## Definition of done`: the suite CI runs, in order, plus the staticlib and LLVM prerequisites without which a run proves nothing.
- @tests/samples/README.md — the corpus layout: `compile_pass/`, `compile_fail/` (where the **error code is part of the contract**), `pending_features/`, and how to add a sample.
- @.claude/rules/CONVENTIONS.md §9 — CONV-032 (naming `test_<unit>_<scenario>_<expected>`), CONV-033 (happy path **and** an error case), CONV-034 (the samples and the invariants are authoritative on what compiles).
- @.claude/rules/CONVENTIONS.md §7 — the doctrine itself, with the bug behind each clause.

A sample is not a unit test. `tests/samples/` is the end-to-end language
contract, so a change that flips a `compile_fail` is a change to the
language, not a test to adjust. The cross-pass invariants
(`crates/2-sema/axle_sema/tests/invariants.rs`) lock the pass ordering; the
neighbours worth knowing are `transform_independence.rs` (the diagnostics
half of CONV-037) and `node_id_uniqueness.rs`.

## What a rule wants: a test, a lint pass, or a gate

- @.claude/docs/overview/watchdogs.md — the authoritative gate list, the fixture harness, and the shared helpers a text gate rides (`test_boundary.sh`, `scan.sh`, `signatures.sh`).
- @.claude/rules/CONVENTIONS.md §11 — the rule-to-mechanism mapping: a property of **code** is an `axle_internal_lint` pass, a property of **text** is a `tools/watchdogs/check_*.sh`, judgement is the reviewer.
- @.claude/docs/overview/doc-integrity.md — when the invariant is about the documentation, and how `tools/doccheck.toml` silences a finding with a justification that itself expires.

Write a grep gate against the **rustfmt-formatted** shape of what it
forbids, and add both fixtures — one the gate must reject, one it must
accept — under `tools/watchdogs/fixtures/<gate>/`, wired into
`test_watchdogs.sh`. A gate written against the pre-rustfmt shape passes
over every violation rustfmt later split across lines; the rule lives as a
lint pass for that reason.

## The run that can actually fail

- Every `cargo test` and `cargo build` runs in the **`guard`** agent, not the main loop (`CLAUDE.md` §1, rule 11): it returns the exit code and the lines that carry information, and has no `Edit` — a red run comes back to be fixed, not adjusted away. `--list` and `--help` are reads and stay.
- `cargo test -p axle_cli --test integration` compiles **and runs** the samples: a double-free shows up as a wrong exit code or a SIGSEGV, which no IR-text assertion would catch.
- The four staticlibs are separate targets — `cargo build -p axle_stdlib -p axle_runtime -p axle_tls -p axle_reactor` — and nothing builds them for you. `RuntimeLibNotFound` means they are missing; tests green against behaviour you removed means an archive from before a toolchain bump.
- `tools/hooks/before_done.sh` is the advisory `Stop` hook (`cargo fmt` + `axle_internal_lint`). It replaces nothing: it prints and exits 0 by construction.
- @.claude/docs/overview/pipeline.md — what a stage-by-stage dump can tell you when a sample's failure is not obvious from its exit code.
