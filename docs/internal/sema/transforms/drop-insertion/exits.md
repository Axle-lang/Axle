# `drop_insertion`: exits and the exit frames

Part of [`drop_insertion`](../drop-insertion.md). This page answers one question:
when control leaves a block, a loop or a function, which releases run, in what
order, and which bindings they must not touch. The releases themselves are
filed on the [ledger](ledger.md); this page covers the walk that emits them.

## In the code

Paths are under `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/`,
except `ExitFrames` (`crates/2-sema/axle_sema_ownership/src/exits/`).

| Step | File | Entry point |
|---|---|---|
| Which entries an exit is offered | `exits/leave.rs` | `ExitFrames` |
| Build one exit and write it | `walk/exit_chain.rs` | `ExitChain::sparing`, `Walker::leave` |
| `return` | `walk/return_exit.rs` | `Walker::handle_return` |
| `throw` | `walk/throw_exit.rs` | `Walker::handle_throw` |
| What the exit keeps alive | `walk/exit_retention.rs` | `ExitRetention::locals_kept_by` |
| Where the exit's value runs | `walk/exit_value.rs` | `ExitChain::value_order` |

## A call that never returns is an exit with no edge

`finalize_block_tail` asks `HirStmt::leaves_join`, which counts a
statement call stamped `CallReturn::NeverReturns` (`exit`, `panicMsg`, the panic
helpers). Unlike `Return` and `Throw`, nothing flushes the scope's cleanups
before such a call, and nothing needs to: the process ends there. So no
scope-exit cleanups are appended after it (`finalize_block_tail` only pops the
frame), and an owned local live before an `exit(...)` is not released, exactly
as it is not on the path of a runtime abort.

A `defer` body that ends in such a
call cuts the batch the way one that returns does. Only a statement call counts;
a never-returning call in a `let` initialiser or an argument keeps the ordinary
shape.

## The exit frames

The frames of the open blocks, the loop bodies and the `try` bodies live in the
kernel's `ExitFrames` (`Walker::exits`), defined in
`axle_sema_ownership::exits`. The walk opens and closes a frame per block
and enters a region per loop and per `try`. Every exit asks the frames for its
list, and never slices the stack itself. See
[`../../ownership-engine.md`](../../ownership-engine.md).

| Query on `ExitFrames` | Asked at | Answers |
|---|---|---|
| `leaving_body` | `return` | every open frame, innermost first, each frame's entries newest first, cut by a `Step::LeaveHandler` at each `try` the exit crosses |
| `leaving_loop` | `break`, `continue` | the same steps for the frames opened since the innermost loop was entered; an error when no loop is open |
| `raising` | a throwing site (a call, an allocation, an `await`, a launch) | the releases down to the floor of the innermost `try` that receives the raised class, and one `WithheldLevel` per enclosing `try`, innermost first |
| `close` | the end of a block | pops the block's frame, so later exits are not offered the block's entries |

A `for` update lies outside its own loop's jump scope: the walk reaches its blocks after the loop's frame has closed, so a `break` or `continue` written there asks for the loop around the `for`.

`raising` takes the innermost handler whose predicate accepts the raised class. On
the path where that handler catches the exception, everything below its floor is
still read. A site no handler receives leaves the body, so it releases every frame
and withholds nothing.

Two drift checks sit on this stack. `walk_loop_body` reports a loop region the
walk left open; a frame operation the kernel refuses is reported as
`drop_insertion_scope_imbalance` (`Walker::report_drift`), and nothing is released
from a slice that does not exist.

## An exit that crosses a `try`

An `ExitChain` (`walk/exit_chain.rs`) holds the steps of one exit, and
`Walker::leave` writes them. What runs once the exit is out of a `try` is nested in
a `LeaveTry` statement, the terminator innermost:

```text
 let a = …;                        LeaveTry {
 try {                    return     [finally]        ← outside the try: what it
   let b = …;            ────────►   release(a)          raises goes to the try around
   return x;             release(b)  return x
 } finally { … }                   }
```

The locals of the body go first, then the `finally`, then what surrounds the `try`,
so a `finally` reads every binding declared around it. A `defer` around the `try`
runs after the `finally`: the innermost block finishes first, as at a normal end.

- **A release raises nothing**, so a chain with no user code left writes no
  `LeaveTry`: where a release sits against a `try` cannot be told.
