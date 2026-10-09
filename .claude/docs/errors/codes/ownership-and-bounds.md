# Ownership, bounds, and iteration

The ownership declaration prefixes, index bounds, the flow lattice that tracks consumption, the `own` / `Shared<T>` transitions, iteration protocol, and aliasing.

## Ownership declaration (E0281-E0283)

| Code | Trigger |
|---|---|
| E0281 | `mut<T>` parameter declared but never mutated |
| E0282 | *(reserved, never minted)* refcount op on non-`Shared<T>` operand — the variant exists in `error/code.rs` but no factory raises it |
| E0283 | mutation through a read-only `self` receiver — a field write, or a call to a `mut self` / `own self` method, in a method declared `self` (not `mut self`). Declare the method `mut self` to write the receiver. Raised by `hir_checks::ownership::receiver_mut`; constructors / destructors carry an implicitly mutable receiver and are exempt |

**Retired** : E0280 (`own<T>` consumed twice, counter-based) — superseded by the branch-aware flow walker E0501, which is the live spelling. The E0280 slot is not reused.

## Bounds (E0293-E0294)

| Code | Trigger |
|---|---|
| E0293 | Index proven out of bounds (literal index or static range overflow) |
| E0294 | Index proven negative |

**Not a slot** : E0295 — sema's `range_check` accepts silently when the bound cannot be proven, so no "unprovable index" diagnostic exists and `ErrorCode` has no variant for it. The number is left free for an opt-in strict-mode bounds check.

## Ownership flow lattice (E0501-E0514)

| Code | Trigger |
|---|---|
| E0501 | `own<T>` consumed on more than one control-flow path (refines retired E0280 with branch-awareness). Also fires on a use after a **move into an owning collection**: a call argument bound to a parameter stamped `ContainerMove::Consumes` (a move-in owned `string` element of `HashMap.put` / `HashSet.add` / `ArrayList.add`, stamped by `instantiate::element_reclaim::insert_reclaim_and_mark_moves`) marks the binding `Consumed`, so a later read reports through the same `use_after_consume` factory. A co-owned `Shared<U>` element is never consumed — the caller keeps its reference. |
| E0502 | A field's value handed to a new owner — a constructor argument it consumes (`new Wrapper(h.buf)`), a call argument, a store (`w.w = h.buf`) — while the object it was read out of still releases that field at teardown: two owners, one allocation, released twice. Unobservable from the read side — nothing re-reads the field, so no E0501 fires — the verdict is raised once per still-charged field where its object's binding is torn down — the end of the block that declared it, the end of a loop turn, a `return`, the end of the body — at the span of the transfer. The lattice keys the transfer on the **field chain** (`h.buf`; `p.l.buf` and `p.r.buf` are two places), not on the object under it, so `h` stays readable, its other fields stay usable, and a field refilled (`h.buf = malloc<i8>(8)`) is cleared. Guards: `tests/samples/compile_fail/ownership/field_handed_on_while_its_object_still_releases_it.axle` (rejected) `field_handed_on_inside_a_scoped_block.axle`, `field_handed_on_inside_a_loop_body.axle`, `field_handed_on_in_an_arm_that_returns.axle`, `field_handed_on_then_its_sibling_refilled.axle` (rejected, same folder), and `tests/samples/compile_pass/ownership/field_handed_on_then_refilled.axle`, `sibling_fields_handed_on_then_refilled.axle` (accepted, and run). An element step (`arr[i].buf`) or a chain deeper than four fields is not charged. |
| E0504 | `own<T>` argument transferred from a binding the caller only borrowed (a `Consumes`-stamped container parameter triggers the same borrow guard), or an `own self` method called through a `Shared<T>` handle (`hir_builder::expr::dispatch::calls::shared_receiver`) |
| E0505 | Conditional consume — one branch consumed, another reached past it, a later read merges them into `MaybeConsumed` |
| E0506 | Use after free — read through a binding after `free(x)` dropped it |
| E0508 | Refcount imbalance — `__retain(x)` calls outnumber `__release(x)` (or vice versa) on a binding |
| E0511 | Local of a `Closeable`-implementing class went out of scope without a visible `close()` |
| E0513 | A reference-typed `borrowed`/`mut` binding escapes its owner — *returned* from the function, *stored into a field*, *stored into an array element*, or *stored through a pointer* — or an owning field read out of one (`m.store`) is stored in one of those places, giving it a second owner. Second-class references: only `own`/`Shared<T>` may outlive the call. The receiver `self` is exempt (returning `self` for chaining is sound). See [`../../sema/checks/borrow-escape.md`](../../sema/checks/borrow-escape.md). |
| E0514 | `free(p)` where `p` is a **parameter the callee only borrowed**. Raised by the flow walker's `Free` arm (`hir_checks/ownership/flow/walk/stmt.rs`), which reads the current function's parameter table for the one fact that makes a release legitimate: the binding was transferred. The failure it closes is asymmetric and worth stating — a borrowed buffer is still owned by the caller, whose teardown releases it too, so the callee's `free` does not leak, it **double-frees**, and the crash lands in the caller on a line that did nothing wrong. `own p : T[]` both grants the right and suppresses the caller's teardown, so the fix is one keyword. Guards: `tests/samples/compile_fail/memory/free_of_a_borrowed_parameter.axle` (rejected) and `tests/samples/compile_pass/memory/free_of_an_owned_parameter.axle` (accepted, and run — a double free would surface as a non-zero exit rather than a failed assertion). |
| E0765 | A field of `self` handed to a new owner — an argument a callee or constructor consumes (`new Holder(self.store)` into `own s`), a store into another place (`other.f = self.store`), directly or through a local bound to the field (`let s = self.store;`) — while `self` keeps it: both release it. The flow lattice has no slot for `self`, so the transfer is refused by `hir_checks/ownership/receiver_move.rs` instead. Guards: `tests/samples/compile_fail/ownership/receiver_field_handed_to_own.axle`, `tests/samples/compile_fail/ownership/receiver_field_moved_through_a_local.axle`. |

