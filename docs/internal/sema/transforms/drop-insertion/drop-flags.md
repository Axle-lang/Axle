# Drop flags and the release of a name

**What.** The two decisions behind a release that depends on the path taken: whether
the exit release of a name frees the value it was given (`release_by_name`), and the **drop
flag** a local carries when it leaves only on some paths.

**Why.** A move under a branch leaves the scope exit unable to tell which path ran, and a
store after a move or a `drop` gives a name a value nobody releases. One answer
per value and one flag per value keep the readers that ask the question in step.

**How to read it.** `drop_insertion::bindings::{release_by_name, drop_flags, flag_candidates,
flagged_stores, split_store, owner_set, own_param_binding}` own the mechanism; the statements they produce are
ordinary HIR that codegen transcribes. The user-facing `drop` and the stores that re-arm a
release after one are in [`explicit-drop.md`](../../../memory/runtime/explicit-drop.md).

## In the code

Paths are under `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/`.

| Question | File | Entry point |
|---|---|---|
| Does the release of a name free this value? | `bindings/release_by_name.rs` | `CalleeReturns::release_by_name` |
| Which binding starts at `null` and owns a later store? | `bindings/null_start.rs` | `NullStarts::of` |
| Which binding starts on nothing this body releases and owns a later store? | `bindings/flag_candidates/scan/unowned_start.rs` | `UnownedStarts::of` |
| Which sets get a flag? | `bindings/flag_candidates/scan.rs` | `flag_candidates` |
| Why was a set refused? | `bindings/flag_candidates/scan/serves.rs` | `Scan::serves` |
| Which operands are doors? | `bindings/departure_doors.rs` | `DepartureDoors::at` |
| What does a declaration owe? | `bindings/flag_minting.rs` | `Walker::flag_intent` |
| Where is the flag set? | `bindings/drop_flags.rs` | `Walker::flag_moves_before` |

## Does the release of a name free its value

Two questions stand between a value and the release its name owes at the scope's exit.
The first belongs to the ownership engine; `bindings/release_by_name.rs` answers the second.

```text
 let a = <value>;
    │
    ├─ whose is it?          Premises::provenance_of     somebody else's ─► nothing to release
    │
    └─ can the name free it? CalleeReturns::release_by_name
         │
         ├─ Serves               the exit releases `a`
         ├─ ServesSomeBranches   the branch that ran says (a flag)
         └─ ServesNothing        another plan serves it, or it leaks
```

| Expression | Whose | The name's release |
|---|---|---|
| `new T(..)` | ours | `Serves`; the escape verdict and the parked receiver stay the reader's own conditions |
| `new T[n]` outside the frame's reclaim | ours | `Serves` |
| `new T[n]` the frame reclaims (stack, arena) | ours | `ServesNothing`: the frame gives the bytes back |
| a call whose callee hands its result over | ours | `Serves` |
| any other call | may be an alias | `ServesNothing` |
| an enum constructor whose payload is ours, with at least one part to release | ours | `Serves` |
| a choice whose value branches are all served, or yield `null` | ours | `Serves` |
| a choice with served and other branches | the branch that ran says | `ServesSomeBranches` (`bindings/partly_owned_choice.rs`) |
| array literal, repeat, concatenation, string concatenation | ours | `ServesNothing`: the tier is routed after this pass |
| a struct literal that takes every field over | ours | `Serves`: the exit runs the struct's destructor |
| a struct literal that only carries a field, a tuple literal | its parts' | `ServesNothing` |
| stack or arena object, `Shared`, closure | counted, or the frame's | `ServesNothing` |
| a block, a wait on a handle, a launch, a read, a scalar | not known, or nobody's | `ServesNothing` |

**Casts are looked through**, a block is not: `make()` received as a `T | null` is the same
storage.

Three more readers ask only whose the value is, and take the engine's word:

| Question | Answer |
|---|---|
| Does the binding become the one owner, whatever releases it? | `CalleeReturns::makes_a_sole_owner` |
| May the storage already have another holder? | `StorageProvenance::may_have_another_holder` |
| What does a value lost to a raising `finally` owe? | `Walker::owed_if_abandoned` |

`ServesNothing` leaks and never frees twice. Widening a row is one edit here and reaches
every reader.

The kind of an expression is read from `HirExpr::storage_origin()` (`axle_hir`), the one
exhaustive match over every expression kind. The other readers of "is this storage new" read
the same origin through their own projection, and keep only what they trust:

