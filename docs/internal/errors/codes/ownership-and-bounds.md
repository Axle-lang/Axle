# Ownership, bounds, and iteration

The ownership declaration prefixes, index bounds, the flow lattice that tracks consumption, the `own` / `Shared<T>` transitions, iteration protocol, and aliasing.

Axle has no lifetime annotations. The compiler infers memory management from ownership declarations
(`own`, `mut`, `borrowed`, `Shared<T>`) and from a flow analysis over every path through a function.

The codes on this page refuse the programs that break that inference: a value consumed on one path
and read on another, a field handed to a second owner while the first still releases it, a borrowed
reference that outlives its call, an index the compiler can prove wrong, and a `for … of` over
something it cannot iterate.

The codes group by the mistake a user makes:

- **Declaring ownership that does not match use** — E0281, E0283.
- **Indexing past or below an array** — E0293, E0294.
- **Consuming, freeing or borrowing a value twice or outside its owner** — E0501
  to E0514, E0521, E0765, E0788.
- **Sharing a task's handle or a receiver's field unsafely** — E0509, E0510.
- **Iterating what cannot be iterated** — E0517, E0518.

## Ownership declaration (E0281-E0283)

| Code | Meaning | Emitted by |
|---|---|---|
| E0281 | A `mut` parameter is never mutated | `hir_checks/ownership/mutate.rs`, `error/msg/ownership.rs` (`mut_param_never_mutated`) |
| E0283 | A read-only `self` receiver or struct parameter is written through, or a `mut self` / `own self` method is called on it | `hir_checks/ownership/receiver_mut.rs`, `error/msg/ownership.rs` |

**E0281**

- Message: `` `{name}` is declared `mut` but is never changed ``
- A nullable parameter tested against `null` is written through its narrowed name: the write counts for both codes
- Samples: `compile_fail/ownership/mut_param_never_mutated.axle`

**E0283**

- Message: `` `{in_method}` changes the object, but takes a read-only `self` `` and `` Cannot write through the read-only parameter `{name}` in `{in_function}` `` (write), with call-form factories (`receiver_readonly_call`, `param_readonly_call`)
- Samples:
  - `compile_fail/oop/self_readonly_write.axle`
  - `compile_fail/functions/param_readonly_struct_field_write.axle`

**E0283 holds for every parameter type.** `fn reset(c : Counter) { c.n = 0; }` on a class,
`fn fill(xs : i32[]) { xs[0] = 1; }` on an array and `fn poke(s : Shared<Cell>) { s.v = 1; }` are
refused like the struct form: the signature says the call cannot change the argument.

Held by `compile_fail/ownership/readonly_class_param_field_write.axle`,
`readonly_array_param_element_write.axle` and `readonly_shared_param_field_write.axle`.

**E0283 follows the storage, not the spelling.** A local that may be the parameter's storage is the
parameter: `let d = c; d.n = 0;`, an object read out of a field
(`let inner = h.cell; inner.bump();`), a cursor walked along the parameter's links, a `for` variable
over its array and a `match` binder reading it each write through it, and each is refused.

Which locals those are is `axle_sema_facts::place::storage_names::StorageNames`, recorded over the
whole body, so a rebinding in a loop is seen before the write that precedes it.

The relation never forgets a rebinding, so `d = c.cell; d = new Cell(1); d.n = 0;` is refused too:
bind the fresh object to a new local. A struct copy and a scalar read are not aliases.

A call result is followed: `let d = c.cell();` is `c`'s object when `cell` returns `self`, a field
of it or an element, through any chain of getters and free functions
(`axle_sema_facts::place::result_sources::ResultSources`), and a callee the program cannot name is
read as returning any argument that can hold storage.

A getter that builds a new object or returns a scalar names nothing, so its result is writable.

Held by `readonly_param_alias_through_a_getter_returning_self.axle`,
`readonly_param_alias_through_a_getter_returning_a_field.axle`,
`readonly_param_alias_through_a_getter_chain.axle` and
`readonly_param_written_through_an_unbound_getter_result.axle`, with the accepted counterpart
`compile_pass/ownership/readonly_param_getter_result_is_a_fresh_object.axle`.

