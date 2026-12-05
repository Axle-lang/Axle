---
name: axle-guide-code
description: "How to work on the Axle codebase — read the area doc before the code, decide the boundary before writing, keep one owner per fact, mutate only inside your phase's window, and ship the guard that makes the bug impossible afterwards. Covers the routing rules, the mutation decision tree, the five working laws, the files and commands that define done, and where open work is recorded. Load before starting any implementation task in this repository."
---

# Axle — how to work here

The code is a compiler, and a compiler is read by what it makes each stage say.
Three references, three roles: `CLAUDE.md` navigates, `CONVENTIONS.md` states
how to write, the `check_*.sh` watchdogs verify. They do not overlap.

## Read before you write

The area's doc is the shortest path to the truth, not a diligence ritual. Read
`README.md` of the area, then the page you are about to invalidate. A page that
contradicts the code is a bug in one of the two — settle which, fix that one,
never route around it silently. And a behaviour change updates the page in the
**same** change; a doc that lies is worse than an absent one.

- @docs/internal/README.md — the docs tree, and how to enter it.
- @docs/internal/overview/philosophy.md — the founding contract, in the words the rest of the tree assumes.
- @docs/internal/overview/pipeline.md — the pipeline, so a change is placed before it is written.
- @.claude/rules/CONVENTIONS.md — the constitution: every rule, and what enforces it.
- The area router: `axle-docs-sema`, `axle-docs-codegen`, `axle-docs-memory`, `axle-docs-stdlib`, `axle-docs-runtime`, `axle-docs-errors`, `axle-docs-language`.

## The five working laws

1. **Completeness or nothing.** Read 100% of the scope. Sampling is a lie.
2. **No ping-pong.** The repository answers before the user does: docs, neighbouring code, samples. Ask only when the answer blocks an irreversible decision; otherwise write `> Hypothesis:` and move.
3. **The layer law is symmetric.** Dependencies descend; data returns upward through return values, never through imports. A rising edge is a dead design.
4. **Mutation discipline.** One owner, one writer, one window, then freeze — and everyone reads through `&`. `&mut` is a phase privilege. A `clone()` without a written reason confesses a design that was not finished.
5. **The pesticide.** A bug is not fixed, its lineage is sterilised: the sample, invariant or watchdog that makes the recurrence impossible ships with the fix.

## The mutation decision tree

```
read-only consumer                  → &T
mutating, inside your phase window  → &mut
semantic copy (snapshot, fork)      → clone() + a written // WHY:
many readers                         → write-once, freeze(), then &
clone() to silence the borrow checker → forbidden; understand the lifetime
```

## Done means all of this

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
for s in tools/watchdogs/check_*.sh; do bash "$s"; done
bash tools/watchdogs/test_watchdogs.sh
cargo test -p axle_cli --test integration
cargo test -p axle_cli --test integration -- --ignored   # the whole-corpus sweeps
```

- @docs/internal/overview/watchdogs.md — one gate per invariant, what each holds, and the harness that proves a gate still looks for something.
- @docs/internal/overview/doc-integrity.md — the documentation gate: every link, anchor, path and closed-namespace name resolves.
- `axle-guide-build` — the build, rebuild and release mechanics, and the stale-artifact traps.

## Where open work goes

- @.claude/roadmap/README.md — the ledger: what remains, and what a `§N.M` id means.
- @.claude/roadmap/bugs.md, @.claude/roadmap/features.md, @.claude/roadmap/refactor.md, @.claude/roadmap/tooling.md, @.claude/roadmap/docs.md — the thematic files.
- @.claude/roadmap/reference.md — the invariants, tripwires and checklists that are not tasks.

Fixing something the ledger lists **deletes** the entry. Fixing something it
never listed touches nothing there. What a fix produces lives elsewhere: the
CHANGELOG is what a user must know, the commit message is the mechanism and its
guard, the area doc is the design as it now stands.

## Searching, sweeping, consolidating

- Locate with `axle-guide-findery` before grepping or reading; run the **docs** project for rationale and the code project for behaviour.
- A sweep for crashes and miscompiles: `axle-guide-bug-hunt` and its regional maps. A sweep for slow code: `axle-guide-perf-hunt`. A consolidation around the kernels: `axle-guide-kernel`. Open work: `axle-guide-roadmap`.
- Syntax work starts at `axle-guide-frontend`; a change a user can see also touches `axle-docs-public`.
