# Memory model — what `new` actually does

Axle has neither a garbage collector nor a user-facing borrow
checker. The compiler decides *for you* where each object lives
and frees it deterministically when its lifetime ends. The one
case where you opt in is `Shared<T>` — refcounted handles for
cross-thread or aliased lifetime; see the dedicated
[`Shared<T>` page](./shared.md).

This page covers everything you can rely on as a user: the tier
rules, the ownership prefixes on parameters, the compiler
optimisations that touch allocations, and the runtime guarantees
that hold underneath.

---

## The four tiers

Every `new T(...)` ends up in exactly one of these tiers. You
don't choose — the compiler proves the right one.

| Tier             | When the compiler picks it                                                                       | What "free" looks like                                                                          |
|------------------|--------------------------------------------------------------------------------------------------|-------------------------------------------------------------------------------------------------|
| **Stack**        | The object provably never escapes its declaring scope.                                           | Frame pop. Zero `malloc`, zero `free`.                                                          |
| **Arena**        | The object's lifetime is bounded by a single function call.                                      | Function exit triggers `axle_arena_reset`. **All** arena objects released in `O(chunks)` time. |
| **Heap (owned)** | The object outlives its scope but only one owner ever holds it.                                  | Single owner is dropped → `free`.                                                               |
| **Shared**       | You wrote `new shared T(...)` (or the binding type is `Shared<T>`). Refcounted, cross-thread safe. | Atomic refcount decrement; last drop runs the destructor and frees.                            |

In practice: short-lived locals → stack, intermediate
allocations inside a function → arena. The first three tiers are
all compiler decisions — you write `new T()` and the right one is
picked. The Shared tier is the one place you opt in explicitly,
because refcounted handles cost an atomic op per copy and you
should know when you're paying that. See
[`Shared<T>` reference counting](./shared.md) for the full
treatment.

---

## Ownership keywords on parameters

A parameter name can carry an optional **prefix keyword** that
declares the calling-convention contract:

```axle
fn read   (p : Point)         : i64  { return p.x + p.y; }   // default: borrowed, read-only
fn modify (mut p : Point)     : void { p.x = p.x + 1; }      // mutable in place
fn take   (own p : Point)     : void { /* consumes p */ }    // takes unique ownership
fn share  (p : Shared<Point>) : void { /* refcounted handle */ }
```

`mut` and `own` are **prefix qualifiers** (sit before the name).
They don't change the runtime representation — a parameter still
compiles to one pointer regardless of which keyword you used.
Only the *contract* differs:

- **Borrowed (default)** params cannot be stored, returned, or
  sent to threads — they end with the call. Because the callee
  cannot retain a borrow, allocations passed through a borrowed
  parameter are *proven not to escape the caller's frame* and
  can be stack-promoted.
- **`mut`** allows in-place mutation but does not transfer
  ownership.
- **`own`** consumes the value; using it after the call is a
  sema error.

`Shared<T>` is a **type wrapper**, not a prefix — it has a real
runtime cost (atomic refcount, 16-byte header). It composes with
generics like any other type (`List<Shared<Cell>>`, `Shared<Cache>`
as a field, …). See [its dedicated page](./shared.md).

You **never** annotate lifetimes, storage tiers, or `free` calls.
The only memory-relevant annotation you can write is `Shared<T>`,
and that's the rare opt-in case.

---

## Compiler optimisations that touch memory

The Axle compiler runs a chain of HIR-level transforms before
emitting LLVM IR. Several of them rewrite or eliminate
allocations entirely.

### Escape analysis and promotion

Two-pass system in the HIR builder (collector + promoter):

1. **Stack promotion.** Allocations that the analysis proves do
   not leave their declaring function — never returned, thrown,
   stored in a field, passed to a function that might retain
   them — are rewritten to `alloca`. No `malloc` is ever
   emitted for them.
2. **Arena promotion.** Remaining allocations whose only escape
   is a containing structure that itself doesn't frame-escape
   are routed to the per-function arena. They are freed in bulk
   at function exit; no per-object destructor runs.
3. **Skip rule.** Classes with a user-declared destructor and
   stdlib "handle" classes (registry-backed integers) are
   excluded from arena promotion — the destructor would never
   fire from a bulk reset.

### Skipped zero-fill (`uninit_alloc`)

When the compiler sees the pattern

```axle
let arr : i64[N] = …;
for (i of 0..N) { arr[i] = compute(i); }
```

and proves every element is overwritten before any read, it
skips the zero-fill on the allocator side. A 10 M-element `i64`
array saves ~80 MB of write bandwidth on the initialisation.

### Slot classification

Locals and parameters that are never reassigned and never
have their address taken are kept as direct SSA values — they
never materialise as an `alloca`. The remaining (mutable or
address-taken) bindings get a stack slot. Result: entry-block
`alloca` count stays minimal, and `mem2reg` at `-O1+` has
almost nothing left to do.

### Loop and idiom rewrites

- **`monotonic_break`** — `for { if (!flag) … }` where `flag`
  flips once from `false` to `true` is rewritten to a top-of-
  loop `if (flag) break;`. Iterations after the flip become
  free instead of running through the body's phi shuffles.
- **`array_idioms`** — `for (i of lo..hi) { arr[i] = byte; }`
  becomes `@llvm.memset`; `for (i of lo..hi) { dst[i] = src[i]; }`
  becomes `@llvm.memcpy`. Zero-fill after `calloc` is removed
  (the allocator already zeroed the buffer).