**Reserved** : E0503, E0507 — lattice expansions gated on the loop-fixpoint refinement and on reachability; reserved slots with no `ErrorCode` variant and no factory that mints them. E0512 — the variant exists in `error::code::ErrorCode` but no factory mints it: `malloc<T>(n)` over a refcount- or destructor-bearing element type compiles safely. A refcount element gets its per-slot walk unconditionally; a destructor-bearing one gets it against the ownership evidence `ArrayElementCleanup::classify` requires, and abandons its elements without it. Both outcomes are safe, so no diagnostic is needed.

## `own ↔ Shared<T>` transitions (E0520-E0522, reserved)

**Reserved — not minted.** No factory in `axle_sema::error::msg` allocates E0520, E0521, or E0522, and the `ErrorCode` enum has no such variants.

`Shared::wrap(x)` and `Shared::try_unwrap(s)` are compiler-intrinsic dispatches (`hir_builder/expr/dispatch/calls/method.rs`):
- An arity error on either reports through **E0006**
- The borrow / consume state of the argument flows through the existing ownership-flow lattice (E0501 / E0504 / E0505) rather than a dedicated transition code

The E0520-E0522 range stays reserved for dedicated transition diagnostics if those flow cases ever need their own codes.

| Reserved slot | Intended trigger (not implemented) |
|---|---|
| E0520 | `Shared::try_unwrap(s)` on a `Shared<T>` whose uniqueness cannot be proven at the call site |
| E0521 | `Shared::wrap(x)` where `x` is borrowed — promoting a borrow into a refcounted owner |
| E0522 | `Shared::wrap(x)` where `x` was consumed earlier on this path — double-consume |

## Concurrency (E0509-E0510)

| Code | Trigger |
|---|---|
| E0509 | `spawn fn(&local, …)` — argument captures a caller-local address; the spawned task runs on its own stack and can outlive the caller's frame |
| E0510 | Double consumption of the same `Future<T>` handle — a second `await f` or `f.timeout(ms)`; each handle is a one-shot consumable |

## Iteration (E0517-E0518)

| Code | Trigger |
|---|---|
| E0517 | `for … of <expr>` iterable is neither a `Range<T>` nor an array. An array (`T[N]` / `T[]`) is desugared to the counted loop by `hir_builder::stmt::loops::for_of_array` and never reaches this check; a collection, a string, or a buffer held through a plain pointer does, because the iterator-protocol lowering for arbitrary iterables is not implemented |
| E0518 | `for … of` over a `Range<T>` whose element type `T` is not an integer (e.g. a floating-point range `0.0..2.0`); the induction steps by 1 in an integer register, so a non-integer range element has no valid lowering |

## Aliasing (E0526, reserved)

**Reserved — not minted.** The `ErrorCode` enum has no E0526 variant and no factory allocates it. The dynamic-array alias case is handled conservatively by the cleanup pass rather than by rejecting the program, and the conservatism has two halves.

For the **buffer**, `hir_passes::drop_insertion` deduplicates aliases through the kernel release ledger and emits a single cleanup per underlying backing.

For the **elements**, no claim can be filed at all — a slot's pointer is a runtime value — so `drop_insertion::elem_ownership` proves the buffer is the objects' only route before the per-slot release walk is emitted, and withholds the walk otherwise. `dst[0] = src[0]` therefore leaks both objects instead of freeing each twice. The gate lives in `ArrayElementCleanup::classify`, which cannot name a `DtorThenFree` or a `FreeString` without the evidence, so the unsafe emission is unreachable rather than merely unlikely.

The slot stays reserved for a dedicated diagnostic if an unresolvable alias origin ever needs to be surfaced as an error rather than absorbed.

## See also

- [`../catalogue.md`](../catalogue.md) — the master index of every code
- [`types-and-members.md`](types-and-members.md) — Types, members, and declarations
- [`unimplemented.md`](unimplemented.md) — Unimplemented language features and the unsafe gate
- [`closures-and-arrays.md`](closures-and-arrays.md) — Closures, array spread, and join
- [`concurrency.md`](concurrency.md) — Concurrency — dispatch, verbs, and async gates
- [`simd.md`](simd.md) — SIMD — vector method dispatch and loop hints
- [`internal-and-codegen.md`](internal-and-codegen.md) — Internal invariants and codegen errors
