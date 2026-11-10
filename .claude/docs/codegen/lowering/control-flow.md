# Control flow lowering

**What.** How `if`, `while`, `do`-`while`, `for`, `match`, `break`, `continue` and `return` become basic blocks and branches.

**Why.** Control flow is where a lowering most easily emits an unreachable or unterminated block. The shapes below use the kernel's typed regions so a missing edge is a compile error, not an invalid module.

**How.** `stmt/` owns the statement forms, `expr/control.rs` the value forms, and `expr/match_*` the pattern tests.

## `if` / `else`

```
%cond = <expr>
br i1 %cond, label %if.then, label %if.else  ; or %if.merge if no else

if.then:
  <stmts>
  br label %if.merge

if.else:                                       ; optional
  <stmts>
  br label %if.merge

if.merge:
  <continuation>
```

`stmt/if_stmt.rs` assembles neither shape itself. Which one is emitted is the
`else` arm's presence:

- a bare `if` is a one-armed kernel `CondGuard` (`GuardedEdge::WhenTrue`): the
  false edge branches straight to the merge, so no empty `if.else` block is
  appended;
- an `if` with an arm (`HirElseRef::Block` or `HirElseRef::ElseIf`) is a
  two-way `CondBranch`, the arm lowered after `otherwise`.

What stays in codegen is what the kernel has no view on:

- the branch-weight profile when sema stamped an arm cold (`ColdArm` →
  `attach_cold_arm`, which uses `branch_weights::attach_flipped` for an
  else-cold arm);
- `!unpredictable` when sema stamped the choice data-dependent
  (`BranchPredictability::Unpredictable` → `unpredictable_md::attach`). Both
  verdicts reach `lower_if` as one `IfHints`, read off the condition's node id
  in the dispatcher;
- `seal_merge`, which terminates the merge with `unreachable` when every arm
  returned. The merge is the site's own block, never shared with a sibling
  `if`, so that `unreachable` cannot cut a live edge.

Labels via `LL_IF_THEN` / `LL_IF_ELSE` / `LL_IF_MERGE` (see [`../types/labels.md`](../types/labels.md)).

## `while` / `do-while`

```
while:
  br label %while.header

while.header:
  %cond = <expr>
  br i1 %cond, label %while.body, label %while.exit

while.body:
  <stmts>
  br label %while.header

while.exit:
  <continuation>
```

`do-while` jumps initially to `do.body` instead of the header. Branch metadata `!llvm.loop` attached at the latch (`br label %header` at body end) — see [`loops.md`](loops.md).

## `for-of-range`

