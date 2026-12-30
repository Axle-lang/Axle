# Flow lattice — E0501 to E0506

**What.** A dataflow analysis that tracks each owned or borrowed binding through
the function, and reports use-after-move, double move, use after free and
refcount imbalance. It is a branch-aware fixpoint walker over a small typed
lattice of binding states.

The walker also emits **E0514** for a `drop` of a parameter the callee only borrows.

**Why.** A flat counter cannot see a move taken on one path and not on
another, and loops make the question harder again. A lattice with a join
(`meet`) at each branch answers both, and a single pass over a function
decides every binding.

**How.** Each binding carries one state, and the walker updates it at each
node. Consumption moves a binding to `Consumed`. A join where one path consumed
and the other did not gives `MaybeConsumed`. Any later read of a consumed
binding is an error.

## Where it lives

`crates/2-sema/axle_sema_passes/src/hir_checks/ownership/flow/` — fixpoint walker over `BindingKey` states. The lattice, the structural walk, and the branch `meet` are the analysis's policy and stay here; the bounded loop convergence (`walk_loop_fixpoint`) rides the shared L0 door `axle_sema_kernel::dataflow::loop_cycle::settle_loop_cycle`, built on `iterate_to_fixpoint`, alongside `may_throw` (`propagate`) and `returns_owned_string` (`grow_fixpoint`).

## The lattice

Each binding holds one of these `BindingState` values (`flow/binding_state.rs`) at every program point :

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

A binding is **branch-aware** : it can be `Consumed` on one path and readable on the other. At the join point, `State::meet` (`flow/state.rs`) resolves each key through `BindingState::join` (`flow/binding_state.rs`), by these rules, tried in this order :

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

The `Dropped`, `MaybeDropped` and `MaybeConsumed` rows read left to right, and the join is
total and associative over the span it keeps (the earliest one); the algebra
lives in `flow/binding_state.rs`, and the unit tests in `flow/state.rs` pin both
properties.

## Codes the walker emits

A use after a move or a drop is reported **once, at the read**: the argument,
constructor operand or stored value is read before its transfer is charged, so
the charge itself stays silent on a binding already dead. A binding read as
partially dropped is reported at that read, and its exit report is withheld.

