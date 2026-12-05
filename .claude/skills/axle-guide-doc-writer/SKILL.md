---
name: axle-guide-doc-writer
description: "The documentation reflex on the Axle compiler — read the design page before touching the area it describes, write it in the same commit as the behaviour, and when a page and the code disagree settle which is wrong and fix that one. Covers reaching an area's pages in one hop, why intent in the page outranks what the source appears to do, how to write a page that survives (one question per page, timeless, carrying the why, marked SPEC ONLY when unbuilt, linked from its index), the two gates that shape a page, and how a behaviour change reaches the user-facing `docs/` tree. Use before editing any compiler area, when a page looks stale, or when adding, splitting or renaming a page."
---

# Axle — the documentation reflex

Two failures cost this tree, and both are preventable at the moment they happen.
A page that contradicts the code, read by somebody who trusted it precisely
because they did not yet know the source. And a page never opened at all,
because the session went straight to the `.rs`.

One sentence prevents both: **read the page before you touch the area, and
update it in the same commit as the behaviour.**

This skill is the reading-and-writing half. Which *surfaces* a change owes — the
area pages, the public tree, the CHANGELOG, the ledger — is the other half, and
it is [`axle-guide-docs`](../axle-guide-docs/SKILL.md). Load both when a change
is finished; load this one before the first edit.

## The reflex — before the first edit

- @CLAUDE.md — §3, "Docs first — how, concretely": the rules of reading.
  The load-bearing one is that **intent in the page outranks what the code
  appears to do** — a field's name is not its contract, the page is, and reading
  the name instead of the page has already cost a real bug.
- @.claude/rules/CONVENTIONS.md §10 — `CONV-035` (read first, update with the
  behaviour, move the public tree too) and `CONV-036` (the area search must
  yield the truth). The asymmetry is the whole argument: a page costs a
  paragraph in the commit that invalidated it, and a wrong conclusion held with
  confidence for every reader afterwards.
- @docs/internal/README.md — the tree's index: the recommended reading order, the
  area table, and the status convention for a page that is not built.
- `axle-docs-<area>` — the router for the area you are about to touch. It names
  every page of that area and, in a line each, what it holds, so the first read
  is one hop instead of a folder listing. Load it rather than `ls`.

## When the page and the code disagree

A page that contradicts the code is a bug in one of them, and there is no third
option. Settle which, and fix that one. Never route around it silently, and
never split the difference in a new page beside the old.

The claim the page makes was paid for by something. Before correcting it, ask
what the page was protecting against — if the code is right, the removal of
that protection is part of the change, not a detail it can leave behind.

## The page you write

- @docs/internal/overview/writing-docs.md — what a page has to be for the gate to
  have something worth keeping true: one question and a name that says it, the
  timeless statement, the why that the source cannot give back, the mark a
  not-yet-built design carries, and the link that keeps it out of the orphan
  list.
- @docs/internal/overview/doc-integrity.md — the mechanical half: the checks
  and the closed set each decides against, why code is blanked rather than
  deleted, the exception file and the stale-entry rule, and the `--full` mesh
  and coverage readings.
- @tools/doccheck.toml — the allowlist a new silence has to enter with its
  justification; an entry that silences nothing fails the run.
- @crates/7-dev/axle_doccheck/README.md — the crate behind the gate.

An absent page sends a reader to the source. A wrong page sends them to a
conclusion, with confidence, and that is the only difference that matters.

## The form — before you save the page

A page that is true and hard to read is still not read. The rules are in
@docs/internal/overview/writing-docs.md, section *It reads without effort*; the
checklist below is what to run against the text you just wrote.

1. No paragraph over three sentences. A blank line between every two.
2. The rule is the first sentence of its section, not the last.
3. Every list of cases, variants or fields is a table. Every procedure is a
   numbered list.
4. A flow is a diagram in box characters (`┌─┐ │ ├──► ▼`). Never `+--+` or
   `-->`. An existing diagram is not redrawn.
5. The guard (sample or test) sits on its own `Guard:` line.
6. A page you rewrote is compared with its previous version before the commit:
   nothing it held is gone, except what you can show was wrong.

When you brief an agent to write or rewrite a page, give it these six lines and
ask for box-drawn diagrams by name: an agent told "ASCII diagram" draws `+--+`.

## Beyond the design tree

- @CONTRIBUTING.md — the definition of done, where the doc half of a change is a
  step rather than a virtue.
- @docs/internal/lsp/doc-comments.md — the published API reference is generated
  from the `/** … */` comments on the stdlib surface, so a doc comment is
  documentation with a reader outside this repository.
- @crates/7-dev/axle_doc/README.md — the generator, and the `docs/` tree it
  feeds.
- @docs/internal/overview/commits.md — where the documents sit in a branch: the
  code, then the proof, then the documents — a statement about the branch order,
  never a licence to defer a page, since `CONV-035` still binds it to the commit
  that changed the behaviour.
