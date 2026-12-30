# ownership-delivery — how `fix/perf-and-leaks` reaches `main`

Companion of [`ownership.md`](ownership.md). The branch starts at `068a26272b` and holds
about 400 commits, a third of them `fixup!`. A copy older than the last fixups is on GitHub, with no pull request.

---

## 1. The order

```text
 last fix of Lot 7
   │
   ▼
 replay every probe, compare the IR of the corpus
   │
   ▼
 read every commit message, a fixup under the commit it repairs, keep its Fixes / Refs
   │
   ▼
 cut the whole diff again, one commit per issue, each compiles alone
   │
   ▼
 five merge requests, each based on the one before     push only when asked
   │
   ▼
 the changelog, last commit of the last one
```

- Before each rewrite: a `refs/backup/…`. After it: `git diff --quiet <old> <new>`.
- Never replay the original commits: the final diff is what is cut. An autosquash conflicts
  from the eighth commit on and brings nothing the cut needs.
- The typed ids and the large refactors come first, rebuilt on the base code; the fixes are
  replayed on top of them.
- One commit per issue. Issues whose changes overlap share a commit, which cites them all.
- No `Fixes` or `Refs` is lost: the list before and after is compared by a script.
- Rewrites run in a worktree, never in the main tree, and the branch moves with
  `git update-ref <branch> <new> <old>`.

## 2. The merge requests

| # | Content | How to review it |
|---|---|---|
| 1 | Isolated fixes: runtime, stdlib, codegen, performance | fast, one fix at a time |
| 2 | Moves and renames: HIR methods, typed ids, lints, docs | the IR of the corpus must be identical before and after |
| 3 | The engine: provenance, take/lend/look, journal, final verifier | **in detail**, page `ownership-engine.md` first |
| 4 | Leaks and double frees, in small groups of issues | issue by issue, with its sample |
| 5 | New refusals (Breaking) | the messages, the `compile_fail` samples, the changelog |

Lots 8 and 9 follow in their own merge requests.

## 3. Messages to repair while cutting

| Commit | Do |
|---|---|
| `3eff64e7dc` | also `Fixes #650` |
| `7676b54b0f` | also `Fixes #651`, after checking it does |
| `bd8d510f1b` | `Refs #416` |
| `669ba5103e` | reword the text about #554 |
| `204d2125b9` | check the text about #228 |
| #682, #686 | both balanced today and cited nowhere. Their samples run at each step of the cut: the commit that turns one green carries its `Fixes` |
| #650, #651 | samples wanted: a temporary inside a struct literal; `E::from` inside a method of `E` |
| #725 | the double free is gone since `ccb9659b9c`: `Refs #725` there. The array the field held before is still not released, so the issue stays open |
| #672 | its own criteria are met: `Fixes #672` with the leftovers in a new issue, or `Refs` |

Which commit settles which issue: `git log 068a26272b..HEAD --format='%h %s%n%b' | grep -E 'Fixes|Refs|^[0-9a-f]{10}'`.

## 4. Changelog

The entries are in [`CHANGELOG.md`](/CHANGELOG.md), under Unreleased.

## 5. Cleaning up afterwards

Look first, ask before deleting anything unknown.

| Ours | Not ours |
|---|---|
| `target/work` (worktree `floors` included), `.git/idx-test`, `refs/prep/*`, the `refs/backup/*` of this work, the prunable scratch worktrees | `.claude/worktrees/agent-*`, the stashes, other backup refs, `scratchpad_*.txt`, `v0.*-discord.md`, `tests/programs/*` |

## 6. What the last review leaves for a later request

Each is a clean-up with no known wrong program. None blocks the delivery.

| Where | What |
|---|---|
| `hir_checks/ownership/{launch_borrow,receiver_move}.rs` | places keyed by a rendered `String`; the other walks have a typed place |
| the four walks over `PlaceAliases` | each writes its own "a `let` or a store rebinds the name" |
| `closeable_check/flow.rs` and `flow/expressions.rs` | the branch of an `if` and of a ternary are walked twice |
| `final_exit/effects/statements.rs` | the statement kinds are listed in two exhaustive matches |
| `stdlib_class/instantiate/element_{ownership,reclaim}.rs` | the store in a block's value position is rewritten twice |
| `HirFunction::nonneg_locals` | stamped, and read by the fingerprint alone |
| `axle_codegen_lowering/src/types/callable.rs` | a fixed array crosses by address on its type, not on sema's stamp |
| `axle_codegen_lowering/src/error/msg/builtin.rs` | four internal errors print a type with `{:?}` |
| `for_function.rs`, `string_array_release/disqualify.rs`, `thread_locality/seed.rs`, `field_plan.rs` | bodies still too long |
| `cfg/unwind.rs`, `unwind/still_owned.rs`, `joined_tasks/flow.rs` | "this node may raise" is asked in three places, two of them in a struct of the same name |
| `drop_insertion/bindings/`, `hir_builder/pre_passes/` | flat folders of thirty files or more, several subjects each |
| `drop_insertion/walk/` | `ExitRetention` and the reclaimable types belong in `program/`; `ledger/` and `walk/` import each other |
| `own_arg_temps/operands.rs` | `Turn` is filled from three vectors zipped together, and lives beside one operand |
| `hir_checks/ownership/flow/walk/expr.rs` | the dispatcher and the step of each kind share one file |
| the two climbs over "a function or a type" | each numbers its nodes its own way, one of them by adding to a function id |
| `length/field_len/candidates.rs` | the page of the module says the static type, the contract says the class that placed the field |
| `pre_passes/field_layouts.rs` and `type_def/class_inherit.rs` | both report a base with no layout (E0742) |
| `pre_passes/mod.rs` | a function named before a type of the same name is accepted; the other order is E0003 |
| stdlib handles in codegen | three predicates ask whether a class is one, over two sets, and codegen reads it from the type |
