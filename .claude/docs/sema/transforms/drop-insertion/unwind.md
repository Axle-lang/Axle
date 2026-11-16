# `drop_insertion`: unwind edges and withheld levels

Part of [`drop_insertion`](../drop-insertion.md). This page answers one question: when a
site raises an exception, which owned locals must its unwind edge release, and which
of them must wait for an enclosing `try` to rethrow. The exit side of the same walk
is on [`exits.md`](exits.md).

## Unwind edges

`stamp_throwing_calls` (in `walk/walker_ops.rs`) stamps each raising site with the owned
locals that are live there. The raising nodes are the shapes `axle_hir_facts::cfg::unwind`
names:

- every throwing `Call`;
- every allocation that invokes a constructor (`HeapAlloc`, `StackAlloc`,
  `ArenaAlloc`, `SharedAlloc`);
- every `Await` and `AwaitTimeout`, because they poll for a throw after the runtime
  consume;
- every launch that the platform refuses to start (a task, or a `Thread::run`).

The node carries the owned-local cleanups that are active at its site. A call carries
them on its `CallEffect`, and the other raising nodes carry them on their
`UnwindEdge`. Codegen replays them on the unwind edge taken when no `try` encloses
the site.

- Each list is interned per function by the released locals, in order. The interned
  list gets a `CleanupSetId`, stored beside the statements in `UnwindCleanups`.
- A list that holds a `defer` body is never interned. A `defer` body is user code, and
  a second site would run it against its own frame. Such a list gets an arm of its own.
- Codegen emits one unwind arm per set. Sites that carry the same id share one arm.
- A **call** inside a `try` also carries `UnwindCleanups::withheld`: the cleanups of
  the scopes below the floor the site's own list stops at, as one `WithheldLevel` per
  enclosing `try`, innermost first. A level holds the scopes opened before that `try`
  and after the one around it.
  - A level is owed when the exception leaves that `try` unhandled, after its
    `finally`: its clauses may read those locals, and nothing further out can name
    them. Codegen's exit release replays each level at that `try`'s rethrow tail (see
    [`../../../codegen/lowering/exceptions.md`](../../../codegen/lowering/exceptions.md)).
  - A site no `try` receives has floor `0`: its own list releases every scope, so
    it carries no level and nothing is released twice. A site whose levels are all
    empty carries none either.
  - The split is the kernel's (`Raise::released`, `Raise::withheld`): the lists name
    every scope entry exactly once. An operation the frames refuse is a drifted walk
    and is reported as `drop_insertion_scope_imbalance`.
  - Each level follows the batch order of the site's own list.
- A **`throw`** statement inside a `try` carries the same levels on its payload
  (`HirThrowStmt::withheld`), built by `withheld_throw_decs` from the withheld half
  of the same `Raise` its own releases came from. A binding the thrown value reads is left out of both:
  it may be the exception itself.
  - An `async fn` has none: its locals move into the coroutine frame after this pass.

A site is stamped with the bindings live when it is reached. An exit evaluates its
value either ahead of its chain or after it, and the stamp follows: a value run first
is stamped with everything live, a value left in the terminator past the chain
(`stamp_throwing_calls_past`) is stamped with what the chain left, so the edge never
replays a binding the chain already released. A `return` and a `throw` share the
rule, `ExitChain::value_order`
([`exits.md`](exits.md#where-the-value-of-an-exit-runs)): the value runs first only
when a `defer` is pending or a `try` of this frame may receive the raise. There a
`throw mk()` binds the call into a temporary, runs its releases, and throws the
temporary. A binding is released by the call's edge when the call raises, and by the
releases when it returns, never by both.

The release lists of one site are built, not emitted, by `active_unwind_decs`
(`walk/walker_ops.rs`), minus the entries the chain it follows already ran. The same `release_batch` that emits an exit batch builds
them, so an entry the exit would release is in the list the unwind edge replays. A
`Future<T>` cancel is one such entry: see
[`off-ledger.md`](off-ledger.md#on-the-unwind-edge).

## Limits

This page carries no limits row of its own. The index's
[combined table](../drop-insertion.md#limits--uncabled) lists the limits of the whole pass.

## See also

- [`exits.md`](exits.md): the normal-exit side of the same `Raise` split.
- [`off-ledger.md`](off-ledger.md): the `Future<T>` cancel on the unwind edge.
- [`../drop-insertion.md`](../drop-insertion.md): the index.

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| `stamp_throwing_calls` stamps each raising site, and the node carries its cleanups | The walk collects the stamps in a side map, and a separate pass copies them onto the raising nodes they were keyed by. The page does not name that pass | missing | `crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion/unwind/unwind_stamp.rs` (module doc) |
