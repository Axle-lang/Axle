# Why no GC, why no borrow checker

## Design constraints

- **Garbage collectors ruin p99.** Stop-the-world pauses are incompatible with the tail-latencies of a 100 k req/s server. No GC.
- **Borrow checkers are correct but costly.** Rust gets the semantics right, but the learning cost is high. Axle aims at TypeScript-shaped ergonomics without paying that price.
- **Arenas match HTTP semantics.** Allocate, run, release. The compiler infers this shape without annotations — request-scoped is the default, cross-request needs `Shared<T>`.
- **Escape analysis cleans up the residue.** Provably-local objects fall to `alloca`; the rest stays on heap or shared.

> **"No borrow checker" is shorthand, not a literal claim.** Axle *does*
> check ownership at compile time — use-after-move, use-after-free,
> double-free, leaked borrows and unbalanced refcounts are compile errors
> (E0501–E0513), enforced by a branch-aware flow lattice. What it does
> **not** have is Rust-style region inference: there are no lifetime
> annotations to write. It is a borrow checker *without lifetimes* (the
> Hylo / Mojo / Val family), not the absence of one — the honest slogan is
> "ownership checking without lifetime annotations".

## The tradeoff

Two ownership prefixes on params (`mut`, `own`) + the `Shared<T>` type wrapper cover the common patterns:

- **borrowed (default, no prefix)** — read-only, caller keeps ownership
- **`mut name: T`** — borrow with mutation, caller keeps ownership
- **`own name: T`** — move / consume, callee takes ownership
- **`Shared<T>`** — refcounted reference. Safe to send across threads: atomic counts guarantee the block is never double-freed regardless of which thread drops last. Spelled as a *type* (not a prefix) because the runtime has a distinct 16-byte header (two `AtomicU32` counts + `u64` payload size).
  - **Thread safety guarantee**: the count is thread-safe.
  - **Data race warning**: the payload is **not** synchronized — concurrent field mutations from two threads are a data race the compiler does not prevent. Guard with `synchronized` (see [The tradeoff](#the-tradeoff) below).

Four storage tiers picked by the compiler:

- **Stack** — provably local, `alloca`
- **Arena** — request-scoped, bump + reset
- **Heap (owned)** — unique ownership, deterministic free
- **Heap (shared)** — atomic refcount

## What the language prevents *by construction*

- **Cross-function use-after-free** — an `own` param consumed twice is caught by the ownership-flow walker (E0501-E0508; see [`ownership/flow-lattice.md`](ownership/flow-lattice.md)).
- **Double-free** — impossible. At most one `axle_shared_free` per `Shared<T>` path. Arenas don't free individually. `free` on a borrowed pointer is a type error.
- **Null dereference** — primitives non-nullable. `Nullable<T>` is opt-in with flow-sensitive narrowing.
- **Corruption of the refcount itself** — the strong/weak counts are atomic, so concurrent `inc`/`dec` from different threads never lose an update or double-free the block. This does **not** extend to the payload: two threads mutating the same `Shared<T>`'s fields race exactly as they would on a raw pointer. Keyword rules (E0509/E0513) only stop a `mut`/`borrowed` *stack reference* from escaping into `spawn` — a different hazard (dangling borrow), not a payload race.

## What the surface does *not* guarantee (be explicit)

The honesty above cuts both ways — these are real holes the model does
**not** close, so user code must not assume them:

- **Mutable aliasing** — two live `mut` borrows of the same value are not
  rejected (the flow lattice is branch-aware, not value-aware). The
  compiler does not *rely* on their absence: `noalias` is
  stamped only where uniqueness is provable (a lone pointer parameter),
  so an aliased call can never miscompile — see
  [`runtime/abi-attributes.md`](runtime/abi-attributes.md).
- **Temporal use-after-free outside `Shared<T>`** — the *direct* escape
  positions are closed without region inference: a `borrowed`/`mut`
  reference that is returned, stored into a field, or `spawn`-captured is
  rejected (**E0513** / E0509 — borrows are second-class). What is still
  not tracked is an *indirect* escape (a borrow laundered through an
  intermediate data structure). Co-ownership that must outlive a scope is
  the job of `Shared<T>`.
- **Reference-cycle leaks** — `Shared<T>` is a *strong* refcount: a cycle
  whose every edge is strong never reaches zero and leaks, because the
  compiler does not detect cycles. The tool to break one is
  `Weak<T>` (`shared.downgrade()` / `weak.upgrade()`, a non-owning
  reference that does not keep the payload alive); making one edge of the
  cycle `Weak<T>` lets the block be reclaimed when the strong owners drop
  (the `Arc`/`Weak` model). Responsibility for *choosing* the weak edge is
  the user's — see [`tiers/shared-refcount.md`](tiers/shared-refcount.md).

## Raw pointers are confined, not blessed

`ptr<T>` is the FFI bridge and is **unchecked**. Every raw-pointer
operation — dereferencing a `ptr<T>`, or casting `i64 ↔ ptr<T>` — is a
compile error (**E0707**) outside an `unsafe { … }` block. The unsafe
surface is therefore *confined and grep-exhaustive*: all dangerous code
is marked. `unsafe` does not make the operation safe; it marks that the
author has taken responsibility for a guarantee the compiler cannot give.
Prefer a bounds-checked array / buffer to a raw `ptr<T>` wherever the
bytes are owned rather than borrowed across the FFI seam.

## What's still on the user (or future walkers)

- Bounds checks on non-literal indices (gated on range analysis)
- Fine-grained data race patterns on non-`shared` aliased data
- The safety *inside* an `unsafe` block — provenance, bounds, and
  lifetime of a raw `ptr<T>` are the author's responsibility there.

See [`../../roadmap/features.md`](../../roadmap/features.md) §5 for tracking.

## See also

- [`tiers/overview.md`](tiers/overview.md) — comparative table of the 4 tiers
- [`ownership/keywords.md`](ownership/keywords.md) — `own` / `mut` / borrow detail (and why `Shared<T>` is a type)
- [`ownership/escape-analysis.md`](ownership/escape-analysis.md) — how the compiler decides
- [`ownership/flow-lattice.md`](ownership/flow-lattice.md) — E0501-E0508 use-after-move, double-move
