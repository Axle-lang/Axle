# Unwind edges — what runs between a poll and the terminator

**What.** The branch a may-throw call takes when its poll finds a pending exception: which cleanups it re-emits, which of three shapes it takes, and which sites share one arm.

**Why.** Most unwind edges have nothing to run. Taking the exception out and handing it straight back costs runtime calls that restore the state they found, so an edge with no cleanups collapses to its terminator.

**How.** `exceptions/post_call_check.rs` routes a failing poll through `exceptions/unwind_route.rs`. A bare edge is the terminator alone. Any other edge takes the exception into SSA first, then routes it to an enclosing try scope or propagates it out of the frame. Sites that replay the same cleanup set under the same frame share one arm.

## Unwind-edge cleanups

The unwind branch of the post-call check
(`exceptions/post_call_check.rs`, routing in `exceptions/unwind_route.rs`) has three shapes:

```
                     axle_has_exception() == true
                              │
                  is_bare_unwind_edge?  (no try-scope, no active finally,
                              │          no call-site cleanup, empty chain)
              ┌───────────────┴───────────────┐
              │ yes                           │ no
              ▼                               ▼
        bare edge:                  take_exception_into_ssa
        terminator alone            (class_id, then ptr — clears both slots)
        (thread-local left                     │
         exactly as the callee        enclosing try-scope on the stack?
         set it)                    ┌───────────┴───────────┐
                                     │ yes                   │ no
                                     ▼                       ▼
                       run finallies above          run every active finally
                       scope.finally_depth           (depth 0, thread-local
                       + the node's unwind            already clear)
                         cleanups (LIFO)                      │
                       + cleanups above             re-emit the node's unwind
                         scope.cleanup_depth          cleanups (LIFO)
                                     │                        │
                                     ▼                        ▼
                       TryScope::receive            emit_unwind_propagation
                       (ptr, class) → dispatch BB   (__axle_throw + return-undef
                                                     chain, or axle_unhandled_
                                                     exception in main)
```

The first is the
**bare edge**: nothing at all runs between the branch and the
terminator — no try-scope, no active `finally`, no call-site unwind
cleanup for this site, and an empty `ctx::cleanup::steps` (no
`synchronized` unlock, no owned-FFI-string, no caught-exception object, no
arena mark).
`is_bare_unwind_edge` (`exceptions/unwind_arm.rs`) tests exactly
those four plus one about the failure itself — it must already sit where this
frame's caller looks (the slot for a frame the caller polls, the record for a
tagged frame) — and the block collapses to the terminator alone: the exception
stays where the callee left it, and the caller observes the very place this
frame would otherwise have cleared and rewritten. Taking it out and handing it straight back is three opaque
runtime calls that restore the state they found.

`cleanup::steps::is_empty` folds the same list `cleanup::steps::emit`
runs, which is what makes the two answers unable to disagree: a fifth
step is one row, and the predicate sees it by construction.

The **loop edge** (`break` / `continue`, `stmt/break_continue.rs`) is the third
exit. It does not consume the list — its floors are the loop's, and it runs the
loop's `finally` blocks before anything else — but it then emits the same steps
in the same order (the unlock stack, then the FFI buffers, then the caught
objects, then the per-iteration arena scope). A step added to the list is
emitted there in the same position.

The other two shapes take the exception into SSA *first*
(`take_exception_into_ssa` — read `class_id` non-clearing, then
`take_exception`, which clears both runtime slots) so a call inside a
`finally` body can't re-observe the pending exception via its own poll
and spuriously unwind. They then diverge:

- **Enclosing try-scope on the stack.** Run the `finally` blocks of
  any construct abandoned between the call and the target try
  (`emit_finallies_above_depth(scope.finally_depth)`), re-emit the owned-local
  cleanups the raising node carries (`emit_call_site_unwind_cleanups` — sema
  bounds them at the try body's first scope, so the catch keeps everything
  declared before the `try`), run the cleanups registered *inside* the try body
  (`emit_cleanups_above_depth(scope.cleanup_depth)` — a `synchronized`
  lock pushed inside the try must not leak), and route into the
  dispatch chain via `TryScope::receive` with the SSA
  `(ptr, class)`.
- **No enclosing try.** Run every active `finally`
  (`emit_finallies_above_depth(0)`) — with the thread-local
  cleared, so a call inside one of those `finally` bodies polls clean —
  then re-emit the owned-local cleanups sema stamped on the raising
  node's own unwind edge (`emit_call_site_unwind_cleanups` re-lowers
  the statements the node carries, in LIFO drop order), then
  `emit_unwind_propagation` (also used by `rethrow_exception` when no outer
  scope exists, whose out-of-frame arm is the failure hand-off
  `emit_failure_exit`, not a runtime abort), which
  re-stashes the SSA `(ptr, class)` via `__axle_throw` and runs the
  return-undef chain (or `axle_unhandled_exception` in `main`). The
  re-emission is sound against double-free: this edge propagates out
  of the frame, so the normal-path decs for those locals are never
  also reached.

Two more sites take the same path:

