---
title: "Memory model"
description: "No GC, no borrow checker: how Axle places every object across its four memory tiers and frees it deterministically — what new really does."
tags: ["memory", "ownership", "allocation", "no-gc"]
---

# Memory model — what `new` actually does

Axle has neither a garbage collector nor a user-facing borrow
checker. The compiler decides *for you* where each object lives
and frees it deterministically when its lifetime ends. This page
teaches that model from the ground up — no prior systems-language
knowledge assumed — then lists everything you can rely on as a
user.

If you only remember one sentence: **you write `new T(...)`
everywhere, and the compiler proves the cheapest place to put it.**

**What this page covers:** why there is no GC and no borrow checker · the four
storage tiers and what each costs · how the compiler routes one `new T(...)`
to one of them · the ownership keywords on parameters · the runtime
guarantees you can rely on · `defer` for ad-hoc cleanup · the surprises to
expect.

---

## First, the two classic places memory lives

Every running program has two regions it can put data in. Axle
adds two more on top, but you have to understand these two first.

### The stack

The **stack** is a scratch region that grows and shrinks as
functions call each other. Every time you call a function, the
program reserves a **frame** at the top of the stack for that
call's local variables. When the function returns, the frame is
popped — instantly, by moving one pointer back down.

```text
   call main()          main() calls f()        f() returns
   ┌──────────┐         ┌──────────┐            ┌──────────┐
   │ main:    │         │ main:    │            │ main:    │
   │   a, b   │         │   a, b   │            │   a, b   │
   └──────────┘         ├──────────┤            └──────────┘
                        │ f:       │  ← frame        ▲
   stack pointer →      │   x, y   │    pushed       │ frame popped:
                        └──────────┘                 x, y gone for free
                        stack pointer →
```

Allocating on the stack costs **nothing** — the frame is reserved
as part of entering the function, and freed as part of leaving it.
No bookkeeping, no fragmentation, no system call. The catch: a
stack value cannot outlive the function that created it. Once the
frame pops, the storage is gone.

### The heap

The **heap** is a big general-purpose pool you can carve pieces
out of at any time, in any order, that live as long as you want.
You ask the allocator (`malloc`) for `n` bytes; it finds a free
gap and hands you a pointer. When you're done you must hand it
back (`free`), or the space leaks.

```text
   heap: a shared pool, allocated/freed in any order
   ┌────┬──────────┬────┬─────────────┬────┬──────────┐
   │used│  free    │used│    used     │free│   used   │
   └────┴──────────┴────┴─────────────┴────┴──────────┘
         malloc looks for a gap big enough, marks it used;
         free marks it free again.
```

The heap is flexible but **expensive**: every `malloc` searches
for space, every `free` returns it, and forgetting a `free` leaks
memory while freeing twice corrupts the pool. This bookkeeping is
exactly what the two hard approaches — a GC and a borrow checker —
exist to automate.

---

## Why no GC, why no borrow checker

Two well-known ways to manage the heap automatically, and why
Axle takes neither:

- **A garbage collector** periodically scans memory to find and
  free what's unreachable. It's convenient, but it pauses your
  program at unpredictable moments to do the scan — fatal for a
  server that must answer within a few milliseconds every time.
  **Axle has no GC and no pauses.**
- **A borrow checker** (as in Rust) proves memory-safety at
  compile time with zero runtime cost — but it makes you annotate
  lifetimes and fight the checker until the proof goes through.
  Correct, but a steep tax on everyday code. **Axle asks for no
  lifetime annotations.**

Axle's bet: **let the compiler infer the cheapest safe storage
for each object, using escape analysis**, and fall back to a small
explicit opt-in (`Shared<T>`) only for the genuinely-shared cases.
You get stack-allocation speed where it's provable, deterministic
cleanup everywhere, and no annotations in the common case.

---

## The four tiers

Axle keeps stack and heap, and slots two more tiers in between.
Every `new T(...)` ends up in exactly one of these four. You
don't choose — the compiler proves the right one.