- **`abs_idiom`** — `let v = e; if (v < 0) { v = -v; }` collapses
  to `@llvm.abs.iN` (one instruction, no branch).

### Arithmetic and pruning passes

- **`const_fold`** — compile-time evaluation of arithmetic and
  boolean expressions on literals.
- **`peephole`** — local rewrites: `x + 0` → `x`, `x * 0` → `0`,
  `x * 1` → `x`, `x ^ x` → `0`, `x & x` → `x`, `!!b` → `b`,
  and ~10 more families.
- **`strength_reduce`** — `x * 2^n` → `x << n`.
- **`dce`** — unused locals with pure initialisers and pure
  expression-statements are dropped (function calls are
  preserved). Runs to fixed-point so `let x = y; let y = lit;`
  collapses transitively.
- **`inline_trivial`** — one-statement `return <leaf>` bodies
  are inlined at the call site even at `-O0`, before sema's
  ownership and exception walkers see the simplified shape.

---

## Runtime guarantees

The compiler links every binary against the runtime described
below; these properties hold without any user opt-in.

### Arena allocator

- **64 KiB chunks**, 16-byte alignment, **thread-local**.
- **Fast path is inlined** in the caller as ~4 instructions plus
  a branch — no function call when the active chunk has room.
- **Big-alloc bypass.** Requests larger than the chunk size go
  straight to `malloc`; the active chunk's cursor is untouched
  so subsequent small allocations resume bumping.
- **Freelist with a bounded retention** keeps recently-released
  chunks for reuse across `reset` calls so a hot function
  doesn't pay for chunk allocation on every invocation.
- **`axle_arena_allocate(0)`** returns null — no header is consumed for a
  zero-byte request.
- **Per-loop scoping.** When the compiler proves a loop body
  allocates into the arena without leaking refs past the iteration
  boundary, it brackets the body with `axle_arena_mark()` and
  `axle_arena_reset_to_mark()`. Peak arena RSS then stays bounded
  by one iteration's footprint rather than growing across the
  loop — no user opt-in required.

### Refcount (shared)

- **16-byte header** in front of the user payload: 8 bytes
  `AtomicU64` for the strong count, 8 bytes carrying the
  user-payload size so the runtime can rebuild the matching
  deallocation layout without help from the call site.
- **Acquire/Release ordering on inc/dec; full `Acquire` fence on
  the last drop**, matching the `Arc` discipline. The destructor
  sees every write performed by sibling threads.
- **Overflow aborts.** Reaching `u64::MAX` calls `abort()`; the
  alternative — wrap-to-zero — would cause the next decrement to
  free a still-live object.
- **OOM is observable, not fatal.** `axle_shared_alloc` (and the
  arena allocator) raise `IllegalStateException` and return null
  on allocation failure rather than panicking the process — user
  code that catches the exception can recover.

### Huge allocations

- **2 MiB threshold.** Allocations ≥ 2 MiB on Linux bypass libc
  and call `mmap(MAP_ANONYMOUS)` directly, then issue
  `madvise(MADV_HUGEPAGE)` to trigger the eager transparent-huge-
  page path (no waiting on the `khugepaged` 10 s scan interval).
- Below 2 MiB the regular `malloc` path is used — the
  page-rounding waste of a fresh mmap would dominate at that
  size.
- macOS / Windows fall through to libc `malloc`; the same API is
  available, with the THP fast-path no-ops.

### Exception cleanup

- **`defer` runs LIFO** at scope exit, on both normal return
  and exceptional control flow.
- **Unhandled throw → arena flush.** When an exception bubbles
  past `main` with no handler, the runtime calls
  `axle_arena_free_all()` before `exit(1)`. The kernel reclaims
  on process exit anyway; this exists so Valgrind / ASAN don't
  report still-reachable arena chunks as leaks.

---

## `defer` for ad-hoc cleanup

```axle
fn process(path : string) : void throws IOException {
    let f : File = File.open(path);
    defer { f.close(); }
    process_lines(f);
}
```

`f.close()` runs on every exit path from the enclosing block —
normal fall-through, early `return`, propagated `throw`. Defers
nest LIFO; if you have three of them, the last-registered fires
first.

---

## Common surprises

- **`Shared<T>` is not free.** Each refcount inc/dec is an
  atomic op. If you can prove single ownership, drop the `Shared`
  wrapper and let the compiler stack- or arena-promote the
  allocation.
- **Arena objects do not run destructors.** If your class has
  cleanup logic (file handle, mutex, network socket), the
  compiler routes it to heap instead of arena, even if escape
  analysis would otherwise allow promotion. Add a destructor
  intentionally to opt out of arena.
- **Escape through return demotes from stack to heap.** A
  function that returns a `new T()` cannot stack-allocate it —
  the value must survive the frame pop.
- **Long-running loops with arena allocations.** Per-loop arena
  scoping (mark/reset around the body) handles the common case
  where allocations don't escape the iteration — peak RSS stays
  bounded by one iteration. The compiler bails on the scoping
  when it can't prove non-escape ; allocations then accumulate
  until the function exit reset. Factor the loop body into a
  helper if you want a strict per-call reset.
- **Refcount overflow aborts.** Holding > 2⁶⁴ live references
  to one object is not a useful program — the runtime treats it
  as a bug and exits.

---

## See also

- [Language tour](./tour.md) — surface syntax overview
- [Reading compiler errors](./errors.md) — how diagnostics are rendered
- [Standard library overview](../stdlib/overview.md) — what's in `std/`
- [API reference](../stdlib/reference/README.md) — every public symbol