Also held by `compile_fail/ownership/readonly_class_param_alias_field_write.axle`,
`readonly_class_param_field_alias_calls_mut_method.axle`,
`readonly_array_param_alias_element_write.axle` and
`readonly_class_param_alias_through_a_loop_cursor.axle`; the accepted counterpart is
`compile_pass/ownership/readonly_param_copy_of_a_scalar_is_written_freely.axle`.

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
    Counter() { self.n = 0; }

    pub fn bump(self) : void {
        self.n = self.n + 1;     // E0283: write through a read-only `self`
    }
}
```

**E0281 fix:** drop the `mut`. A parameter that is only read is a borrow.

**No variant:** E0282 (a refcount operation on a non-`Shared<T>` operand) has no
variant and no factory; see [Limits / Uncabled](#limits--uncabled).

**Retired number:** E0280. Consuming an `own<T>` twice is refused by the flow walker as
[E0501](#ownership-flow-lattice-e0501-e0514), which sees paths. The slot is not reused.

## A `mut` value parameter with no caller storage (E0793)

| Code | Meaning | Emitted by | Held by sample |
|---|---|---|---|
| E0793 | A `mut` struct or tuple parameter of a constructor, an `extern "C"` function or a lambda, or a `spawn` whose target declares one | `hir_checks/ownership/mut_value.rs`, `error/msg/ownership.rs` (`mut_value_param_in_constructor`, `mut_value_param_in_extern_fn`, `mut_value_param_in_lambda`, `mut_value_param_spawned`) | `compile_fail/ownership/mut_struct_param_in_a_constructor.axle`, `mut_struct_param_of_a_spawned_function.axle` |

`mut p : S` on a struct, a tuple or a `T[N]` is the caller's own storage. These functions are handed
a copy of every argument (the allocation site, the coroutine frame, the C
convention, a function value's signature, the task), so the body would write a
copy and the caller's value would stay as it was, with nothing said.

**Fix:** take the struct by value and return the new one, or move the write
into a function called on the caller's own value.

## A `mut` parameter with nothing to write through (E0797)

| Code | Meaning | Emitted by | Held by sample |
|---|---|---|---|
| E0797 | `mut` on a parameter of a number, a `bool`, a `char`, a `string` or an enum | `hir_builder/function/lower_param.rs`, `error/msg/ownership.rs` (`mut_parameter_has_nothing_to_write`) | `compile_fail/ownership/mut_parameter_of_a_number.axle`, `compile_fail/ownership/mut_parameter_of_a_string.axle`, `compile_fail/ownership/mut_parameter_of_an_enum.axle` |

`mut` says the callee writes what the caller passed. A scalar is passed by
value and a `string` is an immutable value, so no write of the callee's reaches
the caller, and a parameter is never re-bound either (E0004): the marker would
promise a write that cannot happen. Raised where the parameter is lowered, once
its type is resolved.

**Fix:** remove `mut`. A body that needs a changing copy declares
`var left = n;` — a local of its own name, since a local cannot take a
parameter's (E0003).

## A struct copied or handed over in writing (E0794-E0796)

| Code | Meaning | Emitted by |
|---|---|---|
| E0794 | A struct that holds an array, an object or a `Shared<T>`, read whole out of a place into a second place with neither `copy` nor `own` written | `hir_builder/expr/mem/value_gestures/contract.rs`, `error/msg/ownership.rs` (`struct_copy_unwritten`) |
| E0795 | A gesture with no meaning: an operand with nothing to copy, hand over or write, an `own` of a struct's field or element, a marker over a temporary or outside a call's arguments, a `copy`, `own` or `mut` written for a parameter that does not claim it | `hir_builder/expr/mem/value_gestures/lower.rs`, `grants.rs` and `contract.rs`, `error/msg/ownership.rs` (`gesture_has_nothing_to_act_on`, `own_of_a_projection`, `call_mut_for_a_reading_parameter`, `call_own_for_a_reading_parameter`, `call_grant_for_a_mut_parameter`, `call_grant_for_an_own_parameter`, `call_grant_on_a_temporary`, `call_grant_outside_an_argument`) |
| E0796 | A `copy` of a struct holding a field nothing duplicates | `hir_builder/expr/mem/value_gestures/copy_source.rs` (`CopySource::refused`, reached when `functions.rs` writes the copy's body), `error/msg/ownership.rs` (`value_has_no_copy`) |

**E0794**

- Samples:
  - `compile_fail/structs/let_of_a_struct_holding_a_buffer_needs_a_gesture.axle`
  - `compile_fail/structs/store_of_a_struct_holding_a_buffer_needs_a_gesture.axle`
  - `compile_fail/structs/return_of_a_struct_field_needs_a_gesture.axle`
  - `compile_fail/structs/own_parameter_needs_a_gesture_from_the_caller.axle`

**E0795**

- Samples:
  - `compile_fail/structs/copy_of_a_value_that_is_not_a_struct.axle`
  - `compile_fail/structs/own_of_a_struct_field.axle`
  - `compile_fail/structs/copy_for_a_parameter_that_only_reads.axle`
  - `compile_fail/ownership/mut_written_for_a_parameter_that_only_reads.axle`
  - `compile_fail/ownership/own_written_for_a_parameter_that_only_reads.axle`
  - `compile_fail/ownership/own_written_for_a_mut_parameter.axle`
  - `compile_fail/ownership/mut_written_for_an_own_parameter.axle`
  - `compile_fail/ownership/grant_written_over_a_temporary.axle`
  - `compile_fail/ownership/own_of_an_object_outside_a_call.axle`

**E0796**

- Samples: `compile_fail/structs/copy_of_a_struct_holding_an_object.axle`

E0796 names the field and its type, and its hint names the way out a class has: declaring `clone()`.

The other held samples are
`compile_fail/structs/let_of_a_struct_holding_a_buffer_needs_a_gesture.axle` (E0794),
`compile_fail/structs/copy_for_a_parameter_that_only_reads.axle` and
`compile_fail/structs/own_of_a_struct_field.axle` (E0795).

The mechanism is on [`value-gestures.md`](../../sema/lowering/value-gestures.md).

All three are raised while lowering, at two moments. E0795 is raised where the gesture or the call
is lowered: what it needs (the operand's type, the parameter's prefix) is known there.

E0794 and E0796 wait for the step that runs once the crate's declarations are lowered
(`value_gestures::settle`): whether a struct holds a resource, and whether each field has a
duplicate, are facts of its fields, which a body above the declaration cannot read.

A read after `own a` is E0501, from the flow lattice
(`compile_fail/structs/read_of_a_struct_after_own.axle`). The rule and its lowering are in
[`../../memory/ownership/aggregates.md`](../../memory/ownership/aggregates.md).

## A call that does not grant what its parameter claims (E0798)

| Code | Meaning | Emitted by | Held by sample |
|---|---|---|---|
| E0798 | A place given to a `mut` parameter without `mut`, or to an `own` parameter of an object, an array or a `Trait` without `own` | `hir_builder/expr/mem/value_gestures/grants.rs` (`DeclaredParameter::judge`), `error/msg/ownership.rs` (`call_grant_missing`) | `compile_fail/ownership/mut_parameter_given_a_bare_place.axle`, `compile_fail/ownership/own_parameter_given_a_bare_place.axle` |

A parameter claims a right and the caller grants exactly that one, in front of the argument, when
the argument is a variable, a parameter, a field or an element the caller still holds. A temporary
needs and takes no marker.

The other half of the rule, a marker the parameter does not claim, is E0795. A struct holding a
resource handed to an `own` parameter keeps its own refusal, E0794.

The table and where each cell is decided are on
[`value-gestures.md`](../../sema/lowering/value-gestures.md).

**Fix:** write the word the message names in front of the argument:
`reset(mut p)`, `keep(own b)`.

## A write into a silent copy (E0799)

| Code | Meaning | Emitted by | Held by sample |
|---|---|---|---|
| E0799 | A `var` initialised from a place without `copy` (`var it = items[i];`), then written in part: a field, an element, a `mut self` method, a `mut` grant | `hir_builder/expr/access_grp/value_write.rs` (`refuse_write_into_a_held_value`), `error/msg/ownership.rs` (`write_into_a_silent_copy`) | `compile_fail/variables/var_copy_of_an_element_written_without_copy.axle` |

A struct read out of a place is a copy, and writing part of the copy leaves the place as it was: the
line reads like a write to the element. `var_decl` marks a `var` whose initialiser is a held place
of a struct type (`silent_copy_source`), and the write door refuses a partial write into it.

Replacing the whole value (`it = other`) is not refused: nobody reads it as a write to the place.
The `let` half of the same door is E0004 (`let_value_written`).

**Fix:** `var it = copy items[i];` for a copy of your own, or write the place
itself: `items[i].tag = 7;`.

## Bounds (E0293-E0294)

Both codes are proven at compile time. The bounds pass
(`hir_builder/bounds/mod.rs`, `check_index_access`) reads the index and the array
length, and it refuses only when the index is provably wrong. An unprovable index
is left to the run-time guard.

| Code | Meaning | Message | Emitted by | Held by sample |
|---|---|---|---|---|
| E0293 | The index is proven out of bounds: a literal index, or a static range that overflows the array length | `` Index range `{lo}..{hi}` is out of bounds for an array of length `{len}` `` | `error/msg/bounds.rs` (`index_out_of_bounds`) | `compile_fail/bounds/edge_index_past_end.axle`, `compile_fail/bounds/for_of_overflow_arith.axle` |
| E0294 | The index is proven negative | `Array index is negative` | `error/msg/bounds.rs` | `compile_fail/bounds/index_negative.axle` |

```axle
fn main() : void {
    let arr : i32[3] = [1, 2, 3];
    let _ : i32 = arr[-1];     // E0294: a negative literal index
}
```

**Reserved:** E0295. When the bound cannot be proven, the range check accepts
silently, so no "unprovable index" diagnostic exists. The number is left free for
an opt-in strict-mode bounds check.

## Ownership flow lattice (E0501-E0514)

The flow walker (`hir_checks/ownership/flow/`) follows each binding through every
control-flow path, with branches and loops, and records whether it is owned,
borrowed, consumed or merged. Each code below is a state the walker reaches and
refuses.

| Code | Meaning | Emitted by |
|---|---|---|
| E0501 | An `own` value is consumed on more than one path, or read after an `own` argument consumed it earlier on this path. Also fires after a move into an owning collection, and after a `match` binder moved an enum local's payload out (the slot is cleared, so a second match or a pass by value would carry null), and on another name of an object a new owner released, or that is given a second time | `error/msg/ownership.rs` (`use_after_consume`, `use_after_store`, `payload_moved_out`, `use_after_gift_of`) |
| E0502 | A field's value is handed to a new owner, directly or through a local bound from the field, while the object it was read out of still releases that field at teardown. A `match` binder handed on while the scrutinee still releases its payload is refused too (`charge_scrutinee_owned_binder` in `flow/transfers.rs`) | `error/msg/ownership.rs` (`field_transferred_while_owned`) |
| E0504 | An `own` argument is transferred from a binding the caller only borrowed, or an `own self` method is called through a `Shared<T>` handle | `error/msg/ownership.rs` (`own_from_borrow`), `hir_builder/expr/dispatch/calls/method/shared_receiver.rs` |
| E0505 | A conditional consume: one branch consumed the binding, another reached past it, and a later read merges them. A loop header whose test reads a binding some turn consumed reaches the read in both states, so the same code reports it | `error/msg/ownership.rs` (`conditional_consume`) |
| E0506 | A use after free: a read through a binding after `drop x` dropped it, or a `drop` covering some paths only (`conditional_drop`, raised by `report_partial_drops` in `flow/tracker.rs`) | `error/msg/ownership.rs` (`use_after_drop`) |
| E0511 | A `Closeable` local, or an `own` parameter, that some path ends without closing or handing on | `hir_checks/ownership/closeable_check.rs` (`closeable_not_closed`) |
| E0513 | A reference-typed `borrowed` or `mut` binding escapes its owner: returned, stored into a field, an array element, through a pointer or over the value of a `mut` parameter, by itself or inside a literal. An owning field read out of a borrowed object and stored in one of those places is refused the same way, and so is what a function hands back of one when it is stored or given away. So is the object of a `Shared<T>`, kept through `*p` | `hir_checks/ownership/borrow_escape.rs` (`borrow_escapes_owner`, `owned_field_of_borrow_escapes`), `hir_checks/ownership/lent_result.rs` (`lent_result_given_away`), `hir_checks/ownership/shared_view.rs` (`shared_object_kept`) |
| E0514 | `drop p` where `p` is a parameter the callee only borrowed | `hir_checks/ownership/flow/walk/stmt.rs` (`drop_of_borrowed_param`) |
| E0765 | A field of `self` is handed to a new owner while `self` keeps it | `hir_checks/ownership/receiver_move.rs` (`move_out_of_receiver`) |
| E0788 | A method taking `own self` returns a field of the receiver while the class runs a user-written `drop()` | `hir_checks/ownership/receiver_move.rs` (`owner_drop_skipped_by_field_move`) |

**E0501**

- Message: `` `{name}` is used after it was given away to an `own` parameter `` / `` `{name}` is used after it was stored in another object, which owns it now `` / `` `{name}` is used after a `match` took its content `` / `` `{name}` is used after the object it names was given away through `{given}` ``
- Samples:
  - `compile_fail/ownership/double_consume_linear.axle`
  - `compile_fail/ownership/both_branches_consume.axle`
  - `compile_fail/ownership/match_payload_binder_scrutinee_moved_twice.axle`
  - `compile_fail/ownership/own_argument_then_read_through_another_name.axle`
  - `compile_fail/ownership/one_object_given_twice_under_two_names.axle`

**E0502**

- Message: `` `{place}` is given to a new owner, but the object it belongs to still owns it ``
- Samples:
  - `compile_fail/ownership/field_handed_on_inside_a_loop_body.axle`
  - `compile_fail/ownership/field_handed_on_inside_a_scoped_block.axle`
  - `compile_fail/ownership/field_handed_on_in_an_arm_that_returns.axle`
  - `compile_fail/ownership/field_handed_on_then_its_sibling_refilled.axle`
  - `compile_fail/ownership/field_handed_on_while_its_object_still_releases_it.axle`
  - `compile_fail/ownership/object_read_from_a_field_then_handed_over_is_refused.axle`
  - `compile_fail/ownership/enum_payload_read_from_a_field_then_handed_to_an_own_parameter_is_refused.axle`

**E0504**

- Message: `` `{name}` cannot be given away: this function only borrows it ``
- Samples: `compile_fail/ownership/own_from_borrow.axle`

**E0505**

- Message: `` `{name}` is used here, but one branch above gave it away ``
- Samples:
  - `compile_fail/ownership/conditional_consume.axle`
  - `compile_fail/ownership/loop_condition_consumes_its_binding.axle`

**E0506**

- Message: `` `{name}` is used after it was dropped `` (`{name}` is the place as written: `h.buf`, `a[0]`)
- Samples:
  - `compile_fail/use_after_free.axle`
  - `compile_fail/memory/drop_on_one_path_only.axle`
  - `compile_fail/ownership/loop_condition_reads_a_binding_the_body_freed.axle`
  - `compile_fail/ownership/edge_do_while_condition_reads_a_binding_the_body_freed.axle`
  - `compile_fail/ownership/catch_reads_a_binding_the_try_freed.axle`
  - `compile_fail/ownership/{drop_then_read_a_let_alias,drop_an_alias_then_read_the_original,drop_then_read_an_assignment_alias,drop_then_read_a_field_object,drop_then_read_a_getter_result}.axle`

**E0511**

- Message: `` `{name}` is opened here and never closed on some path ``
- Samples: `compile_fail/ownership/resource_local_not_released.axle`

**E0513**

- Message: `` `{name}` is only borrowed for this call, and it is {via} here ``; `` `{field}` belongs to a borrowed object, and it is {via} here ``; `` `*` only lends what a `Shared<T>` holds, and it is {how} here ``
- Samples:
  - `compile_fail/ownership/borrow_escape_compound.axle`
  - `compile_fail/ownership/let_alias_of_borrow_returned.axle`
  - `compile_fail/ownership/borrowed_param_stored_inside_a_tuple.axle`
  - `compile_fail/ownership/borrowed_param_stored_inside_an_enum.axle`
  - `compile_fail/ownership/borrowed_tuple_stored_over_a_mut_param.axle`
  - `compile_fail/oop/trait_typed_field.axle`
  - `compile_fail/memory/the_object_of_a_shared_handle_given_a_name.axle`
  - `compile_fail/memory/the_object_of_a_shared_handle_stored_in_a_field.axle`

**E0514**

- Message: `` `{name}` cannot be dropped: this function only borrows it, and the caller releases it ``
- Samples: `compile_fail/memory/free_of_a_borrowed_parameter.axle` (passing twin: `compile_pass/memory/free_of_an_owned_parameter.axle`)

**E0765**

- Message: `` `{field}` is given away here, and `self` still owns it ``
- Samples:
  - `compile_fail/ownership/receiver_field_handed_to_own.axle`
  - `compile_fail/ownership/receiver_field_moved_through_a_local.axle`

**E0788**

- Message: `` Taking `{field}` out of `self` would skip the `drop()` of its class ``
- Samples:
  - `compile_fail/ownership/own_self_returns_field_of_class_with_drop.axle`
  - `compile_fail/ownership/own_self_returns_field_through_local_of_class_with_drop.axle`
  - `compile_fail/ownership/own_self_returns_field_through_base_drop.axle`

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

A store read as a value names an object too. `(h = other).buf` is a field of the
object `other` names, and `(h = new Holder(8)).buf` one of the object `h` now holds.
A store whose value moves the name it is written through (`h.buf = (h = …).buf`)
lands in the object `h` held before, so it refills nothing.

A local bound from the field is the same hand-over. `let c = h.buf;` copies the pointer, so
`new Wrapper(c)` gives the field away exactly as `new Wrapper(h.buf)` does, and is refused at `c`.

A local the function rebinds, or bound from a field the function stores into after binding it, names
no single field and charges none. A store the binding follows, such as a constructor's body spliced
into the caller, leaves `c` naming what the store put there.

```axle
class Holder {
    pub(file) buf : i8[];
    Holder(n : i64) { self.buf = new i8[n]; }
}