| Tier             | When the compiler picks it                                                                       | Cost of allocating | What "free" looks like                                                              |
|------------------|--------------------------------------------------------------------------------------------------|--------------------|-------------------------------------------------------------------------------------|
| **Stack**        | The object provably never escapes its declaring scope.                                           | free (frame reservation) | Frame pop. Zero `malloc`, zero `free`.                                        |
| **Arena**        | The object escapes its scope but not the function — no `return` / `throw` / `spawn` / store into an escaping owner, and the class has no user destructor. | one bump of a pointer | Function exit resets the arena. **All** its objects released in `O(chunks)` time. |
| **Heap (owned)** | The object outlives its scope but only one owner ever holds it.                                  | one `malloc`       | Single owner is dropped → `free`.                                                   |
| **Shared**       | You wrote `new shared T(...)` (or the binding type is `Shared<T>`). Refcounted; the counter is atomic when another thread can reach it. | `malloc` + a 16-byte header | Refcount decrement; last drop runs the destructor and frees.            |

The tiers form a ladder from cheapest to most flexible. The
compiler always tries the cheapest tier that is provably safe and
walks up only when it has to:

```text
   cheapest ───────────────────────────────────► most flexible
   Stack          Arena           Heap (owned)        Shared
   never escapes  escapes scope,  outlives scope,     multiple owners /
   the scope      not the fn      single owner        another thread
   frame pop      bulk reset      one free            reaches it
```

The first three tiers are pure compiler decisions — you write
`new T()` and the right one is picked, invisibly. The **Shared**
tier is the one place you opt in explicitly, because a refcounted
handle costs a reference-count update per copy — atomic when another
thread can reach the value — and you should know when you're paying for
it. See [`Shared<T>` reference
counting](./shared.md) for the full treatment.

### What is an arena?

The **arena** (also called a *bump allocator*) is the middle tier
and the one most languages don't have. It fits a very common
shape: a burst of work allocates a lot of temporary objects, then
throws them all away at once — exactly what an HTTP request does.

An arena is a big block of memory with a single **cursor**.
Allocating means "return the cursor, then move it forward by the
object's size" — one addition, no search:

```text
   arena chunk, allocating three objects
   ┌─────┬─────┬───────┬───────────────────────────────┐
   │  A  │  B  │   C   │              unused            │
   └─────┴─────┴───────┴───────────────────────────────┘
                       ▲
                       cursor — each new object just bumps it right
```

Freeing is the trick: you never free A, B, C individually. When
the burst is done, you move the cursor **back** to where it
started — one assignment reclaims everything at once:

```text
   reset: move the cursor back to the start mark
   ┌───────────────────────────────────────────────────┐
   │                     all free                        │
   └───────────────────────────────────────────────────┘
   ▲
   cursor reset — A, B, C all reclaimed in O(chunks)
```

Axle uses one arena per function call, reset when the function
returns, and reset per loop iteration when it can prove the body's
allocations don't outlive the iteration. Because reset is a bulk
operation, arena objects **never run destructors** — which is why
a class with a destructor (yours, or one the compiler synthesises
for its owned fields) is kept off the arena.

---

## The same code, three different tiers

Here is one class allocated three ways. The source barely
changes; the tier the compiler picks changes completely. You can
see the choice yourself with `axle build file.axle --emit=hir` —
the HIR prints the allocation with a tier keyword (`stack`,
`shared`, or a bare `new` for heap).

```axle
class Point {
    x : i64;
    y : i64;
    constructor(x : i64, y : i64) {
        self.x = x;
        self.y = y;
    }
}

// (1) STACK: p never leaves this function → frame slot, no malloc.
fn local_use() : i64 {
    let p : Point = new Point(3, 4);   // HIR: stack Point(3, 4)
    return p.x + p.y;
}

// (2) HEAP (owned): p is returned, so it must outlive the frame.
fn make() : Point {
    let p : Point = new Point(3, 4);   // HIR: new Point(3, 4)  (heap)
    return p;                          // one owner, freed at its drop
}

// (3) SHARED: you asked for a refcounted handle another owner can hold.
fn shared_use() : i64 {
    let p = new shared Point(3, 4);    // HIR: shared Point(3, 4)
    return p.x + p.y;                  // atomic dec at scope exit → free
}
```

