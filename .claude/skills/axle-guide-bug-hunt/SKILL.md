---
name: axle-guide-bug-hunt
description: "How to run an intensive, region-by-region bug hunt on the Axle compiler, runtime and stdlib — consolidation only, no features. The mindset (think as the bug: which input, which unguarded boundary, which unsafe access), the per-file checklist, how to partition the repository into regions (the `axle-hunt-*` skills), the fix discipline (a test red without the fix, nothing masked with unwrap, exhaustive matches, centralised constants and messages), how to file dated audit reports named by sub-folder, and the protocol for up to eight parallel agents. Use when the task is to audit, harden or sweep code for crashes, memory corruption, miscompiles and incoherences."
---

# Axle — hunting bugs, intensively

The product is a low-level language with no GC, and the target is production use:
a bug here is a corrupted heap in someone else's program. This is a
**consolidation** pass. No feature is added; the existing behaviour is made
correct, guarded and tested.

**What is in scope.** What **crashes**, **corrupts memory** or **miscompiles**; the
structural causes that make those likely (a fact derived in two places, a map keyed
by something that collides, a path that forgets a case); and incoherence between
the docs and the code. Style, naming and file shape are *means* here — they are
changed only where they make a bug easier to see or harder to introduce.

## Read first

- @CLAUDE.md §1 and §7 — the non-negotiable rules and the doctrine *a green check is a claim, not a fact*; the bug behind each line is in @docs/internal/overview/doctrine.md.
- @.claude/rules/CONVENTIONS.md — CONV-001…044 and G-1…G-7: the constitution every fix must satisfy.
- @docs/internal/overview/pipeline.md and @docs/internal/overview/crate-layout.md — the map, so a finding is placed in the right layer.
- @docs/internal/overview/doc-integrity.md — a page that contradicts the code is a bug in one of them: settle which, fix that one.
- `axle-guide-findery` — how to run the many varied queries a sweep needs; `axle-guide-mcp` — the compiler as the oracle for a suspected miscompile.

## The mindset: be the bug

For every function, module and boundary, ask as the bug would:

1. **What input reaches me?** Every value that crosses in: a count, an index, a length, a `TypeId`, a `LocalId`, a node id, an `Option` that "cannot be `None`", a string from the user. Is it validated *here*, or only trusted because the caller usually behaves?
2. **What does the sentinel cost?** Is `0`, `-1`, `u32::MAX`, an empty slice or an empty program accepted silently? Is an id minted from `max(existing) + 1` while the table has holes?
3. **What does a collision do?** A map or memo keyed by a value that can repeat (an id shared by synthesized nodes, a name that is not unique after monomorphisation) — what happens to the second occurrence?
4. **Which path forgets?** Two paths to the same outcome (declared and synthesized, generic and instantiated, stack and heap, success and unwind): does each release, stamp, guard, or record the same things?
5. **What does arithmetic do at the edge?** `count * size + header`, a shift, a narrowing cast, `i64 → u32`, a signed divisor of `-1`: wrap, overflow, saturate — and who checks?
6. **Who owns it, and when does it die?** Exactly once, on every exit, including throw, early `return`, and an owner that is moved then dropped.
7. **What if the optimiser believed me?** A fact stamped on the HIR is a promise LLVM or a later pass will act on (`readonly`, `nonnull`, `noalias`, an elided guard). Is it **proved**, or only usually true?
8. **What does the failing input look like to the user?** Is it an error with a real span, or a panic, or silence?

Think about **conditions favourable to the bug**: concurrent access, a re-entrant call, a cache that outlives its tree, an iteration that mutates what it iterates, a pass whose output feeds a pass scheduled earlier, a rewrite that re-materialises a node (new id) under a map keyed by the old one.

## Pointers, `unsafe` and raw memory — the strictest region

Be *fucking vigilant*. Every `unsafe` block, raw pointer, `transmute`, FFI call and
`from_raw_parts` is read as a proof obligation.

