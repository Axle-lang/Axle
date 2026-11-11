# Ownership, bounds, and iteration

The ownership declaration prefixes, index bounds, the flow lattice that tracks consumption, the `own` / `Shared<T>` transitions, iteration protocol, and aliasing.

Axle has no lifetime annotations. The compiler infers memory management from
ownership declarations (`own`, `mut`, `borrowed`, `Shared<T>`) and from a flow
analysis over every path through a function. The codes on this page refuse the
programs that break that inference: a value consumed on one path and read on
another, a field handed to a second owner while the first still releases it, a
borrowed reference that outlives its call, an index the compiler can prove wrong,
and a `for … of` over something it cannot iterate.

The codes group by the mistake a user makes:

- **Declaring ownership that does not match use** — E0281, E0283.
- **Indexing past or below an array** — E0293, E0294.
- **Consuming, freeing or borrowing a value twice or outside its owner** — E0501
  to E0514, E0765, E0788.
- **Sharing a task's handle or a receiver's field unsafely** — E0509, E0510.
- **Iterating what cannot be iterated** — E0517, E0518.

## Ownership declaration (E0281-E0283)

| Code | Meaning | Message | Emitted by | Held by sample |
|---|---|---|---|---|
| E0281 | A `mut` parameter is never mutated | `` `mut` parameter '{name}' is never mutated; drop the `mut` qualifier `` | `hir_checks/ownership/mutate.rs`, `error/msg/ownership.rs` (`mut_param_never_mutated`) | `compile_fail/ownership/mut_param_never_mutated.axle` |
| E0283 | A read-only `self` receiver or struct parameter is written through, or a `mut self` / `own self` method is called on it | `Cannot mutate through a read-only `self` receiver in `{in_method}`` and `Cannot write through the read-only parameter `{name}` in `{in_function}`` (write), with call-form factories (`receiver_readonly_call`, `param_readonly_call`) | `hir_checks/ownership/receiver_mut.rs`, `error/msg/ownership.rs` | `compile_fail/oop/self_readonly_write.axle`, `compile_fail/functions/param_readonly_struct_field_write.axle` |

**E0283 also covers a lend:** `fn relay(p : P) { set(p); }` with `fn set(mut p : P)`
hands a read-only copy to a callee that writes the struct it is given
(`readonly_param_lent_to_mut`, held by
`compile_fail/ownership/readonly_struct_param_lent_to_a_mut_parameter.axle`).

**E0283 fix:** declare the method `mut self`, or the parameter `mut p`, to write
through it. Constructors and destructors carry an implicitly mutable receiver
and are exempt.

```axle
class Counter {
    n : i32,
    constructor() { self.n = 0; }

    pub fn bump(self) : void {
        self.n = self.n + 1;     // E0283: write through a read-only `self`
    }
}
```

**E0281 fix:** drop the `mut`. A parameter that is only read is a borrow.

