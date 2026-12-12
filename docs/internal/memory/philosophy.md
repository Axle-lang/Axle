# Why no GC, why no borrow checker

Axle manages memory without a garbage collector and without a Rust-style
borrow checker. This page explains the reasons for that choice, what the
language still checks, and what it deliberately leaves to the author. The
mechanisms are described in the pages linked at the end.

## Design constraints

- **Garbage collectors ruin tail latency.** Stop-the-world pauses are
  incompatible with a server handling 100 k requests per second. So there is
  no GC.
- **Borrow checkers are correct but costly to learn.** A checker the user
  must satisfy gets the semantics right at a high learning cost. Axle aims for
  the same safety with no ownership rule to write.
- **Arenas match HTTP semantics.** Allocate, run, release. The compiler infers
  this shape without annotations: request-scoped is the default, and
  cross-request data needs `Shared<T>`.
- **Escape analysis handles the residue.** An object proven local falls to
  `alloca`. The rest lives on the heap or in a shared block.

> **"No borrow checker" is shorthand, not a literal claim.** Axle does check
> ownership at compile time. Use-after-move, use-after-free, double free,
> leaked borrows and unbalanced refcounts are compile errors (E0501 to E0513),
> enforced by a branch-aware flow lattice. What Axle does not have is
> Rust-style region inference, so there are no lifetime annotations to write.
> It is a borrow checker *without lifetimes*, in the family of Hylo, Mojo and
> Val. The accurate slogan is "ownership checking without lifetime
> annotations".

## The tradeoff

Two ownership prefixes on parameters (`mut`, `own`) and the `Shared<T>` type
wrapper cover the common patterns:

| Form | Meaning | Who keeps ownership |
|---|---|---|
| no prefix | borrowed, read-only | the caller |
| `mut name: T` | borrowed with mutation | the caller |
| `own name: T` | moved, consumed | the callee |
| `Shared<T>` | refcounted reference | shared, counted atomically |

`Shared<T>` is safe to send across threads. Its atomic counts guarantee the
block is never double-freed, whichever thread drops last. Its **payload is not
synchronised**. Two threads that mutate the same `Shared<T>` fields race, as
they would on a raw pointer. Guard such fields with `synchronized`. The
type is spelled as a type and not a prefix because the runtime layout is
distinct: a 16-byte header holds two `AtomicU32` counts (strong and weak) and a
`u64` payload size.

Four storage tiers are picked by the compiler:

- **Stack**: provably local, `alloca`.
- **Arena**: request-scoped, bump and reset.
- **Heap (owned)**: unique ownership, deterministic free.
- **Heap (shared)**: atomic refcount.

## What the language prevents *by construction*

- **Cross-function use-after-free.** An `own` parameter consumed twice is
  caught by the ownership-flow walker (E0501 to E0506, see
  [`ownership/flow-lattice.md`](ownership/flow-lattice.md)).
- **Double free.** A `free` on a parameter the callee only borrowed is
  rejected with **E0514**, because the caller still owns that buffer. Arena
  storage is never freed one object at a time. A refcounted block is released
  through its balanced count (see
  [`tiers/shared-refcount.md`](tiers/shared-refcount.md)).
- **Null dereference.** Primitives are not nullable. `Nullable<T>` is opt-in,
  with flow-sensitive narrowing.
- **Corruption of the refcount itself.** The strong and weak counts are
  atomic, so concurrent increments and decrements from different threads never
  lose an update. This guarantee does **not** extend to the payload, as
  described above. The borrow-escape rules (E0509 and E0513) stop a `mut` or
  borrowed stack reference from escaping into `spawn`. That is a dangling-borrow
  hazard, not a payload race.

## What the surface does *not* guarantee (be explicit)

The model is honest about its holes, and user code must not assume these
are closed:

- **Mutable aliasing.** Two live `mut` borrows of the same value are not
  rejected, because the flow lattice is branch-aware and not value-aware. The
  compiler does not rely on their absence. The structural `noalias` attribute
  is stamped only where uniqueness is provable, which is a lone `own` pointer
  parameter, so an aliased call cannot miscompile. See
  [`runtime/abi-attributes.md`](runtime/abi-attributes.md).
