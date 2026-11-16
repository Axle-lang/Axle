# Scope exit lowering — `break`, `continue`, `return`

**What.** How control leaves a scope: a loop edge (`break`, `continue`), a function exit (`return`, the fall-through of a body) and the terminator that ends the block after the cleanups have run.

**Why.** Every resource a body registered must be released on every edge that leaves it, in one order, and no edge may append an instruction past a terminator. The order is observable (a `synchronized` unlock and a string free are not interchangeable), so it is stated once and every edge reads it.

**How.** `stmt/break_continue.rs` owns the loop edges (`unwind_to_loop_edge`). `exit/clean.rs` owns the function exit (`emit_function_exit`). `ctx/cleanup/steps.rs` owns the ordered list both share with the throw path.

## Exit kinds

| Exit | Entry point | Snapshot floor | Ends with |
|---|---|---|---|
| `break` | `unwind_to_loop_edge(LoopEdge::Break)` | the top `LoopContext` on `scopes.loop_stack` | `br break_block` |
| `continue` | `unwind_to_loop_edge(LoopEdge::Continue)` | the same `LoopContext` | `br continue_block` (header, or the update block when the loop has one) |
| `return`, tail expression, fall-through | `ProgramCodegen::emit_function_exit` | `0` (every live frame) | `ret`, `ret void`, or `__axle_exit(code)` in `main` |
| `throw` | the unwind chain, `cleanup::steps::emit` | the try scope's floor | a dispatch to the handler or a propagation |
| `unreachable` (sema bug) | none | none | `unreachable`: no cleanup runs |

`throw` and `unreachable` are deliberately not `ExitReason` variants. A throw
must branch on try-scope presence before it emits the chain, so folding it into
the clean exit would hide that branch without removing it. An `unreachable`
fall-through has no cleanup to run.

## The loop edge

`break` and `continue` run the body's registered frames above the loop's own
floors, in this order:

1. `finally` bodies above `finally_depth`. A `finally` that exits abruptly seals
   the block and ends the transfer (`current_block_is_terminated`).
2. `synchronized` unlocks above `cleanup_depth`.
3. Owned FFI-string frees above `ffi_string_depth`.
4. Caught-exception objects above `caught_exception_depth`, so a loop nested in
   a handler does not release the handler's object.
5. The per-iteration arena scope exit (`emit_arena_scope_exit`): the finalizer
   teardowns, then the rewind to `arena_mark`. It fires only when sema stamped
   `HirLoopMeta::arena_per_iteration`.
6. The branch to the target.

The four depth snapshots are taken once, in `push_loop_context`, so only what the
loop body registered is released.

## The function exit

`emit_function_exit` is the one door every clean exit passes through:

1. A block already terminated returns at once.
2. Active `finally` bodies run (`emit_finallies_above_depth(0)`). A `finally`
   that returns or throws supersedes the rest.
3. The shared list, `cleanup::steps::emit`:
   `synchronized` unlocks, owned FFI-string frees, caught-exception objects
   (floor `0`), per-function arena rewind.
4. The profiler exit hook. It is empty outside profiling builds, and runs after
   the cleanups because they are this function's cost.
5. Every alloca lifetime end registered during the body (`lifetime_slots` is taken).
6. The terminator. A `void` signature always ends in `ret void`, and a value
   handed to it is dropped. In `main` the terminator is `__axle_exit(code)`
   instead of `ret`, because returning from `main` enters the C runtime's exit
   sequence, which can block on Windows. The code must be an `i32`.

```
return / tail / fall-through
        │
        ▼
 terminated? ──yes──► done
        │ no
        ▼
 finally bodies (depth 0) ──abrupt──► done
        │
        ▼
 cleanup::steps::emit      synchronized unlock
   (shared with throw)  →  FFI-string frees
                        →  caught-exception frees (floor 0)
                        →  arena rewind
        │
        ▼
 profiler exit hook → lifetime.end per slot
        │
        ▼
 terminator: ret v | ret void | __axle_exit(code) in main
```

## Why one funnel

A clean exit site left out of the funnel is neither a compile error nor a failing
test: the function returns with a resource live, and a later read sees it. One
door makes the step impossible to forget, and one list fixes the order. The
throw path reads the same list, so `synchronized (m) { throw … }` observes the
same sequence as a `return` from the same body.

## Every exit site reads the stacks; none drains

A body has as many exits as it has `return`s, `throw`s and a fall-through. A
site flush that consumed what it emitted would let the first exit lowered claim
the frame, and the others would release nothing. That is the release skipped on
whichever path the source writes second, usually the main return after a guard
clause. `synchronized` unlocks (`emit_cleanups_above_depth`) and owned FFI-string
frees both hold a non-draining contract. The frames are popped by the owner that
pushed them, `lower_synchronized` for cleanups, through the typed door
`ScopeStacks::pop_loop`.

## Termination probes

`exit/termination.rs` answers `current_function()` and
`current_block_is_terminated()`, read through `cg.ir()`. Every exit and cleanup
site checks the probe before it emits more IR. An abrupt transfer inside a
`finally` leaves the block terminated, and the probe is what makes the post-call
check, the `finally` emission and the function-exit chain stop instead of
appending past the terminator.

## A source `defer` is not a step

A deferred body must run interleaved with the scope's own releases: `defer
b.close()` written under `let b` runs while `b` is still whole, and the
destructor of `b` follows it. Every position available at a terminator is after
the whole body. So `hir_passes::drop_insertion` takes the `Defer` statement over
and writes its body into the HIR at each exit of the block that registered it,
LIFO among that block's releases. Codegen never sees the statement; its
dispatcher refuses one as a sema-to-codegen drift. See
[`../../memory/runtime/destructors.md`](../../memory/runtime/destructors.md).

## Reading the order

The order is owned by `cleanup::steps`. A loop edge does not consume that list,
because its floors are the loop's and it owes the loop's `finally` blocks first,
but it runs the same steps in the same relative order. A step added to the list
must be emitted at the same position on the loop edge.

## Summary

| Question | Answer | Where |
|---|---|---|
| What runs on `break`? | finallies, unlocks, FFI frees, caught objects, arena scope exit | `stmt/break_continue.rs` |
| What runs on `return`? | finallies, then `cleanup::steps`, profiler hook, lifetime ends, terminator | `exit/clean.rs` |
| Why is `defer` absent? | drop insertion schedules it in the HIR | `hir_passes::drop_insertion` |
| Why is `throw` not a return? | the throw branches on try-scope presence first | `exceptions/` |

## See also

- [`control-flow.md`](control-flow.md) — the forms that produce these edges
- [`loops.md`](loops.md) — the loop context the `break` and `continue` edges target
- [`exceptions.md`](exceptions.md) — the unwind side of the same list
- [`../pipeline/state-carriers.md`](../pipeline/state-carriers.md) — `ScopeStacks` and the typed pop doors
- [`../../memory/runtime/destructors.md`](../../memory/runtime/destructors.md) — teardown order

## Limits / Uncabled

None recorded on this page. The loop edge and the function exit share their
order by reference, through the comment in `stmt/break_continue.rs` that names
`cleanup::steps` as its owner.

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| The terminator is `ret`, `ret void` or `__axle_exit(code)` in `main` | a function that takes a failure slot ends in a tagged return (`FailureTag::Answered`), and a coroutine resume widens its value to `i64` first | missing | `crates/3-codegen/axle_codegen/src/hir_codegen/exit/clean.rs` (`emit_function_exit`, `emit_valued_terminator`) |