- **User code is copied per exit.** `walk/cleanup_copy.rs` walks a deferred body or a
  `finally` at each exit that runs it, with the frames taken out to where it runs and
  with fresh node ids. What the copy owes when it raises, or when it leaves by itself,
  is what *that* exit has not released yet.
- **A chain stops at user code that always leaves**: nothing after it is reached.
- **What the exit passed over is owed by the code that interrupts it.** A binding the
  returned value aliases is left alive by the exit; a cleanup that raises abandons the
  value, so its edge releases that binding. The value itself, once bound to a
  temporary, is filed the same way for as long as the exit is being written
  (`Walker::leave_with`).

Guards: `exceptions/a_finally_reads_what_its_exit_releases_after_it.axle`,
`exceptions/cleanup_that_leaves_replaces_the_exit_it_interrupts.axle` and
`exceptions/value_abandoned_by_a_raising_cleanup_is_released.axle` under
`tests/samples/compile_pass/`; `walk/exit_chain_tests.rs` reads each exit as one line.

## What an exit keeps

An exit that hands out a value must not release a binding the value still reaches.
Two queries answer that, both on `Walker`, both closed over the same set:

- `Walker::kept_at_exit(value)`: the bindings the value may name storage of
  (`ExitRetention::locals_kept_by`). These are skipped by the exit's releases.
- `Walker::read_at_exit(value)`: every binding the value reads. These are not
  released while the value is still to be evaluated.

A strong `Shared<T>` handle put in a returned literal is not kept. The literal took
a count of its own (`refcount_balance`), so the binding still owes the one it holds:

| Exit | The binding `s` | Count when the caller has the value |
|---|---|---|
| `return s;` | kept: its own count is what leaves | 1 |
| `return Pack { s: s };`, `return E::Held(s);` | released: the literal holds another | 1 |
| `return new Holder(s);` | released: the constructor's store raised another | 1 |
| `return Pack { node: node };`, `node` an owned object | kept: the object itself leaves | not counted |

Both go through the `held_with` closure in `walk/exit_retention.rs`, which adds:

- the owners each borrow alias points into (`bindings::borrow_alias`), a counted handle
  included unless the alias holds a count itself (`Walker::each_holds_a_count`):

  ```text
   let q = s;         q took a count                 return q;   s gives its own back
   let q = s;         q is net-zero, it took none    ┐
   let l = s.leaf;    l is a part, it took none      ┴ return l;   s is kept: a leak,
                                                       filed `HandedOutPartHasNoCount`
  ```

- the name the ledger filed as holder of each binding's storage. After `out = doc;`
  the release may stay with `doc`, under the flag the two names share, so
  `return out` spares `doc` too. A counted handle is left out: its release is one
  count, not the block.

An adopted `own` parameter needs no
rule of its own: the body reads it through its entry binding, a local like any other.

A net-zero `Shared<T>` alias takes no share and owes no release, so the value it
reads is the value of its source.

`Walker::reads_through` widens an expression's
reads by the `Reach` that `bindings::net_zero_alias::sources_of` builds from the
declarations, so `return alias.child` keeps the source alive. Without that, the
source's release would land before the projection is evaluated.

A strong `Shared<T>` handle that pays its own count keeps nothing of the object
it was read out of (`HirExpr::is_counted_projection`, a pure projection such as
`o.table`). Two places ask it:

| Where | Why the count is paid |
|---|---|
| `Walker::kept_at_return`, for the returned value itself | `refcount_balance`, which runs first, prefixed the `return` with the count the caller receives |
| `ExitRetention::locals_kept_by`, for a strong handle constructor argument (`new Keeper(o.table)`, `new Holder(n)`) | the constructor stores a kept `Shared<T>` parameter with a count of its own, whatever the exit, so the binding still owes its own release |

Neither asks a receiver met deeper in the value: `return o.table.child` hands
out a pointer the shared object owns, which takes no count, and keeps `o`.

A
block tail and a `let` returning the handle itself are not covered, because no
count is proven paid there, so they keep the object as before.

### A constructor argument

`return new T(a, b)` and `let t = new T(a, b); return t;` ask the constructor
that site runs, argument by argument
(`OwnershipFacts::allocation_ctor_args`), the same rule the escape analysis reads.

