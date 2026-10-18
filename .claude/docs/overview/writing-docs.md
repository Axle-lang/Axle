# Writing a page

[`doc-integrity.md`](doc-integrity.md) holds what keeps this tree true: the
duty, the gate, the measurement. This page is the other half — what a page has
to be for the gate to have something worth keeping true. A page that passes
`axle_doccheck` and still misleads is the failure no check reaches, and it is
the common one.

## The shape of a page

```markdown
# Title that names the question

**What.** One sentence on what it is. **Why.** The decision it records. **How.**
The mechanism, with its entry and exit.

## A section per sub-question
```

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
rather than narrated — the status convention in the tree's index says how.

## It carries the why, because that is the half the source cannot give back

The code says what happens. The page is opened by somebody who needs what was
*decided* and why — the alternative it was chosen over, and the failure that
alternative would have had. A page restating the code answers nothing, and once
it drifts it answers wrongly, with the reader's full confidence.

[`memory/runtime/allocator-routing.md`](../memory/runtime/allocator-routing.md)
is the shape to copy.

## It is linked, or it is invisible

A page reachable only by somebody who already knows its path is a page nobody
reads. A new page joins its area's row in the tree index in the same commit,
and a new area gains its row too — the mesh reading in `--full` reports what
nothing links to, which is how an orphan is found. Nothing fails on it, so
nothing finds it for you.

## Two gates shape its form

- A backticked span names a token, so it never spans a line break:
  `tools/watchdogs/check_no_split_backtick_in_doc.sh`. Wrapping a long path
  across two lines turns a claim into two fragments that name nothing.
- A generated page says it is generated, and a gate holds the two in step:
  `axle_doccheck` over each area's `tree.md`, the
  [sema one](../sema/tree.md) among them. A hand-edited inventory is
  regenerated away by the next run, so the edit belongs in the generator.

Both are enumerated with the rest under
[`watchdogs.md`](watchdogs.md).

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Orphan pages (nothing links to them) | Reported by `--full` only, never failing a run | A `tools/watchdogs/` gate on an empty `orphans` list |
| `> **STATUS** :` marker convention | Read by no gate; `tools/watchdogs/` has no script that checks it | A watchdog script that finds design-only pages with no marker, plus a fixture for each side |
| One subject per page, named for its question | Reviewer judgement only | `reviewer` agent on each new page |

## See also

- [`doc-integrity.md`](doc-integrity.md) — the duty, the checks and what
  each decides, the exception file, the mesh and coverage readings.
- [`../README.md`](../README.md) — the tree index, its reading order, and the
  status convention.
- [`introspection.md`](introspection.md) — when the honest page is a way to ask
  the compiler rather than a table restating its current behaviour.