- Each `unsafe` has a concrete `// SAFETY:` stating the invariant, **and the invariant is true** — verify it against the callers, not against the comment.
- If a safe alternative exists, **take it**: a slice and an iterator instead of pointer arithmetic, a typed handle instead of a `usize`, an `Option` instead of a null, `MaybeUninit` instead of an uninitialised read, a kernel door instead of inline LLVM plumbing.
- Look for: lengths and alignments taken from untrusted headers; `offset`/`add` past the allocation; reading before writing; use after the owner is dropped; double release on an error path; a `Send`/`Sync` impl that is a claim nobody checked; integer-to-pointer round trips; aliasing a `&mut`.
- Raw-pointer accesses must reach LLVM as untagged, `align 1`, with no `!tbaa`/`!range` — a wide access into a byte buffer must go through the unaligned load/store door.

## The checklist, per file

- No `unwrap()`, `panic!`, `unreachable!`, `todo!`, `unimplemented!` in production; `.expect("…")` only when the message **is** the invariant. A masked error is a bug hidden, not handled (CONV-021…024).
- No `Span::dummy()` outside tests; errors are data in the phase's typed enum, with the message in the central `error/msg/*` factory (CONV-008, 020, 024).
- **No `_ =>` on a closed enum** — list every variant so adding one breaks the build, not the program. No chained `else if` where an exclusive `match` says it better.
- No bare id (`u32`) where a newtype exists; no positional `bool`; a group that travels together is a named struct.
- No hardcoded string, symbol, label, env name or threshold: `axle_common::abi`, `axle_codegen_lowering::labels`, `axle_common::limits`, `error::msg::*`.
- `::default()` / `..Default::default()` instead of twenty restated defaults — and only where it states a real default.
- Duplicates: the same loop, helper or chained call written in two places is two chances to disagree. Replace by one well-named method **on the type that owns the answer** (CONV-041).
- A file over 450 production lines or with two responsibilities is split along its seam, into a folder named for the theme (`mem/`, `loops/`), with `mod.rs` as wiring only.
- Comments say **why** and nothing else; remove the ones that restate the name, keep the ones that explain an ambiguity, never delete an invariant.

A shape defect is a finding in its own right, not a note under a bug: a duplicated helper, a
file with two responsibilities, a free function that should be a method, a constant written
twice. It gets its own entry, with the structure that would have prevented the bug beside it.

## Map first, then hunt

