---
name: axle-guide-docs
description: "Task-shaped entry into the documentation duty of a change — which of the four surfaces owes an update (the area design pages under docs/internal/, the user-facing docs/ tree, the CHANGELOG, the ledger), how the same-commit rule works, what axle_doccheck resolves and what its exception file has to justify, how the mesh and coverage readings find an orphaned or unreachable page, the snapshot archive and why an open finding lives in the ledger rather than a fiche, and the ledger's three verbs: delete what you fixed, touch nothing you never listed, add an entry with a repro for what you did not fix. Load when writing or reviewing documentation, when a doccheck finding needs disposing, or when a change made a page false."
---

# Axle — keeping the documentation true

The obligation is one duty with several surfaces, and the split is not
arbitrary: **`docs/` is what a user reads, `docs/internal/` is what the compiler
decided**, and a page that contradicts the code is a bug in one of them —
settle which, fix that one, never route around it silently.

This skill covers what a change **owes**. Reading the page before the area is
touched, and writing one that survives, is the other half and the other skill:
[`axle-guide-doc-writer`](../axle-guide-doc-writer/SKILL.md).

## Which surface owes what

- @docs/internal/README.md — the internal tree's index and its reading order; area → contents, one row each.
- @.claude/rules/CONVENTIONS.md §10 — CONV-035 (read first, update with the behaviour, update the public tree too) and CONV-036 (the area search must yield the truth). The reason is asymmetric in time: a page costs a paragraph in the commit that invalidated it, and a wrong conclusion held with confidence for every reader after.
- @CONTRIBUTING.md — the definition of done, where the doc half of a change is stated as a step rather than a virtue.
- @docs/internal/overview/crate-layout.md — where a page about a crate belongs, given the README beside it.

## The mechanical half

- @docs/internal/overview/doc-integrity.md — what `axle_doccheck` resolves (every markdown link, `#anchor`, backticked repo path, `file.rs:120` citation and closed-namespace name) and **where**: both doc trees, `CONVENTIONS.md`, the four top-level pages, every crate README, **and every Rust comment**.
- @crates/7-dev/axle_doccheck/README.md — the crate, its `--full` mesh and coverage readings, and the rule the exception file lives under.
- @tools/doccheck.toml — the allowlist: one entry per silenced finding, each justified, and **an entry that silences nothing fails the run**.
- @docs/internal/overview/watchdogs.md — the doc-shaped gates: `check_no_split_backtick_in_doc.sh` (a backticked span names a token, so it never spans a line break) and `axle_doccheck`'s `stale-inventory` (each area's `tree.md` inventory is generated and says so).
- @docs/internal/lsp/doc-comments.md — the generated reference: `/** … */` on the stdlib surface is the source of the published API pages, so a doc comment is documentation too.

## The ledger — three verbs, and only three

- @.claude/roadmap/README.md — the id table, the rule that ids are stable and global, and `## Comment ajouter une entrée`: what an entry must carry (the **blocker**, not the wish) and what happens when one closes.
- @CLAUDE.md — §5, the same three verbs stated where a session reads them first.

Fixed something the ledger lists → **delete the entry.** Fixed something it
never listed → touch nothing. Found something you are not fixing → add an
entry with a repro and the guard that would keep it fixed. The ledger is open
work, never history; `git log` is the history.

## The archive — where a finding that is not open work goes

- @.claude/audit/README.md — the snapshot tree, filed by theme: what a fiche holds that a ledger entry cannot (why it is a risk, which test closes it, what was tried and dropped), and the one path out — `reviews/` → `decisions/` | `proposals/` | ledger.
- @.claude/audit/AXLE_PERF_DEBUG_GUIDE.md — the perf/debug tooling (benchmarking, reading IR and asm, profiling, LLVM verify).

An open finding belongs in the ledger, never only in a fiche: a residual that
lives in one place only is a lost residual, and the archive README says so.
The tree sits outside every root `axle_doccheck` scans, so nothing checks its
links, its paths or its citations — a reference made there is verified by hand
or it is not verified at all, including one you are about to add.

## The pages nobody else checks

- @docs/internal/north-star.md — what is design-only versus shipped, which is the claim a feature page is most likely to drift from.
- @docs/internal/overview/philosophy.md — the decisions a change can be judged against: no GC, no borrow checker, what replaces them.
- @docs/internal/overview/introspection.md — when the page should be a way to ask the compiler rather than a table restating its current behaviour.

## The public surface and finding stale pages

- The user-facing tree has its own router, `axle-docs-public` (sections, front matter, the generated stdlib reference, when a new page is justified).
- To find what a change left stale, query by *concept* as well as by name — prose drifts without sharing a word with the old identifier: `axle-guide-findery` (a batch over `docs`, `docs/**` and `crates/**`), then `cargo run -p axle_doccheck -- --full` for the mesh and coverage readings.
- Ledger work (add, close, id table): `axle-guide-roadmap`.
