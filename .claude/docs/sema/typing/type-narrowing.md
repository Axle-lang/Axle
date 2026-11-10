# Type narrowing — `is` smart-cast (flow-sensitive)

An `is` test proves that a class binding holds a subclass. The page answers what
the test proves, in which lexical scope, and what ends the proof. The proof narrows
the binding's type, for the lexical scope where the proof holds, so member
calls resolve against the subclass. The mechanism lives in
`hir_builder/narrowing/`: `type_propagate.rs` reads the condition and
`type_scope.rs` holds the frame stack.

## The need

Dispatch on a class is static (no vtable), so a member call through a
base-typed binding resolves on the base. To reach a subclass override on a
base-typed binding, narrow it first:

```axle
fn measure(s : Shape) {
    s.area()                // resolves to Shape.area (the base body)
    if (s is Square) {
        s.area()            // s is seen as Square here → Square.area()
    }
}
```

`is` carries a real runtime tag check (see the RTTI notes in
[`../../codegen/pipeline/dispatch.md`](../../codegen/pipeline/dispatch.md));
narrowing is the sema-side consumer that lets the proven branch resolve
members against the subclass.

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

## What a proof does and when it ends

| Test | Binding reads as | Holds until | Refused with |
|---|---|---|---|
| `x is Sub` (then-branch) | `Sub`, only when `Sub` is a strict subclass of the declared type | the frame pops, or `x` is reassigned | `x as Sub` without a covering `is`: E0001 (`downcast_without_is_proof`) |
| `x is Trait` (then-branch) | a `dyn Trait` view, unless the declared type already satisfies `Trait` | the same | a trait cast without a covering `is`: E0001 |
| `x !is T` (else-branch) | `T`, by double negation | the same | — |

```
  enclosing frame  { s : Shape }
        │
  if (s is Square) {          push TypeScope frame: s -> Square
        s.area()              ──▶ resolves on Square (rvalue read)
        s = other;            ──▶ invalidate_type_narrowing: proof removed
  }                           pop frame
        s.area()              ──▶ resolves on Shape again
```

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
(`assignment::narrowing::invalidate_type_narrowing`) — the new value's runtime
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
  fact). `expr::coerce::type_ops::type_check` lowers it to the same `HirTypeCheck`
  node as the class `is`; codegen reads the trait's implementer set (see the
  RTTI notes in [`../../codegen/pipeline/dispatch.md`](../../codegen/pipeline/dispatch.md)).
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
- A `dyn Trait[]` (or any array) literal **targeting a dynamic `T[]` slot** is
  materialised on the heap — a `[ capacity | length ]`-headered buffer typed
  `Array { Dynamic }` — so it flows into a `T[]` parameter / return / field and
  is bounds-checked and freed off its header. Two shapes produce that buffer:
  - `HeapArrayInit`, lowered by codegen's `aggregates/array/heap_init.rs`, when the element is
    **scalar or a trait object** *and* no element's subtree can unwind. The
    buffer frees once with no per-slot cleanup — no double-free of the elements
    (a trait box is conservatively leaked; scalars copy) — and an all-constant
    literal folds to a single block copy.
  - the named-buffer block of
    [`transforms/array-spread-concat/lowering.md`](../transforms/array-spread-concat/lowering.md),
    otherwise: an owning element type (a class with a destructor, `Shared<U>`,
    an owned `string`) needs a per-element teardown the heap-literal free does
    not emit, and an element whose subtree can unwind would abandon the buffer
    before the binding that owns it exists. The literal lowers to
    `new T[N]` bound to a local, which is what puts the buffer in the
    cleanup ledger's hands — so it crosses a call and is torn down slot by slot
    exactly like one the author wrote.

## See also

- [`nullable-narrowing.md`](nullable-narrowing.md) — the sibling
  flow-narrowing for `T | null`, same frame-stack discipline.
- [`assignability.md`](assignability.md) — up/downcast classification.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Smart-cast on a field (`obj.f is T`) | not tracked: only `Local` and `Param` bindings have a stable key | a purity proof on the field read, then a `TypeKey` for the place |
| Refinement of a narrowing by a reassignment | not implemented: a reassignment drops the proof and nothing refines it | the `invalidate_type_narrowing` choke point in `expr/assignment/narrowing.rs` |
| Single free of a boxed value reached through a trait-typed binding | conservatively leaked (memory-safe) | the owned-trait representation, see [`traits-and-generics/dispatch.md`](traits-and-generics/dispatch.md) |
