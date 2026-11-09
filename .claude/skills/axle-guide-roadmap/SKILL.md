---
name: axle-guide-roadmap
description: "How to work with the open-work ledger in `.claude/roadmap/` — pick what to do next, read an entry, add one for something found but not fixed (with a repro and the guard that would keep it fixed), close one by deleting it, and keep the `§N.M` ids stable. Also tells the ledger apart from the dated audit snapshots in `.claude/audit/`. Use when choosing work, recording a bug or optimisation you are not fixing now, or after fixing something the ledger lists."
---

# Axle — the ledger

The ledger is a **TODO list, not a history**. A fixed entry is deleted; a finding
nobody is fixing yet is added; a thing fixed that the ledger never listed
touches nothing. That asymmetry is the whole discipline, and it is why the
ledger stays short enough to read.

## Read first

- @.claude/roadmap/README.md — the seven theme files, the `§N.M` id table (the only place ids are allocated), and how to read an id.
- @CLAUDE.md §5 — the three verbs (fixed → delete; unlisted fix → touch nothing; found, not fixing → add with a repro) and where a fix's account goes instead (CHANGELOG, commit message, area doc).
- @.claude/audit/README.md — what an audit snapshot is: the argument a ledger entry cannot carry. An open finding must live in the ledger; a finding only in a snapshot is a lost one.
- @.claude/roadmap/cleanup.md — the running consolidation of the five core crates, with findings, batch and proof.

## Which file holds what

| File | A finding that… |
|---|---|
| `bugs.md` | crashes, corrupts memory or miscompiles |
| `perf.md` | costs throughput |
| `optimisations.md` | is a **fact the compiler could establish and does not**, with the premise that blocks it (a catalogue, not a task list) |
| `refactor.md` | is iso-behaviour debt, no observable surface |
| `features.md` | is a new language or stdlib capability |
| `tooling.md` | concerns the CLI, LSP, test infrastructure, benchmarks |
| `docs.md` | is internal documentation debt |
| `reference.md` | is not work: invariants, tripwires, checklists |

## Picking work

1. Open the README index, then the theme file for the kind of work; each opens on a table of id, title, severity or cost, area.
2. Prefer **bugs** by severity, then **optimisations** whose blocking premise is cheap, then refactors that unblock them.
3. Read the whole entry before starting: **Où** (verified paths), **Docs** (the page to read first), **Repro**, **Coût** or severity, **Garde** (the test or gate that will close it), **Taille**, **Dépendances**.
4. Entries cite each other by `§N.M` inside this folder only — never from code, a test or a doc outside it (the ledger moves; code outlives it).

## Adding an entry (found, not fixing)

- Check the id table in the README **before** writing an id: reusing a live id silently merges two subjects. Ids never renumber and survive an entry moving between files.
- Give it a repro a stranger can run, and name the **guard** that would keep it fixed (a sample or a test). An entry without a guard is a complaint.
- Say which way a defaulting rule runs: what it protects against and what it opens.
- Add the row to the file's index table **and** to the README id table, in the same change.

## Closing an entry (fixed)

- **Delete it.** Not "mark done", not a *Corrigé* paragraph, not a rewrite around "what stays open" — that claims a closure it did not make.
- Remove its row from both index tables and any entry that cited it as a dependency.
- The mechanism and the guard go in the commit message; what a user must know goes in the CHANGELOG; the design as it now stands goes in the area page.
- If the fix left a *residue*, that residue is a new entry with its own repro, not a surviving fragment of the old one.

## Audits versus ledger

An audit campaign (a dated report per theme or sub-folder) produces **findings**. Each finding leaves by exactly one door: a fix in code with its test, a ledger entry, a decision recorded, or nothing because verification disproved it. The snapshot keeps only the argument — why it is a risk, which test closes it, what was tried and dropped. See `axle-guide-bug-hunt` and `axle-guide-perf-hunt` for how a sweep files its output.

## Related

- `axle-guide-docs` — the other half of "leave it true".
- `axle-guide-commit` — where a closed entry's deletion lands (the fixing commit, never a later one).
