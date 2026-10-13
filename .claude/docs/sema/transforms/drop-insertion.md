# `drop_insertion` — scope-exit cleanup and the one-release ledger

Module: `hir_passes/memory/drop_insertion/`. Position: after `refcount_balance`, before `exception_check`
(see [`overview.md`](overview.md)).

## What it emits

Per-binding classification, producing cleanup statements at **every exit edge** of each scope
(fall-through, `Return`, `Throw`, `Break`, `Continue`) and at each `defer` flush:

| Statement | Releases |
|---|---|
| `RefcountDec` (an expr) | a `Shared<T>` count |
| `Free` / `FreeArray` / `DropArray` | a buffer — tier-aware: `libc::free` vs `__axle_runtime_huge_free` |
| `StringFree` | an owned string |
| `MutexDestroy` | a mutex |
| `StackDtor` | a stack object's destructor |
| `DropOwnedObject` | an owned heap object: dtor-then-`libc::free`, the `try_unwrap` recovery |
| `WeakDec` | a `Weak<T>` slot |
| `CancelFutureHandle` | an abandoned `Future<T>` handle — see [off-ledger releases](#off-ledger-releases) |

## The walker

- `driver.rs` — the pass driver: every program-level fact computed once under a shared borrow, then one
  mutable pass over the bodies.
- `walker.rs` — the per-function state that pass threads, and the block walk that keeps the scope stack
  balanced.
- The steps it takes, and the question each one asks, are the submodules `drop_insertion/mod.rs`'s `//!` lists.
- Two of them carry the reclaim: `field_store.rs` with `field_plan.rs` for owned **fields**,
  `local_reclaim.rs` for owned **locals**.

## One backing, one release

Every single-owner cleanup is filed against the *storage*, not the binding that names it, in the kernel's
`axle_sema_kernel::ownership::ReleaseLedger`.

- A re-bind (`let b = a`) and a field projection parked in a local (`let old = obj.buf`) each merge two
  names onto one backing. A second filing is **refused** instead of created.
- Six single-owner shapes share that one collapse rule rather than one registry and one pairwise test each:
  dynamic `T[]`, headerless buffer, `Weak<T>` slot, handle registry index, owning enum value, stack
  object's destructor.
- Origin collapse additionally merges aliases through a shared `OriginMap`.

### Reassignment

`a = c` moves the one name it names; every other name that reached `a`'s previous backing keeps reaching it
(`b` still holds that buffer's address in machine terms).

- The release does not travel with the name. It passes to a name still reaching the old backing and is
  registered in *that* name's declaring block — or the backing is abandoned and leaks.
- Two refusals keep the successor from becoming a second release:
  - the reclaim before the store stands down when the release was handed on (it would free the buffer
    *early*, under a name that reads it below the store);
  - a release the author writes by hand follows the **name**, read off the ledger's name-keyed index rather
    than its per-backing one.

### Origin

A backing carries an `Origin`. A claim on one nobody vouched for is refused rather than granted.

- A name minted for a value this body did not obtain — a call handing back a field of its receiver —
  reaches a backing nothing else names.
- A ledger that granted the first claim on any unclaimed backing freed the object's own buffer in its caller.

## Withholdings

Four ways a binding can fail to own what it names, recorded **before** the walk, each carrying its reason:

1. moved out;
2. released by hand;
3. consumed by an `own ↔ Shared` transition;
4. a stdlib handle whose registry index the body read out as a bare `i64` (`inp.rawHandle()`): the index
   has a holder no name in the HIR reaches, and releasing the slot under it is what a recycled index then
   reads through.

A producer whose discipline is exactly-*balanced* rather than exactly-*once* — `HeapShared<T>`, whose
aliases `refcount_balance` balances one-for-one — keeps its dec through a move and drops it only through a
genuine consumption. That is why `HeapShared` is deliberately **off the ledger**.

## Off-ledger releases

`HeapShared<T>` is the first. A `Future<T>` handle is the second:

- **Selected:** a launch-minted handle that **no path leaving the body reads**
  (`future_handle::abandoned_future_handles`).
- **Why the must-polarity:** it is the *must* dual of the set E0769 reads. A refusal may rest on one path
  abandoning a borrow; a release may not, being emitted at every exit.
- **Emitted:** `handle_decl` registers a scope-exit `CancelFutureHandle`; codegen lowers it to
  `axle_coro_cancel`, the verb that abandons a live task so its settled result is released, or releases a
  settled one outright.
- **Left alone:** a handle **any** path reads (awaited, stored, returned, passed) is absent and left to that
  owner. It leaks where a path abandons it rather than being cancelled under a surviving owner.

## Field reclaim

A store into a field ends one generation of the place and begins the next. `field_store` decides the
generation it ends, on the function's one ledger and in one order:

1. A local still reading it (`let old = self.buf`) is offered the release, owed at that local's own block.
2. Otherwise, when `field_plan` proves the field single-owner, the old value is released right before the
   store with the destructor's own `FreeArray` / `DropObject` / `FreeString` shape
   (`synth_dtor::field_cleanup`) — so `StringBuilder._reserve`'s `self.data = bigger` frees the old buffer at
   the store.
3. Otherwise it is left alone, the ledger holding the `Decline` that says why.

`field_plan`'s eligibility is whole-program and solved before any body is rewritten: a standalone-class
single-owner slot, never aliased out anywhere, every store moving a unique owner in. Any doubt leaks, never
double-frees.

Inside a **constructor** a field's first store displaces nothing (the slot holds what `zero_init` left). A
store releases only when an earlier store to the same field sits in the body's own statement list, which
covers a field initialiser the constructor assigns over.

## Local reclaim

At an eligible `s = V` reassignment of an owned single-owner local, the pass prepends `mk_dec_stmt(s)` — the
identical origin-aware cleanup (`DropArray` header/tier-correct, not a bare `Free`) the local gets at scope
exit — freeing the superseded buffer.

### The floor

`local_reclaim::eligible_reassigned_locals` is flow-insensitive. A local qualifies when it has:

- a reclaimable owned type;
- a fresh-alloc initialiser;
- at least one reassignment;
- no move or alias out;
- every assigned value a direct fresh allocation.

The move predicates are shared with `field_plan` through `axle_hir_facts::ownership::reclaim`.

### The flow-sensitive refinement

`local_flow` plus the `local_cfg` HIR→CFG bridge add the sites the floor's "never aliased anywhere" gate
misses: a local aliased early (`let a = s`) but freshly reassigned since uniquely owns its later values.

- **Lattice:** per slot, `Unique ⊑ Bottom ⊑ Aliased`, solved by the kernel worklist engine
  `axle_sema_kernel::dataflow::solve_forward` over the body's CFG.
- **Order:** by how much each state *forbids*, so `Unique` is the lattice ⊥ and climbing means losing the
  right to reclaim.
- **Shapes covered:** linear, `if`, `while` and nested blocks. Any other control flow, or a candidate inside
  intra-expression control flow, bails to the floor.
- **Reclaim point:** each store where the slot is `Unique` entering it, keyed by the assignment's node id
  (`flow_extra_sites`). The in-state is read back through `dataflow::arriving_at`, the solve's own merge.
- **Non-convergence:** a solve that does not converge yields no site at all (`Solved::trusted` hands back a
  fixpoint and nothing else).
- **Positions:** statement-position (`s = V;`) and tail-position (`if { s = V }`, `{ …; s = V }`)
  reassignments are both reclaimed.

## String accumulators

A `string` is off the reclaim path above: its superseded value may be read by the store itself
(`s = s + s`). It has its own, `string_reclaim.rs`.

- **Qualifies:** a **string accumulator** — declared from a literal or an owning producer, written only by
  statement-level stores of one, and read only where its bytes are copied (a concat or comparison operand, an
  argument a builtin or a bodiless callee keeps nothing of) or returned whole.
- **Rewrite:** at each store, `let old = s; s = V; StringFree(old)`, and registered for a scope-exit
  `StringFree`.
- **Otherwise:** any other read, write, capture, launch or async body leaves it alone.

## Unwind edges

`stamp_throwing_calls` stamps each raising site's own unwind edge. The raising nodes are:

- every throwing `Call`;
- every ctor-invoking allocation expression (`HeapAlloc` / `StackAlloc` / `ArenaAlloc` / `SharedAlloc`);
- every `Await` / `AwaitTimeout` (they poll for a task's or a coroutine's throw after the runtime consume);
- every launch (a task or `Thread::run` launch the platform refuses raises).

The node carries the owned-local cleanups active at that site: on its `CallEffect` for a call, on its
`UnwindEdge` for the rest. Codegen re-emits them on the no-enclosing-try unwind edge.

- Each list is interned per function by its released locals, in order, into a `CleanupSetId` stamped beside
  the statements (`UnwindCleanups`).
- A list holding a `defer` body is never interned.
- Codegen emits one unwind arm per set.

## Value-position blocks

A `match` arm body `=> { let s = …; s.n }` is reached through `visitor::rewrite_value_blocks` and rewritten
as its own scope, so an owning binding declared inside one is cleaned up.

- A scalar (`is_returnable_pod`) tail result frees every owning binding in the arm: a copy cannot alias freed
  storage.
- An owning tail result is kept alive (ownership transfers out) — the same hoist as the `Return` path.
- A `Unit` tail runs ahead of its frame's releases whenever the frame owes any: it binds no temp, and its
  operands may carry a raw address into a buffer the frame frees (`addrAsPtr(bufferAddr(buf))`), which no
  `LocalId` test sees.