- **Indirect escape.** The direct escape positions are closed without region
  inference. A `borrowed` or `mut` reference that is returned, stored into a
  field, or captured by `spawn` is rejected (E0513 and E0509). Borrows are
  second-class. A borrow laundered through an intermediate data structure is
  not tracked. Co-ownership that must outlive a scope is the job of
  `Shared<T>`.

  A getter that returns an owned field (`return self.buf;`) is admitted. So a
  caller can hold a reference into an object it owns. When that reference is
  returned out of the scope that owns the object, the program is kept safe by
  **withholding the owner's teardown**, not by refusing it. The owner then
  leaks, whichever way the result is spelled (`return h.field();` or through a
  local). Removing the leak needs the callee's return proven fresh, which is the
  fact `returns_fresh_alloc`, stamped by `hir_passes::drop_insertion`. The
  conservatism runs one way: a leak, never a read of a freed block.
- **Reference-cycle leaks.** `Shared<T>` is a strong refcount. A cycle whose
  every edge is strong never reaches zero, and it leaks, because the compiler
  does not detect cycles. The tool to break one is `Weak<T>`
  (`downgrade shared` and `upgrade weak`). A weak reference does not keep
  the payload alive. Making one edge of the cycle `Weak<T>` lets the block be
  reclaimed once the strong owners drop, as in the `Arc` and `Weak` model. The
  user chooses the weak edge. See [`tiers/shared-refcount.md`](tiers/shared-refcount.md).

## Raw pointers are confined, not blessed

`ptr<T>` is the FFI bridge, and it is **unchecked**. These operations are
compile errors (**E0707**) outside an `unsafe { ... }` block:

- dereferencing a `ptr<T>`;
- casting `i64` to or from `ptr<T>`;
- casting between a `ptr` and a thin C function pointer, in either direction.

The confinement covers those operations. Searching for `unsafe` finds every
dereference and every pointer cast. It does **not** find every foreign call: a
direct call to a top-level `extern "C" fn`, and a call through a
function-pointer value, compile from safe code. `unsafe` does not make an
operation safe. It marks that the author has taken responsibility for a
guarantee the compiler cannot give.

Prefer a bounds-checked array or buffer to a raw `ptr<T>` wherever the bytes
are owned rather than borrowed across the FFI seam.

**Reinterpretation through `ptr<T>` is defined.** Writing a `u32` through a
`ptr<u32>` into an `i8[]` and reading the bytes back is valid. So is writing at
an offset that is not a multiple of four. An access through a raw pointer
claims neither the type of the bytes nor the natural alignment of the address.
The optimiser therefore may not conclude that a word write and a byte read of
the same address cannot see each other, nor that the low bits of the address
are clear. The mechanism is in
[`codegen/optimization/metadata.md`](../codegen/optimization/metadata.md), in
its `!tbaa` section. `unsafe` still leaves two things to the author: provenance
and bounds. Whether the bytes arrive is not in question.

## What's still on the user (or future walkers)

- Bounds checks on non-literal indices, which depend on range analysis.
- Fine-grained data race patterns on aliased data that is not `Shared<T>`.
- The safety *inside* an `unsafe` block. Provenance, bounds and the lifetime
  of a raw `ptr<T>` are the author's responsibility there.

## See also

- [`tiers/overview.md`](tiers/overview.md): comparison table of the four tiers.
- [`ownership/keywords.md`](ownership/keywords.md): `own`, `mut` and borrow in
  detail, and why `Shared<T>` is a type.
- [`ownership/escape-analysis.md`](ownership/escape-analysis.md): how the
  compiler decides a tier.
- [`ownership/flow-lattice.md`](ownership/flow-lattice.md): E0501 to E0506,
  use-after-move and double move.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Mutable aliasing between two live `mut` borrows | Not rejected. The flow lattice is branch-aware, not value-aware. | A value-aware alias domain in `hir_checks/ownership/flow`. |
| Indirect escape of a borrow through a data structure | Not tracked. | A region or escape graph over stored borrows, beyond E0513. |
| Reference cycles of strong edges | Leak. No cycle detector exists. | A sema analysis choosing weak edges, or a cycle collector. |
| Race-freedom of `Shared<T>` payloads | Not provided. Use `synchronized`. | Out of the memory model. |
| Owner leak when a getter's result leaves the owner's scope | The owner's teardown is withheld, so the object leaks rather than being freed twice. Removing the leak needs the callee's return proven fresh for every caller. | The `ReturnedStorage` fold in `hir_passes::drop_insertion` (`returns_fresh.rs`), extended to the getter shape. |
| Mutable aliasing of two `mut` arguments to one call | Not rejected. Only a lone `own` pointer parameter earns structural `noalias`. | A value-aware alias check, if one is ever wanted. |