class Wrapper {
    pub(file) w : i8[];
    Wrapper(b : i8[]) { self.w = b; }
}

fn main() : i32 {
    let h : Holder = new Holder(8);
    let w : Wrapper = new Wrapper(h.buf);   // E0502: h still releases buf
    return 0;
}
```

Fix: give the new owner a copy, or move the object rather than one of its fields.

**E0504.** An `own` parameter takes the object over. A function that only borrowed it
cannot give it away, under its own name or under another:

| Refused | Accepted |
|---|---|
| `eat(own p)` | `look(p)` |
| `let b = p; eat(own b)` | `var b = p; b = new Node(1); eat(own b)` |
| `if (c) { b = p; } eat(own b)` | the same with `b` given its own object on every path |

Fix: receive the parameter as `own`, or give the callee an object of its own.

**E0506.** A binding, a field or an array slot read after `drop` has no storage; so has every other
name for the same storage — `let b = a;`, `b = a;`, a field object read out of the dropped owner and
the result of a getter that hands the dropped object back.

A second `drop` of the same place is refused the same way. A `drop` that covers some paths only
(`if (c) { drop a; }`) is refused too, where the binding leaves its scope: the `drop` withdraws the
automatic release on every path, so the other path would leak.

Release conditionally through a `T | null` local set to `null`.

**E0511.** A `Closeable` local, or an `own` parameter, that some path ends
unclosed leaks its handle. The paths and the ways to release or hand it on are
the rule of
[`resources-and-annotations.md`](../../language/resources-and-annotations.md#resources-that-must-be-released).

Two limits belong to the check, not to the rule: a method named `close` on an
unrelated class does not count, and a throw is not a path the check follows.

**E0513.** A `borrowed` or `mut` reference is valid only for the call that lent
it. Storing it anywhere that outlives the call is the escape the check refuses,
inside a struct, a tuple, an array or an enum literal as much as by itself.
Only `own` values and `Shared<T>` may outlive the call. The receiver `self` is
exempt, so returning `self` for chaining is accepted. A function may hand back a
part of what it borrowed (`return s.card;`): its caller may read the result, not
store it or give it away. `*p` over a `Shared<T>` lends its object for one use:
to keep it, keep the handle (`let b = p;`).

**E0514.** A borrowed buffer is still owned by the caller, which releases it too.
The callee's `drop` would not leak it; it would double-free it, and the crash
would land in the caller on a line that did nothing wrong. Fix: declare the
parameter `own p : T[]`, which both grants the right and suppresses the caller's
teardown.

**E0765.** The flow walker has no slot for `self`, so a field of `self` handed to a
new owner is refused by a separate check. `self` releases the field when it is
destroyed, and so would the new owner. Fix: hand over a copy.

**E0788.** An `own self` method that returns a field takes the storage out of the object, so the
object's teardown is withheld to avoid freeing it twice.

With a user-written `drop()` in the class or a base, that withholding skips the `drop()` silently,
and running it after the move would read a field that is gone. The check is `receiver_move.rs`,
reading the receiver's `Finalization`.

A class whose teardown is synthesised only is unaffected. Fix: return a value created for the
caller, give the owner a value of its own, or hold the field as a `Shared<T>`.

## `own ↔ Shared<T>` transitions (E0521; E0520 and E0522 reserved)

`share x` gives `x` to a counted handle, and the handle's last holder releases
it. That is the only release when the function owns `x` whole. Anything else
keeps a releaser of its own, and the object is released twice.

`unshare s` releases the reference `s` holds, whether or not it recovers the
object. That is the only release of that reference when `s` holds one of its
own. A parameter, a field or an element holds a reference its holder releases
too, and the count drops below the references alive.

| Code | Meaning | Emitted by |
|---|---|---|
| E0521 | `share x` where the function does not own `x` whole, or `unshare s` where `s` holds a reference something else releases | `hir_checks/ownership/flow/transition_right.rs` (`share_of_lent_param`, `share_of_lent_storage`, `share_of_a_part`, `share_of_a_field`, `share_of_an_element`, `unshare_of_a_param`, `unshare_of_a_field`, `unshare_of_an_element`) |

**E0521**

- Message: `` `{name}` cannot be shared: this function only borrows it ``; `` `{name}` cannot be shared: it belongs to `{owner}`, which this function only borrows ``; `` `{name}` cannot be shared: it belongs to `{holder}` ``; `` `{place}` cannot be shared: it belongs to the object that holds it ``; `` An element of an array cannot be shared: it belongs to the array ``; `` `{name}` cannot be unshared: the handle belongs to the caller ``; `` `{place}` cannot be unshared: the handle belongs to the object that holds it ``; `` An element of an array cannot be unshared: the handle belongs to the array ``
- Samples: `compile_fail/ownership/{share_of_a_borrowed_parameter_is_refused,share_of_a_mut_parameter_is_refused,share_of_a_borrowed_receiver_is_refused,share_of_a_local_naming_a_borrowed_parameter_is_refused,share_of_a_field_is_refused,share_of_a_local_held_inside_an_object_is_refused,share_of_an_element_is_refused,unshare_of_a_borrowed_shared_is_refused,unshare_of_an_own_shared_parameter_is_refused,unshare_of_a_shared_field_is_refused,unshare_of_a_shared_element_is_refused}.axle`

The `share` operands, and which way each goes:

| Operand | Verdict |
|---|---|
| a fresh value, an owned local, an `own` parameter, `self` under `own self` | accepted |
| a parameter the function only borrows (`n : T`, `mut n : T`), `self` under `self` / `mut self` | E0521 — the caller still releases it |
| a local naming such a parameter's storage (`let c = n;`) | E0521 |
| a local held inside another binding (`let c = o.child;`) | E0521 — `o` still releases it |
| a field read (`o.child`, `self.child`), an element read (`xs[0]`) | E0521 — the object or array still releases it |

The fix is the ownership word that already exists: `own n : T` or `own self`
hands the object to the function, and `share new …` makes a counted object
from the start.

The `unshare` operands:

| Operand | Verdict |
|---|---|
| a fresh handle (`unshare make()`), a `Shared<T>` local | accepted |
| a parameter, `own` and `mut` included | E0521 — the caller still releases its reference |
| a field read (`h.s`, `self.s`), an element read (`xs[0]`) | E0521 — the object or array still releases it |

`own` is no fix here: on a `Shared<T>` it co-owns, and the caller's handle
stays live. Unshare the handle in the caller, or copy it into a local first:
the copy holds a count of its own, and its `unshare` answers null while the
other holder lives.

A refused operand is left in its state, so a later read of it is not a second
diagnostic. A consumed one goes through the flow lattice like any move: a read
after `share x` is E0501.

| Reserved slot | Intended trigger (not implemented) |
|---|---|
| E0520 | `unshare s` on a `Shared<T>` whose uniqueness cannot be proven at the call site |
| E0522 | `share x` where `x` was consumed earlier on this path: a double consume, which E0501 refuses today |

The transition shapes that are refused today, E0031, E0034 and E0039, are on the
[types and members page](types-and-members.md#shared-allocation--construction-e0031-e0034-e0039-e0789).

## Concurrency (E0509-E0510)

| Code | Meaning | Emitted by |
|---|---|---|
| E0509 | A launch argument the task cannot keep alive: the address of a caller-local, or an object the launching function only borrows (a non-`own` parameter, the borrowed receiver, or a part of either reached by a field, a slot, a call or a local). The task can outlive the call that lent it | `error/msg/concurrency.rs` (`spawn_borrows_caller_local`, `launch_argument_borrowed`), `hir_builder/expr/dispatch/concurrency.rs` (`check_spawn_borrow_capture`), `hir_checks/ownership/launch_borrow.rs` |
| E0510 | A `Future<T>` handle is consumed a second time. A handle is one-shot: a second `await f` or `await f.timeout(ms)` | `hir_analyses/shared/handle_flow/walk.rs` (`await_consumed_future`), driven by `hir_checks/concurrency/double_await.rs` |

**E0509**

- Message: `` The task uses `{name}`, which this function may release before the task ends `` (address); `` `{name}` belongs to the caller, which may release it before this task or thread ends `` (object)
- Samples:
  - `compile_fail/concurrency/spawn_of_a_struct_method_borrows_the_receiver_is_e0509.axle`
  - `compile_fail/concurrency/spawn_of_a_borrowed_param_is_e0509.axle`
  - `compile_fail/concurrency/spawn_of_a_borrowed_field_is_e0509.axle`
  - `compile_fail/concurrency/spawn_of_a_nested_borrowed_field_is_e0509.axle`
  - `compile_fail/concurrency/spawn_of_a_borrowed_receiver_is_e0509.axle`
  - `compile_fail/concurrency/spawn_of_a_local_aliasing_a_borrowed_field_is_e0509.axle`
  - `compile_fail/concurrency/spawn_of_a_borrowed_trait_param_is_e0509.axle`
  - `compile_fail/concurrency/spawn_of_a_part_a_method_hands_back_is_e0509.axle`
  - `compile_fail/concurrency/spawn_of_a_slot_of_a_borrowed_array_is_e0509.axle`
  - `compile_fail/concurrency/thread_run_of_a_borrowed_param_is_e0509.axle`
  - `compile_fail/concurrency/thread_create_of_a_borrowed_param_is_e0509.axle`

**E0510**

- Message: `` `{name}` is awaited a second time, but a `Future<T>` can be awaited only once ``
- Samples:
  - `compile_fail/concurrency/await_consumed_future.axle`
  - `compile_fail/concurrency/future_all_twice.axle`
  - `compile_fail/concurrency/double_await_after_a_draining_call.axle`

**E0509 fix:** pass the value, not its address. For a borrowed object, launch over a
copy (`b.get().clone()`), hold it as a `Shared<T>` (the task keeps a count of its own) or take it
`own` (the task becomes its only owner and releases it when it ends).

A method receiver is a caller-local too. A scalar, a `string`, a struct value, a `Shared<T>` /
`Weak<T>` and a stdlib handle are copied or counted and are not refused; a field of an object the
function itself owns is not refused either.

**E0510 fix:** bind the result once, `let v = await f;`, and reuse `v`. The
linear-use walker that enforces this also tracks a stored `Future<T[]>` joined
by `Future::all`.

## Iteration (E0517-E0518)

| Code | Meaning | Emitted by |
|---|---|---|
| E0517 | A `for … of` iterable is none of a `Range<T>`, an array, or a class that declares an iteration protocol (`Iterator<T>` or `Iterable<T>`). A range held in a value is none of these refusals: it is walked from its fields (`compile_pass/loops/for_of_range_in_variable.axle`) | `hir_checks/types/range_check.rs` (`for_of_non_range_iterable`) |
| E0518 | A `for … of` over a `Range<T>` whose element type is not an integer, such as `0.0..2.0` | `hir_checks/types/range_check.rs` (`for_of_range_must_be_integer`) |

**E0517**

- Message: `` `for … of` cannot walk a `{found}` ``
- Samples:
  - `compile_fail/loops/for_of_collection.axle`
  - `compile_fail/loops/for_of_half_an_iterator.axle`
  - `compile_fail/loops/for_of_wrong_shape_next.axle`
  - `compile_fail/loops/for_of_nullable_collection.axle`
  - `compile_fail/loops/for_of_trait_typed_iterator.axle`
  - `compile_fail/loops/for_of_non_iterable.axle`
  - `compile_fail/loops/for_of_int_iterable.axle`

**E0518**

- Message: `` A `for … of` range must be made of integers, but this one is made of `{found}` ``
- Samples: `compile_fail/loops/s08_for_of_float_range.axle`

An array (`T[N]` or `T[]`) is desugared to a counted loop by
`hir_builder/stmt/loops/for_of_array.rs`, and a class that declares an iteration protocol is written
as a `while` by `hir_builder/stmt/loops/for_of_iteration.rs`; neither reaches this check.

The protocols are `hasNext() : bool` with `next() : T` (an `Iterator<T>`) and
`nextSlot(start : i64) : i64` with `elementAt(slot : i64) : T` (an `Iterable<T>`); `ArrayList`,
`HashSet` and `HashMap` declare the second.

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

For the **elements**, no claim can be filed at all, because a slot's pointer is a runtime value.
`drop_insertion` proves the buffer is the objects' only route before the per-slot release walk is
emitted, and withholds the walk otherwise.

`dst[0] = src[0]` therefore leaks both objects instead of freeing each twice.

The gate is `ArrayElementCleanup::classify`
(`axle_hir_core/src/verdict/memory/release/element_cleanup.rs`), which cannot name a `DtorThenFree`
or a `FreeString` without the evidence, so the unsafe emission is unreachable rather than merely
unlikely.

The slot stays reserved for a dedicated diagnostic if an unresolvable alias origin ever needs to be surfaced as an error rather than absorbed.

## Limits / Uncabled

| Code | State | Why it cannot fire / where it would plug in |
|---|---|---|
| E0280 | retired; the slot is not reused | E0501 carries the rule, path by path |
| E0282 | retired; no variant, listed in the `error/code.rs` header | a refcount operation on a non-`Shared<T>` operand is not reached by any lowering; a factory in `error/msg/ownership.rs` would plug in if one were |
| E0295 | reserved | a bound that cannot be proven is accepted silently; a strict-mode bounds check would be the plug-in point |
| E0503 | reserved, no rule | the code carries no rule; the live set is E0501, E0502, E0504, E0505, E0506 |
| E0507 | reserved, no rule | an unreachable-`free` rule that needs a reachability analysis the flow walk does not perform |
| E0512 | variant in `error/code.rs`, no factory | a `new T[n]` over a refcount- or destructor-bearing element compiles safely: the cleanup pass emits the per-element walk through `HirStmtKind::FreeArray`, so no diagnostic is needed |
| E0520, E0522 | reserved, no variant | intended for dedicated `unshare` and double-`share` diagnostics; the flow lattice refuses a double consume under E0501 and E0505 |
| E0526 | reserved, no variant | an unresolvable alias origin is absorbed by the cleanup pass; a dedicated diagnostic would plug in at `drop_insertion::elements::elem_ownership` |

## See also

- [`../catalogue.md`](../catalogue.md) — the master index of every code
- [`types-and-members.md`](types-and-members.md) — Types, members, and declarations
- [`unimplemented.md`](unimplemented.md) — Unimplemented language features and the unsafe gate
- [`closures-and-arrays.md`](closures-and-arrays.md) — Closures, array spread, and join
- [`concurrency.md`](concurrency.md) — Concurrency — dispatch, verbs, and what a task may borrow
- [`simd.md`](simd.md) — SIMD — vector method dispatch and loop hints
- [`internal-and-codegen.md`](internal-and-codegen.md) — Internal invariants and codegen errors