**Retired:** E0282 (a refcount operation on a non-`Shared<T>` operand) has no
variant and no factory; see [Limits / Uncabled](#limits--uncabled).

**Retired:** E0280 (an `own<T>` consumed twice, counted without regard to
paths). The branch-blind counter gave false positives, and the flow walker
[E0501](#ownership-flow-lattice-e0501-e0514) replaced it. The slot is not reused.


## A `mut` struct parameter with no caller storage (E0793)

| Code | Meaning | Emitted by | Held by sample |
|---|---|---|---|
| E0793 | A `mut` struct parameter of a constructor, an `async fn`, an `extern "C"` function or a lambda, or a `spawn` whose target declares one | `hir_checks/ownership/mut_struct.rs`, `error/msg/ownership.rs` (`mut_struct_param_in_constructor`, `mut_struct_param_in_async_fn`, `mut_struct_param_in_extern_fn`, `mut_struct_param_in_lambda`, `mut_struct_param_spawned`) | `compile_fail/ownership/mut_struct_param_in_a_constructor.axle`, `mut_struct_param_in_an_async_fn.axle`, `mut_struct_param_of_a_spawned_function.axle` |

`mut p : S` on a struct is the caller's own storage. These functions are handed
a copy of every argument (the allocation site, the coroutine frame, the C
convention, a function value's signature, the task), so the body would write a
copy and the caller's value would stay as it was, with nothing said.

**Fix:** take the struct by value and return the new one, or move the write
into a function called on the caller's own value.

## Bounds (E0293-E0294)

Both codes are proven at compile time. The bounds pass
(`hir_builder/bounds/mod.rs`, `check_index_access`) reads the index and the array
length, and it refuses only when the index is provably wrong. An unprovable index
is left to the run-time guard.

| Code | Meaning | Message | Emitted by | Held by sample |
|---|---|---|---|---|
| E0293 | The index is proven out of bounds: a literal index, or a static range that overflows the array length | `Index out of bounds: range [{lo}..{hi}[ exceeds array length {len}` | `error/msg/bounds.rs` (`index_out_of_bounds`) | `compile_fail/bounds/edge_index_past_end.axle`, `compile_fail/bounds/for_of_overflow_arith.axle` |
| E0294 | The index is proven negative | `Array index is negative` | `error/msg/bounds.rs` | `compile_fail/bounds/index_negative.axle` |

```axle
fn main() : void {
    let arr : i32[3] = [1, 2, 3];
    let _ : i32 = arr[-1];     // E0294: a negative literal index
}
```

**Not a slot:** E0295. When the bound cannot be proven, the range check accepts
silently, so no "unprovable index" diagnostic exists. The number is left free for
an opt-in strict-mode bounds check.

## Ownership flow lattice (E0501-E0514)

The flow walker (`hir_checks/ownership/flow/`) follows each binding through every
control-flow path, with branches and loops, and records whether it is owned,
borrowed, consumed or merged. Each code below is a state the walker reaches and
refuses. The walker replaced a counter that could not see paths, so E0501 is
the live spelling of the old "consumed twice" rule.

| Code | Meaning | Message | Emitted by | Held by sample |
|---|---|---|---|---|
| E0501 | An `own` value is consumed on more than one path, or read after an `own` argument consumed it earlier on this path. Also fires after a move into an owning collection, and after a `match` binder moved an enum local's payload out (the slot is cleared, so a second match or a pass by value would carry null) | `Use of '{name}' after it was consumed by an `own` argument earlier on this path` / `Use of '{name}' after a `match` binder moved its payload out earlier on this path` | `error/msg/ownership.rs` (`use_after_consume`, `payload_moved_out`) | `compile_fail/ownership/double_consume_linear.axle`, `compile_fail/ownership/both_branches_consume.axle`, `compile_fail/ownership/match_payload_binder_scrutinee_moved_twice.axle` |
| E0502 | A field's value is handed to a new owner while the object it was read out of still releases that field at teardown | `` `{place}` is handed to a new owner here, and the object it was read out of still releases it at teardown `` | `error/msg/ownership.rs` (`field_transferred_while_owned`) | `compile_fail/ownership/field_handed_on_inside_a_loop_body.axle`, `compile_fail/ownership/field_handed_on_inside_a_scoped_block.axle`, `compile_fail/ownership/field_handed_on_in_an_arm_that_returns.axle`, `compile_fail/ownership/field_handed_on_then_its_sibling_refilled.axle`, `compile_fail/ownership/field_handed_on_while_its_object_still_releases_it.axle` |
| E0504 | An `own` argument is transferred from a binding the caller only borrowed, or an `own self` method is called through a `Shared<T>` handle | `Cannot transfer ownership of '{name}' to an `own` parameter — the caller only borrowed it` | `error/msg/ownership.rs` (`own_from_borrow`), `hir_builder/expr/dispatch/calls/method/shared_receiver.rs` | `compile_fail/ownership/own_from_borrow.axle` |
| E0505 | A conditional consume: one branch consumed the binding, another reached past it, and a later read merges them. A loop header whose test reads a binding some turn consumed reaches the read in both states, so the same code reports it | `Use of '{name}' after a conditional consume — one branch consumed it, another did not` | `error/msg/ownership.rs` (`conditional_consume`) | `compile_fail/ownership/conditional_consume.axle`, `compile_fail/ownership/loop_condition_consumes_its_binding.axle` |
| E0506 | A use after free: a read through a binding after `drop x` dropped it | `Use of '{name}' after drop — the binding was released earlier on this path` (`{name}` is the place as written: `h.buf`, `a[0]`) | `error/msg/ownership.rs` (`use_after_drop`) | `compile_fail/use_after_free.axle`, `compile_fail/memory/drop_on_one_path_only.axle`, `compile_fail/ownership/loop_condition_reads_a_binding_the_body_freed.axle`, `compile_fail/ownership/edge_do_while_condition_reads_a_binding_the_body_freed.axle`, `compile_fail/ownership/catch_reads_a_binding_the_try_freed.axle` |
| E0511 | A local of a `Closeable`-implementing class goes out of scope with no visible `close()` | `Resource '{name}' implements `Closeable` but no `close()` call is visible on this path` | `hir_checks/ownership/closeable_check.rs` (`closeable_not_closed`) | `compile_fail/ownership/resource_local_not_released.axle` |
| E0513 | A reference-typed `borrowed` or `mut` binding escapes its owner: returned, stored into a field, an array element or through a pointer. An owning field read out of a borrowed object and stored in one of those places is refused the same way | `Borrowed reference '{name}' may not escape its owner: it is {via} here, …`; `'{field}' is owned by a borrowed object, and it is {via} here` | `hir_checks/ownership/borrow_escape.rs` (`borrow_escapes_owner`, `owned_field_of_borrow_escapes`) | `compile_fail/ownership/borrow_escape_compound.axle`, `compile_fail/ownership/let_alias_of_borrow_returned.axle`, `compile_fail/oop/trait_typed_field.axle` |
| E0514 | `drop p` where `p` is a parameter the callee only borrowed | `Cannot drop '{name}' — the parameter is borrowed, so the caller still owns the buffer and releases it too` | `hir_checks/ownership/flow/walk/stmt.rs` (`drop_of_borrowed_param`) | `compile_fail/memory/free_of_a_borrowed_parameter.axle` (passing twin: `compile_pass/memory/free_of_an_owned_parameter.axle`) |
| E0765 | A field of `self` is handed to a new owner while `self` keeps it | `` `{field}` is handed to a new owner here, and `self` still owns it `` | `hir_checks/ownership/receiver_move.rs` (`move_out_of_receiver`) | `compile_fail/ownership/receiver_field_handed_to_own.axle`, `compile_fail/ownership/receiver_field_moved_through_a_local.axle` |
| E0788 | A method taking `own self` returns a field of the receiver while the class runs a user-written `drop()` | `` `{field}` is moved out of `self`, and its class's `drop()` would never run `` | `hir_checks/ownership/receiver_move.rs` (`owner_drop_skipped_by_field_move`) | `compile_fail/ownership/own_self_returns_field_of_class_with_drop.axle`, `compile_fail/ownership/own_self_returns_field_through_local_of_class_with_drop.axle`, `compile_fail/ownership/own_self_returns_field_through_base_drop.axle` |

### Reading the common cases

**E0501 and E0505.** A value that one `own` parameter consumes cannot be read
again on that path. When one branch consumes it and another does not, a later
read is refused (E0505), because the path that did not consume still owns it.
Fix: move the read above the consuming call, or clone before passing it.

**E0502.** Reading `h.buf` and handing it to a new owner (`new Wrapper(h.buf)`,
`w.w = h.buf`) gives the buffer to two owners: the new one, and `h`, which still
releases the field when it is torn down. The verdict is raised once per field, at
the transfer, and only while the field is still charged to its object. A field
refilled after the hand-off (`h.buf = new i8[8]`) is clear again.

```axle
class Holder {
    pub(file) buf : i8[];
    constructor(n : i64) { self.buf = new i8[n]; }
}

class Wrapper {
    pub(file) w : i8[];
    constructor(b : i8[]) { self.w = b; }
}

fn main() : i32 {
    let h : Holder = new Holder(8);
    let w : Wrapper = new Wrapper(h.buf);   // E0502: h still releases buf
    return 0;
}
```

Fix: give the new owner a copy, or move the object rather than one of its fields.

**E0504.** An `own` parameter takes the buffer over from the caller. A caller that
only borrowed the buffer cannot give it away. Fix: pass the owner, or change the
parameter to `borrowed`.

**E0506.** A binding, a field or an array slot read after `drop` has no storage; a second `drop` of the same place is refused the same way. A `drop` that covers some paths only (`if (c) { drop a; }`) is refused too, where the binding leaves its scope: the `drop` withdraws the automatic release on every path, so the other path would leak. Release conditionally through a `T | null` local set to `null`.

**E0511.** A `Closeable` local that goes out of scope unclosed leaks its handle.
Call `close()` before the binding leaves scope, or pass it to a function that
closes it. A method named `close` on an unrelated class does not count.

**E0513.** A `borrowed` or `mut` reference is valid only for the call that lent
it. Storing it anywhere that outlives the call is the escape the check refuses.
Only `own` values and `Shared<T>` may outlive the call. The receiver `self` is
exempt, so returning `self` for chaining is accepted.

**E0514.** A borrowed buffer is still owned by the caller, which releases it too.
The callee's `drop` would not leak it; it would double-free it, and the crash
would land in the caller on a line that did nothing wrong. Fix: declare the
parameter `own p : T[]`, which both grants the right and suppresses the caller's
teardown.

**E0765.** The flow walker has no slot for `self`, so a field of `self` handed to a
new owner is refused by a separate check. `self` releases the field when it is
destroyed, and so would the new owner. Fix: hand over a copy.

**E0788.** An `own self` method that returns a field takes the storage out of the
object, so the object's teardown is withheld to avoid freeing it twice. With a
user-written `drop()` in the class or a base, that withholding skips the `drop()`
silently, and running it after the move would read a field that is gone. The check
is `receiver_move.rs`, reading the receiver's `Finalization`. A class whose
teardown is synthesised only is unaffected. Fix: return a value created for the
caller, give the owner a value of its own, or hold the field as a `Shared<T>`.

## `own ↔ Shared<T>` transitions (E0520-E0522, reserved)

**Reserved — not minted.** No factory in `axle_sema::error::msg` allocates E0520, E0521, or E0522, and the `ErrorCode` enum has no such variants.

`share x` and `unshare s` are prefix verbs lowered by `hir_builder/expr/mem/ownership_verbs.rs`:
- A verb takes exactly one operand by construction, so there is no arity diagnostic.
- The borrow or consume state of the argument flows through the existing ownership-flow lattice (E0501, E0504, E0505) rather than a dedicated transition code.

| Reserved slot | Intended trigger (not implemented) |
|---|---|
| E0520 | `unshare s` on a `Shared<T>` whose uniqueness cannot be proven at the call site |
| E0521 | `share x` where `x` is borrowed: promoting a borrow into a refcounted owner |
| E0522 | `share x` where `x` was consumed earlier on this path: a double consume |

The transition shapes that are refused today, E0031, E0034 and E0039, are on the
[types and members page](types-and-members.md#shared-allocation--construction-e0031-e0034-e0039-e0789).

## Concurrency (E0509-E0510)

| Code | Meaning | Message | Emitted by | Held by sample |
|---|---|---|---|---|
| E0509 | A `spawn` argument captures the address of a caller-local. The spawned task runs on its own stack and can outlive the caller's frame | `` `spawn` argument borrows caller-local '{name}' — the spawned task runs on its own stack and can outlive this frame `` | `error/msg/concurrency.rs` (`spawn_borrows_caller_local`), `hir_builder/expr/dispatch/concurrency.rs` (`check_spawn_borrow_capture`) | `compile_fail/concurrency/spawn_of_a_struct_method_borrows_the_receiver_is_e0509.axle` |
| E0510 | A `Future<T>` handle is consumed a second time. A handle is one-shot: a second `await f` or `f.timeout(ms)` | `'{name}' is consumed a second time — a `Future<T>` handle is one-shot` | `hir_analyses/shared/handle_flow/walk.rs` (`await_consumed_future`), driven by `hir_checks/concurrency/double_await.rs` | `compile_fail/concurrency/await_consumed_future.axle`, `compile_fail/concurrency/await_all_twice.axle`, `compile_fail/concurrency/double_await_after_a_draining_call.axle` |

**E0509 fix:** pass the value, not its address, or join the task before the local
goes out of scope. A method receiver is a caller-local too.

**E0510 fix:** bind the result once, `let v = await f;`, and reuse `v`. The
linear-use walker that enforces this also tracks a stored `Future<T[]>` joined
by `Async::all`.

## Iteration (E0517-E0518)

| Code | Meaning | Message | Emitted by | Held by sample |
|---|---|---|---|---|
| E0517 | A `for … of` iterable is none of a `Range<T>`, an array, or a class that declares an iteration protocol (`Iterator<T>` or `Iterable<T>`), or is a range held in a variable rather than written in the loop header (`for_of_range_not_written_in_place`, raised by `hir_builder/stmt/loops.rs`, held by `compile_fail/loops/for_of_range_in_variable.axle`) | `` `for … of <expr>` iterates a range, an array, or a type with an iteration protocol, and `{found}` is none of them `` | `hir_checks/types/range_check.rs` (`for_of_non_range_iterable`) | `compile_fail/loops/for_of_collection.axle`, `compile_fail/loops/for_of_half_an_iterator.axle`, `compile_fail/loops/for_of_wrong_shape_next.axle`, `compile_fail/loops/for_of_nullable_collection.axle`, `compile_fail/loops/for_of_trait_typed_iterator.axle`, `compile_fail/loops/for_of_non_iterable.axle`, `compile_fail/loops/for_of_int_iterable.axle` |
| E0518 | A `for … of` over a `Range<T>` whose element type is not an integer, such as `0.0..2.0` | `` `for … of` over a range requires an integer element type, got `{found}` `` | `hir_checks/types/range_check.rs` (`for_of_range_must_be_integer`) | `compile_fail/loops/s08_for_of_float_range.axle` |

An array (`T[N]` or `T[]`) is desugared to a counted loop by
`hir_builder/stmt/loops/for_of_array.rs`, and a class that declares an
iteration protocol is written as a `while` by
`hir_builder/stmt/loops/for_of_iteration.rs`; neither reaches this check. The
protocols are `hasNext() : bool` with `next() : T` (an `Iterator<T>`) and
`nextSlot(start : i64) : i64` with `elementAt(slot : i64) : T` (an
`Iterable<T>`); `ArrayList`, `HashSet` and `HashMap` declare the second.

What does reach this check:

- a class that declares **half** of a pair, or a method of the wrong shape;
- a `string`, a `T | null`, a trait-typed iterator;
- a buffer held through a plain pointer.

**E0518 detail:** the loop induction steps by 1 in an integer register, so a
non-integer range element has no valid lowering. Fix: iterate an integer range,
and compute the floating-point values from the induction variable.

## Aliasing (E0526, reserved)

**Reserved — not minted.** The `ErrorCode` enum has no E0526 variant and no factory allocates it. The dynamic-array alias case is handled conservatively by the cleanup pass rather than by rejecting the program.

For the **buffer**, `hir_passes/memory/drop_insertion/` deduplicates aliases through the kernel release record and emits a single cleanup per underlying backing.

For the **elements**, no claim can be filed at all, because a slot's pointer is a runtime value. `drop_insertion` proves the buffer is the objects' only route before the per-slot release walk is emitted, and withholds the walk otherwise. `dst[0] = src[0]` therefore leaks both objects instead of freeing each twice. The gate is `ArrayElementCleanup::classify` (`axle_hir/src/stmt/element_cleanup.rs`), which cannot name a `DtorThenFree` or a `FreeString` without the evidence, so the unsafe emission is unreachable rather than merely unlikely.

The slot stays reserved for a dedicated diagnostic if an unresolvable alias origin ever needs to be surfaced as an error rather than absorbed.

## Limits / Uncabled

| Code | State | Why it cannot fire / where it would plug in |
|---|---|---|
| E0280 | retired; the slot is not reused | the counter-based check gave false positives on branches; E0501 is the flow-sensitive replacement |
| E0282 | retired; no variant, listed in the `error/code.rs` header | a refcount operation on a non-`Shared<T>` operand is not reached by any lowering; a factory in `error/msg/ownership.rs` would plug in if one were |
| E0295 | not a slot | a bound that cannot be proven is accepted silently; a strict-mode bounds check would be the plug-in point |
| E0503 | reserved, no rule | the code carries no rule; the live set is E0501, E0502, E0504, E0505, E0506 |
| E0507 | reserved, no rule | an unreachable-`free` rule that needs a reachability analysis the flow walk does not perform |
| E0512 | variant in `error/code.rs`, no factory | a `new T[n]` over a refcount- or destructor-bearing element compiles safely: the cleanup pass emits the per-element walk through `HirStmtKind::FreeArray`, so no diagnostic is needed |
| E0520, E0521, E0522 | reserved, no variant | intended for dedicated `unshare` and `share` transition diagnostics; the flow lattice refuses the same shapes under E0501, E0504 and E0505 |
| E0526 | reserved, no variant | an unresolvable alias origin is absorbed by the cleanup pass; a dedicated diagnostic would plug in at `drop_insertion::elements::elem_ownership` |

## See also

- [`../catalogue.md`](../catalogue.md) — the master index of every code
- [`types-and-members.md`](types-and-members.md) — Types, members, and declarations
- [`unimplemented.md`](unimplemented.md) — Unimplemented language features and the unsafe gate
- [`closures-and-arrays.md`](closures-and-arrays.md) — Closures, array spread, and join
- [`concurrency.md`](concurrency.md) — Concurrency — dispatch, verbs, and async gates
- [`simd.md`](simd.md) — SIMD — vector method dispatch and loop hints
- [`internal-and-codegen.md`](internal-and-codegen.md) — Internal invariants and codegen errors
