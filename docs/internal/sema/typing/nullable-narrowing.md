# Nullable narrowing — flow-sensitive

A `T | null` binding is read as `T` only where the flow has proven it is not
null. The narrowing lives in `hir_builder/narrowing/`:
`HirExpr::null_tests_when` says what a condition proves, `null_propagate.rs` marks
it, and `null_scope.rs` holds the frame stack. It is the
null-side twin of [`type-narrowing.md`](type-narrowing.md).

The page answers two questions: which conditions prove a binding non-null, and
what ends that proof. The proof is lexical. A guard frame opens with the
condition, and everything it proved is gone when the frame pops or when the
binding is reassigned a possibly-null value (see
[What ends a narrowing](#what-ends-a-narrowing)).

## The need

```axle
fn process(x : MyClass | null) {
    if (x != null) {
        x.field         // valid: x is T here
    }
    x.field             // error: x is T | null here
}
```

## `NullScope`

A stack of frames, each a flat `HashSet<Binding>` of names *proven
non-null* in that frame. There is no per-binding state enum — a binding
is either present in some live frame (proven non-null at the current
expression position) or absent (treated as full `T | null`).

Only a `Binding`, a local or a parameter, has a stable identity the narrowing can
mention; field reads and call results are deliberately not tracked
(`obj.f != null` would need a purity proof on `f` to be sound). A
binding is non-null iff *any* frame on the stack contains its key
(`is_non_null`), so an outer-frame narrowing stays visible inside a
pushed inner frame.

A guard frame is pushed by an `if`, `while` or C-style `for` condition and by the
right operand of `&&` / `||`; every block also opens a frame through `with_scope`,
which holds no narrowing until a guard writes into it. Popping a
frame discards every narrowing it established, so a fact proven in a
then-branch never leaks into siblings or the enclosing scope.

```
  enclosing frame  { }
        │
  if (x != null) {          push frame, mark Binding::Local(x) present
        x.field              ──▶ is_non_null(x): true (found on top frame) ──▶ OK
  }                          pop frame — the mark is gone
        x.field              ──▶ is_non_null(x): false ──▶ field_on_nullable_receiver
```

| Condition | Then-branch narrows | Else-branch narrows |
|---|---|---|
| `x != null` / `null != x` | `x` | — |
| `!(x == null)` (≡ `x != null`) | — | `x` |
| `a && b` | both `a` and `b`, recursively | — |
| `!(a \|\| b)` (De Morgan → `!a && !b`) | — | both `a` and `b`, negated, recursively |
| `!(a && b)` | — | — (a disjunction the flat set cannot represent; skipped) |

The narrowing is consumed by the member-access and indexing paths —
`expr::access_grp::access::field_access`, `expr::dispatch::calls::method::method_call`
and `access::require_non_null_indexable` (an index read or write) — through one
predicate, `null_scope::receiver_is_proven_non_null`. An un-narrowed `T | null`
access is rejected with `field_on_nullable_receiver`, `method_on_nullable_receiver`
or `index_on_nullable_receiver`.

One predicate for both, because the two answers cannot differ: dereferencing a
null receiver to read a field and dereferencing it to load a dispatch tag fault
identically. Asking per dispatch kind answers only for that kind — a class
method is caught downstream by its resolved callee's `self` parameter slot, and
a trait method resolves against a contract that has no slot, so the check has
to sit above the dispatch rather than inside a branch of it.

`?.` carries no exemption: it reaches the check through
`safe_method::safe_method_call`, whose guard binds the receiver to a temporary
declared with the **peeled** type — inside the else-branch the value is proven
non-null, so the predicate answers for it like any other narrowed read.

## Narrowing triggers

Driven from `if` conditions by `null_propagate.rs`:

- Then-branch (`propagate_from_condition`): `x != null` / `null != x`
  marks `x` non-null; `a && b` propagates both halves.
- Else-branch (`propagate_from_negated_condition`): `!(x == null)` ≡
  `x != null` marks `x` non-null; `!(a || b)` ≡ `!a && !b` propagates
  both halves negated. (`!(a && b)` is a disjunction the flat set can't
  represent, so it is intentionally skipped.)

- Guard clause (`stmt/if_stmt.rs`): `if (x == null) { … }` with no else
  narrows the statements after it with the negated condition when the then
  block `leaves_join()` — it ends in `return` / `throw` / `break` / `continue`,
  or in a call that never returns (`exit`, `panicMsg`; see
  [Calls that never return](#calls-that-never-return)). The same rule feeds the
  bounds and type scopes.

The right operand of `&&` (and of `||`, under the negated left operand) is
lowered inside the same guard frame (`expr/binary/dispatch.rs`), so
`x != null && x.field == 0` reads `x` as `T` in its right side. `while`
and C-style `for` bodies get the guard frame too (`stmt/loops.rs`).

`?? default` and `x?.field` produce a `T` result value at the
expression level but do not register a `NullScope` narrowing for `x`.

## The `?.` desugar narrows its own temp

`expr::dispatch::calls::method::safe_nav::guard_null` binds the receiver to a
single-evaluation temp and builds the member only on the else-branch of the
null test. It records that proof the ordinary way — a `NullScope` frame marking
the temp non-null — rather than by declaring the temp's name at the payload
type.

The distinction is load-bearing, not stylistic. A read through the name then
takes the narrowed path above, which peels a `T | null` by emitting a
`CastKind::NullableUnwrap`; for a **tagged** nullable (a value payload, laid out
`{ i1 present, T }` — see [`../../codegen`](../../codegen/README.md)) that cast
is the only reading that reaches past the present flag. A name merely relabelled
`T` skips it, and the receiver becomes the address of the whole tagged pair:
the callee then reads the present flag as its first field. Nothing is refused
and nothing faults — the program answers wrongly.

What the guard is depends on the member:

| Member | Guard | Type of `x?.m()` |
|---|---|---|
| gives a value of type `R` | `x == null ? null : m(x)` | `R \| null` |
| `void` method | `if (x != null) { m(x); }` | `void` |

## Calls that never return

A call to a runtime entry point on `axle_common::abi::runtime_fn::NEVER_RETURNS`
(`exit`, `panicMsg`, the panic helpers) ends the path it is written on, so a
guard clause ending in one narrows what follows it. The fact is a
`CallReturn` on the call's `CallEffect`, written by `LowerCtx::make_call` — the
one door every call lowering goes through — from `HirFunction::never_returns`,
which reads the callee's bound symbol (`@link(symbol = …)`) or, for a
bodiless native with none, the catalogue row of its Axle name. Pass 1
reserves each free function's slot already carrying `is_native` and
`link_symbol` (`function::reserve_free`), so a native binding declared below
its caller is stamped like one declared above it. It is stamped at
lowering rather than by an analysis because this narrowing, definite assignment
and the checks below run while the body is still being lowered or right after.
`HirStmt::terminates`, `HirBlock::leaves_join` and `HirExpr::diverges` read it,
so narrowing, definite assignment, the ownership flow walk, the missing-return
check, drop insertion and match-arm typing all agree. The decision keys on the
callee's identity: a function with a body is never on the list, whatever it is
called. A null test repeated after such a guard is refused exactly as after a
`return` guard (the variable is already non-null).

Limit: a user wrapper (`fn die(m) { panicMsg(m); }`) is not inferred — its body
is not known while its callers are lowered, and Axle has no `Never` type or
annotation to declare it.

## What ends a narrowing

| Ends | Effect | Where |
|---|---|---|
| Frame pop | every proof the frame established is dropped | `NullScope` pop |
| Reassignment to a possibly-null value (a `T \| null` value or the `null` literal) | the proof is cleared in every live frame, so a later read is refused again | `expr/assignment/narrowing.rs` (`invalidate_null_narrowing`) |
| Reassignment to a provably non-null value | the proof stands | same function |
| A call, including one that aliases the binding | no effect: the narrowing is not tracked across calls | — |

## Limits

- No inter-procedural tracking
- No narrowing of a field in place — narrowing a field requires an intermediate local
- No three-state tracking: a binding is "proven non-null" or "unknown"; there is no explicit "definitely null" state

## Where the wrap is stamped

A value widening into a `T | null` slot carries a
[`CastKind::NullableWrap`](/crates/0-base/axle_hir_core/src/ops/operators.rs), and
sema stamps it at **one** point: `expr::coerce::into_slot::lower_into_slot`,
which an annotated `let`, a struct literal's field and an assignment's
right-hand side all pass through. Codegen transcribes the cast and decides
nothing about it.

One boundary cannot be settled there: the **return of a generic body**.
`return null` in `fn get() : T | null` meets a slot that is only tagged once
`T` is `i64`, and the `null` literal is never wrapped by `lower_into_slot`,
whatever the slot. `hir_passes::numeric::return_widening` therefore settles
every return path of the instantiated program: a value returned into a tagged
`T | null` that is not already that type — a payload or the `null` literal — is
wrapped in the same cast. A recogniser that reads a returned value peels the
wrap (`HirExpr::peel_nullable_wrap`): it changes how the value is carried, not
what it is.

Codegen has two doors and no third (`axle_codegen_lowering/src/types/nullable.rs`):

| Door | Used by | Decides from |
|---|---|---|
| `lift_into_slot` | the `NullableWrap` cast, an annotated `let`, an arm of an `if` expression, a `?.` field read | the value's **HIR type**: the `null` literal, a `T | null` already, or a payload |
| `expect_slot_shape` | the `return`, where no source type travels with the value | nothing: a value that is not the pair is an internal error |

Neither looks at the LLVM shape of the value to learn what it is. A payload
may itself be a struct and an address may stand for a by-address struct, so
the shape cannot tell a wrapper from its payload nor a `null` from a value;
`lift_into_slot` only uses it to refuse a value whose shape contradicts its
type.

The wrap is applied only once the value reaches the slot's **inner** type (the
"Nullable" section of [assignability.md](assignability.md)): it retypes the
value to the whole nullable type, so wrapping a payload the slot would refuse
would leave the caller's later check comparing `Nullable(X)` with `Nullable(X)`
and accepting on identity a payload no one inspected.

That single point is the whole guarantee. Over a *pointer* payload the two
representations coincide and a missing wrap is invisible; over a **value**
payload the nullable is the tagged `{ i1 present, T }` pair, and a bare `T`
written into that slot lands on the present flag — the flag then reads as the
low bit of the value and the value reads as 0. `let` wrapped and the other two
did not, so a field kept its flag and lost its payload with nothing red.

The kernel holds the floor under it: `FnBuilder::store_field` asks the struct
what the field holds and refuses a value of another shape
([`IrError::IllegalArgument`]). A forgotten wrap is then a typed refusal at
assembly rather than a wrong answer at run time — which is what a guarded
builder is for, since an LLVM pointer carries no pointee type and the raw
store is well-formed IR.

[`IrError::IllegalArgument`]: /crates/3-codegen/axle_codegen_llvm_kernel/src/builder/mod.rs

## `?.` over every receiver kind

- `?.` reaches a **method** and a **field** on every receiver and field kind
  alike. Over a value payload the result is the tagged `{ i1, T }` pair, built
  by `nullable::lift_into_slot` — the one wrap the nullable ternary
  and the `?.` method path already go through, so the three cannot disagree
  about what a present value looks like.
- The field's **declared** type is read from the declaration
  (`read::class::field_type`), not recovered by peeling the expression's own
  type: `x?.f` is `T | null` whether `f` was written `T` or already `T | null`,
  because the two collapse, and peeling the second would load an `i8` out of an
  `{ i1, i8 }` slot.

## See also

- [`assignability.md`](assignability.md) — `T → T | null` and `T | null → T` rules
- [`../checks/flow-reachability.md`](../checks/flow-reachability.md) — reachability analysis it relies on

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Null-test narrowing of a field (`obj.f != null`) | not tracked: only `Local` and `Param` bindings have a stable key, their `Binding` | a purity proof on the field read, then a key for the place |
| Definitely-null state (a third lattice value) | not implemented: a binding is proven non-null or unknown | a second set in `NullScope`, consulted by `receiver_is_proven_non_null` |
| Narrowing from `!(a && b)` | skipped on purpose: a disjunction the flat set cannot represent | a per-frame disjunction, if the flat set grows one |
