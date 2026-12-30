# Flow lattice — E0501 to E0506

**What.** A dataflow analysis that tracks each owned or borrowed binding through a function and reports use after move, double move, use after `drop` and hand-overs the function has no right to make.

**Why.** A flat counter cannot see a move taken on one path and not on another, and loops make it harder. A lattice with a join (`meet`) at each branch answers both, in one pass over the function.

**How to read it.** Each binding (`BindingKey`) carries one state; the walker updates it at each node. Consumption moves a binding to `Consumed`, a join where only one path consumed gives `MaybeConsumed`, and a later read is an error.

| Question | Section |
|---|---|
| What does code E05xx mean? | [Codes](#codes-the-walker-emits) |
| How are two branches joined? | [The lattice](#the-lattice) |
| `let b = a; eat(own a);` | [A given object has other names](#a-given-object-has-other-names) |
| Loops, `break`, `continue` | [A loop is a cycle](#a-loop-is-a-cycle), [A jump goes where it leads](#a-jump-goes-where-it-leads) |
| `catch` | [A handler starts where its `try` can raise](#a-handler-starts-where-its-try-can-raise) |

## In the code

All paths are under `crates/2-sema/axle_sema_passes/src/hir_checks/ownership/flow/`.

| Step | File |
|---|---|
| Lattice and join | `binding_state.rs`, `state.rs` |
| The structural walk | `walk/` (`stmt.rs`, `expr.rs`, `branches.rs`) |
| Loop fixpoint | `walk/branches.rs` (`walk_loop_fixpoint`), on `axle_sema_kernel::dataflow::loop_cycle::settle_loop_cycle` |
| Other names of a binding | `dependents/`, `gifts.rs` |
| Right to `share` / `unshare` | `transition_right.rs` |
| Messages | `diagnostics.rs` |

The lattice, the walk and the `meet` are this analysis's policy. The loop convergence rides the kernel door built on `iterate_to_fixpoint`, beside `may_throw` (`propagate`) and `returns_owned_string` (`grow_fixpoint`).

## The lattice

Each binding holds one of these `BindingState` values (`flow/binding_state.rs`) at every program point:

```
              ┌─────────┐   ┌───────────┐
              │LiveOwned│   │ LiveBorrow│   entry state, from the param's
              └────┬────┘   └─────┬─────┘   OwnershipKind (Owned → LiveOwned,
                   │              │         Mutable / Borrowed → LiveBorrow)
          consume  │              │  drop b
                   ▼              ▼
              ┌─────────┐   ┌──────────┐
              │Consumed │   │ Dropped  │    a read past either surfaces
              │ {at}    │   │ {at}     │    E0501 (re-consume) / E0506 (use
              └─────────┘   └──────────┘    after free)

   at a branch join the lattice `meet` widens "consumed on one path,
   readable on the other" to:
              ┌──────────────┐
              │MaybeConsumed │   E0505 on any subsequent read
              │ {at}         │
              └──────────────┘
   and "dropped on one path, alive on the other" to `MaybeDropped`,
   E0506 on any read and where the binding leaves its scope
```

There is no separate `LiveShared` lattice state, and the walk does not count refcounts: the `RefcountInc` statements come from `hir_passes::refcount_balance` and the `RefcountDec` statements from `hir_passes::drop_insertion`, both of which run after this walk.

A binding can be `Consumed` on one path and readable on the other. At the join, `State::meet` (`flow/state.rs`) resolves each key through `BindingState::join`, by these rules, tried in order:

| Left branch | Right branch | `meet` result | Why |
|---|---|---|---|
| `Dropped` | `Dropped` / `Consumed` | `Dropped` | released on both paths |
| `Dropped` | `LiveOwned` / `LiveBorrow` / `MaybeConsumed` | `MaybeDropped` | dropped on some paths only: the path that did not drop releases nothing, because the `drop` withdrew the scope-end release |
| `MaybeDropped` | anything | `MaybeDropped` | sticks once reached, keeping the earliest **drop** span |
| `MaybeConsumed` | anything | `MaybeConsumed` | sticks once reached |
| `Consumed` | `LiveOwned` / `LiveBorrow` | `MaybeConsumed` | E0505 on any subsequent read |
| `Consumed` | `Consumed` | `Consumed`, keeping the **earliest** span | so a double-move diagnostic points at the first move |
| `LiveOwned` | `LiveBorrow` | `LiveBorrow` | the weaker claim, so the next consume is what reports |
| any state | missing (the binding exists on one path only) | kept as it is | a consume on one branch is not dropped by the join |

The `Dropped`, `MaybeDropped` and `MaybeConsumed` rows read left to right. The join is total and associative over the span it keeps (the earliest one); unit tests in `flow/state.rs` pin both properties.

## Codes the walker emits

A use after a move or a drop is reported **once, at the read**: the argument or stored value is read before its transfer is charged, so the charge stays silent on a dead binding. A binding read as partially dropped is reported at that read and its exit report is withheld.

| Code | In short |
|---|---|
| E0501 | an `own` value consumed, then used or given again |
| E0502 | a field's value handed on while the object still releases that field |
| E0504 | a transfer out of a borrowed binding |
| E0505 | consumed on one path only, then read (`MaybeConsumed`) |
| E0506 | use after `drop`, or a `drop` on some paths only |
| E0514 | `drop` of a parameter the callee only borrows |
| E0521 | `share` / `unshare` of something the function does not own whole |

E0503, E0507 and E0508 are reserved and never minted: they would count refcount nodes, inserted after this walk. The authoritative source is `axle_sema_core::error::code::ErrorCode` (`crates/2-sema/axle_sema_core/src/error/code.rs`, mirrored in [`../../errors/catalogue.md`](../../errors/catalogue.md)).

### E0501: what counts as consuming

- An `own<T>` value consumed on multiple paths (branch-aware).
- Collection-element moves: `HashMap.put`, `HashSet.add`, `ArrayList.add` with `string`, owned or `Weak<U>` arguments consume like `own` parameters. A `string` argument is cloned first (`__string_clone` in `string_acquire`), so `m.put(s, v); s.length` does not consume.
- A store that outlives the source: a constructor parking the value in a field, `h.w = mine` written by hand, a read of the vacated field of a live object.
- One binding given to two consuming positions of one call or constructor (`pair(b, b)`, `new Pair(b, b)`): every argument is read against the entry state, so the site remembers what it already took and reports the second hand-over at its operand.
- The loop variable of a slot-cursor `for … of` (`flow/element_views.rs`), dead after a call that may write the iterated container, since it views an element the call can release.
- Another name of an object already given away: read after a new owner released it, or given a second time ([A given object has other names](#a-given-object-has-other-names)).

### E0502: a field handed on twice

A field's value goes to a new owner while the object it was read from still releases that field at teardown: two releases of one allocation.

- Raised once per still-charged field when the object's binding is torn down (block end, loop turn, `return`, end of body), at the span of the transfer.
- The transfer is keyed on the **field chain** (`h.buf`, `p.l.buf` is not `p.r.buf`), so the object stays readable and a refilled field is cleared. A later read of the vacated field is E0501.
- A local that is another name for the field (`let c = h.buf;` or `c = h.buf;`, `flow/dependents/`) charges the field when handed on, as `drop c` releases it.

### E0504: transferring a borrow

An `own<T>` argument (or a `Consumes` container parameter) taken from a borrowed binding, or from another name of the object it lends: `let b = p;`, `b = p;`, a chain, one branch of a value, or a method that returns `self` (`Dependents::names_of`).

What lies **inside** a borrowed object is refused too, an element included:

| Given to `own`, `s` borrowed | Verdict |
|---|---|
| `s.card`, `s.cards[0]`, `s.rows[0][0]` | E0504, whether `s` is `mut` or not |
| `let k = s.cards[0]; eat(own k);`, `let a = s.all(); eat(own a[0]);` | E0504 when `s` is read-only (`Dependents::owners_of`) |
| the same, `s` declared `mut` | accepted: the function may have put another object in the slot first |
| `s.counts[0]`, `s.names[0]`: a number, a text, a counted handle | accepted: it is copied, and the slot keeps its own |

### E0506: `drop`

**A `drop` on some paths only.** `if (c) { drop a; }` is reported where `a` leaves its scope or the function returns, and on any read of it. The release a `drop` withdraws is withdrawn on every path, so the path that did not drop would release nothing. An early `return` placed before the `drop`, and a `drop` inside an arm that itself returns, are not seen.

**Use after free.** A read after:

- `drop x`, or `drop h.f` of a field place;
- `drop a[0]` of a constant-index slot;
- `drop` of an alias or of the field spelling it pairs with;
- a `drop` of a **name for the same storage**: `let b = a;` (or `b = a;`), the result of a getter returning `a` or its field, or a field object read out of `h`, are all released with their source.

A rebinding moves only the one name it writes, so `let old = head; head = head.next; drop old;` leaves `head` readable. A counted handle (`Shared<T>`, `Weak<T>`) states no relation.

### E0521: the right to share and unshare

| Refused operand of | Cases |
|---|---|
| `share x` | a parameter it only borrows (`self` included, via `Tracker::lent_param`, the test E0514 reads), a local naming such storage or held inside another binding, a field, an element |
| `unshare s` | a parameter (`own` included, `Tracker::param`), a field, an element |

The refused operand is not consumed. See [the right to share](transitions.md#the-right-to-share) and [the right to unshare](transitions.md#the-right-to-unshare).

## A given object has other names

`eat(own a)` ends `a`. When `eat` also **releases** the object, every other name of it reads freed memory, so those names end with it. When the new owner keeps the object alive, they stay readable.

```text
 let b = a;
 eat(own a);      eat releases n        a, b end      b.v  ─► E0501
 list.add(own a); the list keeps n      a ends        b.v  ─► accepted
```

| Who takes the object | The other names |
|---|---|
| a callee proven to release its parameter (`OwnershipFacts::releases_arg`) | end at the call |
| `share a`, which moves the object into a counted block | end at the `share` |
| a callee that stores it, returns it, launches with it, or puts it where the scan does not follow | stay readable |
| a callee nobody can name | stay readable |
| a store into a field or an element | stay readable |

**A second gift is refused in every row**: two owners would release one object. `pair(own a, own b)` with `b` another name of `a` is one site giving it twice.

The rule is `flow/gifts.rs`, and the message names both the name read and the name given. The names come from `Dependents::names_ended_with`, which also follows what the fields hold, one step at a time, whether the holder is a class or a struct:

```text
 let h = t.hold;
 let n = h.node;
 eat(own t);        t ─► t.hold ─► h ─► h.node ─► n        h, n end
```

`eat(own p)` over a struct reaches `eat` through a call that gives `p` back untouched. The names are ended by `eat`, through that call (`HirProgram::argument_given_back_by`).

An element (`xs[0]`) and what a getter hands out are not followed: the callee may have moved them elsewhere before the object died.

## `defer` semantics

`defer { stmt }` registers the statement on the tracker's `deferred_frames` stack, one frame per block, drained LIFO when the block is left.

The body does **not** run at registration. The walker drains the frame and walks each body on the post-scope state, so `defer { consume(x); }` after a path that consumed `x` is **E0501**.

## `finally` and a `drop` target

`finally` runs on every exit path, so it is walked on the merged state of the `try` and its catches, and its own locals are forgotten afterwards.

A `drop` is charged to the place it releases: a binding and the field it aliases, a field and every local aliasing it, or an array slot. The right to release belongs to the root (the object, the array), and a second release of the same constant slot is a double free the lattice can name.

## If / match branch joins

Each arm walk runs on a clone of the state the branch was entered with. Locals declared inside a branch are forgotten from the per-arm state before `meet`, so the join state never carries dead-binding entries.

## A loop is a cycle

A loop is walked as the cycle it is. The header (`while` / `do` condition, `for` test, `for-of` iterable) is re-evaluated on every turn, from the join of the loop's entry state and the previous turn's latch state. A binding the body consumed is therefore read again by the next header.

```text
           entry ──┐
                   ▼
            ┌─► header / test ──false──► exit state
            │        │ true
            │        ▼
            │      body
            │        ▼
            └── latch (the `for` update runs here)
```

Which end of the cycle the test sits on is decided once by `axle_sema_facts::cfg::loop_parts::LoopParts`, read by this walker and by the Closeable check. A `do … while` runs its body first: the test is walked at the latch, the exit state is the tested state, and `continue` reaches the test. So a binding consumed before the loop and re-initialised by the body is readable by the test.

(The HIR → CFG descent models `do … while` header-first for its dominance
queries, a loosening that is safe for a *must* question; a flow walker that did
the same would read the test on a state the first turn never has.)

## A jump goes where it leads

A path ending in `return`, `throw`, `break` or `continue` is not a way into what follows. The walker marks its state as left (`State::leave_path`), and `meet` returns the other side whole when one side left.

| Jump | The state goes to |
|---|---|
| `break` | the loop's exit, joined with the header state the test's false arm leaves |
| `continue` | the loop's latch, joined with the body's fall-through before the `for` update runs |
| `return` | out of the function: nothing joins it |
| `throw` | the handlers of the innermost enclosing `try`, as one of its raising sites, or out of the function |

The loop is the innermost one whose body holds the jump: the collector is open around the body alone, so a jump in a test or an update reaches the enclosing loop.

States are collected per turn on `Tracker::loop_jumps` (`axle_sema_kernel::dataflow::loop_jumps::LoopJumps`, shared with the closeable and assignment walks; innermost frame last, a jump outside every loop refused as a value). Body-local bindings are forgotten from each collected state before the join.

```axle
for (…) { if (c) { eat(a); break; } }   // accepted: no latch state carries the consume
use(a);                                  // E0505: a is MaybeConsumed after the loop
```

The same body ending in `continue`, or with no jump, is E0505 at the next turn.

## A handler starts where its `try` can raise

**A `catch` is entered from any point its protected block can raise**, so its entry state is the join of the states at those points. The policy is `HandlerEntry::JoinOfRaisingSites`, stated once on `State` and read through `ProtectedBlock::join_of_raising_sites` ([`dataflow.md`](../../overview/kernels/dataflow.md#handler_entry--where-a-handler-starts)).

Raising sites are a `throw`, every expression `axle_sema_facts::cfg::unwind` names (a call, an allocation whose constructor runs, an `await`, a `spawn`) and the base constructor a `super(...)` runs. A binding consumed before the raise is spent in the handler.

A call or allocation, on every tier, counts only when it can actually raise (`cfg::unwind::raises_into_a_handler`, asked before `hir_analyses::may_throw` has run). A resolved callee is asked for its declared `!` set, and an empty set means it cannot throw. These always keep the edge:

- an unresolved target (vtable slot, function value);
- a native shim, a machine, a carried body (`cfg::unwind::callee_may_raise`:
  the declared set is not the whole truth there, and the stdlib's lenient `!` sets
  live in those functions, so the answer errs toward the edge);
- an `await`, a `spawn` and a timed wait.

Two boundaries keep the join honest:

- The block's own `let` bindings do not exist in the handler, so they are forgotten from every raise state.
- A `try` whose clauses answer its raises keeps those states off the enclosing handler's entry; a bare `try`/`finally` hands them on. The walk does not match classes against clauses, which can only cost a diagnostic in the outer handler.

## Why a dedicated walker

The walker covers what a flat count of uses cannot:

- moves hidden behind a diverging `if` / `else` (E0505 through `MaybeConsumed`);
- moves through loops: move on turn k, use on turn k+1, in the body, the test or the `for` update;
- partial moves of struct fields;
- closure-capture moves that conflict with later caller-side reads.

`E0280` is retired and its slot is not reused: use E0501 for that family.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| E0503, E0507, E0508 | Reserved, never minted | a walk that counts `RefcountInc` / `RefcountDec` nodes, which exist only after this walk |
| Value-blind branches | Conditions are not evaluated symbolically, so both arms of every `if` are walked | a value-aware domain in `flow/` |
| Loop fixpoint bound | Per loop (`State::loop_ascent_steps`), from a strict step per binding state, consuming site and dependency edge. A walk that meets it is an internal error at the loop, never kept: the join is a *may* join, so a cut-short walk would accept a use after a move | tighten only with an argument for the smaller height |
| Exception classes vs `catch` clauses | A nested `try` with clauses is taken to answer everything it raises | match each raising site's class against the clauses, reading the throws sets `may_throw` reads |
| Lifetimes | Reference lifetimes are not tracked beyond the borrow's owning scope. The direct escape positions are closed structurally: a `borrowed` / `mut` reference returned or stored into a field is **E0513** ([`borrow-escape.md`](../../sema/checks/borrow-escape.md)) | a region analysis |

## See also

- [`keywords.md`](keywords.md) — `own` / `mut` prefixes and the `Shared<T>` type that trigger these analyses
- [`transitions.md`](transitions.md) — `share` and `unshare`
- [`../../sema/checks/ownership.md`](../../sema/checks/ownership.md) — the walker's place in the sema pipeline
- [`../../errors/catalogue.md`](../../errors/catalogue.md) — E0501 to E0506 detail