The rule behind all three: **the compiler picks the cheapest tier
the object's lifetime allows.** `local_use` proves the point never
escapes → stack. `make` returns it → the value must survive the
frame pop, so heap. `shared_use` asked for `shared` → refcount.
The [escape analysis](./escape-and-promotion.md) page explains
exactly what counts as "escaping".

### Reading the tier you got

You don't have to guess which tier the compiler picked — `--emit=hir`
prints the allocation with a **tier keyword** in front of it. The three
functions above lower to:

```text
   local_use:  let p : Point* = stack Point(3, 4);    ← stack slot, no malloc
   make:       let p : Point* = new   Point(3, 4);    ← bare `new` = heap malloc
   shared_use: let p : Shared<Point> = shared Point(3, 4);  ← refcount header
```

`stack` and `shared` are explicit; a bare `new` is the heap tier (and the
arena, the subtle fourth case, is a routing decision the deep-dive pages
spell out). So `axle build file.axle --emit=hir` is the ground truth for
"where did this object actually go".

### The arena — the fourth case

Stack, heap, and shared are easy to see from the source: local use, a
`return`, an explicit `shared`. The **arena** is the one the compiler
reaches for on its own, for an object that outlives its immediate *block*
but not its *function* — the dependency-closure analysis in [escape
analysis](./escape-and-promotion.md) is what proves that shape. You never
spell it, and it never runs a destructor (the reset is bulk), so a
destructor-bearing class is kept off it. Treat it as "heap the compiler
reclaims for free at function exit"; the [escape
analysis](./escape-and-promotion.md) page shows exactly when it applies.

---

## Ownership keywords on parameters

The tier answers *where an object lives*. A second, orthogonal
question is *what a function is allowed to do with an argument* —
just read it, mutate it, or take it over. A parameter name can
carry an optional **prefix keyword** that declares that contract:

