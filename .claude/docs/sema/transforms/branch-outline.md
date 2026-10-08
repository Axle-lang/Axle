# `branch_outline` — keep a small function small

**Where**: `crates/2-sema/axle_sema/src/hir_passes/branch_outline/` — `mod.rs`
(the driver and the candidate filter), `region.rs` (which region may leave,
and what it captures), `extract.rs` (the move). Post-check, row after `dce`.
Tier `Optimise`.

## The shape it answers

```axle
pub fn reserve(mut self, count : i32) : void {
    let needed : i32 = self.length + count;
    if (needed <= self.bytes.length) {
        return;
    }
    let grown : u8[] = malloc<u8>(needed * 2);
    for (i of 0..self.length) { grown[i] = self.bytes[i]; }
    self.bytes = grown;
}
```

`reserve` is small enough for the `Always` tier, so every writer that calls it
carries the allocation, the copy loop and the release of the old buffer — a
function writing through many such calls holds as many copies, most of its
code, for a path taken a handful of times per run. Split, `reserve` keeps the addition,
the test and a call; the heavy half becomes `reserve$tail`, emitted once and
never folded back.

## Candidates

A body `inline_decision` would fold — no larger than
`limits::INLINE_HINT_STMT_THRESHOLD` statements, or declared `@inline(always)` — and whose frame a call can
reproduce: not native, not async (nor an async frame), not a generic template or
a carried body, not arena-scoped (folding and splitting both move arena scopes),
not a body that may throw (the new call would need an unwind poll the caller
does not have). A body already split out is never split again.

Those three verdicts (`is_template_body`, `uses_arena`, `may_throw`) are official
stamps of `run_analyses`, which runs after this pass. The pass computes them
itself on entry, from the same analyses (`template_body`, `arena_usage`,
`may_throw`), as `licm` does for `may_throw`: it stays `Optimise`, declares no
inter-phase `requires`, and does not depend on which earlier transform happened
to have computed them. The final stamps supersede the entry ones for every
later reader.

## The region

Two forms, the first admitted one wins, in statement order:

- the **tail** — every top-level statement after an `if (c) { return; }` guard,
  in a function returning nothing;
- the **block of an `if`** statement at the top level — its `then` block, or a
  terminal `else` block.

Either one ends with its block's parked `result` — sema parks the last
statement written there — and the region moves it as the statement it was
written as, since nothing reads its value.

A region leaves only when it **allocates** (`MallocArray`, `HeapAlloc`,
`SharedAlloc`, `StackAlloc`, array literals and repeats, a concatenation). No
guess about which branch is cold is made: an allocation is the path taken when
the fast one did not fit, and next to a `malloc` a call costs nothing either
way. A loop alone does not qualify. It is as often the function's whole work —
a heap's sift, a probe — and a loop moved into another function loses every
fact the caller had established about its values: the relational and
interprocedural proofs its bounds checks were elided on stay behind in the
caller.

It is **refused**, and the body left as written, when it:

- leaves early or unwinds — `return`, `throw`, a `try`, `defer`, a monitor, a
  `super` call, a nested item;
- captures the frame or suspends — a lambda, a closure, an environment read, an
  arena allocation, `spawn` / `await` and the coroutine constructs — or binds
  through a `match` pattern the scan cannot see declared;
- calls anything that may throw, or a constructor that runs a body;
- reads a caller local that owns something, writes a caller local, or takes the
  address of a local, a parameter or the receiver;
- writes a parameter, or reads an owned parameter that owns something;
- reads a receiver that is not passed by pointer;
- holds a cleanup statement naming a local it does not declare.

Every refusal costs the fold, never a behaviour.

## The move

The new function is a `Free` function named `naming::outlined_tail(parent)`
(`<parent>$tail` — `$` cannot occur in a source identifier). Its parameters are
the region's captures in a fixed order: the receiver (a copy of the caller's
receiver parameter, declared as the receiver by copying the caller's
`self_abi`, so `HirFunction::receiver_param` names it and every pass that reads
the receiver's facts reads them here; a `Param` naming the caller's receiver is
the same capture as `self`), the caller parameters it reads (copies), the caller locals
it reads (by value, borrowed). Every read of a capture is rewritten to the
parameter it became. The locals the region declares **move** to the new
function's table with their `LocalId`s; the caller keeps the rest (a table with
holes is legal). Node ids are unchanged — every node moves, none is copied —
and the call replacing the region takes fresh ones from the program's
allocator.

The pass runs after ownership, `drop_insertion` and every verifier, so the
region's cleanups are already inside it and nothing downstream plans them
again. The function it creates carries `split_from = Some(parent)`, which
`inline_decision` reads to answer `InlineHint::Never` — `noinline` in the IR —
see [`../analyses/tail-call-inline.md`](../analyses/tail-call-inline.md).

## Guards

- `branch_outline/tests.rs` — the growth tail leaves `reserve`, allocates in
  the new function, which is `Never` and declares its receiver; a light tail, a
  tail holding a `return` and a branch that loops without allocating stay; with
  `licm` disabled a throwing callee and a generic template body still keep their
  region.
- `tests/samples/compile_pass/functions/outlined_tail_writes_through_self.axle`
  — a split tail writing through the receiver and reading a caller local,
  checked byte for byte across a thousand growths.
- `crates/6-tools/axle_cli/tests/integration/branch_outline_ir.rs` — at `-O3`
  the tail is its own `noinline` function and the only one allocating a
  run-time-sized buffer.
