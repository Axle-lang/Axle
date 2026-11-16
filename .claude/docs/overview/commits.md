# Commits

**What it is.** The discipline for turning a branch into commits. **Why it matters.** A history that mixes subjects cannot be bisected or reverted. **How to use it.** Write the plan first, then check each commit on its own.

**This page covers** how a branch becomes a history somebody can read, bisect
and revert, in the order a session meets it:

| Step | Section |
|---|---|
| 1. Decide the commits | The plan comes first; One subject per commit |
| 2. Order them | Order: the code, then the docs, then the tooling |
| 3. Prove each one | Each commit compiles alone |
| 4. Word it | The message |
| 5. Repair | What a commit never does; Rebuilding a branch that got it wrong |

The rules are not stylistic: each one is the answer to a branch that had to be
rebuilt because a commit mixed two subjects, or because the commit that broke
the build was not the commit that was blamed for it.

## The plan comes first

A commit plan is written **before** the first `git commit`, as a list of
`theme → paths → message`. It is what turns "commit the work" into a sequence of
decisions taken while the tree is still editable.

A plan produced after the fact is a description, not a plan: the only two ways
left are a commit that mixes everything, or a rebuild. The plan is cheap (one
list), and its absence is what forces the rebuild.

A plan for a three-part branch reads like this:

```text
1. sema: stamp the field           -> crates/2-sema/...  -> "fix(sema): stamp X"
2. sample: lock the behaviour      -> tests/samples/...  -> "test(samples): X"
3. docs: move the area page        -> .claude/docs/...   -> "docs(sema): X"
```

## One subject per commit

A commit answers one question. "Add the analysis pass" and "fix the derived fact
that the pass exposed" are two commits even when the second is what made the
first work — the second is a `fix` on the first, and the history says so.

The test is the revert: *if this commit is reverted alone, what stops working?*
Two unrelated answers means two commits. A commit that reverts to "the compiler
no longer builds" is a commit that has absorbed its neighbour.

**Size is a symptom, not the rule.** A four-hundred-line commit adding one pass
is fine; a forty-line commit touching sema, codegen and a sample is not.

## Order: the code, then the docs, then the tooling

Within a branch, contract first, consequences after:

1. the behaviour — sema, codegen, runtime, stdlib;
2. the proof — samples, invariants, gates with their fixtures;
3. the documents — `.claude/docs/`, `docs/`, the per-crate READMEs;
4. the process — a skill, a hook, a watchdog, a ledger entry;
5. the changelog and the version bump, **last**, so the entry describes the
   branch as merged and not as it looked mid-way.

A doc commit last is not a doc commit late: `CONV-035` still binds each behaviour
change to its page in the **same commit**. What is deferred is the branch-level
account — the CHANGELOG entry, the version badge — which cannot be written
truthfully until the branch has stopped moving.

## Each commit compiles alone

A series is verified **commit by commit**, not at its tip. A green `HEAD` says
nothing about `HEAD~3`, and a series whose middle fails the build is a series
that cannot be bisected — the reason a fix is hard to find later is that the
commit blamed for it never built.

```bash
git rebase --exec 'cargo check --workspace' main
```

The failure mode is a change that exists only in aggregate: an `extern crate`
introduced in the last commit, a symbol renamed in the third and first used in
the first. Neither is visible at the tip, and both are visible here.

## The message

Subject in the imperative, scoped by area: `fix(codegen): the index guard reads
the stamped signedness`. The body carries the **mechanism** and the **guard** —
what was wrong, what changed, and what now stops it coming back. A measured
figure belongs here, where the commit dates it, and not in a comment.

A body that arrives through a pipe can lose its last line, and the line most
often lost is the trailer:

```bash
git commit -F - <<'MSG'
subject

body
MSG
```

The working convention is that every commit ends with the `Co-Authored-By:`
trailer that names the author of the change. After committing,
`git log -1 --format='%(trailers)'` shows whether it was kept.

The trailer is not written down in `CONTRIBUTING.md` and no hook checks it; see
the Limits table below.

## What a commit never does

- **Amend or force-push a commit that has been pushed.** A rewritten published
  commit is somebody else's broken base.
- **Commit a tree that was not verified.** "The tests passed earlier" is a claim
  about a different tree; the suite runs on what is staged.
- **Report the exit code of the pipeline instead of the command.** `cargo test |
  grep something` returns the status of `grep`. The verified form redirects and
  reads `$?` on its own line:

  ```bash
  cargo test --workspace > "$LOG" 2>&1; echo "exit=$?"
  ```

- **Carry a ledger entry as a correction.** Deleting an entry is what fixing it
  looks like; rewriting it around "what stays open" is a commit that claims a
  closure it did not make.

## Rebuilding a branch that got it wrong

When the commits are wrong in shape rather than content, the tree is not redone —
the history is:

```bash
git reset --soft main          # every change staged, nothing lost
git restore --staged .         # back to an unstaged working tree
```

Then the plan is written, and the commits are made from it. This is a normal
repair, not a failure: it is cheaper than reading a history nobody can revert.

## See also

- [`../../../CONTRIBUTING.md`](../../../CONTRIBUTING.md) — prerequisites and the definition of done
- [`../../rules/CONVENTIONS.md`](../../rules/CONVENTIONS.md) — `CONV-035`, the doc duty of a change
- [`watchdogs.md`](watchdogs.md) — the gates a commit must leave green
- [`../../skills/axle-guide-commit/SKILL.md`](../../skills/axle-guide-commit/SKILL.md) — the same procedure as a task-shaped entry

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| One subject per commit, plan before commit | Reviewer judgement only | `counter-review` agent on the staged series |
| Each commit compiles alone | Not run by any gate; a manual `git rebase --exec` | A CI job running `cargo check` per commit of a PR |
| `Co-Authored-By` trailer | Repository convention, not enforced | A `commit-msg` hook under `tools/hooks/` |
| Imperative, area-scoped subject | Reviewer judgement only | A `commit-msg` hook checking the subject pattern |
