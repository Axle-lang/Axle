# Writing a page

[`doc-integrity.md`](doc-integrity.md) holds what keeps this tree true: the
duty, the gate, the measurement. This page is the other half — what a page has
to be for the gate to have something worth keeping true. A page that passes
`axle_doccheck` and still misleads is the failure no check reaches, and it is
the common one.

**This page covers** what a page must be: its shape, how its text is laid
out, the question it answers, why it carries no history, why it carries the
why, how it is reached, and the two gates that constrain its form.

## The shape of a page

```markdown
# Title that names the question

**What.** One sentence on what it is. **Why.** The decision it records. **How.**
The mechanism, with its entry and exit.

## A section per sub-question

## Limits / Uncabled
```

The last section is a table of `Item | State | Where it would plug in`: what
the page's subject cannot do or does not enforce, and where the missing piece
would go. How the text between those two is laid out is
[*It reads without effort*](#it-reads-without-effort).

## It reads without effort

A page is read by somebody in the middle of a task. A wall of text makes them
hunt for the one sentence they came for, and a rule buried in the seventh line
of a paragraph is a rule nobody applies.

| Rule | How |
|---|---|
| One idea per paragraph | Three sentences at most, about five lines. A blank line between two paragraphs, always |
| The rule first | Open a section with the sentence that answers its question. The detail and the reason follow |
| Anything enumerable is a table | Cases, variants, fields, codes, "X does this, Y does that": one row each, never a sentence joined by semicolons |
| A procedure is a numbered list | One step per line, in the order it runs |
| Alternatives and conditions are a bullet list | One per line, when no order holds between them |
| A flow is a diagram | Drawn with box characters (`┌─┐ │ ├──► ▼`), never `+--+`, `|`, `v`, `-->`. An existing diagram is kept as drawn unless a fact in it is wrong |
| An example before the explanation | A few lines of code show the case faster than a sentence describes it |
| Identifiers in code spans | A type, a function, a file, a flag. Prose stays prose |
| The guard on its own line | `Guard:` followed by the sample or the test, not folded into the last sentence |

The sign of a paragraph to break up: it holds a contrast (*this, where that*),
a list of cases, and a mechanism, all at once. Those are a table, a second table
and a numbered list.

```markdown
**The rule.** One sentence.

| Case | What happens |
|---|---|
| ... | ... |

How it is checked:

1. First step.
2. Second step.

Guard: `tests/samples/...`.
```

Splitting never drops a fact. Before a rewritten page is committed, it is
compared with its previous version: the identifiers, headings, links and codes
the old one held are in the new one, or their removal is a correction with its
evidence.

## It answers a question, and is named for it

A page exists because somebody arrives with a question and would otherwise have
to read the source. Name it for that question, not for the module it sits
beside: `allocator-routing.md` names a decision, `alloc.md` would name a file.

One page, one subject. A title that needs an "and" is two pages, and the second
is the one nobody remembers to update.

## It says what is, never how it got there

A page is read as true of the tree in front of the reader, who cannot tell
whether a sentence was written last week or a year ago. `CONV-031` bans the
temporal marker in comments, and the ban is harder here: a comment has a
compiler reading beside it, a page does not. No "for now", no "no longer", no
"will be", no audit or sprint id. `git log` is the history; the page is the
design as it stands.

A design that is decided and not built is the exception, and it is marked
rather than narrated: a `> **STATUS** : SPEC ONLY` or `> **STATUS** : PARTIAL`
header, as the status convention in the tree's index defines. A page with no
marker describes production code.

## It carries the why, because that is the half the source cannot give back

The code says what happens. The page is opened by somebody who needs what was
*decided* and why — the alternative it was chosen over, and the failure that
alternative would have had. A page restating the code answers nothing, and once
it drifts it answers wrongly, with the reader's full confidence.

[`memory/runtime/allocator-routing.md`](../memory/runtime/allocator-routing.md)
is the shape to copy.

## It is linked, or it is invisible

A link has two forms, and which one is decided by where it lands.

| The target is | Write | Why |
|---|---|---|
| a page of the same tree (`docs/internal/` to `docs/internal/`) | relative: `../sema/tree.md` | navigation moves with the pages |
| anything in another tree: a source file, a crate README, a rule, a tool | from the repository root: `/crates/0-base/axle_hir/README.md` | a `..` chain counts the page's depth and breaks when the page moves |

`axle_doccheck` resolves both and refuses the chain that leaves its tree
(`climbing-link`).

A page reachable only by somebody who already knows its path is a page nobody
reads. A new page joins its area's row in the tree index in the same commit,
and a new area gains its row too — the mesh reading in `--full` reports what
nothing links to, which is how an orphan is found. Nothing fails on it, so
nothing finds it for you.

## Two gates shape its form

- A backticked span names a token, so it stays on one line. `axle_doccheck`
  closes an inline span only on the line that opened it
  (`crates/7-dev/axle_doccheck/src/corpus.rs`), so a long path wrapped across
  two lines is two fragments that name nothing, and its path or citation check
  never runs. `tools/watchdogs/check_no_split_backtick_in_doc.sh` holds the same
  rule for doc comments in `.axle` sources.
- A generated page says it is generated, and a gate holds the two in step:
  `axle_doccheck`'s `stale-inventory` check over each area's `tree.md`, the
  [sema one](../sema/tree.md) among them. A hand-edited inventory fails the
  check; `cargo run -p axle_doccheck -- --write` regenerates the blocks, so the
  edit belongs in the generator's registry
  (`crates/7-dev/axle_doccheck/src/checks/inventory.rs`).

Both are enumerated with the rest under
[`watchdogs.md`](watchdogs.md).

## Landing a page

1. Name it for its question and open with What / Why / How.
2. Lay it out to be read: short paragraphs, tables, lists, box-drawn
   diagrams ([*It reads without effort*](#it-reads-without-effort)).
3. Write only what is true of the tree now; mark an unbuilt design `STATUS`.
4. Link it from its area's row in the tree index, and link it from the pages
   that answer the neighbouring questions.
5. `git add` it, then run `cargo run -p axle_doccheck -- --full`: the run reads
   what git tracks, and `--full` reports the orphan and the unreachable page.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Orphan pages (nothing links to them) | Reported by `--full` only, never failing a run | A `tools/watchdogs/` gate on an empty `orphans` list |
| `> **STATUS** :` marker convention | Read by no gate; `tools/watchdogs/` has no script that checks it | A watchdog script that finds design-only pages with no marker, plus a fixture for each side |
| One subject per page, named for its question | Reviewer judgement only | `reviewer` agent on each new page |
| Layout: paragraph length, tables, lists, box-drawn diagrams | Reviewer judgement only | an `axle_doccheck` check on paragraph length and on `+--` / `-->` inside a fenced block |

## See also

- [`doc-integrity.md`](doc-integrity.md) — the duty, the checks and what
  each decides, the exception file, the mesh and coverage readings.
- [`../README.md`](../README.md) — the tree index, its reading order, and the
  status convention.
- [`introspection.md`](introspection.md) — when the honest page is a way to ask
  the compiler rather than a table restating its current behaviour.
