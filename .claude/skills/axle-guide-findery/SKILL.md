---
name: axle-guide-findery
description: "How to search this repository with the `findery` MCP tools (`search_code`, `sync_project`, `list_projects`, `index_status`) — which project id to pass, which `task` and `mode` fit the question, how to phrase queries, and how to run a large research as many varied queries in parallel before reading a single file. Use before grepping or reading when you need to LOCATE code, a doc page, a ledger entry, a test or an error message, and whenever a question spans several crates or the docs tree."
---

# Axle — searching the repository with findery

`findery` is a semantic + keyword index over the repository. It answers **"where
is it?"** cheaply: ranked excerpts with exact line ranges and openable paths.
It does not answer *"is it true?"* — you read the located lines, and for the
final claim you confirm with `Grep` or `Read`. Locate with findery, verify with
the source.

## The two projects

`list_projects` shows what is indexed. For Axle there are two ids that overlap on
purpose:

| id | root | use it for |
|---|---|---|
| `axle` | the whole repository (Rust + Markdown) | code, tests, samples' Rust drivers, crate READMEs, the ledger, the docs |
| `docs` | `docs/internal/` only | "which design page answers this?" — the design SSOT, without the code noise |

Pass `project: "docs"` with `task: "docs"` when the question is *why* or *what was
decided*. Pass `project: "axle"` when the answer is in the code or you do not
know which side holds it. Restrict `axle` to a tree with `paths` instead of
switching project when you want a specific area: `.claude/roadmap/**` (the
ledger), `docs/**` (the user-facing pages), `crates/2-sema/**`, `tests/samples/**`.

## Sync first, then search

The index is incremental. Before searching something you just wrote, or after a
branch switch, a rebase or a large edit, call `sync_project` (it is nearly free
when nothing changed). After editing a few files, pass `paths` to refresh only
those. A hit that cites a line which no longer says what the excerpt claims is
a stale index, not a wrong repository: sync and repeat before concluding
anything.

## Pick the `task` — it changes the ranking

| `task` | Use when | Example |
|---|---|---|
| `code` (default) | a general question about behaviour | "where is a statement-position block spliced into its parent" |
| `symbol` | you have a name and want its definition | `HirNewArray`, `settle_unzeroed_request` |
| `usage` | you want the call sites of something | callers of `declare_runtime` |
| `docs` | rationale, decisions, "why is it like this" | "why is a generic body routed before instantiation" |
| `test` | the tests covering a behaviour | "bounds check elision relational test" |
| `config` | a setting, flag, env var, manifest key | `[profile]` opt-level, `--emit` kinds |
| `error` | a diagnostic text or a panic message | "only allowed inside an unsafe block" |

`instruction` overrides `task` with a free sentence describing the *job* ("find the
design page that states which pass owns this fact"); use it when no `task` fits.

## Pick the `mode`

- `hybrid` (default) — start here.
- `keyword` — an exact identifier, a code (`E0787`), a path fragment, a flag name. Cheap and precise.
- `vector` — a fuzzy concept you cannot name: "what stops the optimiser from folding this", "who decides a buffer is zeroed".

Narrow with `langs` (`rust`, `markdown`, `toml`), `kinds` (`function`, `struct`,
`enum`, `trait`, `impl`, `test`, `doc_section`, …), `symbol_contains`, and `paths`
globs. Raise `k` (up to 50) for a survey, lower `max_snippet_chars` when you only
need locations.

## A large research is many queries, not one

A single query returns the *nearest* chunks to one phrasing. The truth about a
mechanism is spread over the code that implements it, the page that justifies it,
the test that pins it, the diagnostic that reports it and the ledger entry that
admits what is missing. So when the question is big — an audit, "everything that
touches X", a doc/code reconciliation, a design recall before a refactor — **run
many relevant and different queries, in one parallel batch**, then read.

Vary every query along these axes; a good batch covers most of them:

1. **The identifier** — `keyword` / `symbol` on the type, function, field, variant, code.
2. **The concept in prose** — `vector` on how the thing is *described* ("buffer zeroed on allocation unless proven overwritten").
3. **The doc side** — `project: docs`, `task: docs`: the page that states the contract.
4. **The test side** — `task: test`: what pins it today, and what is conspicuously absent.
5. **The usage side** — `task: usage`: every consumer, to find the one that reads it differently.
6. **The failure side** — `task: error`: the message a user sees, which names the rule in the user's words.
7. **The ledger side** — `paths: [".claude/roadmap/**"]`: is it already a known open entry, with which id.
8. **The synonyms and the old names** — the spelling before a rename, the neighbouring subsystem's word for the same thing (`zeroed` / `clear` / `memset` / `calloc`; `drop` / `release` / `free`).
9. **The negative** — what the page says is *not* supported, `refuses`, `Blocker`, `unsupported`.

Practical rules for a big batch:

- Send the whole batch in **one message** so the calls run in parallel; do not chain them one after another.
- Use the vocabulary the first batch returns to write a second, sharper batch. The first round finds the words; the second finds the answer.
- Search across the **code/doc boundary on purpose**: a doc page that cites a symbol the code no longer has is the finding you were looking for.
- Keep excerpts short (`max_snippet_chars`) in the first round; read the few lines that matter with `Read` using the returned ranges.
- Stop when two consecutive rounds return nothing new, not when the first plausible answer appears.

## What findery is not for

- A path you already know → `Read` it. A literal across the tree → `Grep` (findery is for concepts and for not-knowing-where).
- Proving absence. "No result" means no *near* chunk; an exact `Grep` over the tree is the proof that a name is gone.
- Anything the compiler itself can answer: *why a pass refused* is the introspection surface (`axle-guide-mcp`), not a search.

- The `.axle` sources. The index holds Rust, Markdown and TOML: a sample, a stdlib `.axle` module or a demo program is found by its path (`Glob`) and its text (`Grep`). A search that returns no sample says nothing about whether the sample exists.

## Briefing a subagent to search

An agent that is not told to use the index greps, and reads far more than it needs. Put the
protocol in the brief: the project ids, a minimum number of varied queries per file or page
(the axes above), sent in parallel batches, and a query log in the report naming the ones that
paid. Say what the index cannot answer (the `.axle` sources, absence) so a miss is not reported
as a fact.

## Recipes for this repository

- **Which doc page owns this?** `project: docs`, `task: docs`, the concept as a sentence; then read the page's own `## See also`.
- **Is the page still true?** one batch: the symbol (`symbol`, `axle`), the sentence from the page (`vector`, `axle`, `paths: ["crates/**"]`), the test (`test`). Compare the three before editing the page.
- **Does a ledger entry already cover it?** `paths: [".claude/roadmap/**"]`, `mode: keyword` on the key noun, then `hybrid` on the symptom. Check the id table in the roadmap README before minting an id.
- **Where is the guard for this fact?** `task: test` on the behaviour, then `paths: ["tests/samples/**"]`, then `tools/watchdogs/**`.
- **Doc-gap probe.** For a feature you just shipped, query its name with `project: docs`, `task: docs`; a top hit that is unrelated means the docs do not name it yet.

## Related

- `axle-guide-doc-writer` — what to do with a page found stale.
- `axle-guide-roadmap` — reading and closing the ledger entries a search surfaces.
- `axle-guide-bug-hunt` and `axle-guide-perf-hunt` — the sweeps that lean on this skill the hardest.
