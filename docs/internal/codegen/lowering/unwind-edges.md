# Unwind edges — what runs between a poll and the terminator

**What.** The branch a may-throw call takes when its poll finds a pending exception: which cleanups it re-emits, which of three shapes it takes, and which sites share one arm.

**Why.** Most unwind edges have nothing to run. Taking the exception out and handing it straight back costs runtime calls that restore the state they found, so an edge with no cleanups collapses to its terminator.

**How.** `exceptions/post_call_check.rs` routes a failing poll through `exceptions/unwind_route.rs`. A bare edge is the terminator alone. Any other edge takes the exception into SSA first, then routes it to an enclosing try scope or propagates it out of the frame. Sites that replay the same cleanup set under the same frame share one arm.

## In the code

Files are under `crates/3-codegen/axle_codegen_lowering/src/exceptions/`.

| Step | File | Entry point |
|---|---|---|
| Poll, split and fill the arm | `post_call_check.rs` | `emit_polled_unwind_check`, `emit_post_call_unwind_check`, `branch_on_failure` |
| Route or propagate | `unwind_route.rs` | `route_into_try_scope`, `propagate_out_of_frame`, `take_failure` |
| Bare-edge and sharing tests | `unwind_arm.rs` | `is_bare_unwind_edge`, `frame_allows_shared_arm`, `shared_arm_for` |

## Unwind-edge cleanups

The unwind branch of the post-call check
(`exceptions/post_call_check.rs`, routing in `exceptions/unwind_route.rs`) has three shapes:

The failure reaches the check from one of two `FailureSource`s: the runtime slot (polled with `axle_has_exception`) or the tagged record of a callee.

```text
                     the call failed
                              │
                  is_bare_unwind_edge?   no open try, empty cleanup chain,
                              │          no call-site cleanup, failure already
              ┌───────────────┴───────┐  where the caller looks
              │ yes                   │ no
              ▼                       ▼
        terminator alone         take_failure ─► (ptr, class_id) in SSA
                                      │
                         ┌────────────┴─────────────┐
                         │ open try                 │ none
                         ▼                          ▼
              node's unwind cleanups     node's unwind cleanups
              + cleanups above           emit_unwind_propagation
                scope.cleanup_depth      (__axle_throw + return-undef, or
              + caught objects above     axle_unhandled_exception in main)
                its depth
              TryScope::receive ─► dispatch
```

```llvm
%raised = call i1 @axle_has_exception()
br i1 %raised, label %post_call.unwind, label %post_call.cont   ; weighted cold
```

The first is the **bare edge**: nothing at all runs between the branch and the terminator — no try scope, no call-site unwind cleanup for this site, and an empty `ctx::cleanup::steps` (no `synchronized` unlock, no owned FFI string, no caught-exception object, no arena mark). A `finally` needs no test of its own: it is code of the HIR or of the `try` site.

`is_bare_unwind_edge` (`exceptions/unwind_arm.rs`) tests exactly those three plus one about the failure itself — it must already sit where this frame's caller looks (the slot for a frame the caller polls, the record for a tagged frame) — and the block collapses to the terminator alone: the exception stays where the callee left it, and the caller observes the very place this frame would otherwise have cleared and rewritten.

Taking it out and handing it straight back is three opaque runtime calls that restore the state they found.

`cleanup::steps::is_empty` folds the same list `cleanup::steps::emit`
runs, which is what makes the two answers unable to disagree: a fifth
step is one row, and the predicate sees it by construction.

The **loop edge** (`break` / `continue`, `stmt/break_continue.rs`) is the third
exit. It does not consume the list — its floors are the loop's — but it emits the same steps
in the same order (the unlock stack, then the FFI buffers, then the caught
objects, then the per-iteration arena scope). A step added to the list is
emitted there in the same position.

The other two shapes take the exception into SSA *first*
(`take_exception_into_ssa` — read `class_id` non-clearing, then
`take_exception`, which clears both runtime slots) so a call inside a
`finally` body can't re-observe the pending exception via its own poll
and spuriously unwind. They then diverge:

- **Enclosing try-scope on the stack.** Re-emit the owned-local
  cleanups the raising node carries (`emit_call_site_unwind_cleanups` — sema
  bounds them at the try body's first scope, so the catch keeps everything
  declared before the `try`), run the cleanups registered *inside* the try body
  (`emit_cleanups_above_depth(scope.cleanup_depth)` — a `synchronized`
  lock pushed inside the try must not leak), free the caught objects of handlers opened inside it,
  register the site's withheld releases ([catch and finally](catch-and-finally.md#what-a-finally-withholds-and-where-the-release-is-owed)), and route into the
  catch dispatch via `TryScope::receive` with the SSA
  `(ptr, class)`.