| Reader | Reads | Keeps its own |
|---|---|---|
| `allocation_shape` | origin, bare | nothing |
| [`Premises::provenance_of`](../../ownership-engine.md#whose-a-value-is) | origin, past casts, into parts and branches | what the reader knows of its body |
| the element proofs, for a value written into a slot | `SlotValues::moves_in`, that same answer | a new `Shared<T>` counts for the slot; a joined text does not, and a `T[N]` when each value of its literal does |
| the element proofs, for a whole buffer | `HirExpr::buffer_fill()`, past casts, blocks and address wrappers | clean temporaries, `own` parameters, awaited joins |

**An awaited call is that call.** `f(x)` in a function that waits becomes an `await` of
`f`'s machine, and `await spawn f(x)` waits for the same call on a task: both answer
`StorageOrigin::Call`, so who owns the value does not depend on how the call was run. A
wait on a handle whose launch is not in the expression answers `Awaited`, and its reader
asks `AwaitedValues`.

What a function returns is followed the same way. A local that holds a launch stands for
the value the launch resolves to, so `let h = spawn f(x); return await h;` hands over what
`return await spawn f(x);` does (`PathCtx::awaited_storage`). Awaiting a handle does
not park it (`ParkedLocals`); storing it or giving it away does.

Whether the callee hands its result over is one question too,
`CalleeReturns::hands_over_value`; a pass that tests `HirExprKind::Call` itself misses the
value in a launched function and leaks it.

A new expression kind breaks `storage_origin`; a new origin breaks every projection that
names it. No reader re-matches `HirExprKind` for this question.

## Drop flags

A departure under a branch leaves the scope exit unable to tell which path ran. A local that
owns fresh storage (an allocation, a call's handed-over result, or the storage an `own`
parameter transferred, below) and leaves **only** through
doors the walk marks in place, on some paths only, carries a **drop flag**: a boolean local the
walk mints beside the binding (`drop_insertion::bindings::drop_flags`, named `__moved$<id>`
through `naming::moved_flag_temp`). The decision is sema's and the result is ordinary HIR, so
codegen transcribes it.

### A set with no flag

`Scan::serves` (`bindings/flag_candidates/scan/serves.rs`) answers with the first
clause a set fails, as `FlagRefusal`. It asks first whether any path parts from
the value, so a set that needs no flag never reads as failing one.

| `FlagRefusal` | The clause |
|---|---|
| `OwnerUndeclared` | no `let` declares the owner |
| `NothingConditional` | no path hands it on alone; not journalled |
| `MemberOutOfSight` | a member is declared outside the owner's block |
| `Entangled` | a statement moves and stores a member, or a store copies a name |
| `StoredUnderAChoice` | a store replaces a value `let b = c ? a : d` may have named |
| `StoreInsideExpression` | a store sits inside a larger expression |
| `UnmarkedDoor` | a member leaves where the walk sets no flag |
| `StoreCannotSplit` | a store into a shared value runs on some paths only |
| `DropMeetsJoin` | a hand `drop` meets a join |

A refused set is journalled `DropFlagRefused` when some departure takes one of its
members.

### The doors

A **door** is an operand slot a value leaves its frame through. One table lists them,
`drop_insertion::bindings::departure_doors` (`DepartureDoors::at`), read off the node alone:

| Door (`DoorSlot`) | Where | Marked |
|---|---|---|
| `CallArg(i)` | argument `i` of a call that keeps it (`CallMoves::argument_holders`) | yes |
| `CtorArg(i)` | argument `i` of `new C(..)` the constructor parks, `C` a class a teardown releases | yes |
| `StoredValue` | the value of a store into a field, an array slot or through a pointer | yes |
| `EnumPayload(i)` | payload `i` of an enum constructor | yes |
| `SharedOperand` | the operand of `share`, which becomes counted storage there | yes |
| `LaunchedCallee`, `LaunchArg(i)` | what a `spawn` hands its task | never: the name carries no flag |

```text
 s.f = V        a[i] = V        E::K(V)        keep(own V)        new C(V)
      └────────────┴───────────────┴───────────────┘                  │
                           │                               does a teardown release
                           │                               what the object holds?
                           ▼                                 yes │        │ no
                 move_with(V)  ◄─────────────────────────────────┘        ▼
                   │                                     move_what_the_object_outlives(V)
                   ├─ V is a name ───────► that name leaves              │
                   ├─ V picks, or ───────► every name it may be          └─► only the names whose
                   │  is handed back       leaves                            block closes first
                   └─ V is new ──────────► nobody leaves
```

A strong-refcounted constructor argument or enum payload is co-owned, not moved, and is no
door. Two readers look at an operand, and see through different wrappers:

| Operand | The door table (`DoorSlot::doors_in`) | The move set (`CalleeReturns::locals_named_by`) |
|---|---|---|
| `own found`, narrowed from `T \| null` to `T` | sees through the cast: a door | a move |
| `{ f(); x }` | does not see through a block: no door | a move, withheld body-wide |
| `share x`, under any wrapper | sees through all of them, as the withholding it lifts is | a move |
| `yes ? x : y`, `match k { … }`, `x ?? y` | a door per branch that ends in a name | a move of each |
| `[x, make()]`, a literal | a door when the array it fills releases its objects (`elements/placed_names.rs`), none otherwise | the same answer |
| `x.me()`, `pick(x, y)` | names no single value: no door | a move of each, withheld body-wide |

A block's tail is no name the walk can mark: it rewrites a value block before the statement
holding it, and a flag declared inside the block is out of scope at the door.

A `Door` says when its name goes through it (`Passage`). A choice sits on the spine of its
statement and its branches do not, so a mark ahead of the statement would claim the name on
the paths that yield another value. The mark goes in the branch:

```text
 a[0] = t;                     Always         __moved$t = true;  a[0] = t;
 a[0] = c ? t : made();        OnItsBranch    a[0] = c ? { __moved$t = true; t } : made();
                                                     │                             │
                                   the slot has `t` ─┘      the exit releases `t` ─┘
```

A `??` whose branch is marked loses its `branchless` stamp: a mark is an effect, and a
`select` would run it on both sides.

The planner and the walk both read this table, which is the point of it:

- the planner (`bindings::moved_out` through `bindings::door_tally`, then
  `bindings::flag_candidates`) counts each name's doors, and makes a name flaggable only when
  every door is marked and none sits in a deferred body, a closure or a launch;
  a constructor door whose object this body never tears down (`MovedOutCollector::teardown_will_run`)
  refuses the name a flag, since the table lists the door while nothing walks through it. The name
  keeps its release then, unless its block closes before the object's: in
  `{ let t = make(); b = new Box(t); }` an outer `b` still reads `t`, so `t` is withheld. A
  departure `moved_out` reads where the table lists no door for the name (a value read through a
  block tail or `*&`) refuses it a flag too: the walk sets nothing there, so a flag would leave
  the exit releasing what the new holder releases. The candidate scan refuses every member that
  leaves at all and is not flaggable;
- the walk marks every door it reaches (`Walker::flag_moves_before`, `bindings::flag_in_place`)
  and records it by its name and operand slot (`bindings::door_marks`). At the end of the body,
  a flagged name whose doors the walk did not reach exactly as planned, door by door, is an
  internal error (`E0001`, `drop_flag_door_unreached`): an unmarked door is a value its new
  holder and the exit both release, and a door marked twice must not stand for it. A `finally`
  is planned once and walked again in a copy at each exit that crosses it, so each copy is
  compared alone, for the names it declares, then set aside (`DoorMarks::enter_copy`).

```
let a = new T();        let __moved$a = false;     // right after the declaration
__moved$a = true;       eat(a);                     // ahead of the statement that moves
if (!__moved$a) { release(a); }                     // every exit that releases `a`
```

| Where | What the flag does |
|---|---|
| declaration | declared clear right after the `let`; the release is filed under the name's own backing: the pre-walk's withholding does not apply to a candidate |
| a door on the spine of an expression statement or a block's tail (a call, a store) | the flag is set **before** the statement, so a callee that raises has taken the value and a handler that resumes past the call finds the flag set; an operand that raises before the callee runs clears it on its own edge ([unwind](unwind.md#what-a-statement-still-owns-when-an-operand-raises)) |
| a door off the spine (a condition, `&&`, a branch of the operand), or any door in a `let` initialiser or a `return` value | the operand `a` becomes `{ flag = true; a }` (`bindings::flag_in_place`): the flag is set exactly when the door is reached |
| scope exit, `return`, `break`, `continue`, every unwind edge | the one door that emits a release (`Walker::push_entry`) wraps it as `if (!flag) { release }` |
| a store `a = V` of storage this body owns | the old value is copied into a temp, the store runs, the copy is released behind the flag, and the flag is cleared: the name then holds a value of its own. When another name still reaches the old value the store splits it instead, or the stored name parts from it (below) |
| a store under a name still read inside the old value (`let n = p.node; p = V; n.v`) | the store splits the value, and the snapshot releases the old one at the end of the block; under a branch, in a loop or in a machine it is left unreleased (`Leaks { DisplacedValueShared }`) ([below](#a-name-that-reads-inside-the-old-value)) |
| a store of any other value | the old value is released behind the flag the same way, then the flag is set, so the exit does not release a value another owner frees. A value that reads the name may be the old value itself, and leaves it unreleased (`Leaks { DisplacedValueShared }`) |
| a door of a member that parts from its set's value (below) | the mark reads the member's own flag to choose which flag to set: `if (!own) { own = true; } else { shared = true; }` (`Walker::value_selected_mark`) |
| a `drop` of the name (`Walker::free_stmt`) | the flag is set before the release the `drop` emits, and the scope-exit release is not retracted: it reads the flag |

`drop_insertion::bindings::flag_candidates` reads the body before the walk. What qualifies a
binding is that it **solely owns** the storage its initialiser delivers, not how the
initialiser is spelled: a bare `new T(..)` / `new T[n]`, or a call whose callee provably hands
its result over (`CalleeReturns::hands_over`, the proof `let m = make();` is released under).
A call that may return an alias of an argument or of a field delivers storage someone else
owns, so its binding is no candidate. A `let` that **starts at `null`** (or with no value) and that some store makes the sole owner
of its value qualifies the same way (`bindings::null_start`): the release is filed where the
`null` is written, and a `null` releases nothing. Only a type a local's release frees outright
is admitted, so a struct held inline is not: it has no `null` to start at, and takes the flag of the next case.

```text
var t : T | null = null;     // the release of t is filed here
if (c) { t = make(); }       // what it frees, on this path
                             // exit: release(t), a no-op on the other path
```

A `let` with **no value** may have a type that admits no `null`. Its releases check for one all the
same (`Walker::release_of_object`), because the slot holds a `null` until the first store:

```text
 var x : Node;                   x = null
   │
   ├─ c ──► x = make(1);         displaced value: the null, nothing to run
   └─ else ► x = make(2);        same
   │
   ▼
 exit: if (x != null) drop(x)
```

A `var` that **starts on a borrowed parameter**, or a struct or an enum declared with **no value**, that is given a
value of this body's by some store qualifies too (`flag_candidates/scan/unowned_start.rs`). A `null` can be released for
nothing; the caller's object cannot, nor can a slot nothing was written to, so here the flag carries the difference and starts **set**:

```text
 var cur = p;               __moved$cur = true        the caller's: not ours to release
      │
      ├─ c ──► cur = make();   old value: flag set, left alone
      │                        __moved$cur = false    this body's
      │
      ├─ c ──► cur = make();   old value: flag clear, released
      │
      ▼
 exit: if (!__moved$cur) release(cur)
```

| The body | Who answers |
|---|---|
| starts on a parameter, the one store runs on every path, and nothing takes the value away on some paths | [`caller_owned_params`](withholdings.md#5-caller-owned): no flag to read |
| starts with no value, and the first statement naming it stores into it | `stores/first_store.rs`: that store becomes the declaration |
| a store under a branch or in a loop, a second store, a gift on some paths | the flag above |
| a machine | nobody: the stored value leaks |

A local qualifies when it is such a `let`, its departure is
conditional, it never leaves except through a marked door, and it has every store as a
statement of its own or a block's tail. The walk asks the same ownership
question again at the declaration (`Walker::flag_intent`), so a pre-walk answer that was too
generous costs a withholding, never a release. The flag is minted only for a dynamic array, an
owned object, an owning enum or a struct with a destructor.

Guard: `tests/samples/compile_pass/memory/conditional_own_move_releases_on_the_other_path.axle`,
`tests/samples/compile_pass/memory/conditional_own_move_of_a_call_result_releases_on_the_other_path.axle`,
and the unit tests of `bindings/drop_flags.rs` and `bindings/flag_candidates/tests.rs`.

A departure is conditional when it sits in another block than the declaration, when an earlier
`return`, `throw`, `break` or `continue` can skip it, or when it is off the spine of its statement. The spine is what runs whenever the statement runs: an expression statement or
a block's tail, a `let` initialiser, a `return` value, through a store's value and the store
itself, a call's arguments, a constructor's arguments, an enum payload, a `share` operand, the
future an `await` waits on, and both operands of an arithmetic, comparison, bitwise or unary
operator (`DepartureDoors::on_spine`). `let r = eat(a);`, `let h = new Holder(a);` or
`return await take(a);` in the declaring block always moves `a`: no flag, and the declaration
withholds the release, so the caller files none.

A loop body is another block, so `refill`, which parks `buf` in an object each turn and then
refills it, flags `buf`: the store into the object's field sets the flag, the refill releases
the value it displaces behind it (nothing, since the object took it) and clears it, and the exit
releases the last buffer.

A flag belongs to a **value**, the ledger backing it was minted for, not to a name:
`DropFlags` keys it by `BackingId`, and a name reads the flag of the backing it reaches at that
walk position (`Walker::flag_of`). Which names share a flag is the ledger's answer, never a
table beside it.

A `let alias = owner;` names the storage a second time without a second release: its
declaration joins the owner's backing (`ReleaseLedger::alias`), so it reads the owner's flag.
**One flag for the value**, set by the move of any name that reaches it, read by the one
release the ledger files for the backing. The pre-walk groups such names into an `OwnerSet`
only to prove the conditions below; the set carries no identity. It is a candidate only when
every departure of every member is a marked door and every store into a member is one
the walk can order: statements of the owner's own block (a split, below), or the stores of a
member that parts from the value (further below). A chain `let c = b;` is the same set.

A store into a member makes the set a candidate even when every departure is unconditional:
`let b = a; a = new T(); eat(b);` gives the two names two values, and only the flags keep them
apart. A set nothing departs from and no member parts from is left to the reclaim of the
displaced value, which hands it to the name that still reaches it (`reclaim/alias_handoff.rs`),
and so is an array whose slots own storage, whose split would release the buffer and leave them.

A store into one name of a value other names still reach **splits the value**
(`bindings::split_store`). Releasing the old value at the store would free what the others
still read, and leaving its release with the stored name would free the new value on the paths
that moved the old one:

```
var a = new T();   let __moved$a = false;
let b = a;
let old = a;           let __moved$a2 = false;   // ahead of the store
a = new T();
if (!__moved$a2) { release(a); }                 // every exit after the store
if (!__moved$a)  { release(old); }               // the old value, under its own flag
```

| Step | What it does |
|---|---|
| snapshot | `old` copies the value ahead of the store and joins its backing; the name that held the release hands it to `old`, registered in the owner's block |
| the stored name | moves to a fresh backing (`ReleaseLedger::rebind`); when the value is storage this body owns it is filed there and given a flag of its own, declared at the store, otherwise nothing releases it |
| the other names | still reach the old backing, so a later move of `b` sets the flag that guards `old` (`ReleaseLedger::names_reaching` is who still shares the value) |
| the exits | one emitted before the store read the old flag over `a`; one emitted after reads the new flag over `a` and the old one over `old` |

Guard: `tests/samples/compile_pass/memory/alias_set_with_a_store_releases_both_values.axle`.

A name picked by a choice belongs to no set, so a store cannot split the value for it. A name the
choice may have picked is refused a flag once a store replaces its value (`StoredUnderAChoice`):

```
 let b = c ? a : d;      a ──► [1]      d ──► [2]      b ──► [1] or [2], known at run time
 a = d;                  a ─────────────► [2]          b may still read [1]
                                                       releasing [1] here would free it under b
```

`[1]` is left, and the store says so in the journal. A choice written after the store reads the new
value and refuses nothing.

Guard: `tests/samples/compile_pass/memory/a_value_a_choice_may_have_named_outlives_the_store.axle`.

The first store must be a statement of the owner's own block, so it runs on every path that
reaches the exits after it. A later statement of that block stores into a name that holds its
value alone, an ordinary flagged store behind the flag the split gave it. A block's tail and a
member stored as the source of a copy keep the set unflagged; a store anywhere else is a member
that parts from the value, or keeps the set unflagged.

A member stored into under a branch or in a loop **parts from the value**
(`Walker::part_from_the_value`). No walk position says which value it holds at a later exit,
so the shared value's release cannot stay with it, nor go to a snapshot taken at the store:

```
var a = new T();  let __moved$a = false;
let held = a;                                    // the shared value's release, from here
let __moved$a2 = true;                           // a's own flag: no value of its own yet
let b = a;
if (c) {
    let old = a;
    a = new T();
    if (!__moved$a2) { release(old); }           // what an earlier store gave a
    __moved$a2 = false;
}
if (!__moved$a2) { release(a); }                 // every exit after the store
if (!__moved$a)  { release(held); }              // the shared value, under its flag
```

| Step | What it does |
|---|---|
| the owner's declaration | hands the shared value's release to `held`, a hidden copy that never leaves it, filed in the owner's block (`Walker::settle_parting`) |
| the member's declaration | declares the member's own flag, set: the name holds no value of its own |
| each store into the member | releases the previous value behind the own flag (nothing on the paths that never stored), moves the name to a fresh backing that answers to the own flag, files its release in the member's block, and clears the flag |
| a move of another member | sets the shared value's flag, which guards `held` |
| a move of the member itself | sets the flag of the value it holds, chosen at run time by the own flag (below) |

Which value the member holds when it leaves is a fact of the path, so the mark at its door reads
the member's own flag to choose:

```
if (!__moved$a2) { __moved$a2 = true; } else { __moved$a = true; }
eat(a);
```

The own flag is clear exactly when the member holds a value of its own that has not left: a store
clears it, a departure sets it, and the ownership flow check (E0501, E0505) refuses a read of the
member between a departure and the next store. A clear own flag at a door therefore means the
member's own value leaves, and a set one that the shared value does. A hole in that check would let
a door read a member that holds nothing; the mark would then set the shared flag, and the shared
value would leak. The mark's sets go through `Walker::flag_assignment`, so the shared flag is a
`LocalRole::DropFlag` from then on.

The member parts only when every release reads the flag of the value it frees:

| Condition | Why |
|---|---|
| the member leaves only through doors the walk marks, never by a `drop` | a `drop` withdraws the release it reaches, which is one value's on one path and the other's on the other |
| a member that leaves is not read by a returned value other than a primitive, nor by a thrown value | `Walker::handle_return` may emit the exit's releases before such a value is evaluated, so its door's mark would run after the release of `held` it decides; a primitive value is evaluated first, and a block's tail always is |
| no exit value that may name storage mentions a member of the set | the exit keeps a name, and on one path the name is the value `held` releases |
| every alias is a `let` of the owner's block written before the first store | a copy made after it, or made again by a loop, could name either value |
| every store delivers storage this body owns, or, into a member that never leaves, storage read off a parameter | the own flag stays set over a loan, so the exit frees nothing; a member that leaves would hand the loan on |
| no store gives the member another name's value, and the set has no join | the departure of the member would have to set the flag of that other value |
| the type is not an array whose slots own storage | `held` is not the proven owner of the slots |

A member that fails one keeps the set unflagged, and its stores leak. If a store gave it a
loan, the name is [withheld](withholdings.md#7-lent-on-some-paths).

In a machine a member stored into in the owner's own block parts too, where any other body
splits the value (`Scan::with_parted`, `ReleaseSlot::StaysPut`). The frame's teardown names one
slot per value; the split hands the old value's release from the name's slot to the
snapshot's at the store, so before the store the value sits in a slot the descriptor cannot list,
while parting hands the release to `held` at the declaration, before any suspension. A member
parting refuses keeps the split.

The flag is declared beside the owner, so every member must be declared in the owner's block or
inside it. A value block hides the other direction: `let words = ["ab", "cd"];` lowers to
`{ let buf = new string[2]; …; buf }`, and the block's tail makes `words` read as a copy of
`buf`, a temp whose block ends before `words` is used. Such a set is refused, the binding owns
the storage the block hands it, and a move at the binding's own depth is not conditional.

A statement `b = a;` between two names of one block joins the same way **from the store on**
(`OwnerSet::joined`, `bindings::flagged_stores`). `b` owns a value of its own until the store
releases it, behind `b`'s own flag; the store then moves `b` onto `a`'s backing
(`ReleaseLedger::repoint`), so from then on `b` owes no release and a move of `b` sets the flag of
`a`'s value, which guards the one release of the shared value.

The store's value is read through one door, `CalleeReturns::local_that_is`: the name itself, or a
call whose result is exactly one argument (`ResultAlias::Input`, as `b = a.me()` when `me` returns
`self`). A result that may name one argument or another is no join. `bindings::result_names`
withholds the argument a moved `b` takes along, and reports it a move a flag can serve when only
such exact stores reach it. It is sound only when:

| Condition | Why |
|---|---|
| both names are `let`s of the declaring block, owning fresh storage, and the store is a statement of that block | the store then runs on every path that reaches the later statements |
| `b` is stored into once and never moved before the store | the displaced value has no other name |
| `a` is never stored into | the value `b` takes stays `a`'s |
| both sets are served | a pair with one side unflagged would release the shared value twice |

A target the declaration withheld (an arena object, for instance) is not an owner, so the pair is not
a candidate and keeps leaking.

The repoint passes no release to a name still on `b`'s old value: at the store `b` holds its flagged
release, which the store withholds, or nothing. A successor there would be a release no scope
registered, so the walk reports it as an internal error (`E0001`) rather than emitting nothing.

A `for` header's `let` is a candidate like any other: the flag declaration the walk mints behind
the binding is hoisted ahead of the loop statement, since the header has no block to hold it.

A `drop` of a local is a departure like a move: it counts toward the conditional reach and sets the
flag. The flag is the value's, so `drop b` after `let b = a;` sets the flag the release of `a`'s
value reads, exactly as `drop a` does. A store after the `drop` is ordered by the flag as a store
after a move is: the displaced value is released behind the flag (nothing runs on the path that
dropped it), and the stored value starts clear, under the same flag for a lone name or under a flag
of its own when the store splits a shared value. The re-armed release ([`explicit-drop.md`](../../../memory/runtime/explicit-drop.md#a-store-after-a-drop)) answers only a name no
flag serves, so the two never answer for one value. A set a join touches is not served when dropped:
the join hands one name another set's value, whose flag the `drop` would have to follow across the
store. The reclaim of a reassigned local stands aside for a flagged name, whose store only the flag
can order. A `drop` written directly in
a `defer` or a `finally` sets the flag where its body registers ([`explicit-drop.md`](../../../memory/runtime/explicit-drop.md#what-drop-does-not-do)); any other `drop` inside one
still withholds the name.

A statement that moves the name into a callee and stores a result back into it
(`b = grow(b)`) does not disqualify it when the stored value is storage this body solely owns
(`release_by_name`: a new allocation, or a call whose callee hands its result over): the statement
orders the argument, the call and the store, so the flag is set ahead of the call (the callee owns
the old value, and the store's snapshot release, guarded by the flag, runs nothing), and the store
clears it over the new value. A result that may alias another name's storage keeps the name out.

A name assigned from another outside that shape is not a candidate, and the
declaration withholds it as before. A candidate
whose release cannot be filed under its own name when the declaration is reached is withheld
again.

What still leaks, never frees twice:

- a name that is not a candidate (the list above): the value leaks on the path that did not
  move it;
- a name of a coroutine, or one that parts from its set's value, given away beside an operand
  that raises: the flag is already set, and the edge cannot clear it
  ([what a statement still owns](unwind.md#what-a-statement-still-owns-when-an-operand-raises));
- a name leaving through a launch, or through a door inside a deferred body or a
  closure: it carries no flag and keeps the body-wide withholding;
- an `own` parameter also handed on by a position that is no marked door (a `return`, a
  `throw`, a capture, `&p`, a launch), written by the body, of a machine, or an array whose
  slots own storage: it keeps the body-wide withholding (below);
- a store under a branch, in a loop or in a machine, when a name still reads inside the value it
  displaces;
- a store of a value this body does not own into a name no other name shares: the displaced
  value leaks;
- a member stored into under a branch or in a loop that is dropped, that leaves inside a value
  the exit's releases may run ahead of, that an exit value naming storage names, that a later copy
  names, or whose slots own storage: the set keeps no flag;
- the slots of an owning-element array a split hands to its snapshot: the snapshot is not the
  proven sole owner of the slots, so its release frees the buffer and leaves them.

### A name that reads inside the old value

`let n = p.node;` gives `n` no share of what `p` holds: releasing it at `p = V;` would free the
object `n` still reads. `bindings::read_past_store` lists those stores before the walk, from the
lives of the names ([views](reclaim.md)). Every store into a local asks it first, flagged or
not: one that needs no flag leaves the old value unreleased when somebody reads on.

```text
 p = V;     p carries a flag
  │
  ├─ no name read out of p is alive past the store ──► the old value is released here
  │
  ├─ an owner took a part of p (`h.node = p.node`) ──► left unreleased: `h` frees that part
  │
  └─ `n` is, and the store is ─┬─ a statement of p's own block ──► it splits the value:
                               │                                   `old` releases it at the exit
                               └─ under a branch, in a loop, ────► left unreleased, and the
                                  in a machine                     journal says so
```

| `n` was given | Read out of `p` |
|---|---|
| `p.node`, `c ? p.node : x`, `[p.node]`, `q.leaf` where `q` was read out of `p` | yes |
| `p.count`, a number | no, it is a copy |
| `build(p)`, when the callee hands its result over | no |
| `p` itself, by a `let` | no, the ledger follows both names (a split, above) |
| what a pattern binds in `match (p) { … }`, the whole value included | yes, no pair follows it |
| a payload the pattern took away (`binder_owns_payload`) | no, the enum's slot is cleared |

An exit that hands `n` out spares `old` as it would have spared `p` (`Reach::extend_readers`).

Guard: `tests/samples/compile_pass/memory/a_part_read_past_a_store_outlives_what_the_store_replaces.axle`,
`tests/samples/compile_pass/memory/what_a_match_binds_is_readable_after_its_source_is_replaced.axle`.

### An `own` parameter handed on along some paths

`fn f(own a : Node, c : i32) { if (c > 5) { return eat(a); } return 0; }` owes `a` on the path
that skips `eat`. A flag belongs to a local and is planned over the untouched body, while the
entry binding a claimed parameter is released through is written later (`Walker::enter_body`). So
`drop_insertion::bindings::own_param_binding` binds such a parameter first, right after the
declarations are folded and before any per-body fact is read:

```
let __owned_a = a;                         // LocalRole::TransferredParam
if (c > 5) { return eat(__owned_a); }
```

The binding is then an ordinary flagged local: the candidate scan reads its role as owned storage,
`Walker::flag_intent` mints its flag (`Walker::adopted_params` answers for the transfer), and
`Walker::adopt_bound_params` files the transfer against the parameter's backing instead of
minting a second binding.

A hand-off is also conditional when a `return`, `throw`, `break` or `continue` written earlier can
skip it, whatever block it sits in (`flag_candidates::early_exits`, read in walk order; a block's tail
counts after its statements). `if (n == 0) { return; } descend(own a, n - 1);` hands `a` on in the body's
own block, yet the early `return` leaves with `a` still owed, so the binding is flagged and that path
releases it. An exit written after the hand-off skips nothing and changes no verdict. The same rule
serves any local, not only a parameter.

A parameter handed on along every path needs no flag, but owes its value until then:
`let k = risky(); return eat(own a, k);` abandons `a` when `risky` raises. The same binding serves
it, and the plan reads it as a fresh local that leaves later
([unwind](unwind.md#what-a-statement-still-owns-when-an-operand-raises)): every exit ahead of the
statement it leaves by releases it.

```text
 fn pass(own a : Node) : i32          let __owned_a = a;
                                        │
     let k = risky();                   │ raises ──► release(__owned_a)
                                        ▼
     return eat(own a, k);            the release is taken off, `eat` owns the object
```

| `own` parameter | Bound for this shape |
|---|---|
| an object handed on past something that may raise | yes |
| an object named by a `drop` | no: it leaks when a raise comes first |
| an array | no: an array carries no departure verdict, as for a local |
| an object of a coroutine | no: its frame owns the parameter |

For the first shape, a parameter is bound only when every position that hands it on is a door the walk marks, which is
asked of a copy of the body: bound there, every door of the binding must be one the walk marks
(`MovedLocals::flaggable`), and with those doors taken out the capture walk
(`captured_params_policy`) must no longer find the parameter handed on. Any other position the
capture walk lists keeps the withholding, which leaks and never frees twice. An element or field
address (`&a.f`, `&xs[i]`) is not such a position: under this pass's policy it is a read of its
place, followed by the binding's release like a local's. The binding is
written for a dynamic array whose slots own no storage or an owned object, never written by the
body, outside a receiver and a machine.

A binding of a machine is planned like any other. The flag is a body local, so the
frame rewrite (`machine_lowering`) gives it a field beside the binding: it survives a suspension, and
every guard that reads it, in the statement stream or on an unwind edge, addresses that field.

A flag every set of which is written right before the statement the value leaves at (a door, a
`drop`) is stamped `LocalRole::DepartureFlag`; any other set (a name given a value it does
not own, a `finally` drop settled ahead of the `try`) stamps it `LocalRole::DropFlag`. The coroutine
teardown clears a departure flag's slots where it is set, so the release it guards stays on the
descriptor; the rules are in [`../../../concurrency/frame-teardown.md`](../../../concurrency/frame-teardown.md).

### A field a struct literal carried

A flag can stand for a field rather than a name. A struct literal that carries a field for its own
owner empties it before the struct's destructor runs, and a later store of a fresh object into that
field takes it over. `walk::carried_fields` declares the field's flag set with the struct, clears it
after a store that takes the field over, sets it after any other store, and reads it at each exit
before emptying the field. Declared set, the flag is a `LocalRole::DropFlag`, and it guards a store
of `null`, never a release. The table of cases is in
[`aggregates.md`](../../../memory/ownership/aggregates.md#who-releases-the-value).

## See also

- [`../drop-insertion.md`](../drop-insertion.md): the index of the pass.
- [`withholdings.md`](withholdings.md): the body-wide withholdings a flag refines to a path.
- [`ledger.md`](ledger.md): the filing door these flags guard.
- [`reclaim.md`](reclaim.md): the reclaim of a reassigned local, which stands aside for a flagged name.
- [`../../../memory/runtime/explicit-drop.md`](../../../memory/runtime/explicit-drop.md): the `drop` statement and the stores after it.
- [`../../../concurrency/frame-teardown.md`](../../../concurrency/frame-teardown.md): the departure-flag teardown of a coroutine.
