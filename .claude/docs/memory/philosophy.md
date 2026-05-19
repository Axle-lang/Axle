# Why no GC, why no borrow checker

## Design constraints

- **Garbage collectors ruin p99.** Stop-the-world pauses are incompatible with the tail-latencies of a 100 k req/s server. No GC.
- **Borrow checkers are correct but costly.** Rust gets the semantics right, but the learning cost is high. Axle aims at TypeScript-shaped ergonomics without paying that price.
- **Arenas match HTTP semantics.** Allocate, run, release. The compiler infers this shape without annotations — request-scoped is the default, cross-request needs `shared<T>`.
- **Escape analysis cleans up the residue.** Provably-local objects fall to `alloca`; the rest stays on heap or shared.

## The tradeoff

Three keywords (`mut<T>`, `own<T>`, `shared<T>`) cover the common patterns:

- **borrowed (default)** — read-only, caller keeps ownership
- **`mut<T>`** — borrow with mutation, caller keeps ownership
- **`own<T>`** — move / consume, callee takes ownership
- **`shared<T>`** — refcounted reference, cross-thread safe

Four storage tiers picked by the compiler:

- **Stack** — provably local, `alloca`
- **Arena** — request-scoped, bump + reset
- **Heap (owned)** — unique ownership, deterministic free
- **Heap (shared)** — atomic refcount

## What the language prevents *by construction*

- **Cross-function use-after-free** — an `own<T>` consumed twice is caught by the ownership-flow walker (E0501-E0508; see [`ownership/flow-lattice.md`](ownership/flow-lattice.md)).
- **Double-free** — impossible. At most one `axle_shared_free` per `shared<T>` path. Arenas don't free individually. `free` on a borrowed pointer is a type error.
- **Null dereference** — primitives non-nullable. `Nullable<T>` is opt-in with flow-sensitive narrowing.
- **Data race on `shared<T>`** — refcount ops are atomic. `synchronized` + keyword rules prevent sending a `mut<T>` across `spawn`.

## What's still on the user (or future walkers)

- Bounds checks on non-literal indices (gated on range analysis)
- Fine-grained data race patterns on non-`shared` aliased data
- Pointer arithmetic outside an array (gated on `unsafe` blocks, not yet shipped)

See [`.claude/roadmap/remaining.md`](../../roadmap/remaining.md) §5 for tracking.

## See also

- [`tiers/overview.md`](tiers/overview.md) — comparative table of the 4 tiers
- [`ownership/keywords.md`](ownership/keywords.md) — `own` / `shared` / `mut` / `borrow` detail
- [`ownership/escape-analysis.md`](ownership/escape-analysis.md) — how the compiler decides
- [`ownership/flow-lattice.md`](ownership/flow-lattice.md) — E0501-E0508 use-after-move, double-move
