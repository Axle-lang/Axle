# Type narrowing — `is` smart-cast (flow-sensitive)

`type_propagate.rs` + `type_scope.rs` — narrows a class binding to the
subclass an `is` test proves, for the scope where the proof holds.

## The need

Dispatch is static (no vtable), so a member call through a base-typed
binding resolves on the base — to reach a subclass override on a
base-typed binding, narrow it first:

```axle
fn measure(s : Shape) {
    s.area()                // resolves to Shape.area (the base body)
    if (s is Square) {
        s.area()            // s is seen as Square here → Square.area()
    }
}
```

`is` carries a real runtime tag check (see
[`../../codegen` RTTI]); narrowing is the sema-side consumer that lets the
proven branch resolve members against the subclass.

## `TypeScope`

A stack of frames, each a `HashMap<TypeKey, HirType>` mapping a binding
proven in that frame to its **narrowed type** — the binding's declared
wrapper rebuilt around the proven subclass id
(`HeapOwned<Biome>` → `HeapOwned<Dirt>`, via `HirType::with_class_id`).

```rust
pub(crate) enum TypeKey {
    Local(LocalId),
    Param(ParamId),
}
```

Only `Local` / `Param` bindings have a stable identity the narrowing can
mention; field reads and call results are not tracked (an `obj.f is T`
proof would need a purity analysis on `f`). Inner frames shadow outer
ones, so a nested `if (b is Animal) { if (b is Dog) … }` reads `b` as the
most specific proof in scope.

Push on `if` / `while` / block-scope entry, pop on exit — popping a frame
discards every narrowing it established, so a fact proven in a then-branch
never leaks into siblings or the enclosing scope.

## Narrowing triggers

Driven from `if` / loop conditions by `type_propagate.rs`:

- Then-branch (`propagate_from_condition`): `x is T` narrows `x` to `T`;
  `a && b` propagates both halves; `!cond` re-enters the negated path.
- Else-branch (`propagate_from_negated_condition`): `!(a || b)` ≡
  `!a && !b`; `!(!cond)` ≡ `cond`, so the else of `if (x !is T)` proves
  `x is T`. A bare `x is T` known *false* gives no positive type, so it
  narrows nothing.

## Consumption

The narrowing is consumed at the **rvalue read** in
`expr::leaves::identifier`: a read of a tracked binding carries the
narrowed type instead of its declared type, so member resolution and a
`x as Sub` downcast both see the subclass. A *downward-only* guard
applies the proof only when the proven class is a **strict subclass** of
the declared one — never widening to a superclass nor crossing to an
unrelated class — so a redundant `if (dog is Animal)` cannot downgrade
`dog`'s view to `Animal`.

The lvalue (write) path is **not** narrowed: an assignment type-checks
against the declared type, and reassigning the binding clears its proof
(`expr::assignment::invalidate_type_narrowing`) — the new value's runtime
class is not tracked.

## `as`-downcast gating

A base → subclass cast `x as Sub` is a downcast. It is accepted only when
`x` already reads as `Sub` (or a subclass) through an `is` proof — the
`is` is the runtime check, so the cast lowers to an identity reinterpret.
A downcast without a covering `is` is rejected: there is no unchecked
downcast. An upcast (subclass → ancestor) is always a safe reinterpret.

## Cross-trait `is` / `as` (capability narrowing)

A value typed as one trait (`dyn Mob`) — or a base class — can be queried
at runtime for a **different** trait capability:

```axle
// `mobs` is a heterogeneous local `dyn Mob[]` (built here, iterated here).
for (i of 0..n) {
    let m : dyn Mob = mobs[i];
    m.hit();                     // Mob contract — static trait dispatch
    if (m is Flies) {            // does m's concrete type implement Flies?
        (m as Flies).flee();     // proven → dyn Flies view, Flies dispatch
    }
}
```

- `x is TraitB` is a runtime membership test: is `x`'s concrete
  `__type_id` in the set of types that implement `TraitB`? Accepted for
  any trait-object or class scrutinee (the concrete type is a runtime
  fact). `type_ops::type_check` lowers it to the same `HirTypeCheck`
  node as the class `is`; codegen reads the trait's implementer set (see
  [`../../codegen/pipeline/dispatch.md`] RTTI).
- Inside `if (x is TraitB)` the binding reads as `dyn TraitB`
  (`type_propagate` marks it via `with_class_id(TraitB)`), so
  `x.traitBMethod()` resolves against the `TraitB` contract and
  dispatches by RTTI. The consumption guard in
  `expr::leaves::identifier` applies a trait proof only when the declared
  type does **not** already statically satisfy it — a redundant
  `if (flyer is Mob)` on a `dyn Flies` binding cannot downgrade its view.
- `x as TraitB` is a capability downcast: accepted only where a covering
  `is TraitB` has proven it (the proof makes the source read as
  `dyn TraitB`, so the cast classifies as the identity `Reinterpret`).
  Without the proof, `classify_user_cast` rejects it as a `Downcast`
  (E0001) — the same rule and E-code as an unproven class downcast. A
  statically-known capability (a class to a trait it implements, a
  sub-trait to a super-trait it extends) is always a safe reinterpret.

Boxed value types compose uniformly: a struct / enum / primitive stored
in a `dyn TraitA` slot is boxed into a tagged class-box whose leading
`__type_id` is the concrete type in the implementer set, so the runtime
test and the reinterpret work with no special case.

## Limits

- No inter-procedural tracking.
- No smart-cast on fields (a narrowed field requires an intermediate local).
- The proof is dropped on any reassignment, not refined by it.
- A `dyn Trait[]` built from a literal is consumed **in the same scope**. An
  array literal lowers to a fixed-size (`Static`) array — a headerless inline
  buffer — whereas a `T[]` parameter is a heap buffer carrying a
  `[ capacity | length ]` header that a bounds-checked index reads at
  `ptr - 8`. Reinterpreting the former as the latter would read a bogus
  length, so a `Static → Dynamic` array flow is rejected across a call
  (`E0001`, `expected T[], found T[N]`). Passing an array to a function needs
  a real heap dynamic array, not a literal; iterate the literal where it is
  built.

## See also

- [`nullable-narrowing.md`](nullable-narrowing.md) — the sibling
  flow-narrowing for `T | null`, same frame-stack discipline.
- [`assignability.md`](assignability.md) — up/downcast classification.
