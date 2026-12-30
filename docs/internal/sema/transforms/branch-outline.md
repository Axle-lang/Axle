# `branch_outline` — keep a small function small

**What.** `branch_outline` moves the heavy branch of a small function into a
function of its own.

**Why.** Every caller then carries the cheap part, and the heavy part is paid for
once.

**How to read it.** The candidate filter, the region that may leave, then the move.

**Where.** The pass lives in `crates/2-sema/axle_sema_passes/src/hir_passes/branch_outline/`:

| File | Role |
|---|---|
| `mod.rs` | the module contract and the candidate filter |
| `pass.rs` | the driver loop |
| `region.rs` | which region may leave: `Region::first_of` |
| `extract.rs` | the move: `Region::split_out` |

What a region reads, writes and declares is asked of the shared
`hir_passes/outlining/scan.rs`. Its captures cross the call by `outlining/capture.rs`.

**When it runs.** It is the `branch_outline` row of
`hir_passes/transforms_schedule/post_check.rs`: right after `dce`, which it
`requires`, and before the loop-shaping rows. Its tier is `Optimise`, its toggle
`branch_outline`, and it keeps the body stamps.

## The shape it answers

```axle
pub fn reserve(mut self, count : i32) : void {
    let needed : i32 = self.length + count;
    if (needed <= self.bytes.length) {
        return;
    }
    var grown : u8[] = new u8[needed * 2];
    for (i of 0..self.length) { grown[i] = self.bytes[i]; }
    self.bytes = grown;
}
```

`reserve` is small enough for the `Always` tier, so every caller that inlines it
carries the allocation, the copy loop and the release of the old buffer. Most
callers take the fast path, which returns at once, so the heavy code is paid for
on every call site for a path taken only a handful of times per run.

After the split, `reserve` keeps the addition, the test and a call. The heavy
half becomes `reserve$tail`, which is emitted once and kept out of line:

```text
before                               after
reserve:                             reserve:
  needed = length + count              needed = length + count
  if needed <= cap: return             if needed <= cap: return
  grown = malloc(needed * 2)           reserve$tail(self, count, needed)   ── call
  copy loop                            ◀── the tail is a separate noinline function
  self.bytes = grown                   reserve$tail:  grown = malloc(...); copy; swap
```

## Candidates

A body is a candidate when `inline_decision` would fold it. That means it is no larger
than `limits::INLINE_HINT_STMT_THRESHOLD` statements, or it folds into every caller
(`InlineRequest::folds_into_every_caller`): declared `@inline(always)`, or a copy the
compiler demanded.

The frame of a candidate must also be one that a call can reproduce. So a candidate is:

- not native;
- not a machine, and not a machine frame;
- not a generic template or a carried body;
- not arena-scoped, because folding and splitting both move arena scopes;
- not a body that may throw, because the new call would need an unwind poll the caller
  does not have.

A body that was already split out is never split again. Bodies that `inline_decision`
keeps out of line (a cold heat, or `@inline(never)`) are skipped for the same reason.
Splitting them would move no cost off a caller that folds them.

Those three verdicts (`is_template_body`, `uses_arena`, `may_throw()`, the error mask's
answer) are official stamps of `run_analyses`, which runs after this pass. The pass computes them on entry from the same analyses (`template_body`,
`arena_usage`, `may_throw`), as `licm` does for `may_throw`, through
`hir_analyses::effects::body_stamps`.

The pass stays `Optimise`, declares no inter-phase `requires`, and does not depend on
which earlier transform computed them. The final stamps supersede the entry ones for
every later reader.

The pass also records them as current (`AnalysesRun::body_stamps`), and its row keeps
them. So a reader after it does not derive them again.

That holds after a split because of the candidate gate. What leaves is a piece
of a body that uses no arena, raises nothing and is no template.

So the new function carries exactly the default stamps, and the caller lost only
code. A `branch_outline` test holds the stamps it leaves to a fresh derivation
over a program that splits.

## The region

Two forms are admitted, and the first one that is admitted wins, in statement
order:

- the **tail**: every top-level statement after an `if (c) { return; }` guard, in a
  function that returns nothing. The guard's other side is the rest of the body;
- the **block of an `if`** at the top level: its `then` block, or a terminal `else`
  block.

Either form ends with its block's parked `result`. The region moves that result as
the statement it was written as, because nothing reads its value.

A region leaves only when it **allocates**: `NewArray`, `HeapAlloc`,
`SharedAlloc`, `StackAlloc`, array literals and repeats, or an array
concatenation (a string concatenation does not count). The pass makes no guess
about which branch is cold. An allocation is the path taken when the fast one
did not fit, and next to a `malloc` a call costs nothing either way.

A loop alone does not qualify. It is often the function's whole work (a heap's
sift, a probe), and a loop moved into another function loses every fact the
caller had established about its values. The bounds checks that were elided on
those facts would stay behind in the caller.

The region is **refused** (`RunRefusal` names the scan's
reasons), and the body is left as written, when it:

- leaves early or unwinds: `return`, `throw`, a `try`, `defer`, a monitor, a
  `super` call, or a nested item;
- captures the frame or suspends: a lambda, a closure, an environment read, an
  arena allocation, `spawn` / `await` and the coroutine constructs, or a binding
  introduced by a `match` pattern;
