# `borrow_escape` — E0513 borrows are second-class

Closes the dangling-borrow hole **without region inference**. A `borrowed` / `mut` reference is *second-class*: it
is valid only for the duration of the call that lent it. The flow lattice
(`flow/`) tracks consume / use-after-free *within* a function but
deliberately does no lifetime analysis, so a borrow that **escapes the
frame** — returned, stored into a field, stored into an array element, or
stored through a pointer — would outlive its owner with no diagnostic.
This check forbids those escape positions outright — only `own` and
`Shared<T>` may outlive the call.

**Entry / exit.** Entry: the HIR is built and ownership-annotated. Exit: every
escape of a reference-typed `borrowed`/`mut` binding — `return <borrow>`, the
implicit return of a function-body tail expression (`fn f() : Box { b }`), or a
store into a field / array element / through a pointer (`obj.f = b`, `arr[i] = b`,
`*p = b`) — has surfaced E0513, and so has every such store of an owning field
read out of one. A return position that is itself control flow in value position
(`return cond ? a : b`, a `match`/`if`/`??` whose branches are borrows, a value
block) is destructured into its branches: each branch is itself a return position,
so a borrow laundered through a conditional is caught.

A sibling rule already covers the concurrency escape: `spawn(&local)` is
**E0509** (`hir_builder::expr::dispatch::concurrency`).

## Where it lives

`crates/2-sema/axle_sema/src/hir_checks/ownership/borrow_escape.rs`, wired into
the ownership check entry (`ownership::check`) alongside `mutate` and
`flow` — it runs per user function during the blocking-check phase. It
rides `HirVisit` (the light pattern, like `closeable_check`).

The flat alias tracking assumes per-function-unique `LocalId`s: `borrow_locals`
grows in source order and is never cleared at a branch exit, so an alias
established inside one branch stays marked for the rest of the body. This is
sound *only* because a `LocalId` is minted once per `let` and never reused across
scopes within a function, so two distinct source bindings never collide on the
same id — the flow lattice that would clear an alias at scope exit is not needed
under the invariant, and a `debug_assert!` in `check_function` pins it against a
future slot-reuse pass.

## What it flags (E0513)

For every parameter that is a **reference-typed** `borrowed`/`mut`
binding (and every local that directly aliases one via `let r = p`):

| Escape position | Example | Verdict |
|---|---|---|
| Return the binding | `return p;` | E0513 (`returned`) |
| Store into a field | `self.f = p;` / `obj.f = p;` | E0513 (`stored in a field`) |
| Store into an array element | `arr[i] = p;` | E0513 (`stored in an array element`) |
| Store through a pointer | `*q = p;` | E0513 (`stored through a pointer`) |

The four escape positions are the three store targets (a field, an array
element, a pointer deref) and the return site. The store-target half is decided
by `classify_escape` in `crates/2-sema/axle_hir_facts/src/ownership/escape.rs`,
which the check reads rather than re-deriving. A `Local` / `Param` target is an
in-frame rebind and is safe.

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

## Three deliberate exemptions (keep it non-breaking)

1. **The receiver `self` is never a borrow binding here.** `self` is
   `OwnershipKind::Borrowed`, but returning `self` for method chaining
   (the builder pattern — pervasive in the stdlib's `StringBuilder`) is
   sound: the caller owns the receiver and gets back a reference to its
   own live object. Keyed on the param name `naming::SELF_PARAM_NAME`.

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
   `HeapOwned` / `HeapShared` / `HeapWeak` / `Borrow` / `ArenaRef` / `User`,
   and `Nullable` of those). A `borrowed i32`, `string`, `TypeParam`, or raw
   `ptr<T>` is passed by value — returning or storing it copies the value,
   never a dangling pointer. (Excluding `TypeParam` is what keeps generic
   constructors like `Pair<K,V> { constructor(k:K){ self.key = k } }`
   legal — the template body's `k` is a `TypeParam`, not a reference.)
3. **An inert value type is not a reference.** `User(id)` spells a class
   and a `struct` the same way, so a struct parameter lands in the gate
   above as if it were a pointer — and it is not one: storing it *copies*
   it into the slot, so the field holds a new object and no borrow is
   left addressing the caller's. `check_function` therefore drops a
   parameter whose type is a value type owning **nothing**, transitively
   (`HirProgram::is_inert_value_type`, `axle_hir/src/program/model/value_type.rs`).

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

## Limit (honest)

Only the **direct** escape positions are closed. An *indirect* escape — a
borrow laundered through an intermediate data structure, or returned
behind a `Cast` — is not tracked (the check does not peel through derived
expressions, by design: under-report rather than risk a false positive).
The reachable, common dangling shapes (return / field-store / array-store
/ pointer-store / spawn) are covered; the residue is noted in
`memory/philosophy.md`.

Two further edges are left out on purpose:

- **Interior address-of (`return &p.field`) is not modelled.** Taking the
  *address* of an interior field would produce a pointer into the borrowed object
  that dangles past the call, but `&expr` producing a `ptr<T>` is already
  `unsafe`-gated in surface Axle (`check_no_raw_ptr_outside_unsafe`, E0707), so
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

`tests/samples/compile_fail/ownership/{return_borrow,store_borrow_in_field,let_alias_of_borrow_returned,store_field_of_borrow_in_field}.axle`
→ E0513, plus `store_owning_struct_in_field.axle` for the boundary of the
value-type exemption (a `struct` carrying a `string` is still gated).
`tests/samples/compile_pass/ownership/{copy_value_field_out_of_a_borrow,nullable_shared_field_of_a_borrow_stored}.axle`
hold the two edges of the owning-field rule: a scalar field stores freely, and a
`Shared<T> | null` field is co-owned rather than refused.
`tests/samples/compile_pass/ownership/{copy_value_out_of_borrow,return_self_chaining,store_value_struct_in_field}.axle`
lock the three exemptions (value-copy-out stays legal; `return self` stays
legal; an inert `struct` stores into a field and an array element with no
`own`). The stdlib's `return self` sites are the end-to-end guard.

## See also

- [`../../errors/catalogue.md`](../../errors/catalogue.md) — E0513
- [`../../memory/ownership/flow-lattice.md`](../../memory/ownership/flow-lattice.md)
  — the within-function lattice this check complements
- [`../../memory/philosophy.md`](../../memory/philosophy.md) — what the
  surface does (and does not) guarantee temporally

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Indirect escape: a borrow laundered through an intermediate data structure, or returned behind a `Cast` | not tracked, by design (under-report rather than false positive) | a derived-expression peel in `hir_checks/ownership/borrow_escape.rs` |
| Interior address-of, `return &p.field` | not modelled; the address-of is `unsafe`-gated (E0707) before this position is reachable | an interior-address rule in `borrow_escape.rs` if the `unsafe` barrier is ever relaxed |
| Store into a stack-local array or through a stack pointer | rejected conservatively; the destination's memory tier is not consulted | `borrow_escape.rs`, reading the tier stamped elsewhere |
