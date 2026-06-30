---
title: "Memory model"
description: "No GC, no borrow checker: how Axle places every object across its four memory tiers and frees it deterministically — what new really does."
tags: ["memory", "ownership", "allocation", "no-gc"]
---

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
| **Arena**        | The object escapes its declaring scope (e.g. captured by an in-frame parent) but not the function — no `return` / `throw` / `spawn` / store into an escaping owner. | Function exit resets the arena. **All** arena objects released in `O(chunks)` time.            |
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
// default: borrowed, read-only
fn read(p : Point) : i64 {
    return p.x + p.y;
}

// mut: mutable in place
fn modify(mut p : Point) : void {
    p.x = p.x + 1;
}

// own: takes unique ownership (consumes p)
fn take(own p : Point) : void {
}

// Shared<T>: refcounted co-ownership handle
fn share(p : Shared<Point>) : void {
}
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
  compile-time error. Moving a parameter *into a field* also takes
  `own` — storing a user object or enum value (or a `Shared<T>`
  handle) into a field needs ownership, so a borrowed parameter
  cannot be stored (E0513).

`Shared<T>` is a **type wrapper**, not a prefix — it has a real
runtime cost (atomic refcount, 16-byte header). It composes with
the rest of the type system (`Shared<Cache>` as a class field, a
`spawn` argument, a return type, …). See
[its dedicated page](./shared.md).

You **never** annotate lifetimes, storage tiers, or `free` calls.
The only memory-relevant annotation you can write is `Shared<T>`,
and that's the rare opt-in case.

---

## What the compiler does for you

The compiler chooses each allocation's tier from the source
shape — you write `new T(...)` and the right one is picked. A
separate chain of rewrites turns hot loops into single vector
or `memcpy`-style operations and prunes arithmetic the optimiser
would have folded anyway.

Two outcomes you can rely on :

- **`new T(...)` whose receiver never leaves the function is a
  stack slot.** No `malloc` ever runs for it.
- **`for (i of 0..n) { dst[i] = byte; }`** lowers to a single
  `memset` ; **`{ dst[i] = src[i]; }`** between distinct
  buffers lowers to `memcpy`. You write the loop, the compiler
  emits the intrinsic.

The full mechanism is documented page by page : escape analysis
in [Escape analysis and promotion](./escape-and-promotion.md)
(this section's last two pages), the loop and idiom rewriter and
the arithmetic peepholes in [Compiler internals](../internals/README.md).
You don't need to read any of it to write Axle code ; it's there
when you want to know **why** a particular allocation went where
it did.

---

## Runtime guarantees

These properties hold for every program ; no user opt-in.

- **Arena allocations are bulk-released** at function return
  (and per-iteration when the compiler proves the body's
  allocations don't escape).
- **`Shared<T>` is thread-safe** — the refcount inc/dec are atomic
  ops whose ordering guarantees the destructor on the last drop
  sees every write any prior holder made.
- **Refcount overflow aborts** the process — saturating the
  32-bit count (about four billion live references to one object)
  is the symptom of a bug, never a useful program state.
- **OOM is observable, not fatal.** Allocation failure raises
  `IllegalStateException` and returns null ; user code that
  catches the exception can recover.
- **Owned locals are released when an exception propagates.**
  When a call — or a constructor — throws out of a function with
  no enclosing `try`, everything the abandoned scope owned
  (shared handles, dynamic arrays, owned objects) is released on
  the way out, and the function's `defer`s still fire. A
  propagated exception never leaks what the scope owned.
- **Classes that own heap fields free them automatically.** A
  class whose fields are dynamic arrays, owned objects, or
  `Shared<T>` / `Weak<T>` handles gets a compiler-synthesised
  destructor that releases each owned field when the instance is
  destroyed — you never write that cleanup.
- **Allocations ≥ 2 MiB route through huge pages** on Linux
  (`mmap` + `MADV_HUGEPAGE`) so large buffers don't fragment the
  general libc heap. The threshold is one constant shared by the
  compiler and the runtime — no drift.
- **Unhandled throws flush the arena** before `exit(1)` so
  Valgrind / ASAN don't report still-reachable chunks as leaks.

Implementation details live in this section's deep-dive pages :
exact atomic ordering on each refcount op in
[Refcount and transitions](./refcount-and-transitions.md), and
chunk size / huge-page flags in the [Compiler internals](../internals/README.md)
pages.

---

## `defer` for ad-hoc cleanup

```axle
use std::io::BufferedReader;

fn first_line(path : string) : string ! IOException {
    let fis : FileInputStream = new FileInputStream(path);
    defer { fis.close(); }
    let br : BufferedReader = new BufferedReader(fis);
    return br.readLine();
}
```

`fis.close()` runs on every exit path from the **enclosing
function** — normal fall-through, early `return`, propagated
`throw`. A `defer` written inside a nested block still fires at
function exit, not at the inner block's end. Defers stack LIFO;
if you have three of them, the last-registered fires first.

---

## Common surprises

- **`Shared<T>` is not free.** Each refcount inc/dec is an
  atomic op. If you can prove single ownership, drop the `Shared`
  wrapper and let the compiler stack- or arena-promote the
  allocation.
- **Arena objects do not run destructors.** The arena release is
  a bulk reset, so per-object cleanup never runs there. The
  compiler keeps destructor-bearing classes — including classes
  whose destructor is synthesised because they own heap fields —
  off the arena, even when escape analysis would otherwise allow
  promotion. For external resources (file handle, socket), pair
  the object with a `defer … close()`.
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
- **Refcount overflow aborts.** Holding > 2³² live references
  to one object is not a useful program — the runtime treats it
  as a bug and exits.

---

## See also

- [Language tour](../language/tour.md) — surface syntax overview.
- [`Shared<T>` reference counting](./shared.md) — the one
  opt-in memory model.
- [Conventions → When to use which storage tier](../language/conventions.md#when-to-use-which-storage-tier)
  — idiomatic tier selection.
- [Reading compiler errors](../errors/errors.md) — how diagnostics are
  rendered, including E0501–E0508 ownership-flow errors.
- [Escape analysis and promotion](./escape-and-promotion.md)
  — the analysis that picks each tier.
- [Refcount and transitions](./refcount-and-transitions.md)
  — the `Shared<T>` header and atomic-ordering details.
- [Standard library overview](../stdlib/overview.md) — what's
  in `std/`.
- [Concept index](../language/concept-index.md) — every memory concept
  on one page.
