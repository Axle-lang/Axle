# Ownership checks — E0281 + E0283 + flow lattice E0501-E0508 + borrow escape E0513

Details the ownership walkers in `hir_checks/ownership/`.

## Sub-modules

| Sub-module | Codes | Role |
|---|---|---|
| `mutate.rs` | E0281 | Naive counter: `mut` parameter never mutated |
| `receiver_mut.rs` | E0283 | A read-only `self` receiver is mutated |
| `flow/` | E0501-E0508 (E0280 alias) | Fixpoint walker on `Live/Moved` lattice |
| `borrow_escape.rs` | E0513 | A `borrowed`/`mut` reference binding escaping its owner |

`check` (`ownership/mod.rs`) runs all four rules per non-native function (a
carried generic-collection body is skipped — it was ownership-checked on its
stdlib template). `mutate.rs` and `receiver_mut.rs` are simple linters; `flow/`
is real flow-sensitive analysis. Double-consume of an `own` value is a
flow-sensitive verdict (E0501), branch- and loop-aware. E0280 is the legacy
spelling of E0501 — `axle_diagnostics::ErrorCode::E0501.legacy_name()` returns
`Some("E0280")` so older diagnostics and external references still resolve.

## E0281 — `mut` parameter never mutated

```axle
fn maybeUpdate(mut x : MyClass) {
    x.field;            // E0281: 'x' is `mut` but never mutated — use borrow instead
}
```

The write counter tallies assignments / compound-assigns / inc-dec whose
root binding is the parameter — a whole-binding write (`x = ...`), a field
write (`x.field = ...`), or an element write (`x.0 = ...`). A method call
(`x.push(v)`) is **not** counted: distinguishing a mutating method from a
read-only one needs callee introspection the E0281 walker does not do. If
the write counter is 0, warn.

## E0283 — read-only `self` receiver mutated

`receiver_mut.rs` fires only for a method whose receiver is declared bare
`self` (`OwnershipKind::Borrowed`, keyed on `naming::SELF_PARAM_NAME`) — not
`mut self` / `own self`. Such a receiver borrows the object read-only, so the
body may read `self.field` but may not, *through the receiver*:

- **write a field** — `self.field = v` (`receiver_readonly_write`), nor
- **call a `mut self` / `own self` method** on the receiver
  (`receiver_readonly_call`) — that would mutate it transitively.

Both spellings key on the same E0283. Constructors and destructors carry an
implicitly mutable receiver (`OwnershipKind::Mutable`, injected by
`hir_builder::function::builder`) and are never checked. The scope is the
receiver only; an ordinary `borrowed` parameter is not yet read-only-enforced.
Rejecting here keeps a `mut self` promise honest: a method that mutates must
declare it, so a caller passing a shared receiver knows what can change.

## Flow lattice E0501-E0508