| The argument | At the exit |
|---|---|
| a scalar, or a buffer of scalars, that the constructor keeps nowhere | released: the object holds no pointer to it |
| one the constructor stores or declares `own`, or one of an unresolved constructor | kept |
| a function value | kept: a callee may store it past the frame |
| anything that can reach other storage (an array of objects, an object, a `string`) | kept |
| a strong `Shared<T>` handle | released, as in the table above |

The fourth row does not read the retention fact. A stored parameter is followed
by that fact, a stored element or field of one is not (`self.first = nodes[0]`),
so releasing `nodes` would free what the returned object points at. It errs
towards a leak.

## The order of one batch

Every exit, jump, fall-through and unwind edge writes its releases from an
`ExitChain` (`walk/exit_chain.rs`), in three steps:

1. `ExitChain::sparing` builds the chain. It drops the entries that release a spared
   binding or do not run on this edge (`ExitPaths`), and cuts after the first user
   code that always leaves.
2. `Walker::mark_release_order` (`ledger/release_order.rs`) marks, for that chain, which
   releases cannot be the one that frees a shared object (the `ruled_out` field of
   `Walker`).
3. The entries are written in order, each release behind its drop flag when it has one.

| `CleanupEntry` | Runs on |
|---|---|
| `Release`, `Defer` | every exit |
| `ReleaseAfterTasks` | normal exits only: an unwind edge leaks it |
| `ReleaseOnRaise`, `ReleaseWrittenField` | unwind edges and `throw`s only |

**Only the last release of a shared object can reach zero.** Two bindings that alias one
`Shared<T>` allocation each hold a share, so a release whose root has a later release in
the same chain is ruled out. The mark is per chain, not per function: a release an
enclosing frame still holds is never counted, and a release wrongly marked emits no free.

A raising site also reads a cleanup-set identity (`cleanup_set_of`): a list of releases
shares it with its twins, while an empty list, or one holding a `defer` body or a written
field's release, answers `CleanupSetId::UNSHAREABLE`.

## The return path

`Walker::handle_return` (`walk/return_exit.rs`) flushes every frame at a `return`.
It first stamps the throwing calls in the returned expression, then picks one of
three shapes:

- a value of plain data (`ExitRetention::leaves_as_plain_data`: a number, an enum
  with no payload, a struct of those) that reads through a local while an owning
  binding is in scope is hoisted into a temporary, the owning bindings are released,
  and the temporary is returned. A copy of plain data cannot alias freed storage;
- a value hiding a freeable scratch is hoisted, and every binding it does not alias
  is released;
- otherwise every binding the value reads (`read_at_exit`) is spared, and the chain
  decides where the value runs (below).

