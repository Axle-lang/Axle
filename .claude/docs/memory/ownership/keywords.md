# Ownership keywords

Function parameters take 3 optional keywords that express ownership. Default (none) = borrow read-only.

## Table

| Keyword | Semantics | Compile-time enforcement |
|---|---|---|
| (none) | Borrow read-only. Caller keeps ownership. | Writes to a non-`mut` borrow are rejected by the lvalue lowerer. Zero-cost, just a pointer copy. |
| `mut<T>` | Borrow with mutation. Caller keeps ownership. | E0281 — `mut<T>` parameter never mutated in the body (`checks/ownership/mutate.rs`). |
| `own<T>` | Move / consume. Callee takes ownership. | E0280 — `own<T>` parameter referenced more than once in the body (`checks/ownership/consume.rs`). |
| `shared<T>` | Refcounted reference. Cross-thread safe. | Auto-applied to elements of long-lived collections (`ArrayList<T>`, `HashMap<K, V>`). |

## Subtleties

- Passing `mut<T>` across `spawn` is rejected (`E0509`).
- Returning a value that closes over an `own<T>` escapes the callee frame — escape analysis sees the flow.
- Ownership-flow dataflow (E0501-E0508) catches use-after-move and double-move patterns the simple consume counter misses. See [`flow-lattice.md`](flow-lattice.md).

## Where it lives in the code

- `checks/ownership/consume.rs` — naive counter for E0280
- `checks/ownership/mutate.rs` — naive counter for E0281
- `checks/ownership/flow/` — fixpoint walker on `BindingKey` states for E0501-E0508

## Examples

```axle
fn read_only(x : MyClass)       { x.field }              // borrow by default
fn mutate(mut<MyClass> x)       { x.field = 42 }         // mutate via borrow
fn consume(own<MyClass> x)      { /* x moved here */ }   // E0280 if reused after
fn share(shared<MyClass> x)     { /* auto refcount inc/dec */ }
```

## Why 3 keywords and not more

Axle aims at Kotlin-shaped ergonomics. Three keywords (plus the default borrow) cover the common patterns — read, mutate, consume, share — without introducing Rust-style lifetime annotations.

Rare patterns (temporary mutable aliasing, pointer arithmetic, unsafe blocks) are not exposed at the language surface today. They'll be added via `unsafe { ... }` when the need arises (see [`.claude/roadmap/remaining.md`](../../../roadmap/remaining.md)).

## See also

- [`escape-analysis.md`](escape-analysis.md) — how these keywords influence the chosen tier
- [`flow-lattice.md`](flow-lattice.md) — E0501-E0508 dataflow checks
- [`../tiers/overview.md`](../tiers/overview.md) — the 4 storage tiers
