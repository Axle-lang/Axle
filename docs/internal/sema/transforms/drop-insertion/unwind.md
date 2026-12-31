# `drop_insertion`: unwind edges and withheld levels

Part of [`drop_insertion`](../drop-insertion.md).

**What.** When a site raises, which owned locals its unwind edge releases, and which
wait for an enclosing `try` to rethrow.

**Why.** The raising edge bypasses the statement list, so the scope-exit cleanups
there never run on it.

**How to read it.** The raising sites, the replay lists, the withheld levels, then the
fields a raising constructor wrote. The exit side of the same walk is on
[`exits.md`](exits.md).

```text
 let a = new A();                      site carries:  replay = [release a]
 try {                                                withheld[0] = [release a]  (below the try)
     let b = new B();                  replay   = [release b]
     risky();  ─── raises ──► replay b ─► catch / finally ─► unhandled? ─► withheld a ─► caller
 } finally { … }
```

## Unwind edges

`stamp_throwing_calls` (in `walk/walker_ops.rs`) records, for each raising site, the owned
locals that are live there. The walk keeps the lists in a side map;
`unwind/unwind_stamp.rs::stamp_node_unwind_cleanups` copies each onto its node once the
mutable borrow of the functions ends. A node the walk never reaches replays nothing: a
leak on the throwing path, never a second release. The raising nodes are the shapes `axle_sema_facts::cfg::unwind`
names:

- every throwing `Call`;
- every allocation that invokes a constructor (`HeapAlloc`, `StackAlloc`,
  `ArenaAlloc`, `SharedAlloc`);
- every `Await` and `AwaitTimeout`, because they poll for a throw after the runtime
  consume;
- every launch (`Spawn`), which raises when the platform refuses to start it (a task,
  or a `Thread::run`);
- every `super(…)`, which runs the base constructor. It is a statement, so
  `stamp_super_call` stamps it in place and `HirStmt::unwind_cleanups` reads it.

`axle_sema_facts::cfg::unwind` names the expressions once, for the four passes that touch the
lists.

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
  - A machine has none: its locals move into the coroutine frame after this pass.

### What a statement still owns when an operand raises

A name leaves when the node that takes it runs, after every operand of that node. The walk
answers for the whole statement: ahead of it, it takes the name's release off, or sets its drop
flag. An operand that raises in between abandons a value nobody took, so its edge says what the
statement no longer does (`unwind/still_owned.rs`).

```text
 let k = new Pair(own n, boom());

   n is read ──► boom() ──► Pair takes n ──► the constructor runs
                   │                             │
                   raises                        raises
                   ▼                             ▼
             n is the frame's              n is the object's
             its edge releases it          its edge leaves it alone
```

| How `n` leaves | What the walk did ahead of the statement | What the edge of `boom()` runs |
|---|---|---|
| on every path of its block | took its release off | the release, at its old place in the order: the last declared goes first |
| on some paths, behind a drop flag | `flag = true;` | `flag = false;`, then the guarded release every edge has |

A handler of the frame that resumes past the statement finds the flag clear, so the scope exit
releases `n`.

A site runs ahead of the taking in two ways:

- it is among the operands of the node that takes the name, on either side of it:
  `late(boom(), own n)`, `take(own n, boom())`, `Slot::Full(n, boom())`, and the arguments of
  `super(own n, boom())`, a statement that takes them like the `new` of its base;
- it is on the spine of the statement, before that node: `boom() + take(own n, 2)`.

| Left with the statement's own answer | Why |
|---|---|
| a site under a `try` of the statement, `take(own n, boom() catch _ { 8; })` | the handler resumes inside the statement, which then takes `n`: a release on the edge would be the first of two |
| a site inside a deferred body | it runs at an exit, after the statement |
| a member that parts from its set's value | its mark chose between two flags, and which one it set is lost: a leak |
| a flagged name of a coroutine | the value was moved out of its frame slot when the flag was set, and the release reads the slot: a leak |

Guards: `unwind/still_owned_tests.rs` reads the edge of each call, and
`tests/samples/compile_pass/memory/an_object_given_away_is_released_when_a_later_argument_throws.axle`
holds the balance.

### Fields a raising constructor wrote

A constructor that raises leaves the block its allocation obtained to the caller, and the
object is not built, so its destructor does not run.

A field the constructor already wrote would leak with it. The destructor cannot release
it: it would run the author's `drop()` on an object never built, and read fields no store
reached.

What can be said is which stores dominate a raise.