The block-tail mirror, `block_tail::value_then_releases`, applies the same rules
to a single block frame. The tail rules are on
[`match-and-value-blocks.md`](match-and-value-blocks.md#value-position-blocks).

### A returned object taken out of its container

Before the three shapes, a `return` may take its object out of the container that
holds it, so the container's release no longer reaches it and the exit keeps nothing
for it. The value is bound to a temporary, the place is emptied, and the temporary is
returned:

| The value | The container | The rule |
|---|---|---|
| `arr[i]` at a stable object slot | an array whose teardown walks its slots | `elements::taken_element` ([elements.md](elements.md#a-returned-element)) |
| `b.leaf`, or `t` after `let t = b.leaf;` | a holder declared `new C(..)` | `fields::taken_field` |

A field is taken out only when nothing else can reach the holder or the object, and
nothing can read the emptied field:

1. the holder is never bound again, and appears only as the receiver of a field read
   or of a store into a field: no call, alias or move;
2. its class's teardown is the synthesised field release, base chain included
   (`Finalization::FieldRelease`), so no user `drop()` reads the field;
3. the field is read once and never stored into, and the name is read once and never
   bound again;
4. the value is an object, and the function is not a machine.

```
let b : Branch = new Branch(new Leaf(5));
let t : Leaf = b.leaf;
let __ret = t;          // the object, bound
b.leaf = null;          // the destructor skips the field
release(b);
return __ret;           // the caller owns it alone
```

`program::returns_fresh` reads the same answer to make the caller the owner: a path
that takes its object out is `SoleOwner`. The walk answers over the body
`stores::first_store` folded, which only turns stores into declarations, so every path
`returns_fresh` proves is one the walk empties; one it did not prove leaks the
object, never releases it twice
(`tests/samples/compile_pass/memory/field_returned_out_of_a_released_holder.axle`).
A name relayed into a second one, a holder handed to a call, and a getter call kept
as a call keep the holder alive instead, and leak it.

## The throw path

`Walker::handle_throw` (`walk/throw_exit.rs`) asks the frames for `raising` with the
class the `throw` names. Three things are settled before anything is emitted:

1. the throwing calls in the value are stamped, with the bindings live there;
2. `HirThrowStmt::value_owned` is asked of the value as the source wrote it;
3. every local the value reads is spared, both from the chain and from the
   withheld levels: the value leaves the frame with the exception, and one of
   those locals may be it.

The chain is the released half of the `Raise`, and the withheld half becomes
`HirThrowStmt::withheld` ([`unwind.md`](unwind.md)).

## Where the value of an exit runs

A `return` and a `throw` run their chain before the terminator, and the terminator
evaluates the value. One rule, `ExitChain::value_order` (`walk/exit_value.rs`),
decides for both whether the value stays there. It is asked of what the chain holds
and of where a raise from the value goes (`ValueReach`, read by
`Walker::value_reach` from the same `raise_of` that built the chain):

| The chain holds | A raise from the value goes | The value |
|---|---|---|
| nothing | anywhere | stays in the terminator: no temporary is paid |
| a `defer` body or a `finally` | anywhere | runs first: that is user code, and `return x` would report what it wrote. A literal stays: it reads nothing |
| a release | into a `try` or `finally` of this frame | runs first: the handler reads the bindings the chain releases, so they must still be alive |
| a release | out of the frame, or nowhere | stays in the terminator |

A `finally` receives every raise, so a pending `finally` keeps the hoist for a value
that raises.

`Walker::leave_with` carries the decision out and stamps the value's raising sites to
match, through the one door `stamp_throwing_calls_past`:

| Order | Stamp |
|---|---|
| value first | everything live, since the chain has not run |
| value in the terminator | what the chain left: the edge replays no binding the chain already released |

So a raise that leaves the frame is not a reason to hold the value behind a
temporary. `return f(x)` stays a call in the terminator, keeps the `tail` qualifier
`tail_call` reads from the `Return(Some(Call))` shape, and the frame's bindings are
released before the call, not after it returns.

A value bound first sits in a temporary read under the value's own span. The
temporary owes nothing at the exit: a `return` hands it to the caller, a `throw` to the
exception. While user code of the chain is still to run it does owe a release, on the
edges where that code abandons it.

The chain is what this exit runs, so a binding below the floor of a `try` that
receives the `throw` does not count. A `throw mk()` whose only live owner was
declared before its `try` keeps the call in place. The block tail needs no such
stamp: it pops its frame before it stamps, so the stack already says what is left.

A constructor that declares no `!` still counts as raising: every allocation that
calls a constructor is a raising site (`axle_sema_facts::cfg::unwind`), the direction
that pays a temporary under a `try` and never a double release.

A `throw E(..)` with something to release under a receiving `try` therefore binds its
allocation first.

A lambda is a leaf of that reading: its body raises into its own frame.

Guards, one per exit, each run with the allocation counter:

| Exit | Sample (under `tests/samples/compile_pass/exceptions/`) |
|---|---|
| `return g()` from a recursion, and inside a `try` whose `catch` reads the local | `unwind_recursive_owned_local_released_once.axle` |
| `return f(x)` keeps the `tail` qualifier after the release, and a raising call's edge replays nothing the chain released | `return_call_after_release_stays_a_tail_call.axle`, `exit_value_ir.rs` |
| `throw mk()`, `throw E(..)` whose constructor raises, inside a `try` whose `catch` reads the local, and from a `finally` | `throw_raising_value_releases_once.axle` |

## See also

- [`ledger.md`](ledger.md): the releases an exit emits, and the filing that makes each one once.
- [`unwind.md`](unwind.md): the raising sites, which `raising` answers for.
- [`match-and-value-blocks.md`](match-and-value-blocks.md): the block-tail rules that share this walk.
- [`../drop-insertion.md`](../drop-insertion.md): the index.
