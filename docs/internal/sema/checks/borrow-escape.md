# `borrow_escape` — E0513 borrows are second-class

**What.** The check that stops a `borrowed` / `mut` reference from outliving the
call that lent it.

**Why.** Axle does no region inference: a borrow is *second-class*, valid only for
the call. The flow lattice (`flow/`) tracks consume and use-after-free within one
function and does no lifetime analysis, so an escaping borrow would outlive its
owner silently. Only `own` and `Shared<T>` may outlive the call.

**How to read it.** The escape positions first, then what is exempt, then what
stays open.

## When it runs and what it refuses

```text
 HIR built, ownership-annotated
        │
        ▼
 ownership::check, per user function:
   mutate ─► flow ─► borrow_escape ─► lent_result ─► launch_borrow ─► receiver_move ─► ...
        │
        ▼
   E0513 on every escape of a reference-typed borrowed / mut binding
```

| Escape | Forms |
|---|---|
| return | `return b`, or the function body's tail expression (`fn f() : Box { b }`) |
| store into a field, element, pointer or the caller's value | `obj.f = b`, `arr[i] = b`, `*p = b`, `out = b` for a `mut out`, and the compound forms |
| store inside a literal, or behind a choice | `obj.pair = (b, 1)`, `obj.f = c ? b : made()` |
| store of an owning field read out of a borrow | the same store positions |
| gift of what a call hands back of a borrow | `obj.f = held(b)`, `eat(held(b))`, `new Box(b.get())`: [behind a call](#behind-a-call) |

A return position that is itself control flow in value position
(`return cond ? a : b`, a `match` / `if` / `??` whose branches are borrows, a
value block) is destructured into its branches by
`HirExpr::for_each_value_out`: each branch is a return position, so a borrow
laundered through a conditional is caught, including a block-bodied `match` arm.

**The concurrency sibling is E0509.**

- `spawn(&local)` is refused where the call is lowered
  (`hir_builder::expr::dispatch::concurrency`).
- A borrowed object handed to a launch (`spawn`, `Thread::run`,
  `Thread::create`) is refused by `launch_borrow.rs`, and so is a part of one,
  behind a method or in a slot ([what a launch argument
  names](ownership.md#launch-of-a-borrowed-object-e0509-launch_borrowrs)).
- The task must co-own the object as a `Shared<T>` or be handed it `own`. A
  scalar, a `string`, a struct value and a stdlib handle are not objects here.

## Where it lives

| Piece | Location |
|---|---|
| The check | `crates/2-sema/axle_sema_passes/src/hir_checks/ownership/borrow_escape.rs` |
| The check behind a call | `crates/2-sema/axle_sema_passes/src/hir_checks/ownership/lent_result.rs` |
| Which results are lent | `crates/2-sema/axle_sema_facts/src/ownership/retention/lent_results.rs` (`LentResults`) |
| Which operands are given away | `crates/2-sema/axle_sema_facts/src/ownership/retention/given.rs` (`OwnershipFacts::values_given_by`) |
| Store-target classifier | `crates/2-sema/axle_sema_facts/src/ownership/values/escape.rs` (`EscapeKind::of_store`) |
| Values a control-flow form yields | `crates/0-base/axle_hir/src/expr/project.rs` (`HirExpr::for_each_value_out`) |
| Reference-type predicate | `HirType::is_escapable_ref` (`axle_hir_core/src/ty/classify/ownership.rs`) |
| Inert-value-type predicate | `HirProgram::is_inert_value_ty` / `is_inert_value_type` (`axle_hir/src/program/model/value_types/owned_resource.rs`) |

`ownership::check` skips a `carried_body` generic (checked at the stdlib build).
The check rides `HirVisit` (the light pattern, like `closeable_check`). The
store-target half is decided by `EscapeKind::of_store`; a `Local` / `Param`
target is an in-frame rebind and is safe.

### How aliases of a borrow are tracked

`ownership/place_aliases.rs`, shared with E0765 and E0509
([`ownership.md`](ownership.md#the-places-a-transfer-is-charged-to)):

- `borrow_locals` grows in source order and is not cleared at a branch exit, so
  an alias made in one branch stays marked for the rest of the body.
- Only a reassignment `r = <non-borrow>` on a path that cannot be skipped clears
  it.
- A loop body is walked again until its bindings settle, so an alias bound at the
  end reaches a `return` at its start.

This is sound *only* because a `LocalId` is minted once per `let` and never reused
in a function. A `debug_assert!` in `check_function` pins it against a slot-reuse
pass.

## What it flags (E0513)

For every parameter that is a **reference-typed** `borrowed`/`mut` binding (and
every local that directly aliases one via `let r = p` or `r = p`):

| Escape position | Example | Verdict |
|---|---|---|
| Return the binding | `return p;` | E0513 (`returned`) |
| Store into a field | `self.f = p;` / `obj.f = p;` | E0513 (`stored in a field`) |
| Store into an array element | `arr[i] = p;` | E0513 (`stored in an array element`) |
| Store through a pointer | `*q = p;` | E0513 (`stored through a pointer`) |
| Store over the caller's value | `out = p;` for a `mut out` | E0513 (`stored in the caller's value`) |
| Store inside a literal, or behind a choice | `self.pair = (p, 1);` / `self.f = c ? p : made();` | E0513, at `p` |

The check keys on **reference identity** — it fires when the escaping
expression *is* the borrow binding (a bare `Param`/`Local`, or a local aliasing
it), and when it is an **owning field read out of one**. A *value copied out of*
the borrow is legal:

```axle
// copies the i32 — legal
fn ok(b : Box) : i32 {
    return b.n;
}
// E0513 — the borrow escapes
fn bad(b : Box) : Box {
    return b;
}
```

A field of a class type (`m.store`) or an array type (`m.buf`) is not a copy:
it is the object `m`'s owner releases at its teardown. Stored into a field, an
array element or through a pointer, it gains a second owner and is released
twice, so it is refused in those **store** positions exactly as the borrow is —
through a field chain (`m.inner.store`) and through a local bound to one. A
**return** of it stays legal: it is the getter shape the `self` exemption below
admits, and `drop_insertion` answers it at the caller. A `Shared<T>` / `Weak<T>`
field, `| null` or not, is refcounted and stays out.

A `Shared<T>` borrow, `| null` or not, is co-owned rather than refused where the compiler
increments it: returned whole (`refcount_balance`), or stored into a field or
array element. A store through a pointer carries no increment and stays flagged.
A conditional over `Shared` bindings in a return position
(`return flag ? a : b;`) is judged leaf by leaf, as a plain `return a;` is:
`refcount_balance` raises every arm of a branching strong reference a `return`
owns, so each arm hands the caller a count of its own.

### What a store hands over

The place stored into comes to hold each value the source can be, and what a literal is given for its fields,
its elements or its payload (`HirExpr::values_put_in_place`). Each is judged on its own:

```text
 self.pair = c ? (b, 1) : (new Box(2), s)

                 ┌── (b, 1) ────────────┬── b          a borrow            E0513 at b
 the value is ───┤                      └── 1          a number            fine
                 └── (new Box(2), s) ───┬── new Box    made here           fine
                                        └── s          a Shared<T>         counted there, fine
```

| The literal is | A borrow inside it |
|---|---|
| stored in a field, an element, the caller's value | refused: the holder may outlive the owner of the borrow and read a dead object, or release it a second time |
| bound to a name that is stored later | refused at that store (`BorrowShape::Enclosed`) |
| returned | accepted: the caller sees an object it still owns, and no callee proves the result fresh |

A part of the caller's value put back into it, `p = Pair { a: p.a, b: made() }`, gains no second owner and is
accepted.

## Behind a call

A function may hand back an object that still belongs to its argument. The caller reads the result as it would
read the field: it may look at it or return it, and may not give it to a new owner.

```text
 fn held(s : Spare) : Card { return s.card; }

 h.one = s.card       the field itself                 E0513, borrow_escape
 h.one = held(s)      the same object, behind a call   E0513, lent_result
 h.one = made(s)      a new object                     accepted
```

**Which results are lent.** `LentResults` answers for every function and every input, the receiver being input 0.
Each `return` is followed back to where its value was read from, and the functions it calls are solved together:

```text
 return s.card ───────────────────────► input 0
 return c ? s.card : new Card(1) ─────► input 0, or nothing
 let c = s.card; return c ────────────► c ──► input 0
 return held(s) ──────────────────────► held, input 0 ──► s ──► input 0
 return s.cards[0] ───────────────────► input 0, a slot
```

**An object or a slot.** `LentPart` says which one the result is, and each may go to different places. A slot whose
object is stored elsewhere is left out of its array's releases. A callee releases the object while the slot still
names it:

| `s` is borrowed | Stored: `h.one = x` | Taken: `eat(x)`, `new Box(x)`, `super(x)` |
|---|---|---|
| `held(s)`, which returns `s.card` | E0513 | E0513 |
| `first(s)`, which returns `s.cards[0]` | accepted, as `h.one = s.cards[0]` is | E0513 |
| `s.cards[0]` itself | accepted | E0504, by the ownership flow |

| Question | Answer |
|---|---|
| Which way does it err? | towards *not lent*: a program is refused only where a `return` was read and leads to the argument |
| Two functions that only return each other's result? | neither lends: the least fixpoint starts from nothing |
| A native function? | what the stdlib build declared of its result |
| A trait call? | lent when one of the bodies it may run lends |
| An `own` argument? | never lent: the function gives what it owned |

**Which operands are given away.** `values_given_by` lists them once, for this check and for `receiver_move`:

| Site | Given |
|---|---|
| `eat(x)`, `h.put(x)` | the arguments the callee takes |
| `new Box(x)`, `super(x)` | the arguments the constructor takes |
| `h.one = x`, `a[i] = x` | the value stored |

**Whose object.** The refusal is for an object the *caller* owns: a parameter that is not `own`, or the receiver.
An object that belongs to a local is left to `drop_insertion`, which withholds the release of the owner.

**The object of a `Shared<T>`.** Its handles release it, and a counted release cannot be held back. So a part of
it is refused to a second owner whoever holds the handle, a local included:

```text
 let s = share new Spare();

 h.one = s.get()                 E0513: the last handle of `s` releases the card
 eat(s.get())                    E0513
 read(s.get()),  s.get().v       a look
 h.shared = s                    the handle itself: one more count
```

A method reads the object through a view of the handle (`HirExpr::shared_view_handle`), and
`BorrowedValues::holders_behind` follows the view back to it. A launch is not refused on this ground
(`Keeper::Handles`): only what the caller releases is (E0509).

**An array of the function.** A slot of it may hold a lent object: the array carries what its slots are given, and
is judged where it goes. `return [held(s)];` leaves each object to its holder, and `h.cards = [held(s)];` is E0513.
What a slot gives back is judged like a call's result, whoever filled the slot:

```text
 let a = [s.card];
 h.one = a[0];                   E0513: `s` still owns the card
 h.one.v = a[0].v;               a look
 let b = a;  b[0] = held(s);     E0513: `a` and `b` name one array, so the store is judged at once
```

**What is put back.** A part of the value a store replaces gains no second owner, and is accepted:

```text
 let first = self.head;
 self.head = first.after();      the old head is replaced by what followed it
 self.spare = first.after();     E0513: the list still holds it
```

## Exemptions (keep it non-breaking)

1. **The receiver `self` is never a borrow binding here.** `self` is
   `OwnershipKind::Borrowed`, but returning `self` for method chaining (the
   builder pattern — pervasive in the stdlib's `StringBuilder`) is sound: the
   caller owns the receiver and gets back a reference to its own live object.
   The receiver is the parameter `HirFunction::receiver_param` names (the
   canonical `naming::SELF_PARAM_NAME`).

   The exemption covers the receiver and does **not** peel a derived
   expression, so `return self.buf;` — a getter handing out an owned field —
   is admitted too. That is deliberate and it is what makes a getter
   writable, but it moves the question to the *caller*: a function returning
   a value borrowed from a local it owns must not free that local on the way
   out. `drop_insertion` answers it there, by keeping the owner alive
   ([`../../memory/ownership/escape-analysis.md`](../../memory/ownership/escape-analysis.md)),
   and the cost is a leak until the callee's return is proven fresh — never
   a use-after-free.
2. **Only reference-typed borrows are tracked** (`HirType::is_escapable_ref`:
   `HeapOwned` / `HeapShared` / `HeapWeak` / `Borrow` / `ArenaRef` / `User` /
   `TraitObject`, and `Nullable` of those). A `borrowed i32`, `string`,
   `TypeParam`, tuple or raw `ptr<T>` is passed by value — returning or storing
   it copies the value, never a dangling pointer. Excluding `TypeParam` is what
   keeps generic constructors like `Pair<K,V> { Pair(k:K){ self.key = k } }`
   legal: the template body's `k` is a `TypeParam`, not a reference. A dynamic
   `T[]`, a `Function` and a `Future` are excluded too, on purpose: arrays are
   forwarded as ownership transfers, closures and handles are governed by
   capture ownership and the concurrency model (the predicate's own doc says why).
3. **An inert value type is not a reference.** `User(id)` spells a class
   and a `struct` the same way, so a struct parameter lands in the gate
   above as if it were a pointer — and it is not one: storing it *copies*
   it into the slot, so the field holds a new object and no borrow is
   left addressing the caller's. `check_function` therefore drops a
   parameter whose type is a value type owning **nothing**, transitively.

   The exemption stops where ownership starts. A `struct Label { text :
   string }` is still gated: its copy duplicates a heap handle, and `own`
   is how the source says which of the two is responsible for it. So the
   caution runs in the safe direction on both sides — a `false` verdict
   costs a keyword, a wrong `true` would cost a double free, and anything
   the predicate cannot see through (an unresolved id, a type parameter,
   a cycle) answers `false`.

   The exemption is applied at the tracking site rather than inside
   `HirType::is_escapable_ref`, because that predicate has a second reader:
   `hir_analyses::abi::param_ref_attrs` uses it to stamp `nocapture`, which
   asks a different question (is this parameter a pointer nobody keeps)
   and must keep its own answer.

## What stays open

An *indirect* escape — a borrow behind a `Cast` — is not tracked (the check does not peel through derived
expressions, by design: under-report rather than risk a false positive).
The reachable, common dangling shapes (return / field-store / array-store
/ pointer-store / spawn) are covered; the residue is noted in
[`../../memory/philosophy.md`](../../memory/philosophy.md).

Two further edges are left out on purpose:

- **Interior address-of (`return &p.field`) is not modelled.** Taking the
  *address* of an interior field would produce a pointer into the borrowed object
  that dangles past the call, but `&expr` producing a `ptr<T>` is already
  `unsafe`-gated in surface Axle (`raw_ptr_op_outside_unsafe`, E0707), so
  the user has crossed an explicit `unsafe` barrier before this position is
  reachable. The guarantee is stated for safe code; an interior `&p.field` escape
  is the responsibility of the `unsafe` block that took the address.
- **A store into a stack-local array / through a stack pointer is rejected
  conservatively.** `arr[i] = b` / `*p = b` surface E0513 without distinguishing
  the destination's memory tier: a store into a strictly stack-local `arr` does
  not actually let `b` outlive the call and is in fact safe, but is rejected
  anyway. This errs toward rejecting safe code, never toward missing an escape —
  the correct side for a defensive check — because the destination's tier is
  stamped elsewhere and threading it here would only *relax* the rule.

## Tripwires

| Samples (under `tests/samples/`) | Hold |
|---|---|
| `compile_fail/ownership/{return_borrow,store_borrow_in_field,let_alias_of_borrow_returned,store_field_of_borrow_in_field}.axle` | E0513 |
| `compile_fail/ownership/{return_borrow_via_match_block_tail,s08_return_borrow_ternary}.axle` | E0513 through a conditional / block-bodied branch |
| `compile_fail/ownership/{borrowed_param_stored_inside_a_tuple,borrowed_param_stored_inside_an_enum,borrowed_tuple_stored_over_a_mut_param}.axle` | E0513 for what a literal holds, and for a store over the caller's value |
| `compile_fail/ownership/{an_accessor_result_of_a_borrowed_object_is_stored,an_accessor_result_of_self_is_given_away}.axle` | E0513 behind a call |
| `compile_pass/ownership/an_accessor_result_is_read_and_a_new_object_is_stored.axle` | a look at a lent result, and the gift of a new object |
| `compile_pass/memory/a_value_stored_over_a_mut_parameter_is_the_callers.axle` | a name of the callee stored there is released once, by the caller |
| `compile_fail/ownership/store_owning_struct_in_field.axle` | the boundary of the value-type exemption (a `struct` carrying a `string` is still gated) |
| `compile_pass/ownership/{copy_value_field_out_of_a_borrow,nullable_shared_field_of_a_borrow_stored}.axle` | the two edges of the owning-field rule: a scalar field stores freely, a `Shared<T> \| null` field is co-owned rather than refused |
| `compile_pass/ownership/{copy_value_out_of_borrow,return_self_chaining,store_value_struct_in_field}.axle` | the exemptions: value-copy-out stays legal, `return self` stays legal, an inert `struct` stores into a field and an array element with no `own` |

The stdlib's `return self` sites are the end-to-end guard.

## See also

- [`../../errors/catalogue.md`](../../errors/catalogue.md) — E0513
- [`../../memory/ownership/flow-lattice.md`](../../memory/ownership/flow-lattice.md)
  — the within-function lattice this check complements
- [`../../memory/philosophy.md`](../../memory/philosophy.md) — what the
  surface does (and does not) guarantee temporally

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Indirect escape: a borrow behind a `Cast` | not tracked, by design (under-report rather than false positive) | a derived-expression peel in `hir_checks/ownership/borrow_escape.rs` |
| Interior address-of, `return &p.field` | not modelled; the address-of is `unsafe`-gated (E0707) before this position is reachable | an interior-address rule in `borrow_escape.rs` if the `unsafe` barrier is ever relaxed |
| Store into a stack-local array or through a stack pointer | rejected conservatively; the destination's memory tier is not consulted | `borrow_escape.rs`, reading the tier stamped elsewhere |