`flow/` — fixpoint walker catching the branch- and loop-sensitive patterns a flat counter cannot:
- Use-after-move on a CFG path
- Double-move on a path
- Inconsistent states at join (one branch moves, the other doesn't)
- Move from within destructor (cycle)

### The lattice and its `meet`

Each binding sits in one of five states (`flow/state.rs`): `LiveOwned`,
`LiveBorrow`, `Consumed { at }`, `Dropped { at }`, and `MaybeConsumed { at }`
— the "consumed on some paths but not others" state a branch join produces.
`State::meet` is the branch-join reduction, defined arm-by-arm rather than by a
catch-all: a `Consumed` on one side against a still-readable other widens to
`MaybeConsumed` (the conditional-consume that fires E0505 on the next read);
`Dropped` dominates any pairing (use-after-free already surfaced); a
`MaybeConsumed` on either side sticks; and — the arm the catch-all would
otherwise swallow — `Consumed × Consumed` stays `Consumed`, keeping the
**earliest** span so the double-move diagnostic points at the first move
(`if c { take(own w) } else { take(own w) }` is moved on every path). The final
`(Some(a), Some(b))` catch-all is reserved for the one construction-reachable
distinct pair, `(LiveOwned, LiveBorrow)`, which folds to the conservative
`LiveBorrow`; a `debug_assert!` pins that no other pair can reach it, so a stray
corruption surfaces as E0504 on the next consume rather than a panic.

The walker handles short-circuiting branch shapes (`If`, `Ternary`, `Match`,
`MatchType`, `??` / `NullCoalesce`, and each `try` / `catch` frame) with a
clone-and-meet pattern: the per-arm state is forked from the pre-branch state,
walked independently, then joined — `if` through `then.meet(&else)`, the
multi-arm forms (`Match` / `MatchType` / `TryCatch`) through the shared
`meet_all` fold. Expression-position arms ride `walk_branch_body`, the
statement-position `if` its `walk_scoped_block`; both walk the arm and then
**forget the arm's own block-scope locals** before the meet, so a `let` bound
inside one alternative never leaks a binding into the join. That arm-local
hygiene is applied uniformly across `If` / `Ternary` / `Match` / `MatchType` /
`NullCoalesce` / `TryCatch`. A consume that only happens on the rhs of `a ?? b`
widens to `MaybeConsumed` past the merge instead of polluting the
lhs-succeeded path. Loop bodies (`while` / `do-while` / `for` / `for-of`)
converge the binding lattice by re-walking the body until the state stabilises,
a bounded fixpoint (cap 8) driven by the shared L0 engine
`axle_sema_kernel::dataflow::iterate_to_fixpoint` — the kernel owns the
converge-until-`state == prev` loop, the `meet` stays here as policy.

A re-bind through an lvalue (`apply_lvalue_write`) restores a `Local` to
`LiveOwned` (a later use is valid even after a prior consume), but a **`Param`**
keeps its `LiveBorrow` contract: a write mutates *through* the binding and never
transfers ownership, so a borrowed / `mut` param stays `LiveBorrow` (a later
`own`-transfer still trips E0504) while only an owned param is restored to
`LiveOwned`. A borrowed param never reaches `Consumed`, so its current state
alone distinguishes the two.

The walker also descends into the bodies of `Throw`, `TryCatch`, `TryResources`, `Synchronized`, `SuperCall` and `Defer`, plus the `ArrayFill` / `ArrayCopy` statements emitted by the `array_idioms` transform — every HIR statement variant that can move or borrow a binding is covered. Scoped-block-bearing statements share the `walk_scoped_block` helper (walk the block, then forget its scope-locals), so a new scoped `HirStmtKind` cannot walk without also forgetting.

A callee parameter consumes its argument in two cases: it is declared `own<T>`, **or** it carries the `ContainerMove::Consumes` stamp — placed by the stdlib-collection reclaim rewrite (`instantiate::element_reclaim::insert_reclaim_and_mark_moves`) on every element the container **takes**: a `string`, an owned class, or a `Weak<U>`. A `Shared<U>` element is not consumed (the callee acquires it with a `RefcountInc`). For a `string`, what keeps the caller's binding alive is upstream, not the stamp: `hir_passes::container_acquire` rewrites the argument to `__string_clone(s)` whenever its source survives the call, so the consumed argument is the copy and `s` is only read. A name that *dies* at the call — declared in the same block from a producer, read once, never rewritten — is handed over instead, and then the binding really is consumed. Either way a later use of a consumed argument fires E0501 (`use_after_consume`), and passing a borrowed binding fires `own_from_borrow`.

See [`../../memory/ownership/flow-lattice.md`](../../memory/ownership/flow-lattice.md) for code and algorithm detail.

## Borrow escape E0513 (`borrow_escape.rs`)

A `borrowed` / `mut` reference is second-class — valid only for the call that
lent it. The flow lattice does no region inference, so a borrow that is
*returned* or *stored into a location that outlives the call* would dangle with
no diagnostic. `borrow_escape.rs` closes that hole by forbidding the escape
positions outright: an explicit `return <borrow>`, the implicit tail-expression
return, or a store into a field / array element / through a pointer
(`obj.f = b`, `arr[i] = b`, `*p = b`) surfaces **E0513** (a value laundered
through a value-position conditional is destructured into its branches, so each
is itself a return position). The receiver `self` is exempt (builder-pattern
`return self`), and a `Shared<T>` stored into a field / element is co-ownership,
not an escape.

Which parameter types the check tracks is the exhaustive `is_escapable_ref`
predicate: the owning / borrowing / arena pointer wrappers and `User(class)`
qualify (peeling `Nullable`), while every scalar, `string`, `TypeParam`, raw
`Ptr`, `Tuple`, `Range`, and `Vec` is passed by value and is excluded. Three
exclusions are **deliberate**, enumerated (no wildcard) so they cannot be
"fixed" into the gate: `Array` (`T[]`) — the stdlib routinely forwards and
stores array params as an ownership transfer, governed by the four-tier / owned-
field model, not this gate; and `Function` / `Task` / `Future` — an escaping
closure or concurrency handle is governed by capture-ownership and the handle
model, not the second-class-borrow escape gate.

## See also

- [`../../memory/ownership/keywords.md`](../../memory/ownership/keywords.md) — keywords these checks validate
- [`../../memory/ownership/flow-lattice.md`](../../memory/ownership/flow-lattice.md) — lattice + E05xx codes
- [`../../errors/catalogue.md`](../../errors/catalogue.md)
