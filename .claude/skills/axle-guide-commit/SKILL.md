---
name: axle-guide-commit
description: "Task-shaped entry into turning a branch into readable history — writing the commit plan before the first commit, splitting by subject and testing a split by the revert, the branch order (behaviour, proof, documents, process, changelog last), verifying each commit compiles alone with a rebase --exec rather than trusting the tip, the imperative subject and the body that carries the mechanism and the guard, the Co-Authored-By trailer and the git commit -F - form that loses it, reading an exit code on the command rather than on the pipeline that filtered it, rebuilding a branch with reset --soft when the commits are wrong in shape, and what a commit never does to a pushed tree. Load before committing anything, when a branch needs un-committing or re-splitting, or when a review asked for a commit plan."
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
