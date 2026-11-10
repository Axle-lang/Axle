# `drop_insertion`: `match` arms, value-position blocks and payload binders

Part of [`drop_insertion`](../drop-insertion.md). This page answers two related questions:
which block of a `match` arm is a scope the pass cleans up, and which `match`
payload binder owns the payload it reads. Both are about a block whose value may or
may not be read; the return and fall-through paths they share are on
[`exits.md`](exits.md).

## Value-position blocks

A `match` arm body such as `=> { let s = …; s.n }` lives in expression position.
`visitor::rewrite_value_blocks` reaches it, and the arm is rewritten as its own scope,
so an owning binding declared inside it is cleaned up.

- A scalar tail result (`is_returnable_pod`) lets the arm free its owning bindings. A
  copy of a scalar cannot alias freed storage.
- An owning tail result is kept alive, because ownership transfers out of the arm.
  The same hoist applies on the `Return` path.
- A `Unit` tail runs ahead of its frame's releases whenever the frame owes any. It
  binds no temporary, and its operands may carry a raw address into a buffer that the
  frame frees (`addrAsPtr(bufferAddr(buf))`). No `LocalId` test can see that address.

A block is a value only where something reads it. The braced arms of a `match` or
`match type` whose value is dropped are walked in statement position
(`walk::block_tail::reach_discarded_expr`). Two places drop it: an expression statement, and
the tail of a block that is itself in statement position (a loop, `if` or `try` body,
the body of a function that returns `Unit`).

- Their tail stores are lifted into statements, so a string accumulator or a
  `Shared<T>` store there still releases the value it supersedes.
- The scrutinee and the guards are read, and stay value positions.
- A block expression in those places (what a `match type` over a concrete type folds
  to) is walked in statement position as well.
- A block whose value is read (`let r = match …`, a function that returns a value)
  keeps its arms as values.

The same rules govern the `Return` path (`walk/return_exit.rs`, which names
`block_tail` as its mirror). Which tails run first is decided by
`block_tail::tail_must_run_first`: a pending `defer`, a tail that reads a
released binding, a `Unit` tail when the frame owes releases, or a primitive tail
that reads through a released local.

## Payload binders moved out of a `match` scrutinee

A `match` payload binder is a projection of the scrutinee's inline union: codegen
copies a union field into the binder's own alloca, and the scrutinee's tag-keyed
`DropEnumPayload` releases the field at scope exit. When the arm hands the binder
to a new owner, `hir_passes::payload_binder_move` states the **partial move** by
stamping `HirLocal::binder_owns_payload`; codegen then clears the union slot when
the arm body starts, and this pass files the binder itself as the arm's release.

- **The scrutinee is released at the exit its `match` is returned from.** A
  `match` hands out one of its arm values, so `ExitRetention` reads the arm
  bodies and not the scrutinee: a local is not kept alive for having been
  scrutinised. What ties a value back to the scrutinee is the binder it reads,
  and `bindings::borrow_alias` seeds that relation from every pattern before
  the walk (`borrow_alias::of_pattern_binders`): a read-only binder names the
  storage of the local its `match` scrutinises, a binder stamped
  `binder_owns_payload` does not. So `return match s { A(x) => x, B(y) => new
  T() }` hoists the value, then runs `s`'s `DropEnumPayload` — the payload of
  `A` is `x`'s and its slot is cleared, the payload of `B` is released there —
  while `B(y) => y.tags` keeps `s` alive, because the buffer handed out is in
  the payload `s` still owns. A scrutinee that is not a bare local is read as
  before.
- `Walker::rewrite_arm_body` gives the arm body a block when it was a bare
  expression, sets `pending_binders`, and `rewrite_block` drains them into that
  block's frame. The release therefore fires at the arm's end, before the arm's
  value leaves it, and the block-tail hoist keeps a result that still reads the
  binder ahead of it.
- `register_binder_cleanup` files a single-owner shape through
  `file_release_acquired`: a binder has no initialiser to derive an origin from,
  so the release door's entry point for a moved acquisition states
  `Origin::Acquired` itself. An arm that moved the payload into a callee still
  withholds the release — the callee owns it. A strong-refcounted `Shared<T>`
  binder registers directly — its dec balances the call-site co-ownership —
  unless a `Shared` transition consumed it.
- A `T[]` binder classifies its slots with `ElementOwnership::owns_objects`,
  the same evidence `drop_enum` reads on the union field: the variant owned the
  payload outright, so the arm's release walks the elements.
- The stamp covers a top-level `EnumVariant` binder whose scrutinee is a local
  the body initialises with an `EnumCtor`. Every other binder keeps the
  ownership check's E0502 and never reaches this pass. The scrutinee local is
  stamped `payload_moved_out` alongside the binder, and the ownership flow
  refuses any later read of it (E0501): the slot is cleared, so a second match
  or a pass by value would carry null.
- The **arm value** is a binder transfer when an arm yields its binder
  (`match s { Slot::Full(x) => x }`). Over a parameter, `store_away` marks the
  parameter `Sole` and `returns_fresh` proves the yielded value the caller's, so
  the caller surrenders the enum and releases the result. Over a **local**
  scrutinee the same proof holds only for a stamped binder: the stamp cleared the
  union slot, so the local's `DropEnumPayload` does not release the payload and
  `returns_fresh::match_storage` proves the result `SoleOwner`. The leaving walk
  follows a control-flow carrier, so the value-position spelling
  `return match s { … => x, … }` stamps exactly as `return x` inside the arm
  does. An unstamped local still releases the payload; the result stays unproven
  — a leak, never a double free.

## Limits

This page carries no limits row of its own. The index's
[combined table](../drop-insertion.md#limits--uncabled) lists the limits of the whole pass.

## See also

- [`exits.md`](exits.md): the return and fall-through paths that share the tail rules.
- [`ledger.md`](ledger.md): the filing door the binder's release goes through.
- [`unwind.md`](unwind.md): the unwind lists of a raising arm.
- [`../drop-insertion.md`](../drop-insertion.md): the index.