| Code | Trigger |
|---|---|
| E0501 | `own<T>` consumed on multiple paths (branch-aware). Includes collection-element moves: `HashMap.put` / `HashSet.add` / `ArrayList.add` with `string` / owned / `Weak<U>` args consume like `own` params. `string` arguments are cloned first (`__string_clone` in `string_acquire`), so `m.put(s, v); s.length` does not consume. Includes a store that outlives the source — a constructor parking the value in a field, `h.w = mine` written by hand, and a read of the vacated field of a live object. Includes one binding given to two consuming positions of the same call or constructor (`pair(b, b)`, `new Pair(b, b)`): every argument is read against the entry state, so the site itself remembers the binding it already took and reports the second hand-over at its operand. Includes the loop variable of a slot-cursor `for … of` (`flow/element_views.rs`), dead after a call that may write the iterated container, since it views an element the call can release |
| E0501 | Another name of an object already given away: read after a new owner released it, or given a second time ([a given object has other names](#a-given-object-has-other-names)) |
| E0502 | A field's value handed to a new owner while the object it was read out of still releases that field at teardown — two owners of one allocation, released twice. Raised once per still-charged field when its object's binding is torn down (block end, loop turn, `return`, end of body), at the span of the transfer. The transfer is keyed on the **field chain** (`h.buf`, `p.l.buf` ≠ `p.r.buf`), so the object stays readable and a refilled field is cleared; a read of the vacated field afterwards is E0501. A local that is another name for the field (`let c = h.buf;` or `c = h.buf;`, `flow/dependents/`) charges the field when it is handed on, as `drop c` releases it |
| E0504 | `own<T>` argument transferred from a borrowed binding, or from another name of the object it lends: `let b = p;`, `b = p;`, a chain of either, one branch of a value, a method that returns `self` (`flow/dependents/`, `Dependents::names_of`). Same guard for `Consumes` container params |
| E0505 | Conditional consume — one path taken, another bypassed, later read merges to `MaybeConsumed` |
| E0506 | A `drop` that covers some paths only — `if (c) { drop a; }` — reported where `a` leaves its scope or the function returns, and on any read of it. The release a `drop` withdraws is withdrawn on every path, so the path that did not drop would release nothing. An early `return` placed before the `drop`, and a `drop` inside an arm that itself returns, are not seen |
| E0506 | Use after free — read after `drop x`, of a field place after `drop h.f`, of a constant-index slot after `drop a[0]`, of the alias/field pair after `drop` through the other spelling, or of a **name for the same storage**: `let b = a;` (or `b = a;`) and the result of a getter returning `a` or a field of it are released with `a`, and a field object read out of `h` is released with `h` (`flow/dependents/`). A rebinding moves the one name it writes, so `let old = head; head = head.next; drop old;` leaves `head` readable. A binding of a counted handle (`Shared<T>`, `Weak<T>`) states no relation |
| E0521 | `share x` of a value the function does not own whole: a parameter it only borrows (`self` included, read through `Tracker::lent_param`, the test E0514 reads), a local naming such a parameter's storage or held inside another binding (`flow/dependents/mod.rs`), a field or an element. Also `unshare s` of a reference the function does not hold: a parameter, `own` included (`Tracker::param`), a field or an element. The refused operand is not consumed. Detail: [`transitions.md`](transitions.md#the-right-to-share), [`transitions.md`](transitions.md#the-right-to-unshare) |

**Reserved in the same range, never minted**: E0503, E0507 and E0508. The slots are held because the refcount nodes they would count are inserted after this walk, so the walk cannot see them. The authoritative source is `axle_sema_core::error::code::ErrorCode` (`crates/2-sema/axle_sema_core/src/error/code.rs`, mirrored in [`../../errors/catalogue.md`](../../errors/catalogue.md)).

## A given object has other names

`eat(own a)` ends `a`. When `eat` also **releases** the object, every other name
of it reads freed memory, so those names end with it. When the new owner keeps
the object alive, they stay readable.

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

A second gift is refused in **every** row: two owners would release one object.
`pair(own a, own b)` with `b` another name of `a` is one site giving it twice.

The rule is `flow/gifts.rs`; the names come from `Dependents::names_ended_with`,
which also returns the names of a field read out of the object. The message
names both: the one that was read and the one that was given.

## `defer` semantics

`defer { stmt }` registers the statement on the tracker's `deferred_frames` stack, one frame per block, drained LIFO when the block is left.

**Execution model**: the defer body does **not** run at registration — it runs at scope exit. The walker drains the frame LIFO and walks each body on the post-scope state. A `defer { consume(x); }` after a path that consumed `x` surfaces **E0501** (double-consume).

## `finally` and a `drop` target

`finally` runs on every exit path, so it is walked on the merged state of the
try and its catches, and its own locals are forgotten afterwards. A `drop` is
charged to the place it releases: a binding and the field it aliases, a field
and every local aliasing it, or an array slot. The right to release belongs to
the root (the object, the array), and a second release of the same constant
slot is a double free the lattice can name.

## If / match branch joins

Each arm walk runs on a clone of the state the branch was entered with. Locals declared inside a branch are forgotten from the per-arm state before `meet`, so the join state never carries dead-binding entries.

## A loop is a cycle

A loop is walked as the cycle it is, not as a body preceded by a prologue: the
header — the `while` / `do` condition, the `for` test, the `for-of` iterable —
is re-evaluated on every turn, from the join of the loop's entry state and the
latch state the previous turn produced. So a binding the body consumed is read
again by the next turn's header, and the `for` update runs at the latch, after
the body, where the language puts it. The exit state is the header state with
the test applied — control leaves a loop on the test's false arm.

Which end of the cycle the test sits on is the language's, decided once by
`axle_sema_facts::cfg::loop_parts::LoopParts` and read by this walker and by the
Closeable check alike. A `do … while` runs its body before its first test: the
test is walked at the latch on the state the body left, the loop's exit state is
that tested state, and a `continue` reaches the test. A binding consumed before
the loop and re-initialised by the body is therefore readable by the test.

(The HIR → CFG descent models `do … while` header-first for its dominance
queries, a loosening that is safe for a *must* question; a flow walker that did
the same would read the test on a state the first turn never has.)

## A jump goes where it leads

A path that ends in `return`, `throw`, `break` or `continue` is not a way into
whatever follows, so it constrains nothing there. The walker marks its state as
having left (`State::leave_path`), and `meet` returns the other side whole when
one side left.

| Jump | The state goes to |
|---|---|
| `break` | the loop's exit, joined with the header state the test's false arm leaves |
| `continue` | the loop's latch, joined with the body's fall-through before the `for` update runs |
| `return` | out of the function: nothing joins it |
| `throw` | the handlers of the innermost enclosing `try`, as one of its raising sites, or out of the function |

The loop is the innermost one whose body holds the jump: the collector is
open around the body alone, so a jump written in a test or an update reaches the
enclosing loop, as `LoopParts` decides.

The states are collected per loop turn on `Tracker::loop_jumps`, a
`axle_sema_kernel::dataflow::loop_jumps::LoopJumps` shared with the closeable and
assignment walks (innermost frame last, a jump outside every loop refused as a
value), so a `break` inside a nested loop reaches that loop's exit and the outer
loop still turns again. Body-local bindings are forgotten from each collected state
before the join, as at the end of a turn.

So `for (…) { if (c) { eat(a); break; } }` is accepted: the header joins the
entry and the latch, and no latch state carries the consume. After the loop `a`
is `MaybeConsumed` — the exit joins the paths that broke with those that did
not — and a read there is E0505. The same body ending in `continue`, or with no
jump, is E0505 at the next turn.

## A handler starts where its `try` can raise

A `catch` is entered from any point its protected block can raise, so its entry
state is the join of the states at those points. That is the lattice's handler
policy, `HandlerEntry::JoinOfRaisingSites`, stated once on `State` and read
through the kernel's `ProtectedBlock::join_of_raising_sites` door, which a
lattice of another policy cannot call
([`dataflow.md`](../../overview/kernels/dataflow.md#handler_entry--where-a-handler-starts)).
The raising sites are a `throw` statement, and every
expression `axle_sema_facts::cfg::unwind` names as a raising site (a call, an
allocation whose constructor runs, an `await`, a `spawn`), plus the base
constructor a `super(...)` runs. A binding the block consumed before the raise
is therefore spent in the handler, and its read there is reported.

A call or an allocation — on every storage tier, the arena included — counts only
when it can actually raise (`cfg::unwind::raises_into_a_handler`, the one answer
asked before `hir_analyses::may_throw` has run): a callee the walker resolves is asked for its declared
`!` set, and an empty set means it cannot throw. These keep the edge:

- an unresolved target (vtable slot, function value);
- a native shim, a machine, a carried body (`cfg::unwind::callee_may_raise`:
  the declared set is not the whole truth there, and the stdlib's lenient `!` sets
  live in those functions, so the answer errs toward the edge);
- an `await`, a `spawn` and a timed wait.

So a value consumed by a non-throwing call and read by the `catch` is not a
conditional consume, while an `own` value consumed before a site that can raise
is still spent in the handler.

Two boundaries keep the join honest. The block's own `let` bindings do not exist
in the handler, so their states are forgotten from every raise state before the
join. A `try` whose clauses answer its raises keeps those states off the
enclosing handler's entry; a bare `try`/`finally` answers nothing and hands them
on. Where a clause does not cover the class a site raises, the states are not
forwarded — the walk does not match exception classes against clauses here,
which can only cost a diagnostic in the outer handler.

## Why a dedicated walker

The counter-based pre-cursor (`E0280` — own parameter referenced > 1) caught nothing that depended on a path. The fixpoint walker covers :

- Moves hidden behind a diverging `if` / `else` (move on branch A, not on B, then use after merge → E0505 via `MaybeConsumed`).
- Moves through loops (move on iter k, use on iter k+1 — in the body, in the
  test, or in the `for` update — after the fixpoint).
- Partial-move patterns on struct fields.
- Closure-capture moves that conflict with later caller-side reads.

`E0280` is retired and its slot is not reused. No code path mints it. Use E0501 for the family.

## Current limits

- **Branch-aware**, not value-aware : conditions are not evaluated symbolically.
- **Loops** converge over the whole cycle — test, body, latch — within a turn
  bound argued from the lattice (`State::loop_ascent_steps`). The join is a
  *may* join, so a walk cut short holds less consumption than the program
  reaches and would accept a use after a move: a walk that meets the bound is
  refused as a typed internal error at the loop, never kept.
- **Exception classes are not matched to clauses** when a handler's entry is
  joined: a raise inside a nested `try` with clauses is treated as answered by
  them, so a class no clause of that `try` covers is not carried to the handler
  around it — a missed diagnostic, never an invented one.
- No region inference (Rust-style lifetimes) ; reference lifetimes are not tracked beyond the borrow's owning scope. The *direct* escape positions are nonetheless closed structurally — a `borrowed`/`mut` reference returned or stored into a field is rejected (**E0513**, [`../../sema/checks/borrow-escape.md`](../../sema/checks/borrow-escape.md)) — so a borrow cannot trivially outlive its owner even without a region analysis.

## See also

- [`keywords.md`](keywords.md) — `own` / `mut` prefixes and the `Shared<T>` type that trigger these analyses
- [`../../sema/checks/ownership.md`](../../sema/checks/ownership.md) — the walker's place in the sema pipeline
- [`../../errors/catalogue.md`](../../errors/catalogue.md) — E0501-E0506 detail

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| E0503, E0507, E0508 | Reserved, never minted. | A walk that counts `RefcountInc` / `RefcountDec` nodes, which exist only after this walk. |
| Value-blind branches | Conditions are not evaluated symbolically, so both arms of every `if` are walked. | A value-aware domain in `flow/`. |
| Loop fixpoint bound | The bound is per loop: a strict step per binding state, per consuming site and per dependency edge the loop can add, so a settled walk never meets it. A walk that does is an internal error at the loop; the state after it falls back to the entry state. It can reject a valid program and cannot accept an invalid one. | Tighten `State::loop_ascent_steps` only with an argument for the smaller height. |
| Exception classes vs `catch` clauses | A nested `try` with clauses is taken to answer everything its protected block raises, so a class it does not cover is not forwarded to the enclosing handler. | Match each raising site's class against the clauses, once the walk reads the same throws sets `may_throw` does. |