- **No enclosing try.** Re-emit the owned-local cleanups sema stamped on the raising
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

Three more sites take the same path:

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
- **A `super(…)`.** `lower_super_call` (`expr/super_call.rs`) makes the check of
  `call_ctor` with the edge `HirSuperCall` carries. It names no abandoned block: the
  block belongs to the allocation that runs the derived constructor.
- **A `spawn`.** The lowerer (`concurrency/launch/spawn.rs`) hands the node's own
  unwind edge into the same check, and the unwind pass counts a spawn alongside
  a throwing call: the task door and the `Thread::run` door raise
  `IllegalStateException` when the platform refuses the task its stack or
  fault handler, or the OS its thread, and the owned locals live across a
  refused launch have no owner on that edge. `Thread::create` raises nothing,
  so its poll is never taken.

## Sharing an unwind epilogue — how it is decided

`post_call_check.rs` takes the kernel's `guard_split` — two blocks, the branch, and the builder left inside the cold one — and fills the unwind arm in place.

It is `guard_split` rather than a `CondGuard` because the arm is anything but one call and its terminator is the unwind edge, not a rejoin; a `None` from the split is a condition folded to a constant, which cannot happen here because it is a runtime call's return, and is refused (`msg::POST_CALL_GUARD_FOLDED`).

When two sites replay the same cleanups under the same frame, the second takes
`guard_split_reusing` instead: the compare branches to the block the first one
built, and nothing is emitted twice. That is the whole reason a frame owning a
resource and making N raising calls writes the resource's release once instead
of N times. Three things have to hold, and they are checked, not assumed.

**The sites must replay one list, and sema says which.** `walker_ops.rs` mints fresh node ids per site, so a `HirNodeId` is not an identity; and `drop_insertion` interns the entry list it built the statements from — the released locals, in order — into a `CleanupSetId` (`crates/0-base/axle_hir_core/src/ids.rs`) that two sites with the same list share.

A list holding a `defer` body is never interned, because that body is user code a second site would run against its own frame. The statements need no fingerprint at interning time: they are a function of the entries (`mk_dec_stmt` shapes each one from its local's type), so equal entries mean equal statements.

That equality has to survive the passes that edit a stamped list afterwards, and the door says which kind of edit it is: `UnwindEdge::cleanups_mut` is for an edit one site alone receives and **drops the identity**; `cleanups_mut_keeping_set` (`unwind::node_unwind_cleanups_mut_keeping_set` on a node) is for an edit applied to every site of a set — `thread_locality`'s atomicity stamp, `machine_lowering`'s frame redirection, `release_nulling`'s null store, each a function of the statement or the binding it names.

The unsafe direction is a keeping edit that reached one site and not its twins; the cleanup count the arm records catches a length divergence and nothing else.

**The frame around the cleanups must be the same.** `frame_allows_shared_arm` (`exceptions/unwind_arm.rs`) requires a shareable set (`CleanupSetId::is_shared`), no enclosing `try` (its catch dispatch carries that scope's floors) and an empty `cleanup::steps` chain — the `synchronized` unlocks, owned FFI strings, caught objects and arena rewind are all named by *this* site's scopes.

A site where one of these fails emits its own arm, as does a site that abandons a block. A shared arm is reused only if its cleanup count and failure source also match (`shared_arm_for`).

**The value operands must be sound across the sites.** They are, for a reason
of their own: the arm reloads an `Alloca`-backed binding *inside* the shared
block — the per-block caches rotate on entering it, so no earlier block's load
is reused, which would not dominate — and a `Direct` binding has a single
definition that dominates every site.

The soundness argument the arm carries — *this edge propagates OUT of the frame, so the normal-path decs are never reached* — is a claim about the terminator, not about which site took it, so a block entered from several sites states it just as well.

One thing the sharing does not preserve is per-site span: a debug build would attribute the arm to the site that built it. The compiler emits no debug info.

Guard: `crates/6-tools/axle_cli/tests/integration/shared_unwind_arm_ir.rs`.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A list holding a `defer` body is never shared | each site emits its own arm | the interning in `drop_insertion` |

## See also

- [`exceptions.md`](exceptions.md) — the two transports, and the post-call check whose unwind branch this page describes.
- [`catch-and-finally.md`](catch-and-finally.md) — the catch dispatch a routed exception enters, and the `finally` bodies an edge runs first.
- [`../../sema/analyses/effects.md`](../../sema/analyses/effects.md) — `may_throw`, which decides whether a site needs an edge at all.
