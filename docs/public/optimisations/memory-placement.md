---
title: "Memory placement — the heap is the last resort"
description: "You write new T(...) everywhere; the compiler proves the cheapest safe place to put it. The stack > arena > heap ladder and the opt-in `Shared<T>` tier, why there's no GC and no lifetime annotations, and where the heap becomes unavoidable."
tags: ["optimisation", "memory", "stack", "arena", "no-gc"]
---

# Memory placement — the heap is the last resort

The single biggest thing the Axle compiler does for your program's
speed happens before a line of arithmetic runs: it decides **where
each object lives**.

In most languages `new T(...)` means "call the allocator" — a search through
the heap on the way in, a free on the way out, and pressure on the cache the
whole time.

In Axle, `new T(...)` means "put this object in the cheapest place its
lifetime allows", and the heap is only one of four answers — the
one the compiler reaches for **last**.

You never annotate this. You write `new T(...)` everywhere, and an
analysis proves the tier.

This page is the optimisation-lens view; the full model — with the diagrams, the
ownership keywords, and the runtime guarantees — is in the [Memory model](../memory/memory.md)
chapter, and the analysis that drives it in [Escape analysis and
promotion](../memory/escape-and-promotion.md).

## The ladder: stack > arena > heap, then `Shared<T>`

Every `new T(...)` lands in exactly one of four tiers. Three of them form a
ladder from *cheapest and least flexible* to *most flexible*, and the
compiler picks the **cheapest rung the object's lifetime allows**, climbing
only when it must. The fourth, `Shared<T>`, is not a rung the compiler climbs
to: you opt into it, and it costs more than an owned heap block.

```text
   cheapest ───────────────────────────────────────► most flexible
   Stack          Arena            Heap (owned)        Shared<T>  (opt-in)
   never leaves   leaves the       outlives the        several owners, or
   the function   scope, not       function, one       another thread
                  the function     owner               can reach it
   ─────────      ─────────        ─────────           ─────────
   frame pop      bulk reset       one malloc /        refcount per copy
   (free)         (one add)        one free            (16-byte header)
```

- **Stack** — the object provably never escapes the function that
  created it. Allocating costs *nothing*: the storage is part of the
  function's frame, reclaimed the instant the function returns. No
  `malloc`, no `free`, no fragmentation. Even inside a tight loop the
  slot is materialised once and overwritten in place.
- **Arena** — the object outlives its immediate block but not its
  function. It's placed in a per-function *bump allocator*, and the
  whole arena is reset in one operation when the function returns.
- **Heap (owned)** — the object outlives its function with a single
  owner. This is the classic `malloc` / `free`, and Axle uses it only
  when the two cheaper tiers are provably unavailable.
- **Shared** (`Shared<T>`) — the one tier you opt into, for a value that
  is genuinely shared, or that another thread can reach. It pays a
  reference count per copy, atomic unless the class is proved to stay on
  one thread.

The heap is correct for every case — which is exactly why it's the
*default the analysis has to beat*. Each cheaper tier is an upgrade
applied only when the compiler can prove it safe.

### What is an arena?

The **arena** (or *bump allocator*) is the tier most languages don't
have, and it fits a shape that shows up constantly: a burst of work
allocates a lot of short-lived objects, then throws them all away at
once — exactly what handling one request, or one loop iteration,
looks like.

An arena is a block of memory with a single **cursor**.

Allocating is "hand back the cursor, then move it forward by the object's
size" — one addition, no search.

Freeing is the trick: you never free objects one by one. When the burst ends,
you move the cursor **back** to where it started, and *every* object is
reclaimed at once, in time proportional to the number of chunks — not the number
of objects:

```text
   allocate A, B, C        →         reset (one assignment)
   ┌───┬───┬─────┬───────┐           ┌──────────────────────┐
   │ A │ B │  C  │ …free │           │       all free       │
   └───┴───┴─────┴───────┘           └──────────────────────┘
             ▲ cursor                ▲ cursor back to start
```

Axle uses one arena per function call, rewound at return — and per
loop iteration when it can prove the body's allocations don't outlive
the iteration, so a long-running loop's peak memory stays bounded by
a single pass.

