# Type narrowing — `is` smart-cast (flow-sensitive)

**What.** When an `is` test lets a base-typed binding be used as the subclass.

**Why.** Member calls resolve statically, so the narrowed type decides which body runs.

**How to read.** [Narrowing triggers](#narrowing-triggers) says what proves it,
[What a proof does and when it ends](#what-a-proof-does-and-when-it-ends) how long it lasts.

## In the code

| Step | File (under `hir_builder/`) | Entry point |
|---|---|---|
| Read the condition | `narrowing/type_propagate.rs` | `propagate_from_condition`, `propagate_from_negated_condition` |
| Hold the proofs | `narrowing/type_scope.rs` | `TypeScope` |
| Open a narrowed frame | `ctx/scope_doors.rs` | `LowerCtx::with_narrowed_guard` |
| Apply at a read | `expr/leaves/identifier.rs` | `narrowed_read_type` |
| Drop on a write | `expr/assignment/narrowing.rs` | `invalidate_type_narrowing` |
| Judge an `as` | `expr/coerce/cast_classify.rs` | `classify_user_cast` |

It all runs during lowering. Nothing is stamped for codegen beyond the narrowed type on the read node.

```
  condition ─▶ type_propagate ─▶ TypeScope frame ─▶ identifier read takes the narrowed type
                                       ▲
                       assignment ─────┘ clears the proof in every frame
```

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

A stack of frames, each a `HashMap<Binding, HirType>` mapping a binding
proven in that frame to its **narrowed type** — the binding's declared
wrapper rebuilt around the proven subclass id
(`HeapOwned<Biome>` → `HeapOwned<Dirt>`, via `HirType::with_class_id`).

Only a `Binding`, a local or a parameter, has a stable identity the narrowing can
mention; field reads and call results are not tracked (an `obj.f is T`
proof would need a purity analysis on `f`). Inner frames shadow outer
ones, so a nested `if (b is Animal) { if (b is Dog) … }` reads `b` as the
most specific proof in scope.

Frames are pushed by `with_scope` (block, `if`, loops, lambda, match arm, catch) and `with_narrowed_guard`.
Popping one discards what it proved, so a fact never leaks into a sibling or the enclosing scope.

## Narrowing triggers

| Where the condition applies | What is propagated |
|---|---|
| then-branch of `if`, ternary-like guard, `while` and `for` bodies | the condition |
| `else` branch | its negation |
| right side of `a && b` | `a` |
| right side of `a \|\| b` | the negation of `a` |
| **after** `if (cond) { return / throw / break / continue }` with no `else` | the negation of `cond`, for the following statements |

| Condition shape | True | False |
|---|---|---|
| `x is T` | narrows `x` to `T` | narrows nothing: no positive type |
| `a && b` | both halves | — |
| `a \|\| b` | — | both halves negated |
| `!cond` | the falsity of `cond` | `cond` (so the `else` of `x !is T` proves `x is T`) |

Only a `Local` or `Param` operand is recorded (`binding_key`).

## What a proof does and when it ends

| Test | Binding reads as | Holds until | Refused with |
|---|---|---|---|
| `x is Sub` (then-branch) | `Sub`, only when `Sub` is a strict subclass of the declared type | the frame pops, or `x` is reassigned | `x as Sub` without a covering `is`: E0001 (`downcast_without_is_proof`) |
| `x is Trait` (then-branch) | a `Trait` view, unless the declared type already satisfies `Trait` | the same | a trait cast without a covering `is`: E0001 |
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

The narrowing is consumed at the **rvalue read** in `expr::leaves::identifier`:
a read of a tracked binding carries the narrowed type instead of its declared
type, so member resolution and a `x as Sub` downcast both see the subclass.

A *downward-only* guard applies the proof only when the proven class is a
**strict subclass** of the declared one — never widening to a superclass nor
crossing to an unrelated class — so a redundant `if (dog is Animal)` cannot
downgrade `dog`'s view to `Animal`.

A trait proof follows the same rule: it applies only when the declared type does not already satisfy the trait.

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

A value typed as one trait (`Mob`) — or a base class — can be queried
at runtime for a **different** trait capability:

```axle
// `mobs` is a heterogeneous local `Mob[]` (built here, iterated here).
for (i of 0..n) {
    let m : Mob = mobs[i];
    m.hit();                     // Mob contract — static trait dispatch
    if (m is Flies) {            // does m's concrete type declare Flies?
        (m as Flies).flee();     // proven → Flies view, Flies dispatch
    }
}
```

- `x is TraitB` is a runtime membership test: is `x`'s concrete `__type_id` in
  the set of types that declare `TraitB`? Accepted for any trait-object or class
  scrutinee (the concrete type is a runtime fact).

  `expr::coerce::type_ops::type_check` lowers it to the same `HirTypeCheck` node
  as the class `is`; codegen reads the trait's declarer set (see the RTTI notes
  in
  [`../../codegen/pipeline/dispatch.md`](../../codegen/pipeline/dispatch.md)).
- Inside `if (x is TraitB)` the binding reads as `TraitB`
  (`type_propagate` marks it via `with_class_id(TraitB)`), so
  `x.traitBMethod()` resolves against the `TraitB` contract and
  dispatches by RTTI. The consumption guard in
  `expr::leaves::identifier` applies a trait proof only when the declared
  type does **not** already statically satisfy it — a redundant
  `if (flyer is Mob)` on a `Flies` binding cannot downgrade its view.
- `x as TraitB` is a capability downcast: accepted only where a covering
  `is TraitB` has proven it (the proof makes the source read as `TraitB`, so the
  cast classifies as the identity `Reinterpret`). Without the proof,
  `classify_user_cast` rejects it as a `Downcast` (E0001) — the same rule and
  E-code as an unproven class downcast.

  A statically-known capability (a class to a trait it declares, a sub-trait to
  a super-trait it extends) is always a safe reinterpret.

Boxed value types compose uniformly: a struct / enum / primitive stored
in a `TraitA` slot is boxed into a tagged class-box whose leading
`__type_id` is the concrete type in the declarer set, so the runtime
test and the reinterpret work with no special case.

## A trait-array literal in a dynamic slot

A `Trait[]` (or any array) literal targeting a dynamic `T[]` slot is materialised on the heap: a
`[ capacity | length ]`-headered buffer typed `Array { Dynamic }`. It flows into a `T[]` parameter, return or field,
and is bounds-checked and freed off its header.

| Shape | When | Teardown |
|---|---|---|
| `HeapArrayInit` (codegen `aggregates/array/heap_init.rs`) | the element is scalar or a trait object **and** no element's subtree can unwind | freed once, no per-slot cleanup; a trait box is conservatively leaked, scalars copy; an all-constant literal folds to one block copy |
| the [named-buffer block](../transforms/array-spread-concat/lowering.md): `new T[N]` bound to a local | otherwise: an owning element (class with a destructor, `Shared<U>`, owned `string`), or an element that can unwind | the cleanup ledger holds the buffer and tears it down slot by slot, like one the author wrote |

Guard: `tests/samples/compile_pass/oop/downcast_after_is.axle`, `compile_pass/oop/trait_is_narrowing.axle`,
`compile_fail/classes/edge_downcast_rejected.axle`, and the `classify_user_cast` tests in
`expr/coerce/type_ops_tests.rs`.

## See also

- [`nullable-narrowing.md`](nullable-narrowing.md) — the sibling
  flow-narrowing for `T | null`, same frame-stack discipline.
- [`assignability.md`](assignability.md) — up/downcast classification.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Inter-procedural proofs | not tracked | none planned |
| Smart-cast on a field (`obj.f is T`) | not tracked: only `Local` and `Param` bindings have a stable key; bind the field to a local first | a purity proof on the field read, then a key for the place |
| Refinement of a narrowing by a reassignment | not implemented: a reassignment drops the proof and nothing refines it | the `invalidate_type_narrowing` choke point in `expr/assignment/narrowing.rs` |
| Single free of a boxed value reached through a trait-typed binding | conservatively leaked (memory-safe) | the owned-trait representation, see [`traits-and-generics/dispatch.md`](traits-and-generics/dispatch.md) |
