# Unwinding into a `try` of the same frame

**What.** What an exception releases when a `try` of the same function catches it.
The exception does not leave the frame, and the catch clause still reads every
binding declared before the `try`. So the release is bounded: only what the `try`
body declared may go.

**Why.** A release that reaches below the `try` frees a local the handler reads,
and the scope exit then frees it again. A release that stops too high leaks. The
bound must therefore name exactly the scope the exception is received at.

**How to read it.** `drop_insertion` decides the bound while walking the body, and codegen only replays the list stamped on the site.

```text
 walker enters a try body ─► ExitFrames handler (Walker::exits)
 raising site / throw ─► floor = innermost try that RECEIVES what is raised
                      ─► stamp the releases above the floor (UnwindCleanups)
```

## In the code

| Step | File (under `crates/2-sema/`) | Entry point |
|---|---|---|
| Who receives a raise | `axle_sema_passes/src/hir_passes/memory/drop_insertion/unwind/unwind_reach.rs` | `TryFrame::{open, receives}` |
| Exit frames | `axle_sema_ownership/src/exits` | `ExitFrames::raising` |
| Stamp | `axle_sema_passes/src/hir_passes/memory/drop_insertion/walk/walker_ops.rs` | `stamp_throwing_calls` |
| `throw` | `drop_insertion/walk/throw_exit.rs` | `Walker::handle_throw` |

Related: [`destructors.md`](destructors.md) (index),
[`propagated-exception.md`](propagated-exception.md) (the exception that leaves the
frame, and the levels a `finally` withholds).

## Which `try` receives a raise

`drop_insertion::unwind::unwind_reach::TryFrame` is what one enclosing `try` body
receives. `TryFrame::open` reads the clauses of the `try`:

| The `try` | Receives |
|---|---|
| carries a `finally` | every class (`Caught::Anything`): the `finally` is read before the clauses, and it may read below any floor |
| a clause names no class at all | nothing from that clause |
| a clause's type is not a class (an unreadable clause) | everything: the `try` receives the whole raise rather than the part it could read |
| clauses that name classes, no `finally` | the classes named (`Caught::These`) |

`TryFrame::receives(raised)` answers the question for one raise:

| Raised | Answer |
|---|---|
| anything, or an unknown raise | receives |
| `Raised::These(classes)`: a `throw` names its class exactly (`HirThrowStmt::thrown_class`) | a clause names the raised class or one of its ancestors, since a clause accepts a class and every subclass of it |
| `Raised::Declared(classes)`: a callee's `! Fault` declaration, an upper bound | a clause above a declared class, **or** a clause below it, since the callee may raise any subclass |

The second half of the declared case matters. A callee declaring `! Fault` may raise a subclass of `Fault`, so `catch e : Sub` around the call handles some of what it raises and lets the rest leave. A `try` that answered "no" for the clause below would release the whole frame on the edge into a handler that then runs, and the scope exit would release it again.

The `try` therefore receives the site whenever a clause sits on either side.

The floor is `ExitFrames::raising` over those answers. Where the receiving `try`
does not take the whole raise, the bindings below its floor are the site's
**withheld** levels: one per enclosing `try`, replayed at that `try`'s rethrow tail
when no clause matched and the exception leaves it (see
[`propagated-exception.md`](propagated-exception.md)).

## Ignorance reads as "receives"

A floor that is too low releases a binding the handler still reads. A floor that is
too high leaks. When sema cannot read the relation, it answers the safe direction for
the handler and receives:

- an unresolved callee;
- a callee that declares no `throws` at all;
- a clause whose type names no class;
- a `try` carrying a `finally`.

Each of these is a case the pass cannot prove narrow, so the `try` takes the site.
The binding that could be released too early is then kept, which leaks on the
leaving path at worst. It never releases a binding a handler reads.

## The clause relation is read upwards

`HirProgram::catch_closure` answers "which classes does this clause accept" **downwards**, and codegen's catch dispatch is emitted from it. Its index is stamped by the analyses table, which runs after `drop_insertion`: read there it is empty, so a `catch _` would receive nothing and the `try`'s entry buffer would be released on the edge into the handler.

So `drop_insertion` walks the **raised** class's `base` chain upward (`axle_hir::program::base_chain_walk`, which `catch_closure` is built from) and looks for a clause class on it: the same relation, asked where its evidence is final.

## An empty list is a decision

**A site is decided by its first reading, and an empty list counts.** `let v = f() catch _ { … };` lowers to a value-position block holding the `try`, rewritten (`rewrite_value_blocks`) before the declaration around it. The call is read once under the `try`'s floor and again as part of the initialiser at the frame's floor.

If the second reading could fill the first, the edge into the `catch` would release `outer` and the scope exit would release it again. `drop_insertion::run` drops empty entries before the map reaches the program.

The stamp is `UnwindCleanups` on the raising node (`walker_ops::stamp_throwing_calls`).
A site with no live owned binding is stamped with an empty list.

## What a `throw` releases

- `Walker::handle_throw` releases the bindings above the floor of the receiving `try`.
- The thrown value's own reads are left out: one may be the exception in flight.
- A `throw` no `try` of the frame receives leaves the function, and every binding goes.
- A thrown value with a raising site received by a `try` of the frame is evaluated **before** those releases, since that handler reads what they free. A site that leaves the frame stays in the `throw`, and its unwind edge replays only what the releases left
([`exits.md`](../../sema/transforms/drop-insertion/exits.md#where-the-value-of-an-exit-runs)).

## Guards

Each direction of the bound has a sample:

| Direction | Sample (under `tests/samples/compile_pass/`) |
|---|---|
| a `throw` keeps the locals declared before the `try` | `control_flow/throw_caught_in_same_frame_keeps_outer_local.axle` |
| a call that throws into the `try` releases what the body declared | `control_flow/call_throws_into_same_frame_try_frees_try_local.axle` |
| a `catch` expression leaves the frame's locals alone | `control_flow/catch_expression_keeps_outer_local.axle` |
| a `catch` on a subclass of a declared throw keeps the outer local | `control_flow/catch_subclass_of_declared_throw_keeps_outer_local.axle` |
| a declared throw past a subclass catch leaves the frame | `control_flow/declared_throw_past_subclass_catch_leaves_the_frame.axle` |

Unit tests of the relation sit beside `unwind_reach.rs`
(`test_open_with_no_clauses_receives_nothing`,
`test_open_with_an_unreadable_clause_receives_everything`,
`test_open_with_a_finally_ignores_what_the_clauses_name`).

## See also

- [`propagated-exception.md`](propagated-exception.md): when the exception leaves the
  frame, and what a `finally` holds back.
- [`exit-chain.md`](exit-chain.md): the chain the normal exit runs.
- [`../../codegen/lowering/exceptions.md`](../../codegen/lowering/exceptions.md): the catch dispatch codegen emits for the handlers.