A store `self.f = v` that is a statement of the constructor's own body runs before every raise
that follows it in that body. The walk (`fields/written_fields.rs`) files one
`CleanupEntry::ReleaseWrittenField` at that store, holding the field's release as the
destructor builds it (`synth_destructors::field_cleanup`, over the store's own `self`). The entry is
owed at **raising exits only** (`ExitPaths::RaisingExitsOnly`): `raise_of` keeps it, and
`batch`, the one door every emitter passes through with its `ExitEdge`, drops it from a normal
exit, where the object is built and its destructor owns the field.

| Shape in the constructor | The raise releases |
|---|---|
| a store, then a raise (a `throw`, or a call that raises) | the field's current value |
| a raise before the store | nothing: the slot was never written |
| two stores, a raise between | the first field only |
| a field stored twice, then a raise | the value it holds, once; the displaced one is the overwrite reclaim's |
| a `Shared` or a `Weak` stored, then a raise | the count the field holds, whoever else names the object |
| a store in a branch, a loop or a `try` | nothing: the store does not dominate the raise, a declared leak (`FieldWrittenOffSpine`) |
| `super(..)` that raises | nothing: the base constructor releases its own |
| `super(..)`, then a raise | the fields the class wrote, then every field its base classes declare |
| a receiver the constructor parks | nothing: neither the block nor a field (`ReceiverParked`) |

`super(..)` counts as a store of each field the base classes declare:

```text
 super(new Node(1))      Base wrote `low`            ──► file the release of `low`
 self.high = new Node(2) Derived wrote `high`        ──► file the release of `high`
 throw                   the object is not built     ──► release `high`, then `low`
```

A field the base left unwritten may be null, and only in an object zeroed first, where the
release skips it (E0740 refuses any other).

Which fields owe the release is `HirFunction::unwind_owner`, `Allocation { fields }`: the
kernel's `decide_unwind` over what the field plan names for the class
and for its base classes (`FieldPlan::fields_released_on_raise`):

| The field holds | Named when |
|---|---|
| an object, an array, a text, an enum | the field is the only name of the value: one handed on, aliased out or moved in from something else is not |
| a `Shared` or a `Weak` | always: the count is the field's own |

It is stamped in the prologue, right after the plan is solved, and read by the walk to file
the entries. A `try` inside the constructor withholds the entry like any scope entry below its floor: it runs
only if the exception leaves the frame. Each entry is filed `Released` in the
constructor's `FieldDecisions` table (`FieldScope::Constructor`), and a named field the
body writes only off its own statement list is filed `Leaked { FieldWrittenOffSpine }`.
`check_written_fields` closes the pass against the verdict, both ways: an entry the
verdict does not name is an internal error, and a named field on the list that no entry
covers is left unfiled by the close. Both the declared leaks and the unfiled fields are
listed under `AXLE_OWNERSHIP_AUDIT`, by `release_audit` alone.

A site is stamped with the bindings live when it is reached. An exit evaluates its value
either ahead of its chain or after it, and the stamp follows:

- a value run first is stamped with everything live;
- a value left in the terminator past the chain (`stamp_throwing_calls_past`) is stamped
  with what the chain left, so the edge never replays a binding the chain already released.

A `return` and a `throw` share the rule, `ExitChain::value_order`
([`exits.md`](exits.md#where-the-value-of-an-exit-runs)). The value runs first only when
a `defer` is pending or a `try` of this frame may receive the raise.

There, a `throw mk()` binds the call into a temporary, runs its releases, and throws the
temporary. A binding is released by the call's edge when the call raises, and by the
releases when it returns, never by both.

The release lists of one site are built, not emitted, by `active_unwind_decs`
(`walk/walker_ops.rs`), minus the entries the chain it follows already ran. The same `release_batch` that emits an exit batch builds
them, so an entry the exit would release is in the list the unwind edge replays. A
`Future<T>` cancel is one such entry: see
[`off-ledger.md`](off-ledger.md#on-the-unwind-edge).

## Guards

Guard: `test_throwing_call_with_live_owned_local_is_stamped_for_unwind`
(`axle_sema/tests/pipeline/invariants.rs`),
`test_throwing_calls_replay_only_the_owners_live_at_each_call` (`exit_paths_tests.rs`)
and the two tests of `unwind/unwind_stamp.rs`.

## Limits

This page carries no limits row of its own. The index's
[combined table](../drop-insertion.md#limits--uncabled) lists the limits of the whole pass.

## See also

- [`exits.md`](exits.md): the normal-exit side of the same `Raise` split.
- [`off-ledger.md`](off-ledger.md): the `Future<T>` cancel on the unwind edge.
- [`../drop-insertion.md`](../drop-insertion.md): the index.
