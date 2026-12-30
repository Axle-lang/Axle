# `drop_insertion`: `match` arms, value-position blocks and payload binders

Part of [`drop_insertion`](../drop-insertion.md).

**What.** Which block of a `match` arm is a scope the pass cleans up, and which
`match` payload binder owns the payload it reads.

**Why.** Both concern a block whose value may or may not be read, and a payload
must be released by exactly one of the enum or the binder.

**How to read it.** Value-position blocks, payload binders, then surrendered and
`own` enum parameters. The return and fall-through paths they share are on
[`exits.md`](exits.md).

```axle
let r = match s { Slot::Full(g) => keep(own g), Slot::Empty => 0 };
// the arm hands `g` on: it owns the payload, the union slot is cleared, and
// the enum teardown of `s` leaves that slot alone
```

## Value-position blocks

A `match` arm body such as `=> { let s = …; s.n }` lives in expression position.
`visitor::rewrite_value_blocks` reaches it, and the arm is rewritten as its own scope,
so an owning binding declared inside it is cleaned up.

- A tail of plain data (`ExitRetention::leaves_as_plain_data`) lets the arm free its
  owning bindings. A copy of plain data cannot alias freed storage.
- An owning tail result is kept alive, because ownership transfers out of the arm.
  The same hoist applies on the `Return` path.
- A `Unit` tail runs ahead of its frame's releases whenever the frame owes any. It
  binds no temporary, and its operands may carry a raw address into a buffer that the
  frame frees (`addrAsPtr(bufferAddr(buf))`). No `LocalId` test can see that address.

```text
 arm block ──► value read?  ── yes ──► the tail is kept alive, ownership moves out of the arm
                   │
                   └── no  ──► statement position: tail stores lifted into statements
```

A block is a value only where something reads it. The braced arms of a `match` or
`match type` whose value is dropped are walked in statement position
(`walk::nested_blocks::reach_discarded_expr`). Two places drop it: an expression statement, and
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
`block_tail` as its mirror). `block_tail::runs_before_releases` decides which tails
run first, in a frame that owes something:

| The tail | Runs first because |
|---|---|
| any, when the frame runs a `defer` | the deferred body may write what the tail reads |
| is `Unit` | it binds no temporary, and may hold a raw address into a freed buffer |
| reads a name the frame releases | the name is gone afterwards |
| is plain data read out of some name | the name may be a view of what is released |

```text
 { let a = make(); a.size() }          runs first            left in place

                                       let a = make();       let a = make();
                                       let tmp = a.size();   release a;
                                       release a;            7
                                       tmp                   { let a = make(); 7 }
```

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
  the walk (`borrow_alias::of_pattern_binders`): a read-only binder names what a
  `let` of the scrutinee would (`ProgramTables::locals_lent_to_a_name`), a binder stamped
  `binder_owns_payload` names nothing. So `return match s { A(x) => x, B(y) => new
  T() }` hoists the value, then runs `s`'s `DropEnumPayload` — the payload of
  `A` is `x`'s and its slot is cleared, the payload of `B` is released there —
  while `B(y) => y.tags` keeps `s` alive, because the buffer handed out is in
  the payload `s` still owns. A binder over a slot or a field names its holder, so
  the arm is computed before the holder is released:

  ```text
   return match items[0] { o => twin(o), };

      o  ──►  items                 the binder names the array
      let __ret = twin(o);          computed while the object is alive
      free_array(items);
      return __ret;
  ```

  Where a scrutinee is not a bare local, `ExitRetention` reads it with the arms.
- `Walker::reach_arm_body` gives the arm body a block when it was a bare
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
- The stamp covers a top-level `EnumVariant` binder whose scrutinee this body
  releases: a local the body initialises with an `EnumCtor`, or a parameter its
  callers surrender (below). Every other binder keeps the ownership check's
  E0502 and never reaches this pass. The scrutinee local is
  stamped `payload_moved_out` alongside the binder, and the ownership flow
  refuses any later read of it (E0501): the slot is cleared, so a second match
  or a pass by value would carry null.