```axle
class Point {
    x : i64;
    y : i64;
    constructor(x : i64, y : i64) {
        self.x = x;
        self.y = y;
    }
}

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

| Form              | The callee may…                                | Ownership       |
|-------------------|------------------------------------------------|-----------------|
| `p : T` (default) | read `p` only, for the duration of the call    | stays with caller |
| `mut p : T`       | read **and mutate** `p` in place               | stays with caller |
| `own p : T`       | do anything, including store or free `p`       | **transferred** to callee |
| `p : Shared<T>`   | take a co-owning refcounted reference          | shared          |

`mut` and `own` are **prefix qualifiers** (they sit before the
name). They don't change the runtime representation — a parameter
still compiles to one pointer regardless. Only the *contract*
differs, and that contract is what lets escape analysis work:

- **Borrowed (default)** params cannot be stored, returned, or
  sent to a task — they end with the call. Because the callee
  *cannot retain* a borrow, an allocation passed through a
  borrowed parameter is **proven not to escape the caller's
  frame** and can be stack-promoted.
- **`mut`** allows in-place mutation but does not transfer
  ownership — same non-retention guarantee as a borrow.
- **`own`** consumes the value; using it after the call is a
  compile-time error. Moving a value *into a field* also requires
  `own` — storing a user object or enum value into a field needs
  ownership, so a borrowed parameter cannot be stored (**E0513**). A
  `Shared<T>` handle is the exception: storing or returning one takes a
  counted reference of its own, so a borrowed `Shared<T>` parameter may
  be stored into a field or returned.
- **Storing an owned buffer into an object moves it.** `h.w = mine`
  and `new Holder(mine)` give `mine`'s buffer to the object, whose
  teardown frees it, so reading `mine` afterwards is a compile-time
  error (**E0501**) — read it back through the object instead. A
  `Shared<T>` or `string` stored the same way is co-owned, and a
  value type is copied: neither takes the caller's binding.

`Shared<T>` is a **type wrapper**, not a prefix — it has a real
runtime cost (atomic refcount, 16-byte header) and composes with
the rest of the type system (`Shared<Cache>` as a class field, a
`spawn` argument, a return type). See [its dedicated
page](./shared.md).

You **never** annotate lifetimes, storage tiers, or `free` calls.
The only memory-relevant annotation you can write is `Shared<T>`,
and that's the rare opt-in case.

---

## What the compiler does for you

The compiler chooses each allocation's tier from the source shape
— you write `new T(...)` and the right one is picked. A separate
chain of rewrites turns hot loops into single vector or
`memcpy`-style operations and prunes arithmetic the optimiser
would have folded anyway.

Two outcomes you can rely on:

- **`new T(...)` whose receiver never leaves the function is a
  stack slot.** No `malloc` ever runs for it — even inside a tight
  loop, where the slot is materialised once at function entry and
  overwritten in place each iteration.
- **`for (i of 0..n) { dst[i] = byte; }`** lowers to a single
  `memset`; **`{ dst[i] = src[i]; }`** between distinct buffers
  lowers to `memcpy`. You write the loop, the compiler emits the
  intrinsic.

The full mechanism is documented page by page: escape analysis in
[Escape analysis and promotion](./escape-and-promotion.md), the
loop and idiom rewriter and the arithmetic peepholes in [Compiler
internals](../internals/README.md). You don't need to read any of
it to write Axle code; it's there when you want to know **why** a
particular allocation went where it did.

---

## Runtime guarantees

These properties hold for every program; no user opt-in.

- **Arena allocations are bulk-released** at function return (and
  per-iteration when the compiler proves the body's allocations
  don't escape).
- **The `Shared<T>` counter is safe against a second thread** — when
  the compiler cannot rule one out, the refcount inc/dec are atomic
  ops whose ordering guarantees the destructor on the last drop
  sees every write any prior holder made.
- **Refcount overflow aborts** the process — reaching the 32-bit cap
  (about four billion live references to one object) is the symptom of
  a bug, never a useful program state. The count never saturates; the
  increment that would overflow stops the process instead.
- **Out-of-memory aborts, except where the runtime marshals it into an
  exception.** An owned-string allocation — `stringFromBytes`, string
  concatenation, and everything built on them, `StringBuilder` among them —
  raises a catchable `IllegalStateException` with a null sentinel, so
  `catch e : IllegalStateException` can recover.
  Every other tier stops the process: the shared allocator and the arena's
  chunk growth go through `handle_alloc_error`, and the libc-malloc heap
  aborts the same way. Stack slots never fail — their storage is already
  part of the frame.
- **Owned locals are released when an exception propagates.** When
  a call — or a constructor — throws out of a function with no
  enclosing `try`, everything the abandoned scope owned (shared
  handles, dynamic arrays, owned objects) is released on the way
  out, and the function's `defer`s still fire. A propagated
  exception never leaks what the scope owned.
- **Classes that own heap fields free them automatically.** A
  class whose fields are dynamic arrays, owned objects, or
  `Shared<T>` handles gets a compiler-synthesised destructor that
  releases each owned field when the instance is destroyed — you
  never write that cleanup.
- **Allocations ≥ 2 MiB route through huge pages** on Linux
  (`mmap` + `MADV_HUGEPAGE`) so large buffers don't fragment the
  general libc heap. The threshold is one constant shared by the
  compiler and the runtime — no drift.
- **Unhandled throws flush the arena** before `exit(1)` so
  Valgrind / ASAN don't report still-reachable chunks as leaks.
- **Short-lived blocks are recycled, not re-allocated.** A freed
  `Shared<T>` block or string buffer goes onto a per-thread free list
  bucketed by size and is handed back to the next allocation of that
  size — a few unlocked instructions instead of a `malloc`/`free`
  round trip. The lists are depth-capped, so a churn-heavy phase
  never grows the program's memory footprint, and a thread returns
  everything it still holds when it exits. This is invisible from
  your code: it changes where a block comes from, never which tier
  the compiler chose or when the block is released.

Implementation details live in this section's deep-dive pages:
exact atomic ordering on each refcount op in [Refcount and
transitions](./refcount-and-transitions.md), and chunk size /
huge-page flags in the [Compiler internals](../internals/README.md)
pages.

---

## `defer` for ad-hoc cleanup

Deterministic cleanup extends past memory. For an external
resource — a file handle, a socket — you name the release with
`defer`, and it runs on every exit path:

```axle
use std::io::BufferedReader;