- calls anything that may throw, or a constructor that runs a body;
- reads a caller local that owns something, writes a caller local (read back or
  not: a capture reaches `$tail` by value, so the write would land in the
  callee's copy; `Region::admit` closes over `read_locals` ∪ `written_locals`),
  or takes the address of a local, a parameter or the receiver (the binding itself,
  a field of it or an element of it);
- writes a parameter, or reads an owned parameter that owns something;
- reads a receiver that is not passed by pointer;
- holds a cleanup statement that names a local it does not declare.

Every refusal costs the fold and never a behaviour.

A buffer only the frame reaches lives in the frame's arena, so a function that
holds one is no candidate and its region stays
(`test_branch_outline_region_allocating_a_frame_confined_buffer_stays`).

## The move

The scan (`outlining::scan::Scan`) and the capture table
(`outlining::capture`: `Captured::bind`, `call`, `CaptureMap`) are the one
classifier of what a run touches and the one rule for how a capture is passed.

The scan counts every store as a write to its root binding: an assignment, a
store through a field or an element, and a bulk array statement
(`ArrayFill`, `ArrayCopy`, `ArrayMove`) into its destination. A region that
writes an outer binding it would receive by value refuses. Handing out the
address of a place rooted at a local or a parameter (`&x`, `&x.f`, `&a[i]`) is
the same refusal: a later store through it would land in the callee's copy.

An argument granted `mut` or `own` is a write too (`Scan::record_granted_arguments`):
the callee stores through that parameter, and the store lands in whatever the
caller passed. A callee whose parameters cannot be paired with the arguments is
read as writing every one of them.

The new function is a `Free` function named `naming::outlined_tail(parent)`, which
is `<parent>$tail`. A `$` cannot occur in a source identifier, so the name never
collides with user code.

Its parameters are the region's captures, in a fixed order:

1. the receiver, if the region reads `self`. It is a copy of the caller's
   receiver parameter, declared as the receiver by copying the caller's
   `self_abi`, so `HirFunction::receiver_param` names it. A `Param` naming the
   caller's receiver is the same capture as `self`;
2. the caller parameters the region reads, as copies;
3. the caller locals the region reads, by value and borrowed.

Every read of a capture is rewritten to the parameter it became. The locals the
region declares **move** to the new function's table with their `LocalId`s. The
caller keeps the rest, and a table with holes is legal. Node ids do not change:
every node moves and none is copied. The call that replaces the region takes fresh
ids from the program's allocator.

The pass runs after ownership, `drop_insertion` and the verifiers, so the region's
cleanups are already inside it, and nothing downstream plans them again. The new
function carries `split_from = Some(parent)`. `inline_decision` reads that field and
answers `InlineHint::Never`, which becomes `noinline` in the IR (see
[`../analyses/tail-call-inline.md`](../analyses/tail-call-inline.md)).

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A loop that allocates nothing | Stays: the facts established about its values would be left behind | `Region::admit`, the `heavy` test |
| One region per function and run | The first admitted region only | `pass.rs`, `Region::first_of` |
| A region writing a caller local or a parameter | Refused: a capture is passed by value | `outlining::capture`, which would need a by-pointer capture |
| A body that may throw, or uses an arena | Not a candidate | `is_candidate` in `pass.rs` |

## See also

- [`../analyses/tail-call-inline.md`](../analyses/tail-call-inline.md) — how the split tail is kept out of line.
- [`structural.md`](structural.md) — the neighbouring body rewrites.

## Guards

- `branch_outline/tests.rs` — the growth tail leaves `reserve`: the caller no
  longer allocates, it calls `reserve$tail`, and the new function allocates and is
  `Never`. The same file checks that the tail declares its receiver
  (`test_branch_outline_tail_declares_its_receiver`). It also checks that the
  following regions stay where they are: a region that writes an outer local
  (`test_branch_outline_region_writing_an_outer_local_stays`), a region that
  writes one it never reads back and its splitting control
  (`test_branch_outline_region_writing_an_outer_local_it_never_reads_stays`), a
  region that reads an owning outer local
  (`test_branch_outline_region_reading_an_owning_outer_local_stays`),
  a light region or one that returns early (`test_branch_outline_light_or_returning_region_stays`),
  and a loop that allocates nothing (`test_branch_outline_loop_without_allocation_stays`).
  The same file also covers the `then` and `else` blocks
  (`test_branch_outline_then_block_takes_receiver_and_earlier_local`,
  `test_branch_outline_else_block_that_allocates_leaves_its_caller`), a written
  field or parameter, a nested return, a body past the hint size, a second run
  that splits nothing more, and the stamps after a split
  (`test_branch_outline_stamps_after_a_split_match_a_fresh_derivation`).
  Two more tests keep a throwing callee and a generic template body in place with
  `licm` disabled (`test_branch_outline_throwing_callee_stays_without_licm`,
  `test_branch_outline_generic_template_body_stays_without_licm`).
- `tests/samples/compile_pass/functions/outlined_tail_writes_through_self.axle` —
  a split tail that writes through the receiver and reads a caller local. The
  sample calls `put` a thousand times, so the tail runs at every growth, and
  `main` returns non-zero if any byte written before a growth is lost.
- `tests/samples/compile_pass/functions/outlined_branch_written_outer_local_kept.axle`
  — the growth branch writes a caller local it never reads, and `main` reads that
  local after the branch. A split that captured the local by value would return
  zero; the sample expects the written value.

- `crates/6-tools/axle_cli/tests/integration/branch_outline_ir.rs` — at `-O3` the
  tail is its own `noinline` function, and it is the only function that allocates a
  buffer of a run-time size.
