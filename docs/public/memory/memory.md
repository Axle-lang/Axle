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
expect · what is not built yet.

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
- **A borrow checker** proves memory-safety at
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

| Tier             | When the compiler picks it                                                                                                                                  | Cost of allocating       | What "free" looks like                                                                 |
|------------------|-------------------------------------------------------------------------------------------------------------------------------------------------------------|--------------------------|----------------------------------------------------------------------------------------|
| **Stack**        | The object provably never escapes its declaring scope.                                                                                                      | free (frame reservation) | Frame pop. Zero `malloc`, zero `free`.                                                 |
| **Arena**        | The object escapes its scope but not the function: no `return`, `throw`, `spawn`, or store into an escaping owner.                                          | one bump of a cursor     | The function's exit (or the end of a loop iteration) rewinds the arena in bulk.        |
| **Heap (owned)** | The object outlives its scope but only one owner ever holds it, or it is a stdlib handle, or the arena cannot take it.                                     | one `malloc`             | Single owner is dropped → destructor (if any) → `free`.                                |
| **Shared**       | You wrote `share new T(...)` (or the binding type is `Shared<T>`). Refcounted; the counter is atomic when another thread can reach it.                    | `malloc` + a 16-byte header | Refcount decrement; last drop runs the destructor and frees.                        |

The tiers form a ladder from cheapest to most flexible. The
compiler always tries the cheapest tier that is provably safe and
walks up only when it has to:

```text
   cheapest ───────────────────────────────────► most flexible
   Stack          Arena           Heap (owned)        Shared
   never escapes  escapes scope,  outlives scope,     multiple owners /
   the scope      not the fn      single owner        another thread
   frame pop      bulk rewind     one free            reaches it
```

The first three tiers are pure compiler decisions — you write
`new T()` and the right one is picked, invisibly. The **Shared**
tier is the one place you opt in explicitly, because a refcounted
handle costs a reference-count update per copy — atomic when another
thread can reach the value — and you should know when you're paying for
it. See [`Shared<T>` reference
counting](./shared.md) for the full treatment.

