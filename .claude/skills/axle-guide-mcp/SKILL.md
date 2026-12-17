---
name: axle-guide-mcp
description: "How to drive the Axle compiler through its MCP tools (`axle_check`, `axle_hir`, `axle_llvm`, `axle_why`, `axle_own`, `axle_matrix`, `axle_trace`, `axle_run`, `axle_expect_fail`, `axle_verify`, `sandbox_*`, `axle_doctor`, `axle_restart`) instead of shelling out and re-reading multi-thousand-line dumps. Use to check a snippet, read one function's HIR or IR, ask why a pass refused, attribute an effect to a pass, find a leak, or author a compile_fail fixture — and to know when the tool is answering from a stale compiler."
---

# Axle — asking the compiler through MCP

`axle_mcp` links the compiler **as a library** and answers verdict-first, bounded
questions. It replaces `axle build --emit=llvm` followed by reading the whole
file. The tools are deferred in a Claude Code session: load a schema with
`ToolSearch` (`select:mcp__axle__axle_check,…`) before calling it.

## Read first

- @crates/7-dev/axle_mcp/README.md — every tool, the input model (`inline` / `file` / `project`), the response envelope and the token controls (`budget`, `max`).
- @docs/internal/overview/introspection.md — `axle_why`, `axle_matrix`, `axle_trace` and `--alloc-stats`: what each reports and how to read it without fooling yourself.
- @docs/internal/sema/analyses/decision-journal.md — the record `axle_why` reads: what each pass concluded **and refused**, with the blocker.
- @docs/internal/codegen/introspection.md — the lowering attribution that ties an SSA value back to the HIR node that produced it.

## Which tool for which question

| Question | Tool | Notes |
|---|---|---|
| Does this compile? What are the diagnostics? | `axle_check` | sema only, the cheapest loop; start here. `deep: true` also lowers to verified IR, to see what only codegen would refuse |
| Does this fail with *exactly* these codes? | `axle_expect_fail` | the way to author a `compile_fail` fixture with its `E0xxx` |
| What did sema decide about this function? | `axle_hir` `fn:<name>` | `summary` first; `spy` follows one binding's reads and writes |
| What IR did codegen emit for it? | `axle_llvm` `fn:<name>` or `grep:<pattern>` | never `full` blindly |
| Is the IR valid? | `axle_verify` | `module.verify()` — the real build does not run it |
| Why did a proof fail / an optimisation not fire? | `axle_why` | `summary`, then `not:<subject>`, `fn:<name>`, `ir:<ssa-name>` |
| What does this pass buy, with it off? Or this target? | `axle_matrix` | N sources (inline, file or project) × M configurations (`opt`, `without`, `target_cpu`, `target_features`), reports only what differs |
| Where did the compiler spend its path? | `axle_trace` | the profiler's samples joined to the journal's verdicts |
| Who owns this value and where does it die? Any leak? | `axle_own` | `unreleased: true` is the leak list |
| Which facts did sema stamp for codegen? | `axle_facts` | `may_throw`, `uses_arena`, `inline_hint`, per-class `sharing` |
| What does this program print / exit with? | `axle_run` | bounded: timeout, capped output |
| What does `axle fmt` do to it? | `axle_fmt` | `check` / `diff` / `full` |
| Is my environment sound? Is the stdlib baked in stale? | `axle_doctor`, `axle_stdlib_freshness` | run first when a result contradicts the source |

## A debugging session, in order

1. `sandbox_new` + `sandbox_write` for a scratch workspace (under the OS temp dir, never the working tree), or pass `inline`.
2. `axle_check` until the diagnostics are the ones you expect.
3. `axle_hir summary`, then `fn:<name>` for the one function; `axle_llvm grep:<call or symbol>` for the one instruction you care about.
4. When something should have been optimised and was not: `axle_why summary`, then `not:<subject>` — read the **blocker** and `what_would_unblock()` before touching a pass.
5. To attribute an effect to a pass, `axle_matrix` with a `without` list at **`stage=hir`**, not `llvm`: LLVM folds many things itself and hides whether sema did its job. `opt` moves the backend, `without` moves sema. `target_cpu` / `target_features` move both: they pick the SIMD level sema plans for and the one LLVM emits, so a copy made at `x86-64-v3` shows only under it.
6. Pin the result: a sample under `tests/samples/` (see `axle-guide-tests`), then clean the sandbox with `sandbox_clean`.

## Rules that keep the answer honest

- **Read the error class first.** `TOOLCHAIN` and `TOOL` mean the environment or the call is wrong; only `DOMAIN` means the Axle program is. Never "fix" a program on a `TOOLCHAIN` error.
- **The server runs the RELEASE binary.** After changing a compiler crate, `cargo build --release -p axle_mcp` and then `axle_restart`. A debug build refreshes a binary nobody runs, and the tool keeps answering from the old compiler. `axle_stdlib_freshness` says when the baked stdlib no longer matches the sources.
- **A refusal count is an upper bound on guarded sites**, not a count of them; read `distinct_sites` and the `by_blocker` distribution, not the printed prefix.
- **An unreleased owning binding is not automatically a bug**: the conservative default leaks rather than risk a double free. The list is where the compiler declined to prove ownership — the list worth reading, not a verdict.
- **The spy compiles without `const_fold`**, so it shows the sites the source wrote; `mutable:false` means sema proved it never reassigned, not how it was spelled.
- **`--alloc-stats`** (a CLI flag, not an MCP tool) says how many times an allocation site *ran*; the static tier stamp cannot.

## Related

- `axle-guide-debug` — the stage-bisecting route (`--emit` dumps) that this surface shortens.
- `axle-guide-optimize` / `axle-guide-perf-hunt` — where the refusal list turns into a missing fact.
- `axle-guide-memory` — leaks and double frees, with `axle_own` as the first question.