The rewind is bulk, so a destructor is not found by walking the arena. A class
with a destructor (yours, or one synthesised for its owned fields) registers it
at allocation, and the rewind runs the registrations newest first before
reclaiming the memory.

## Watch it happen

You don't have to guess which tier you got. `axle build file.axle
--emit=hir` prints each allocation with a **tier keyword** in front
of it. Here one class is used two ways:

```axle
class Point {
    pub x : i64;
    pub y : i64;
    constructor(x : i64, y : i64) {
        self.x = x;
        self.y = y;
    }
}

// p never leaves this function → STACK, no malloc ever runs.
fn local_use() : i64 {
    let p : Point = new Point(3, 4);
    return p.x + p.y;
}

fn main() : i32 {
    return local_use() as i32 - 7;   // 3 + 4 - 7 = 0
}
```

Emitting the HIR shows the promotion in the keyword — a bare `new`
would be the heap, `stack` is the promoted form:

```text
$ axle build point.axle --emit=hir
    let p : Point* = stack Point(3 as i64, 4 as i64);
```

Return the object instead of consuming it locally, and the same
allocation demotes to the heap — the value now has to survive the
frame pop:

```axle
class Point {
    pub x : i64;
    pub y : i64;
    constructor(x : i64, y : i64) {
        self.x = x;
        self.y = y;
    }
}

fn hand_out() : Point {
    let p : Point = new Point(3, 4);   // HIR: new Point(3, 4)  → heap malloc
    return p;                          // one owner, freed at the caller's drop
}
```

The bodies are identical except for the last line. That single
difference — does the object escape? — is the whole decision.

### Counting what actually ran

`--emit=hir` shows the tier a site *got*; it says nothing about how many times
that site ran, and a loop body that allocates once per iteration reads the same
as a one-off. `axle build file.axle --alloc-stats` answers the other half: the
built program counts the allocator calls it makes — the standard library's
included, not just yours — and prints the tally when it exits, even when that
tally is zero.

The lines have a fixed shape. The numbers below are illustrative, not
a measurement of any program:

```text
$ axle build word_count.axle --alloc-stats -o word_count && ./word_count
axle-alloc-stats: allocs=<n> bytes=<n> frees=<n> reallocs=<n> mean_bytes=<n> sized_freed_bytes=<n>
axle-alloc-stats: hist <band_start>=<count> <band_start>=<count>
```

`frees` counts only blocks the counter handed out. A `foreign_frees=<n>` line
appears when memory it never saw was freed.

When blocks are still allocated at exit, the report lists them by size, the
largest holding first. A program that frees everything prints none of these
lines:

```text
axle-alloc-stats: live_blocks=<n> live_bytes=<n>
axle-alloc-stats: live size=<n> count=<n> kind=block
axle-alloc-stats: live size=<n> count=<n> kind=string
```

A freed block is filled with the byte `0xDD`, so a read through a pointer kept
after the free answers that pattern.

`--emit=hir` also prints a `locals:` block for each function: every variable,
its type, and what the compiler decided about its storage and release.

The second line is a histogram of requested sizes by power-of-two band, so
a `8=<count>` entry counts the requests between 8 and 15 bytes — usually the fastest
way to see that a program's allocation profile is one shape repeated, which is
the shape the runtime recycles rather than re-allocates.

Three caveats:

| Caveat | What holds |
|---|---|
| The **counts** are exact, the **duration is not your program's** | each allocation pays a call and two atomics, so measure time with the flag off and shape with it on |
| A build without the flag | costs nothing at all: the counting is compiled in, not switched on at runtime |
| What the runtime allocates **internally** | is not in the tally: a `Shared<T>` block, the argument block a `spawn` hands its task, a task's stack, a coroutine frame, the string a long interpolation is assembled into |

A program whose memory is all of that kind reports `allocs=0` — not
allocation-free, allocation-elsewhere.

## Why no GC, and no lifetime annotations

Two well-known ways to manage the heap automatically, and why Axle
takes neither:

- **A garbage collector** frees memory for you, but pauses your
  program at unpredictable moments to scan — unacceptable for a
  server that must answer within a few milliseconds every time.
  **Axle has no GC and no pauses**; cleanup is deterministic, tied to
  where the object's lifetime ends.
- **A borrow checker** proves safety at compile time
  with no runtime cost, but makes you write lifetime annotations and
  satisfy the checker. **Axle asks for no lifetime annotations.** The
  only memory annotation you can write is `Shared<T>`, for the rare
  genuinely-shared case.

The bet is that a compiler can *infer* the cheapest safe storage for
most objects, and fall back to a small explicit opt-in only when
sharing is real. You get stack-allocation speed where it's provable,
deterministic cleanup everywhere, and no annotations in the common
case.

## The cheapest tier is no allocation at all

The ladder answers *where* an object goes. There is a rung below it: an owned
child that lives and dies with its parent does not need a home of its own — it
can live **inside** the parent.

```axle
class Inner  { value : i32 }