fn first_line(path : string) : string ! IOException {
    let fis : FileInputStream = new FileInputStream(path);
    defer { fis.close(); }
    let br : BufferedReader = new BufferedReader(fis);
    defer { br.close(); }
    return br.readLine();
}
```

Each `defer` runs on every exit path from its **enclosing block** —
normal fall-through, early `return`, propagated `throw`, `break`, or
`continue`. A `defer` written inside a nested block (`if`, `for`, a bare
`{ … }`) runs at the end of *that* block, so one registered inside a loop
body fires once per iteration. Defers stack LIFO: `br.close()` was
registered last, so it runs first, releasing the reader before the stream
underneath it.

Both resources need their own `defer`. `BufferedReader` and
`FileInputStream` each satisfy `Closeable` independently, and wrapping
one in the other does not transfer the obligation — omit the second and
sema rejects the function with **E0511**, naming the binding it cannot
see a `close()` for.

---

## Common surprises

- **`Shared<T>` is not free.** Each refcount inc/dec is a
  reference-count update — an atomic one when another thread can
  reach the value, a plain read-modify-write otherwise. If you can prove
  single ownership, drop the `Shared` wrapper and let the compiler
  stack- or arena-promote the allocation.
- **Arena objects do not run destructors.** The arena release is a
  bulk reset, so per-object cleanup never runs there. The compiler
  keeps destructor-bearing classes — including classes whose
  destructor is synthesised because they own heap fields — off the
  arena, even when escape analysis would otherwise allow
  promotion. For external resources (file handle, socket), pair
  the object with a `defer … close()`.
- **Escape through return demotes from stack to heap.** A function
  that returns a `new T()` cannot stack-allocate it — the value
  must survive the frame pop.
- **Long-running loops with arena allocations.** Per-loop arena
  scoping (mark/reset around the body) handles the common case
  where allocations don't escape the iteration — peak RSS stays
  bounded by one iteration. The compiler bails on the scoping when
  it can't prove non-escape; allocations then accumulate until the
  function-exit reset. Factor the loop body into a helper if you
  want a strict per-call reset.
- **Refcount overflow aborts.** Holding > 2³² live references to
  one object is not a useful program — the runtime treats it as a
  bug and exits.

---

## Limitations

| Limit | Why it holds |
|---|---|
| There is no garbage collector and no borrow checker | placement is a compile-time decision, so there is nothing to collect at run time and nothing for a user to annotate |
| The tier of an object is not written in the source | `new T(...)` says *a new object*, never *which region*; the compiler picks |
| An arena is freed only as a whole | an individual object inside one cannot be released early |
| `defer` is per-block, not per-function | it fires when the block holding it exits, so a `defer` in a loop body registers and runs once per iteration, and one in a nested block runs before the block around it |
| A cycle of strong `Shared<T>` references leaks | reference counting cannot detect a cycle; break one edge with `Weak<T>` |

The limits a *specific* construct imposes — the escape analysis's refusals, the
refcount transitions, the shared-ownership rules — belong to their own pages,
linked below.

## See also

- [Language tour](../language/tour.md) — surface syntax overview.
- [Memory placement](../optimisations/memory-placement.md) — the
  same model seen through the optimisation lens: why the heap is the
  last resort, in the census of everything the compiler optimises.
- [`Shared<T>` reference counting](./shared.md) — the one opt-in
  memory model.
- [Conventions → When to use which storage tier](../language/conventions.md#when-to-use-which-storage-tier)
  — idiomatic tier selection.
- [Reading compiler errors](../errors/errors.md) — how diagnostics
  are rendered, including E0501–E0508 ownership-flow errors.
- [Escape analysis and promotion](./escape-and-promotion.md) — the
  analysis that picks each tier.
- [Refcount and transitions](./refcount-and-transitions.md) — the
  `Shared<T>` header and atomic-ordering details.
- [Standard library overview](../stdlib/overview.md) — what's in
  `std/`.
- [Concept index](../language/concept-index.md) — every memory
  concept on one page.