Before the first finding, write the coverage table: one row per sub-folder of every crate
(`Glob` `crates/*/*/src/**/mod.rs`, plus the area's generated `tree.md`), with its theme, its
reader and the report it will produce. A sub-folder with no row is a sub-folder nobody read.
For each row, take the census of what has no test: `findery` with `task: test` on each public
function or pass name, then `Grep` to prove the absence. The untested list is the first
section of the region's report and the first thing to fix.

## Regions — one hunt skill each

Partition by region and give each region to one reader. Load `axle-region-<name>` for what the
region owns, what is true there and its standing missions, then the matching hunt skill for
its map, failure modes, landmines and the tests to grow:

| Skill | Covers |
|---|---|
| `axle-hunt-frontend` | `axle_lexer`, `axle_parser` |
| `axle-hunt-hir` | `axle_hir_core`, `axle_hir`, `axle_ast`, `axle_common`, `axle_diagnostics`, `axle_sema_facts` |
| `axle-hunt-kernels` | `axle_interval`, `axle_sema_kernel`, `axle_codegen_kernel`, `axle_codegen_llvm_kernel` |
| `axle-hunt-sema-lowering` | `hir_builder`, `hir_checks`, `error/`, `assignability/` |
| `axle-hunt-sema-analyses` | `hir_analyses/` |
| `axle-hunt-sema-passes` | `hir_passes/` |
| `axle-hunt-codegen` | `axle_codegen_lowering` (the lowerers, `labels`) and `axle_codegen` (`compiler`, `binary`) |
| `axle-hunt-runtime` | `axle_runtime`, `axle_reactor`, `axle_tls` |
| `axle-hunt-stdlib` | `axle_stdlib` (`.axle` surface and native half), `axle_stdlib_macros`, `axle_stdlib_drift` |
| `axle-hunt-tools` | `axle_cli`, `axle_project`, `axle_fmt`, `axle_lsp`, `axle_mcp`, `axle_bench`, the dev crates |

Cross-cutting questions (a fact that crosses sema → codegen, a stdlib name that the runtime must agree with) go to the region that **writes** the fact, with the reader named in the finding.

## Fix discipline

1. **Reproduce first.** A minimal Axle program or a unit test that fails now. Without a failing input it is a suspicion, not a finding — record it as such.
2. **Fix the cause, not the symptom.** Name the stage at fault (`axle-guide-debug`); a miscompile fixed by a codegen special case is a sema fact that was never stamped.
3. **The test must be seen red without the fix** — break the code, watch it go red. A test that is green on the broken code certifies the bug (CONV-034, doctrine §7). Prefer unit tests; pair hand-built HIR with a real front-end sample.
4. **Keep the contract.** Existing unit tests stay; `.axle` programs that must compile and run stay; the `compile_fail` samples that expect failure (with their `E0xxx`) stay. Do not adjust a sample to make it green without an explicit justification.
5. **Close the class**, not the instance: grep the sibling occurrences; if the structure made the bug easy, change the structure (a setter door, an exhaustive match, a kernel engine) so the next one cannot be written.
6. **Docs in the same commit** (CONV-035); a deleted ledger entry if it was listed; a new entry with a repro and a guard for anything found and **not** fixed.
7. **Run the suite properly.** Every `cargo test` / `cargo build` through the `guard` agent or with output redirected and the exit code read on its own line; the four staticlibs first; `cargo test -p axle_cli --test integration` is the anti-double-free tripwire. Do not spam the full suites.

## Reports: one dated audit per theme

A sweep leaves **qualitative** reports, not a dump. One `.md` per theme or sub-folder, named for the
sub-folder and the subject, never generic, with the date:

```
.claude/audit/<theme>/<SUBFOLDER>_<SUBJECT>_<YYYY-MM-DD>.md
e.g.  .claude/audit/sema/HIR_ANALYSES_BOUNDS_relational_guard_shift_2026-11-07.md
```

Each report: the region and files read; one entry per finding with **severity**
(crash / corruption / miscompile / incoherence), **location** (`file:line`),
**the conditions that trigger it**, a **repro**, the **fix or the reason it was not
fixed**, the **guard** (test or sample) and the **pesticide** — the structural change
that makes the class impossible. Map every sub-folder of every crate to at least one
report, so coverage is visible; target dozens of reports for the whole tree.

An open finding **must also reach the ledger** (`axle-guide-roadmap`) — an audit file is a
snapshot, not a place work is taken from.

## Running it with parallel agents

Only when the user asks for a sweep, and never as a reflex (a fan-out is expensive):

- Up to **eight agents at once**, one region each, from the table above. Brief each as a peer: the region, the files, this skill, the report naming rule, what is already ruled out.
- Agents **write only** (files and reports) and do **no** `cargo`; one agent or the main loop runs cargo, through the `guard` agent, on the merged tree. A red run returns to the same agent.
- One git door: agents never commit, stash or clean; the main loop commits, thematically, one subject per commit, never sweeping in untracked programs.
- Use `Read`/`Write`/`Edit`/`Grep` natively so no approval loop is needed.
- **Narrow lots.** A small model runs out of context on a whole region: give it one sub-folder, or two to five files, and launch the next lot when it returns.
- **The brief carries the search protocol**, because an agent left alone greps: at least eight `findery` `search_code` queries per file or page before reading (the identifier, the concept in prose, the doc side, the test side, the usage side, the error side, the ledger side, a synonym), sent in parallel batches, and a log of the queries in the hand-back. `Grep` is for proving absence and `Read` for the located lines.
- **What an agent may not do**: remove a citation, a sample name or a test name without checking the exact path with `Glob` (the index does not hold the `.axle` samples, so "findery found nothing" proves nothing about them); invent a module path it did not open; report a finding it did not reproduce as anything but a suspicion.
- **The main loop rereads every diff** an agent returns, restores what was wrongly removed, and runs the doc check before anything is committed. An agent's report is a claim.
- Finish with `counter-review` on the diff in a fresh context, then the definition of done in `CLAUDE.md` §1.

## Related

- `axle-guide-debug` (one symptom to its cause), `axle-guide-memory` (leaks, double frees), `axle-guide-tests` (the proof), `axle-guide-clean-code` (the shape), `axle-guide-kernel` (when the fix is "this belongs in an engine"), `axle-guide-commit`.
