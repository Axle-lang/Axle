# Ownership keywords

Function parameters take **2 optional prefix keywords** that express the calling-convention contract. Default (no keyword) = borrow read-only.

```
[mut|own] name : T
```

The keyword sits *before* the parameter name. It records the contract on the binding; it does **not** change the runtime representation. `Shared<T>` is **not** an ownership keyword — it's a type wrapper (see §"Shared is a type, not a qualifier" below).

## Table

| Form | Semantics | Compile-time enforcement |
|---|---|---|
| `x : T` (no keyword) | Borrow read-only. Caller keeps ownership. | Writes to a non-`mut` borrow are rejected by the lvalue lowerer. Zero-cost, just a pointer copy. |
| `mut x : T` | Borrow with mutation. Caller keeps ownership. | E0281 — `mut` parameter never mutated in the body (`hir_checks/ownership/mutate.rs`). |
| `own x : T` | Move / consume. Callee takes ownership. | E0501-E0508 — branch-aware use-after-move / double-move via the ownership-flow walker (`hir_checks/ownership/flow/`). |

The three forms share **the same runtime representation** (one pointer). Only the contract differs. That's why they're spelled as prefix qualifiers, not as types.

## The method receiver — `self` / `mut self` / `own self`

An instance method on a `class` / `struct` / `enum` / `trait` names its receiver as an **explicit first parameter**, carrying the same three contracts applied to the receiver:

| Receiver | Semantics |
|---|---|
| `self` | Read-only borrow of the receiver. Fields may be read; a write to a field is rejected by the lvalue lowerer, exactly like a non-`mut` parameter. |
| `mut self` | Mutable borrow. Field writes are permitted and — for a class or a by-pointer struct receiver — visible on the caller's binding. |
| `own self` | Consumes the receiver; the callee takes ownership. |

The body refers to the receiver through `self`. A method with **no** `self` receiver is a static / associated function called on the type. Constructors and destructors (`drop()`) do not spell a receiver: they carry an **implicit mutable receiver**, so their bodies use `self` and may write fields (a `readonly` field is writable only there). `this` is not a keyword.

```axle
class Counter {
    n : i32,
    constructor()          { self.n = 0 }        // implicit mutable receiver
    fn get(self) : i32     { return self.n }      // read-only borrow
    fn bump(mut self)      { self.n = self.n + 1 } // mutating receiver
}
```

## Subtleties

- Passing a `mut` borrow across `spawn` is rejected (`E0509`) — cross-thread mutable aliasing would race.
- Returning a value that closes over an `own` parameter escapes the callee frame — escape analysis sees the flow.
- The flow walker (E0501-E0508) replaces the earlier counter-based E0280 check. E0280 remains as a legacy alias on E0501 so older docs / diagnostics still resolve.

## Where it lives in the code

- `hir_checks/ownership/mutate.rs` — `mut` un-used check (E0281)
- `hir_checks/ownership/flow/` — fixpoint walker on `BindingKey` states (E0501-E0508)
- `axle_common::OwnershipKind` — the 3-variant enum (`Borrowed` / `Mutable` / `Owned`)

## Examples

```axle
fn read_only(x : MyClass)             { x.field }              // borrow by default
fn mutate(mut x : MyClass)            { x.field = 42 }         // mutate via borrow
fn consume(own x : MyClass)           { /* x moved here */ }   // E0501 if reused after
fn share(x : Shared<MyClass>)         { /* x is a refcounted handle */ }
```

## Shared is a type, not a qualifier

`Shared<T>` has a **distinct runtime representation** (a 16-byte `[strong: AtomicU32 | weak: AtomicU32 | size: u64]` header in front of the payload), while `mut` / `own` / borrow all compile to the same pointer with different contracts. So `Shared<T>` is a real type-constructor (capital S, generic-like brackets) — not a prefix keyword. It composes naturally with containers:

```axle
class Pool {
    entries : List<Shared<Entry>>
}

fn process(cache : Shared<Cache>, mut counter : i32) {
    counter = counter + 1
    cache.lookup(counter)
}
```

The constructor sugar `new shared T(...)` is the way to *produce* a `Shared<T>` value:

```axle
let p : Shared<Cell> = new shared Cell(42)
let q = new shared Cell(7)              // type inferred as Shared<Cell>
```

See [`../tiers/shared-refcount.md`](../tiers/shared-refcount.md) for the runtime header layout, the dtor+free drop pipeline, and the current aliasing limitations.

## Why 2 keywords and not more

Axle aims at Kotlin-shaped ergonomics. Two prefix qualifiers (plus the default borrow) cover read/mutate/consume; `Shared<T>` covers the cross-thread / aliased case as a real type. No Rust-style lifetime annotations.

Raw-pointer work is confined to `unsafe { … }`, which is a real enforced gate: dereferencing a `ptr<T>` and `i64 ↔ ptr<T>` casts are rejected outside it with **E0707** (see [`../philosophy.md`](../philosophy.md) §"Raw pointers are confined"). Other rare patterns (temporary mutable aliasing) are not surfaced at the language level today (see [`.claude/roadmap/remaining.md`](../../../roadmap/remaining.md)).

## See also

- [`escape-analysis.md`](escape-analysis.md) — how these keywords influence the chosen tier
- [`flow-lattice.md`](flow-lattice.md) — E0501-E0508 dataflow checks
- [`../tiers/overview.md`](../tiers/overview.md) — the 4 storage tiers