- **A throwing constructor.** `call_ctor` (`alloc/heap.rs`) calls
  `emit_polled_unwind_check` with the allocation node's own unwind edge when
  `callee_may_throw`. A constructor cannot carry the failure in its return, so
  the runtime-slot probe is the question; the locals live at `new C(…)` are
  released when the ctor throws.

  The edge also carries what the allocation owes of the block it obtained before
  the call, `UnwindReplay::abandoned`, stamped by
  `hir_analyses::abandoned_release` from the tier and the constructor's
  `HirFunction::unwind_owner`: `HeapFree` on a heap site and `SharedRelease` on a
  shared one whose constructor is `Allocation`, `Withheld` everywhere else.

  When it names a release, `emit_polled_unwind_check_abandoning` runs it through
  `AbandonedBlock::release`
  (`crates/3-codegen/axle_codegen_lowering/src/alloc/abandoned.rs`: `free`
  for a heap block, the refcounted release for a shared one) on the arm ahead of
  those locals. The object is not built, so no destructor runs, and the arm stays
  out of the shared-arm cache, since the address is the site's own.

  A constructor outside the set may have parked `self`, so its block is left. A
  stack or arena allocation, and a constructor run over a parent's sub-object,
  release nothing. The constructor's arguments are evaluated before the block is
  obtained, so an argument that raises owes nothing.
- **A `spawn`.** The lowerer (`concurrency/spawn.rs`) hands the node's own
  unwind edge into the same check, and the unwind pass counts a spawn alongside
  a throwing call: the task door and the `Thread::run` door raise
  `IllegalStateException` when the platform refuses the task its stack or
  fault handler, or the OS its thread, and the owned locals live across a
  refused launch have no owner on that edge. `Thread::create` raises nothing,
  so its poll is never taken.

## Sharing an unwind epilogue — how it is decided

`post_call_check.rs` takes the kernel's `guard_split` — two blocks, the branch,
and the builder left inside the cold one — and fills the unwind arm in place.
It is `guard_split` rather than a `CondGuard` because the arm is anything but
one call and its terminator is the unwind edge, not a rejoin; a `None` from the
split is a condition folded to a constant, which cannot happen here because it
is a runtime call's return, and is refused (`msg::POST_CALL_GUARD_FOLDED`).

When two sites replay the same cleanups under the same frame, the second takes
`guard_split_reusing` instead: the compare branches to the block the first one
built, and nothing is emitted twice. That is the whole reason a frame owning a
resource and making N raising calls writes the resource's release once instead
of N times. Three things have to hold, and they are checked, not assumed.

**The sites must replay one list, and sema says which.** `walker_ops.rs` mints
fresh node ids per site, so a `HirNodeId` is not an identity; and `drop_insertion`
interns the entry list it built the statements from — the released locals, in
order — into a `CleanupSetId` (`crates/0-base/axle_hir_core/src/ids.rs`) that two
sites with the same list share. A list holding a `defer` body is never
interned, because that body is user code a second site would run against its own
frame. The statements need no fingerprint at interning time: they are a function
of the entries (`mk_dec_stmt` shapes each one from its local's type), so equal
entries mean equal statements. That equality has to survive the passes that
edit a stamped list afterwards, and the door says which kind of edit it is:
`UnwindEdge::cleanups_mut` is for an edit one site alone receives and **drops
the identity**; `cleanups_mut_keeping_set` (`unwind::node_unwind_cleanups_mut_keeping_set`
on a node) is for an edit applied to every site of a set — `thread_locality`'s
atomicity stamp, `async_lowering`'s frame redirection, `release_nulling`'s null
store, each a function of the statement or the binding it names. The unsafe
direction is a keeping edit that reached one site and not its twins; the cleanup
count the arm records catches a length divergence and nothing else.

**The frame around the cleanups must be the same.** `frame_allows_shared_arm` (`exceptions/unwind_arm.rs`) requires no
enclosing `try` (its dispatch chain carries that scope's floors), no active
`finally` (arbitrary user code), and an empty `cleanup::steps` chain — the
`synchronized` unlocks, owned FFI strings, caught objects and arena rewind are
all named by *this* site's scopes. A site where any of the three is present
emits its own arm.

**The value operands must be sound across the sites.** They are, for a reason
of their own: the arm reloads an `Alloca`-backed binding *inside* the shared
block — the per-block caches rotate on entering it, so no earlier block's load
is reused, which would not dominate — and a `Direct` binding has a single
definition that dominates every site.

The soundness argument the arm carries — *this edge propagates OUT of the frame,
so the normal-path decs are never reached* — is a claim about the terminator,
not about which site took it, so a block entered from several sites states it
just as well. One thing the sharing does not preserve is per-site span: a
debug build would attribute the arm to the site that built it. The compiler
emits no debug info.

## See also

- [`exceptions.md`](exceptions.md) — the two transports, and the post-call check whose unwind branch this page describes.
- [`catch-and-finally.md`](catch-and-finally.md) — the dispatch chain a routed exception enters, and the `finally` bodies an edge runs first.
- [`../../sema/analyses/effects.md`](../../sema/analyses/effects.md) — `may_throw`, which decides whether a site needs an edge at all.
