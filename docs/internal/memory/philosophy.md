# Why no GC, why no lifetime annotations

**What.** Axle manages memory without a garbage collector and without user-written lifetimes.

**Why.** This page records that choice: what the language checks, and what it deliberately leaves to the author.

**How to read it.** The mechanisms are in the pages of [See also](#see-also); [`README.md`](README.md) is the map.

## Design constraints

| Constraint | Consequence |
|---|---|
| Stop-the-world pauses ruin tail latency of a busy server | no GC |
| A checker the user must satisfy is correct but costly to learn | the same safety with no ownership rule to write beyond two prefixes |
| A request is "allocate, run, release" | the compiler infers this shape; request-scoped is the default, cross-request data needs `Shared<T>` |
| Most objects never leave their function | escape analysis puts them in `alloca`; the rest lives on the heap or in a shared block |

> **"No borrow checker" is shorthand.** Axle does check ownership at compile time: use after move, use after free, double free, leaked borrows and unbalanced refcounts are compile errors (E0501 to E0521 family), enforced by a branch-aware flow lattice. It has no region inference, so there are no lifetime annotations. The accurate slogan is "ownership checking without lifetime annotations".

## The tradeoff

Two prefixes on parameters and the `Shared<T>` type cover the common patterns:

| Form | Meaning | Who keeps ownership |
|---|---|---|
| no prefix | borrowed, read-only | the caller |
| `mut name: T` | borrowed with mutation | the caller |
| `own name: T` | moved, consumed | the callee |
| `Shared<T>` | refcounted reference | shared, counted atomically |

**`Shared<T>` is safe to send across threads, but its payload is not synchronised.** The atomic counts guarantee the block is never double-freed, whichever thread drops last. Two threads mutating the same fields still race, so guard them with `synchronized`.

It is a type and not a prefix because its layout is distinct: a 16-byte header with two `AtomicU32` counts (strong, weak) and a `u64` payload size.

The compiler picks one of four storage tiers:

- **Stack**: provably local, `alloca`.
- **Arena**: request-scoped, bump and reset.
- **Heap (owned)**: unique ownership, deterministic free.
- **Heap (shared)**: atomic refcount.

## What the language prevents by construction

| Hazard | Guard |
|---|---|
| Cross-function use after free | an `own` parameter consumed twice is caught by the flow walker (E0501 to E0506, [`flow-lattice.md`](ownership/flow-lattice.md)) |
| Double free | a `drop` of a parameter the callee only borrowed is **E0514**; arena storage is never freed object by object; a shared block is released through its balanced count ([`shared-refcount.md`](tiers/shared-refcount.md)) |
| Null dereference | primitives are not nullable; `Nullable<T>` is opt-in with flow-sensitive narrowing |
| Refcount corruption | counts are atomic, so concurrent increments and decrements never lose an update (the payload is not covered) |
| A borrow dangling in a task | the borrow-escape rules (E0509, E0513) stop a `mut` or borrowed reference escaping into `spawn` |

## What the surface does not guarantee

User code must not assume any of these are closed.

### Mutable aliasing

Two live `mut` borrows of one value are not rejected: the flow lattice is branch-aware, not value-aware. The compiler does not rely on their absence. The structural `noalias` attribute is stamped only where uniqueness is provable (a lone `own` pointer parameter), so an aliased call cannot miscompile ([`abi-attributes.md`](runtime/abi-attributes.md)).

### Indirect escape

- **Direct escapes are closed.** A `borrowed` or `mut` reference that is returned, stored into a field or captured by `spawn` is rejected (E0513, E0509): borrows are second-class.
- **A borrow laundered through an intermediate data structure is not tracked.** Co-ownership that must outlive a scope is the job of `Shared<T>`.
- **A getter returning an owned field (`return self.buf;`) is admitted.** When that reference is returned out of the scope that owns the object, safety comes from **withholding the owner's teardown**, not from refusing the program. The owner then leaks, however the result is spelled.

Removing that leak needs the callee's return proven fresh, the fact `returned_storage` stamped by `hir_passes::drop_insertion`. The conservatism runs one way: a leak, never a read of a freed block ([`fresh-call-results.md`](ownership/fresh-call-results.md)).

### Reference cycles

`Shared<T>` is a strong count, so a cycle whose every edge is strong never reaches zero and leaks: the compiler does not detect cycles. Break one with `Weak<T>` (`downgrade shared`, `upgrade weak`): a weak reference does not keep the payload alive, and the author chooses the weak edge ([`shared-refcount.md`](tiers/shared-refcount.md)).

## Raw pointers are confined, not blessed

`ptr<T>` is the FFI bridge, and it is **unchecked**. Outside an `unsafe { ... }` block, these are compile errors (**E0707**):

- taking the address of a value with `&`;
- dereferencing that address or a `ptr<T>`;
- casting `i64` to or from `ptr<T>`;
- casting between a `ptr` and a thin C function pointer, either way.

The confinement covers those operations only. Searching for `unsafe` finds every dereference and pointer cast, but **not** every foreign call: a direct call to a top-level `extern "C" fn`, and a call through a function-pointer value, compile from safe code. `unsafe` does not make an operation safe: it marks that the author took responsibility for a guarantee the compiler cannot give.

Prefer a bounds-checked array to a raw `ptr<T>` wherever the bytes are owned.

### Reinterpretation through `ptr<T>` is defined

Writing a `u32` through a `ptr<u32>` into an `i8[]` and reading the bytes back is valid, as is writing at an offset that is not a multiple of four. A raw-pointer access claims neither the type of the bytes nor the natural alignment of the address, so the optimiser may not conclude that a word write and a byte read of one address cannot see each other, nor that the address's low bits are clear. See [`metadata.md`](../codegen/optimization/metadata.md) (`!tbaa`). `unsafe` leaves provenance and bounds to the author.

## What stays on the author

- Bounds checks on non-literal indices depend on range analysis.
- Fine-grained data races on aliased data that is not `Shared<T>`.
- Safety **inside** an `unsafe` block: provenance, bounds and lifetime of a raw `ptr<T>`.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Two live `mut` borrows | Not rejected (branch-aware, not value-aware) | a value-aware alias domain in `hir_checks/ownership/flow` |
| Indirect escape through a data structure | Not tracked | a region or escape graph over stored borrows, beyond E0513 |
| Cycles of strong edges | Leak, no cycle detector | a sema analysis choosing weak edges, or a cycle collector |
| Race freedom of `Shared<T>` payloads | Not provided; use `synchronized` | out of the memory model |
| Owner leak when a getter's result leaves the owner's scope | Teardown withheld, so the object leaks rather than being freed twice | the `ReturnedStorage` fold in `hir_passes::drop_insertion` (`returns_fresh.rs`), extended to the getter shape |
| Two `mut` arguments to one call naming one value | Not rejected; only a lone `own` pointer parameter earns `noalias` | a value-aware alias check |

## See also

- [`tiers/overview.md`](tiers/overview.md) — the four tiers compared
- [`ownership/keywords.md`](ownership/keywords.md) — `own`, `mut`, borrow, and why `Shared<T>` is a type
- [`ownership/escape-analysis.md`](ownership/escape-analysis.md) — how a tier is decided
- [`ownership/flow-lattice.md`](ownership/flow-lattice.md) — E0501 to E0506
