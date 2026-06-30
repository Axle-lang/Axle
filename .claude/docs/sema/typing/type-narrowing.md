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

## Limits

- No inter-procedural tracking.
- No smart-cast on fields (a narrowed field requires an intermediate local).
- The proof is dropped on any reassignment, not refined by it.

## See also

- [`nullable-narrowing.md`](nullable-narrowing.md) — the sibling
  flow-narrowing for `T | null`, same frame-stack discipline.
- [`assignability.md`](assignability.md) — up/downcast classification.