class Outer {
    a : Inner;
    constructor() { self.a = new Inner(); }   // one allocation, not two
}
```

Written this way, `Outer` is two objects and two `malloc`s: one for the parent,
one for the child, with a pointer between them. The compiler folds the child's
storage into the parent's, so there is one allocation, one free, and `o.a.value`
becomes two constant offsets instead of an offset, a dependent load, and another
offset. Nothing about the source changes — `o.a` still names the child, and you
can still pass it to a function.

It applies when the compiler can prove the child never outlives its parent:

- every write to the field is a fresh `new` — never a pointer handed in from
  elsewhere, and never a compound assignment;
- the child is never stored anywhere else, returned, or thrown;
- the field is not `Shared<T>` (a refcounted handle is shared by definition);
- neither class is part of an inheritance chain, and neither is an `extern "C"`
  layout (below).

Passing `o.a` to a function is fine as long as the callee only *borrows* it: a
parameter the compiler has already proven does not capture its argument and
frees nothing. That is a lending, not an escape.

### Fields sit where alignment wants them

Independently of the fold, fields are ordered by descending alignment rather
than by the order you wrote them, so the padding between them disappears. A
struct of `{ i8, i64, i8 }` occupies 24 bytes laid out as written and 16 laid
out by alignment.

This is invisible from Axle — `p.flag` names the field you declared, whichever
slot it landed in. It is *not* invisible across an FFI boundary, which is what
`extern "C" struct` and `extern "C" class` are for: they declare that the C layout is
the contract, and the compiler then touches neither the field order nor the
fold. See [FFI and interop](../interop/ffi.md).

## Where it stops — honestly

The analysis is **conservative**: a false "it escapes" only costs a
`malloc` that could have been avoided, but a false "it's local" would
free memory still in use. So doubt always resolves to the safe, heap
answer. In particular:

- **Escape through `return` / `throw` / `spawn` / a stored field**
  demotes an object to the heap — it must outlive the frame.
- **A destructor the compiler cannot name keeps its object on the heap.**
  A class whose destructor is registered at allocation can still use the
  arena; a stdlib handle class always stays on the heap, because its
  handle is owned by the native half of the standard library.
- **A value passed to a function that might retain it** is assumed to
  escape unless the parameter's contract promises otherwise.
- **A `new T[k]` buffer is placed in the frame only when the function
  alone reaches it.** A literal count of plain scalars that the function
  just indexes or measures needs no allocator; the moment the buffer is passed
  to a function, returned, stored, captured, freed by hand or re-assigned, it
  stays a heap block.
- **`Shared<T>` is never silently downgraded to owned heap.** Once you
  ask for shared ownership, an alias the compiler can't see could
  outlive any single owner, so the refcount stays — dropping it would
  risk a use-after-free.

In every one of these cases the object is placed safely and freed
deterministically; you lose a cheaper tier, never correctness.

## See also

- [Memory model](../memory/memory.md) — the full four-tier model,
  ownership keywords (`mut` / `own` / `Shared<T>`), `defer`, and the
  runtime guarantees.
- [Escape analysis and promotion](../memory/escape-and-promotion.md)
  — the analysis that proves each tier, and the eight allocator
  routing strategies it stamps.
- [`Shared<T>` reference counting](../memory/shared.md) — the one
  opt-in tier, in full.
- [Optimisations overview](./README.md) — the complete census.
- [Concept index](../language/concept-index.md) — every memory
  concept on one page.
