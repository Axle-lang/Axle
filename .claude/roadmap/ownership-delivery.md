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

## 4. Changelog draft

The changelog holds no line of this branch yet. Write what a user receives, never a mechanism.

### Breaking

| Now refused | Code | Write instead |
|---|---|---|
| Redeclaring an inherited field with another type | E0003 | rename the field |
| A `const` whose left shift leaves its type (`1 << 31` as `i32`) | #681 | `-1 << 31`, or `u32` |
| `void` as the type of a parameter, field, variable, element, alias; `void \| null` | #28 | remove it |
| `new` on an enum or a trait | E0741, #680 | the enum's variant, a class |
| A variable given to `super(…)` and used after | E0501, #696 | give it last, or a copy |
| A variable given and lent in one call, `new Pair(own a, a)` included | E0501, #698 | read before the call |
| A name read out of an object given away with `own` | E0501, #700 | read what you need first |
| An array used after a function put it in a struct, an enum or a tuple | E0501, #721 | |
| A stored value read after its owner took it | E0502 | |
| A struct that holds a tuple, or a `T[N]`, of objects, texts or handles, passed without `own` or `copy` | E0794 | say which |
| `Shared<T>[N] \| null`, `Trait[N] \| null` | E0001, #661 | |
| #666: a `mut` tuple or fixed array now writes the caller | E0792, E0793 | |
| A borrowed object stored inside a struct or tuple literal | E0513, #668 | |
| An object an accessor returns, stored or given away; `n.next = self.head()` before `self.head` is replaced too, as the direct read already was | E0513, #723 | store a new object |
| A borrowed object put in a local array, then given away from its slot | E0513, #735 | a copy, or a new object |
| A slot of a borrowed object's array given to an `own` parameter: `eat(own s.cards[0])` | E0504, #736 | declare the parameter `own`, or give a copy |
| A `T[]`, enum, function or task variable read before it is assigned | E0010, #678 | give it a value |
| `*b = new Box()`, which wrote an address over the fields of the object | E0001 | `b = new Box()` |
| `let b = *p`, with `p : Shared<Box>` | E0513, #720 | `let b = p` |

### Fixed — programs that crashed, read freed memory or freed twice

#1 #22 #23 #32 #565 #587 #592 #624 #648 #649 #656 #657 #658 #660 #664 #665 #668 #696
#698 #699 #700 #701 #702 #703 #707 #721 #723 #724 #725 #735 #736 #737; a loop that copies an array of
`Shared` (#622); a string kept in a returned struct (#644); a value handed back by a
method or picked by a choice, then stored in a longer-lived place; a value read out of an
object that is replaced later; an enum returned with one object in two payloads; an object
stored by a choice at each turn of a loop; a string put in `[...a, s]` or `a + b`.

### Fixed — values never released

#225 #316 #557 #558 #562 #566 #570 #576 (part) #586 (part)
#599 #600 #602 #604 #605 #606 #607 #612 #625 #628 #637 #645 #647 #650 #653 #662 #663 (part)
#667 #670 #671 #672 #674 #677 #682 #683 #686 #695 #697 #706 #708
#709 #711 #712 #713 #714 #715 #717 #718 #719 #722; the objects of a fixed array literal;
the object a choice did not take; an object held through its base class runs its own
`drop()`; a task that returns by several paths; a variable that starts at `null`.

### Fixed — valid programs refused, or stopped by an internal error

#59 #70 #491 #504 #542 #555 #556 #571 #573 #593 #632 #646 #651 #673
#675 #676 #679 #685 #703 #704 #716; `read(*p)` with `p : Shared<Box>` (#720); an inherited
method called through a `Shared<T>`.

### Fixed — wrong results

#554 (`1 << n` at 64 bits), #710 (a loop left from a `match` arm at `-O 2`), `continue`
inside a `match` arm of a `for` that hung in 0.25.0, #669 (a fixed array given another one
kept no bounds check), an enum tag in the upper half of `u64`, #228, #241, #317, parts of
#66 and #68. A TLS cut read is a failure; the `io` readers throw `IOException`.

### No line

Id and position types, the final verifier, and defects the branch made and repaired:
the uninitialised variable, a masked E0010, the arena double free of an inline `catch`, the
trait-slot leak, "decided twice", the returned `match` over a released slot. #659: 0.25.0
was right.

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