> **Note**
>
> A class with a destructor can still live in the arena. The
> compiler registers its destructor when the object is allocated and
> runs the registered destructors, newest first, when the arena
> rewinds. The [Destructors](#destructors-and-the-arena) section
> below explains what that means for you.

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
   │  A  │  B  │   C   │              unused           │
   └─────┴─────┴───────┴───────────────────────────────┘
                       ▲
                       cursor — each new object just bumps it right
```

Freeing is the trick: you never free A, B, C individually. When
the burst is done, the runtime moves the cursor **back** to the
mark it recorded on entry — one assignment reclaims everything
allocated since then:

```text
   rewind: move the cursor back to the mark taken on entry
   ┌───────────────────────────────────────────────────┐
   │                     all free                      │
   └───────────────────────────────────────────────────┘
   ▲
   cursor rewound — A, B, C all reclaimed in one step
```

Axle takes a mark on entry to each function that uses the arena and
rewinds to it on every return path, including the unwind path. A loop
body whose allocations provably do not outlive one iteration is wrapped
the same way, so its memory is reclaimed at each turn of the loop
rather than at function exit. Nested calls nest their marks, so a callee
returning never disturbs the objects its caller still holds.

Because the rewind is a bulk operation, the arena does not free objects
one by one. Destructors are therefore not run by walking the arena at
rewind time: each object that has one is **registered** when it is
allocated, and the rewind runs those registrations in reverse order
before it reclaims the memory.

---

## The same code, three different tiers

Here is one class allocated three ways. The source barely
changes; the tier the compiler picks changes completely. You can
see the choice yourself with `axle build file.axle --emit=hir` —
the HIR prints the allocation with a tier keyword (`stack`,
`shared`, or a bare `new` for heap).

```axle
class Point {
    pub x : i64;
    pub y : i64;
    Point(x : i64, y : i64) {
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
    let p = share new Point(3, 4);    // HIR: shared Point(3, 4)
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
prints the allocation with a **tier keyword** in front of it. The
shape of the three functions above in the HIR is:

```text
   local_use:  let p : Point* = stack Point(3, 4);          ← stack slot, no malloc
   make:       let p : Point* = new   Point(3, 4);          ← bare `new` = heap malloc
   shared_use: let p : Shared<Point> = shared Point(3, 4);  ← refcount header
```

`stack` and `shared` are explicit; a bare `new` is the heap tier.
The arena is also a routing decision the compiler makes on its own:
an object that escapes its block but not its function is marked for
the arena by the escape pass, and you never write that keyword.
`axle build file.axle --emit=hir` is the ground truth for "where did
this object actually go".

### The arena — the fourth case

Stack, heap, and shared are easy to see from the source: local use, a
`return`, an explicit `shared`. The **arena** is the one the compiler
reaches for on its own, for an object that outlives its immediate *block*
but not its *function* — the dependency-closure analysis in [escape
analysis](./escape-and-promotion.md) is what proves that shape. You never
spell it. Treat it as "heap the compiler reclaims in bulk when the
function (or loop iteration) ends"; the [escape
analysis](./escape-and-promotion.md) page shows exactly when it applies.

---

## Destructors and the arena

A class with a destructor — one you wrote with `drop()`, or one the
compiler synthesised because it owns heap fields — is still eligible
for the arena. The compiler handles its destructor like this:

1. At the allocation site, the object is placed in the arena and its
   destructor is **registered** with the arena.
2. When the arena rewinds (function exit, or the end of a loop
   iteration that was wrapped), the registrations run newest first,
   and only then is the memory reclaimed.

A class is kept **off** the arena when the compiler cannot name the
function that will run its teardown, and a stdlib handle class (for
example a lock or a file-like resource) always stays on the heap,
because its handle is an integer that the native half of the standard
library owns.

```axle
class Log {
    pub lines : i64;
    Log() { self.lines = 0; }
    drop() { println("log closed"); }   // runs at the arena rewind, if the Log lives there
}
```

> **Attention**
>
> The rewind happens when the function returns, not when your last
> use of the object is. A destructor that closes a resource therefore
> runs at the end of the function, not earlier. For a resource whose
> release you want at a precise point, pair it with `defer` (see
> below).

---

## Ownership keywords on parameters

The tier answers *where an object lives*. A second, orthogonal
question is *what a function is allowed to do with an argument* —
just read it, mutate it, or take it over. A parameter name can
carry an optional **prefix keyword** that declares that contract:

```axle
class Point {
    pub x : i64;
    pub y : i64;
    Point(x : i64, y : i64) {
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

| Form              | The callee may…                                | Ownership         |
|-------------------|------------------------------------------------|-------------------|
| `p : T` (default) | read `p`, for the duration of the call (by contract) | stays with caller |
| `mut p : T`       | read **and mutate** `p` in place               | stays with caller |
| `own p : T`       | do anything, including store or free `p`       | **transferred** to callee |
| `p : Shared<T>`   | take a co-owning refcounted reference          | shared            |

`mut` and `own` are **prefix qualifiers** (they sit before the
name). For a class a parameter compiles to one pointer whatever the prefix,
and only the *contract* differs; a `struct` under `mut` is the caller's own
storage passed by address, and a scalar or an enum is passed by value. The
contract is what lets escape analysis work:

- **Borrowed (default)** params cannot be stored, returned, or
  sent to a task — they end with the call. Because the callee
  *cannot retain* a borrow, an allocation passed through a
  borrowed parameter is **proven not to escape the caller's
  frame** and can be stack-promoted.
- **`mut`** allows in-place mutation but does not transfer
  ownership — same non-retention guarantee as a borrow.
- **`own`** consumes the value; using it after the call is a
  compile-time error. So is using another name of the same object
  (`let b = a; eat(own a); b.v`) when the call releases it. Moving a
  value *into a field* also requires `own` — storing a user object or
  enum value into a field needs ownership, so a borrowed parameter
  cannot be stored (**E0513**). Neither can a part of it that a function
  hands back: after `fn held(s : Spare) : Card { return s.card; }`,
  `h.one = held(s)` is refused as `h.one = s.card` is. A
  `Shared<T>` handle is the exception: storing or returning one takes a
  counted reference of its own, so a borrowed `Shared<T>` parameter may
  be stored into a field or returned.
- **Storing an owned buffer into an object moves it.** `h.w = mine`
  and `new Holder(mine)` give `mine`'s buffer to the object, whose
  teardown frees it, so reading `mine` afterwards is a compile-time
  error (**E0501**) — read it back through the object instead. A
  `Shared<T>` or `string` stored the same way is co-owned, and an
  enum or a struct of plain data is copied: neither takes the caller's
  binding.

### `mut` is write access, not exclusivity

`mut` says the callee may write the caller's value. It does not say nobody else
can reach that value during the call. The compiler checks each argument against
its own parameter and never compares two arguments with each other, so one
object may be passed to two `mut` parameters, and both writes land on it:

```axle
class Point {
    pub x : i64;
    Point(x : i64) {
        self.x = x;
    }
}

fn bump(mut a : Point, mut b : Point) : void {
    a.x = a.x + 1;
    b.x = b.x + 1;
}

fn main() : i32 {
    let p = new Point(1);
    bump(mut p, mut p);          // both parameters name the one object
    return (p.x - 3) as i32;     // → 0
}
```

Nothing in the generated code relies on the two parameters being distinct. The
one place the compiler assumes it is the only holder is a lone `own` pointer
parameter, which no sibling parameter can alias; a function with two pointer
parameters earns no such assumption (see
[What the compiler tells LLVM](../optimisations/llvm-attributes.md)). `own` is
the exclusive form: the callee takes the value and the caller stops using it.
If a function must not see one object through two names, take one parameter and
read the other from it, or take `own`.

A **struct** that holds an array, an object or a `Shared<T>` adds one
gesture at the call: an `own` parameter is passed `keep(copy a)` or
`keep(own a)`, so the line says whether the caller keeps its value. See
[Structs: `copy` and `own`](./structs-copy-and-own.md).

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
chain of rewrites turns hot loops into single bulk operations and
prunes arithmetic the optimiser would have folded anyway.

Two outcomes you can rely on:

- **`new T(...)` whose receiver never leaves the function is a
  stack slot.** No `malloc` ever runs for it — even inside a tight
  loop, where the slot is materialised once at function entry and
  overwritten in place each iteration.
- **`for (i of 0..n) { dst[i] = byte; }`** lowers to a single
  `memset` and **`{ dst[i] = src[i]; }`** between distinct buffers
  lowers to `memcpy`, at optimisation level `-O1` and above. You write
  the loop, the compiler emits the bulk call. At `-O0` the loop is
  emitted as written.

The full mechanism is documented page by page: escape analysis in
[Escape analysis and promotion](./escape-and-promotion.md), the
loop and idiom rewriter and the arithmetic peepholes in [Compiler
internals](../internals/README.md). You don't need to read any of
it to write Axle code; it's there when you want to know **why** a
particular allocation went where it did.

---

## Runtime guarantees

These properties hold for every program; no user opt-in.

- **Arena allocations are released in bulk** when their scope rewinds:
  at function return, and per loop iteration when the compiler proves
  the body's allocations do not outlive the iteration.
- **The `Shared<T>` counter is safe against a second thread** — when
  the compiler cannot rule one out, the refcount inc/dec are atomic
  ops whose ordering guarantees the destructor on the last drop
  sees every write any prior holder made.
- **Refcount overflow aborts** the process — reaching the 32-bit cap
  (about four billion live references to one object) is the symptom of
  a bug, never a useful program state. The count never saturates; the
  increment that would overflow stops the process instead.
- **What a struct holds is released with it.** A struct variable
  releases each array, string and object in its fields when it goes out
  of scope, a field you overwrite releases what it held, and an array of
  structs releases every element before the array itself. See
  [Structs: `copy` and `own`](./structs-copy-and-own.md#who-releases-what-a-struct-holds).
- **Out-of-memory aborts the process**, with one exception described
  in [Limits / Uncabled](#limits--uncabled). An object, array, or
  `Shared<T>` allocation that the system refuses ends the program with
  a message; it is not an exception you can catch. Stack slots never
  fail — their storage is already part of the frame.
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
- **Large array buffers route through huge pages on Linux.** A
  constant-size array buffer of at least 2 MiB is mapped with `mmap`
  and given the huge-page hint, so large buffers do not fragment the
  general libc heap. Single objects (`new T(...)`) always use the
  ordinary allocator. On other platforms the same request falls back to
  the ordinary allocator. The threshold is one constant shared by the
  compiler and the runtime — no drift.
- **Unhandled throws flush the arena** before the process exits with
  status 1, so Valgrind or ASAN do not report still-reachable chunks
  as leaks.
- **Short-lived blocks are recycled, not re-allocated.** A freed
  `Shared<T>` block or string buffer goes onto a per-thread free list
  bucketed by size and is handed back to the next allocation of that
  size — a few unlocked instructions instead of a `malloc`/`free`
  round trip. Each size class keeps a bounded number of blocks per
  thread, so a churn-heavy phase never grows the program's memory
  footprint, and a thread that the runtime started returns everything
  it still holds when it exits. This is invisible from your code: it
  changes where a block comes from, never which tier the compiler chose
  or when the block is released.

Implementation details live in this section's deep-dive pages:
exact atomic ordering on each refcount op in [Refcount and
transitions](./refcount-and-transitions.md), and the allocation
routing in [Escape analysis and promotion](./escape-and-promotion.md).

---

## Allocating a buffer: `new T[n]`

An object is `new C(…)`; a buffer is `new T[n]`. The element type is written,
never inferred, so the size of what you allocate is on the line that allocates
it:

```axle
let a : i32[] = new i32[4096];     // 4096 slots, every one 0
let cells : Cell[] = new Cell[8];  // 8 slots, every one null
let flags = new bool[n + 1];       // the count may be any integer expression
```

The slots start **zeroed**: `0`, `false`, `null`. Reading a slot you never wrote
is therefore defined, never leftover bytes from an earlier allocation. The
buffer is released at the end of its scope like any owner, or earlier with
`drop`; a buffer of owning elements (objects with a destructor, `string`,
`Shared<T>`) releases each slot first.

`new T[n]` is the heap buffer. A fixed-size array whose length is part of its
type (`i32[4]`) is a different thing: it lives inline, with no allocation.

### Arrays of arrays

A `T[][]` holds buffers. When its slots are filled with fresh buffers and only
read or written through (`grid[i][j]`, `grid[i].length`), it releases every
inner buffer with itself:

```axle
var grid : f64[][] = new f64[][rows];
for (i of 0..rows) {
    grid[i] = new f64[cols];   // released with `grid`, no `drop` needed
}
grid[0][0] = 1.5;
```

If a row escapes — kept in another name, stored elsewhere, handed to a function
that keeps it, or the whole array re-bound — the compiler cannot tell who else
holds it, so the rows are yours to release with `drop grid[i]`. A `drop grid[i]`
empties its slot, so it never collides with the array's own release.

### Skipping the clearing: `new unzeroed`

Zeroing is what makes a buffer safe to read, and it costs a pass over memory the
program may be about to overwrite. A buffer you fill yourself can start
unwritten:

```axle
fn squares(n : i64) : i64[] {
    unsafe {
        return new unzeroed i64[n];   // slots hold whatever the allocator left
    }
}
```

`new unzeroed` is only accepted inside an `unsafe { }` block (error `E0787`
otherwise): it is your promise that every slot is written before it is read. A
buffer of owning elements (`string`, objects with a destructor, `Shared<T>`) is
zeroed anyway, because releasing it visits every slot and a stale pointer would
be freed.

---

## Releasing by hand: `drop`

Most releases need no statement: the compiler ends an owner's life at its
scope exit. `drop x;` is for the ones you want earlier — a buffer you are done
with, an object a loop replaces each turn.

```axle
var buf : i32[] = new i32[1024];
// ... use buf ...
drop buf;                    // released here, not at the end of the scope
```

`drop` is a prefix statement, like `return`: the operand follows it bare, and
`drop(buf)` is refused. It ends the value's life with the release its scope
exit would have taken: an object runs its destructor first and goes back to the
allocator, an array of owning elements releases every element before its
buffer, and which tier the memory returns to is the compiler's business.

**What `drop` accepts.** An owned object, a dynamic `T[]` and a raw `ptr`. It
refuses what has nothing to give back: a `Shared<T>` or `Weak<T>` (released by
its refcount), a static `T[N]` (inline storage), an arena reference (reclaimed
when its arena rewinds), and a field of a `Shared<T>` (the block releases its
own fields). A field or a slot of a **borrowed** parameter is refused too
(`E0514`): it is the caller's, and the caller releases it at its own scope
exit.

**What `drop` leaves empty.** The place you named, and every other name for the
same storage:

```axle
var a = h.buf;
drop a;
let x = h.buf[0];            // E0506: h.buf was released through `a`
```

A field (`drop h.buf`) and a slot written with a constant index (`drop a[0]`)
are places of their own: reading one afterwards, or dropping it twice, is
`E0506`. Refill it (`h.buf = new i32[4]`) and it is live again. A slot
written with a variable index (`drop a[i]`) cannot be named at compile time, so
`drop` empties the slot at run time instead: the array's own teardown skips it
and still releases its siblings, and a second `drop` of the same slot does
nothing.

**What `drop` does not do.** It cannot release on one path only and let the
other path's scope exit take over for every shape: a local dropped inside an
`if` that falls through is refused (`E0506`), unless the name is given a new
value on that path before its scope ends. Drop it on every path, or not at all. A branch that drops and then leaves (`if (c) { drop buf; return 0; }`) is
fine for a name, or a copy of it (`let b = a;`), never reassigned: the path that skipped
the branch still releases the buffer at its scope exit. A `return` written
*before* the `drop` is fine too: that exit still releases the buffer, and the
`drop` releases it for the exits after. The same holds for a `drop` written in
a `defer` or a `finally` of the block that declared the variable: an exit taken
before the `defer` (or before the `try`) still releases it, and the exits after
leave the release to the deferred body. Reassigning the variable before the
`defer`, in that same block, is fine: the reassignment releases the old value,
and the deferred `drop` the last one.

**Handing a value on, on one path only.** A local passed to an `own`
parameter, stored into a field or an array slot, parked by a constructor
(`new Box(a)`), put in an enum payload, or turned into a `Shared<T>` with
`share`, on some paths only, is released by its scope on the other paths. So is
an `own` parameter the function hands on that way, and a variable given a value
of its own on some paths before it is handed on. The compiler records which path
handed which value on; each value is released exactly once.

**Releasing on one path: `x = null`.** A variable that may be released early
says so in its type. A `T | null` owns what it holds while it is not null, and
assigning `null` releases that value; the scope exit then releases whatever is
still there, and does nothing when the variable is empty. The same holds for a field
(`h.buf = null`) and for a slot of a `(T | null)[]` (`slots[i] = null`). The price of the
type is a proof at each use: `buf[i]`, `buf.length` and a method call on a `T | null` are
refused until `if (buf != null)`, `?.` or `??` has narrowed it.

```axle
var buf : i32[] | null = new i32[1024];
if (done) { buf = null; }    // released here on this path only
// scope exit: releases buf if it still holds a buffer
```

`drop` itself refuses a nullable operand and points at the assignment: two
spellings for one release would leave the reader asking whether they differ.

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
see a `close()` for on every path. A `defer` is how every path gets one:
a `close()` written by hand has to be on each `return`, and in each arm of a
branch.

### What runs at an exit, in order

Four mechanisms clean up when control leaves a scope. They run in this
order:

| Order | What runs | When it is registered | Rule inside the row |
|---|---|---|---|
| 1 | `defer` bodies, the release of each block's own locals, and the `finally` of each `try` the exit leaves | at the `defer`, at the declaration, or at the `try` | one list, newest first: a `defer` written under a declaration runs before that binding is released, and a `finally` runs after what its `try` declared |
| 2 | the destructors of the objects the arena holds | at the allocation | newest first |
| 3 | the arena's memory is reclaimed | at function entry, or at the start of a loop iteration | once, after row 2 |

Row 2 comes before row 3 because a destructor reads an object that lives in the
memory row 3 gives back. A `defer` has already run by then, so it may still use
arena objects.

The innermost block finishes first, so a `finally` can read everything declared
around its `try`, and a `defer` written around the `try` runs after it. That is
the order of a `return`, a `break`, an exception and a normal end alike
([`finally` and `defer`](../errors/error-handling.md#finally)).

---

## Common surprises

- **`Shared<T>` is not free.** Each refcount inc/dec is a
  reference-count update — an atomic one when another thread can
  reach the value, a plain read-modify-write otherwise. If you can prove
  single ownership, drop the `Shared` wrapper and let the compiler
  stack- or arena-promote the allocation.
- **Arena rewinds run destructors late.** An object in the arena has
  its destructor run when the arena rewinds — at the end of the
  function, or of the loop iteration — not at its last use. For an
  external resource (file handle, socket), pair the object with a
  `defer … close()` so the release happens where you expect.
- **Escape through return demotes from stack to heap.** A function
  that returns a `new T()` cannot stack-allocate it — the value
  must survive the frame pop.
- **Long-running loops with arena allocations.** Per-iteration arena
  scoping (mark and rewind around the body) handles the common case
  where allocations don't escape the iteration — peak memory stays
  bounded by one iteration. The compiler skips the per-iteration scoping
  when it cannot prove non-escape; allocations then accumulate until the
  function-exit rewind. Factor the loop body into a helper if you want a
  strict per-call reset.
- **Refcount overflow aborts.** Holding more than 2³² live references
  to one object is not a useful program — the runtime treats it as a
  bug and exits.

---

## Limitations

| Limit | Why it holds |
|---|---|
| There is no garbage collector and no borrow checker | placement is a compile-time decision, so there is nothing to collect at run time and nothing for a user to annotate |
| The tier of an object is not written in the source | `new T(...)` says *a new object*, never *which region*; the compiler picks |
| An arena is released as a whole | an individual object inside one cannot be released early |
| `defer` is per-block, not per-function | it fires when the block holding it exits, so a `defer` in a loop body registers and runs once per iteration, and one in a nested block runs before the block around it |
| A cycle of strong `Shared<T>` references leaks | reference counting cannot detect a cycle; break one edge with `Weak<T>` |

The limits a *specific* construct imposes — the escape analysis's refusals, the
refcount transitions, the shared-ownership rules — belong to their own pages,
linked below.

## Limits / Uncabled

| Feature | State | Detail or workaround |
|---|---|---|
| Catching an arena out-of-memory failure | Not catchable on the emitted path. The runtime can raise `IllegalStateException` from the arena's slow path, but the generated allocation check ends the process first. | Treat arena exhaustion as fatal. Reduce the allocation volume per request or call (see the loop note above). |
| Catching a string-buffer out-of-memory failure | The runtime's string-buffer allocation returns a null sentinel and raises `IllegalStateException` through the marshalling path. Whether a particular string operation surfaces it as a catchable exception depends on that operation's lowering, which is not uniform. | Unverified for every string operator; do not rely on catching it. |
| Object and `Shared<T>` allocation failure | Aborts the process. | None; the failure is fatal by design. |
| Huge pages on non-Linux targets | Not provided; the request falls back to the ordinary allocator. | Nothing to do; the fallback is correct. |
| Destructors of arena objects that the compiler cannot name | Such an object stays on the heap, so its destructor runs at its owner's scope exit instead. | Nothing to do; this is a placement choice, not an error. |

## See also

- [Language tour](../language/tour.md) — surface syntax overview.
- [Memory placement](../optimisations/memory-placement.md) — the
  same model seen through the optimisation lens: why the heap is the
  last resort, in the census of everything the compiler optimises.
- [Structs: `copy` and `own`](./structs-copy-and-own.md) — how a
  struct value changes hands, and who releases what it holds.
- [`Shared<T>` reference counting](./shared.md) — the one opt-in
  memory model.
- [Conventions → When to use which storage tier](../language/conventions.md#when-to-use-which-storage-tier)
  — idiomatic tier selection.
- [Reading compiler errors](../errors/errors.md) — how diagnostics
  are rendered, including E0501–E0506 ownership-flow errors.
- [Escape analysis and promotion](./escape-and-promotion.md) — the
  analysis that picks each tier.
- [Refcount and transitions](./refcount-and-transitions.md) — the
  `Shared<T>` header and atomic-ordering details.
- [Standard library overview](../stdlib/overview.md) — what's in
  `std/`.
- [Concept index](../language/concept-index.md) — every memory
  concept on one page.
