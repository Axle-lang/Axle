---
name: axle-guide-commit
description: "Turning a branch into readable history on Axle — write the commit plan before the first commit, split by subject and test the split by the revert, order the branch (behaviour, proof, documents, process, changelog last), verify each commit compiles alone with `git rebase --exec`, write the imperative subject and a body carrying mechanism and guard, keep the Co-Authored-By trailer (`git commit -F -`), read exit codes on the command rather than the pipeline, and rebuild a branch with `reset --soft` when its shape is wrong. Use before committing, when a branch needs un-committing or re-splitting, or when a review asks for a commit plan."
---

# Axle — turning a branch into readable history

A commit is a claim that a tree was in one state for one reason. Everything
below exists because a commit that could not be reverted alone, or that never
compiled, cost somebody the time to find that out.

## The doctrine

- @.claude/docs/overview/commits.md — the whole of it: the plan before the first
  commit, one subject per commit and the revert as the test, the branch order
  with the changelog last, `git rebase --exec` to prove each commit compiles
  alone, the message shape, the trailer, and the two repairs (`reset --soft`, the
  verification that reads `$?` on the command).

## What a commit is the last step of

- @.claude/skills/axle-guide-tests/SKILL.md — the definition of done: which suite
  holds which contract, and what "green" is allowed to mean.
- @.claude/skills/axle-guide-docs/SKILL.md — the documentation duty of the same
  change, and the ledger's three verbs.
- @.claude/rules/CONVENTIONS.md — `CONV-035`: a behaviour change updates its area
  page **in the same commit**, which is what makes "documents last" a statement
  about the branch and not a licence to defer a page.
- @CONTRIBUTING.md — the prerequisites and the gate list a commit must leave
  green, including that a gate a change stops satisfying is a red commit.

## The branch-level account, written last

- @CLAUDE.md — §5: the version bump in the root manifest lands with the
  `CHANGELOG.md` entry **and** the version badge in `README.md`, and nothing
  derives that badge from the manifest. Also the ledger rule: fixing an entry
  **deletes** it, and a rewritten entry is not a fix.
- @.claude/roadmap/README.md — what an entry must carry, and the stable `§N.M` id
  table to check before writing one.

The changelog is the one document that cannot be written mid-branch: it
describes what a user receives, and a branch that is still moving has not decided
that yet. Everything it depends on has already landed by then.