Lowering of `for (i of 0..N)` in `loops/range/`, which builds its own blocks around a header φ rather than riding `HirLoopBuilder`, and shares the loop-context and precheck infrastructure with `while`; the loop payload carries a sema-stamped `LoopUnrollDirective` ([`../../sema/analyses/lowering-stamps/loops-and-calls.md#loop_unroll`](../../sema/analyses/lowering-stamps/loops-and-calls.md#loop_unroll)) that codegen reads at the latch to attach `!llvm.loop.vectorize.enable` / `!llvm.loop.unroll.count` metadata.

## Value-position `if` / ternary / `??`

`expr/control.rs` lowers `cond ? a : b`, `if (cond) a else b` and
`lhs ?? rhs` through the kernel's `CondBranch` region: open it on the
condition, lower the `then` arm, `otherwise` into the `else` arm, then `seal`
with the result type. The region appends the blocks, emits the branch, reads
each arm's exit block off the builder rather than from the caller, and covers
all four live/dead shapes — including the branch that terminated early via
`return` / `throw` / `break`, and the "both arms terminated" fall-through.
What stays in `control.rs` is the HIR-informed then/else type-agreement
diagnostic.

**Branchless `??`.** `null_coalesce` (`expr/control.rs`) dispatches on
the sema-stamped `HirNullCoalesce.branchless` bit (set by
`hir_passes::numeric::peephole` when both arms are side-effect-free): when true it
lowers to a single `select` on `is_null(lhs)` — **no basic blocks, no
phi at all** (`null_coalesce_select`) — and only falls back to the
diamond above when the peephole could not prove the arms safe to
speculate.

## `match`

Two files, because a match is two questions. `expr/match_expr.rs` owns the
**site**: the arm chain, the result slot, the merge. `expr/match_pattern.rs`
owns the **test**: one function per pattern family behind a dispatcher that
stays a single arm per `HirPattern` variant, emitting no control flow of its
own except the or-pattern's — it answers a `Cond` and records the bindings the
pattern brought into scope, which the arm's exit unwinds. An or-pattern tests
each alternative in its own block through the kernel's `GuardChain`, so a later
alternative's dereferencing sub-pattern never runs after an earlier one matched;
the hit and miss paths rejoin behind one φ. (`expr/match_enum.rs` is the variant half of the
second.) A new pattern family lands as one arm and one helper, never as growth
in the dispatcher.

Supported patterns:
- Literals (int, char, bool, null)
- Enum variants (`E::A` tag dispatch) and payload destructuring
  (`E::Mixed(r, g, b)` — GEP the variant struct off the union storage and
  bind each field; see `expr/match_enum.rs`)
- Struct destructuring (`Point { x: 0 }`)
- String literals against a `string` scrutinee — `__stringEquals`, with the
  scrutinee's nullability stamped on the pattern by sema so the null guard is
  a fact codegen reads rather than one it infers
- Ranges (`lo..hi` / `lo..=hi`), compared in the scrutinee's own signedness
  ([`../optimization/const-div.md`](../optimization/const-div.md), section
  "Signedness of an integer operation"), or-patterns (`a | b`)
- Constant patterns (`ConstEq`): a pattern name that sema resolved to a
  `const` (local / param / global) — evaluated at the match site and
  compared with a single `icmp eq`, the same bound-evaluation path ranges use
- Wildcard (`_`), guards (`pat if cond`)

Enum `match` is checked for exhaustiveness in sema, so a fully-covered
`match` needs no `_` arm. Tuple patterns and float literal patterns do not
parse into a `Pattern` form at all, so neither reaches this lowering. See the
Limits / Uncabled section below.

**The arm chain.** Each arm is one test. A failed test falls to the next arm's
block, and the last failure reaches the no-match tail:

```
arm 0 test ──match──► arm 0 body ─────────┐  (stores the result slot)
   │ no                                   │
   ▼                                      ▼
arm 1 test ──match──► arm 1 body ───────► merge
   │ no
   ▼
no-match tail ──► axle_panic_msg (prints, aborts)
```

**The tail no arm matched** routes to `axle_panic_msg`, which prints and
aborts. The two alternatives both lose the program: falling through to the
merge loads whatever the uninitialised result slot held, and a bare
`unreachable` lowers to `ud2` at `-O0` and `undef` above it — neither tells the
user what went wrong.

## `narrowChecked<T>(x)` — a cast that is control flow

`expr/narrow_guard.rs`, split out of `expr/casts.rs` because it is the one
"cast" that is a *shape*: up to two compares, a cold block that calls and never
returns, and the narrowed value on the path that resumes.

Which of the two bounds can be missed is a question about the two **types** — a
`u32` source cannot fall below a `u8`'s zero, an `i64` source can miss both ends
of an `i8` — and the kernel's `guard_int_window` answers it from the two
`IntWindow`s. Each bound gets its own guard rather than one `or` of two
compares: the abort block is cold and `unreachable`-terminated, so two of them
cost two branches on a path no correct execution takes, and each names in the IR
which bound was missed.

The compares run in the **source's** width, against the target's bounds widened
into it, under the source's signedness: a negative `i32` must read as below a
`u8`'s zero, which an unsigned compare would read as a very large value instead.
That case is the whole reason the intrinsic exists.

What stays on the codegen side is the trap's four words —
the refused value, the window it missed, and the reading word
`axle_common::abi::narrow_trap` defines — because the runtime takes them apart
with those same constants.

## `break` / `continue` / `return`

- `break`: jump to the `break_block` of the top `LoopContext` on `EmitState::loop_stack`
- `continue`: jump to its `continue_block` — the header, or the dedicated update block when the loop has one
- `return`: the full function-exit chain below

Both `break` and `continue` first emit everything the loop body registered,
in `stmt/break_continue.rs` (`unwind_to_loop_edge`):

1. `finally` bodies above the loop's `finally_depth` snapshot; a `finally`
   that exits abruptly seals the block and ends the transfer there;
2. owned FFI-string frees (`ffi_string_depth`), then the `synchronized`
   cleanups (`cleanup_depth`);
3. caught-exception objects of handlers the loop is nested in
   (`caught_exception_depth`);
4. the per-iteration arena scope exit, `emit_arena_scope_exit`, which runs the
   teardowns and then rewinds to the `LoopContext.arena_mark` snapshot. It
   fires only when sema stamped `HirLoopMeta::arena_per_iteration` (see
   [`loops.md`](loops.md)).

The snapshots are taken once, in `push_loop_context`, so only what the loop
body itself registered is released. A source `defer` is not among these
steps: its body is already in the HIR ahead of this edge, emitted there by
`hir_passes::drop_insertion`.

`return` runs the single `ProgramCodegen::emit_function_exit` chain
(`exit/clean.rs`; see [`../../memory/runtime/destructors.md`](../../memory/runtime/destructors.md)).
It first runs every active `finally` body (`emit_finallies_above_depth(0)`),
guarded by `current_block_is_terminated`, so a `finally` that itself returns
or throws supersedes the rest. Then `cleanup::steps::emit` runs the one
ordered list shared with the throw path:

1. `synchronized` unlocks (`emit_pending_cleanups`)
2. owned FFI-string frees (`emit_owned_ffi_string_frees`)
3. caught-exception objects of the handlers being left (floor `0`)
4. per-function arena rewind (`emit_arena_rewind_if_used`)

After the list come the profiler exit hook (empty outside profiling builds),
the alloca lifetime ends, and the terminator (`ret value` / `ret void`, or
`__axle_exit(code)` in `main`). A function declared `void` always ends in
`ret void`: a value handed to it (a self-call the tail-call rewrite left in
`Return` position; sema refuses `return call();` itself) is a call run for its effect and is dropped, except in an
async resume machine, which answers through the i64 ABI.

**A source `defer` is not a step in this chain, and cannot be.** A
deferred body must run *interleaved* with the scope's own releases —
`defer b.close()` written under `let b` runs while `b` is still whole,
and the destructor of `b` follows it — while every position available at
a terminator is after the whole body. So `hir_passes::drop_insertion`
owns the schedule: it takes the `HirStmtKind::Defer` over and emits the
body into the HIR at each exit of the block that registered it, LIFO
among that block's releases. Codegen never sees the statement; its
dispatcher refuses one as a sema↔codegen drift.

**Every exit site reads the stacks; none of them drains.** A body has as
many exits as it has `return`s, `throw`s and a fall-through, so a site
flush that consumed what it emitted would let the first exit lowered
claim the frame and leave the others with nothing — the release skipped
on whichever path the source happens to write second, which is the main
return whenever a guard clause comes first. `synchronized` unlocks
(`emit_cleanups_above_depth`) and owned-FFI-string frees both hold that
non-draining contract; the frames themselves are popped by the owner that
pushed them (`lower_synchronized` for cleanups).

## `termination` / `exit`

- `exit/termination.rs` — the block-termination probes: `current_function()`
  and `current_block_is_terminated()` — the kernel `FnBuilder`'s
  insert-block terminator probe, read through `cg.ir()` — the guard
  every exit / cleanup site checks before emitting more IR.
  An abrupt transfer inside a `finally` body leaves the current block
  already terminated; the guard makes the post-call check, the finally
  emission, and the function-exit chain bail rather than append an
  instruction past the block's terminator.
- `exit/clean.rs` — the canonical function-exit chain (`emit_function_exit`):
  active `finally` bodies → the shared `cleanup::steps` list (`synchronized`
  unlocks → owned-FFI-string frees → caught-exception objects → arena rewind)
  → profiler exit hook → alloca-lifetime close → terminator. For `main` the
  terminator is `__axle_exit(code)` (bypassing the C-runtime exit sequence), not a `ret`.

`ExitReason` has two variants: `Return { value: Option<_> }` (the fall-through
terminator of a body is `Return { value: None }`) and `TailExpr`.

Routing every clean-exit site through the one `emit_function_exit` funnel is
what makes the cleanup step impossible to forget. `Throw` is deliberately
**not** routed through it: the unwind chain
(`ctx::cleanup::steps::emit`) runs the same ordered list the clean exit does,
but the throw site must still branch on try-scope presence (dispatch vs
propagate) before emitting the chain, so folding it into `ExitReason` would
obscure that branch without removing it. `unreachable` is outside `ExitReason`
too — no clean-exit chain runs on a sema-bug fall-through, so funnelling those
sites through the dispatcher would only add a no-op branch.

## See also

- [`loops.md`](loops.md) — loop lowering detail
- [`../../sema/analyses/lowering-stamps/loops-and-calls.md`](../../sema/analyses/lowering-stamps/loops-and-calls.md) — `loop_unroll` heuristics + `LoopUnrollDirective` stamp
- [`../pipeline/dispatch.md`](../pipeline/dispatch.md) — stmt dispatcher

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| Tuple patterns in `match` | not parsed into a `Pattern` form, so they never reach this lowering | the parser's `Pattern` grammar, plus a coverage rule for a labelled product so sema can prove exhaustiveness |
| Float literal patterns in `match` | not parsed into a `Pattern` form | a defined equality for a float match (the comparison a float literal means), decided in the parser and sema before `match_pattern.rs` can test it |