- The **arm value** is a binder transfer when an arm yields its binder
  (`match s { Slot::Full(x) => x }`). Over a parameter, `store_away` marks the
  parameter `Sole` and `returns_fresh` proves the yielded value the caller's, so
  the caller surrenders the enum and releases the result. The callee then
  **takes the enum over** (next section). Over a **local**
  scrutinee the same proof holds only for a stamped binder: the stamp cleared the
  union slot, so the local's `DropEnumPayload` does not release the payload and
  `PathCtx::match_storage` proves the result `SoleOwner`. The leaving walk
  follows a control-flow carrier, so the value-position spelling
  `return match s { … => x, … }` stamps exactly as `return x` inside the arm
  does. An unstamped local still releases the payload; the result stays unproven
  — a leak, never a double free.

## A parameter the callers surrender

`fn pick(s : Slot, n : i64) : Guard { return match s { Slot::A(x) => x, Slot::B(y) => new Guard(n) }; }`
hands the payload of `A` back, so every caller gives the whole enum up. The
payload of `B` then has no releaser unless the callee is one.

```
store_away (body rung)      payload_binder_move            drop_insertion (enter_body)
  an arm yields its binder    the parameter is borrowed,     a `match` over a parameter
  → the parameter is `Sole`   never written, read once,      has a stamped binder
  → callers withhold their    as the scrutinee of that       → entry binding
    release of the enum       match, and its rung is `Sole`    `let s' : Slot = s;`
                              → stamp the leaving binder       reads retargeted onto s'
                                                               → `DropEnumPayload(s')`
```

| Step | Who | What it guarantees |
|---|---|---|
| The callers give the enum up | `axle_sema_facts` `store_away`, read by each caller through `OwnershipFacts::keep_of` | Nobody outside the callee releases the enum or its payloads |
| The binder is stamped | `payload_binder_move`, from `OwnershipFacts::body_keep_of_param` (the same rung) and the one-reading test | The stamp exists only where every caller surrendered and no second reading can meet the cleared slot |
| The callee takes the enum over | `drop_insertion::bindings::own_params`, which reads **the stamp** and nothing else | The entry binding is the scrutinee; its tag-keyed release frees the payload of the arm that yielded nothing and finds the yielded arm's slot cleared |

Inside `drop_insertion` the answer is asked twice and computed once
(`SurrenderedScrutinees::of`): the ledger's seeding, which withholds every other
borrowed parameter as the caller's, leaves this one unspoken for, and
`enter_body` files it as acquired. A release withheld there and claimed here
would come back refused, silently — the leak with one more step.

The take-over is keyed by the stamp so the two passes cannot disagree: no stamp,
no entry binding, and the parameter stays a borrow whose unyielded payload leaks
— the safe direction. A parameter read a second time, written, declared `mut` or
`own`, or matched through a projection is left out.

Guards: `tests/samples/compile_pass/memory/parameter_match_releases_the_unyielded_payload.axle`
(run, and held to allocation balance), and the three functions of
`test_drop_insertion_enum_parameter_handed_back_by_a_match_is_released_by_the_callee`
and its twin in `crates/2-sema/axle_sema/tests/pipeline/param_alias_release.rs`.

## An `own` enum parameter

An `own` parameter whose enum has an owning payload is the callee's to release,
through the same entry binding an `own` object or array gets
(`own_params::owned_param_verdicts`). A `match` over the bare parameter is a
read there (`MatchOverParam::ReadsTheTag` on `CapturePolicy`): it tests the tag and a
binder copies a slot out. A binder that handed its payload on is refused by the
ownership check (E0502), which is what keeps the entry binding the only
releaser. Returning, parking or passing the parameter on is a hand-off as for
any `own` parameter, and the callee then releases nothing.

Guards: `tests/samples/compile_pass/memory/owned_enum_field_local_consumed_by_own_parameter.axle`
(held to allocation balance) and the `test_own_enum_param_*` cases of
`own_params`.

## Limits

This page carries no limits row of its own. The index's
[combined table](../drop-insertion.md#limits--uncabled) lists the limits of the whole pass.

## See also

- [`exits.md`](exits.md): the return and fall-through paths that share the tail rules.
- [`ledger.md`](ledger.md): the filing door the binder's release goes through.
- [`unwind.md`](unwind.md): the unwind lists of a raising arm.
- [`../drop-insertion.md`](../drop-insertion.md): the index.
- [`../../lowering/match-lowering.md`](../../lowering/match-lowering.md) — how the arms and binders this page cleans up are built.
