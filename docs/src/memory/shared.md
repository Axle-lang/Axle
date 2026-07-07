---
title: "Shared<T> reference counting"
description: "Axle's refcounted pointer Shared<T>: when to reach for multiple owners, how cloning and dropping work, and the thread-safe sharing rules."
tags: ["memory", "shared", "refcount", "ownership"]
---

# `Shared<T>` reference counting

`Shared<T>` is Axle's refcounted-pointer type. Use it when a
single object needs more than one live owner — a long-lived
collection, a cache reachable from several worker threads, a
graph node referenced by multiple parents, anything where the
escape-analysis tiers (stack / arena / heap-owned) don't fit.

It's the only memory model in Axle that costs you an explicit
keyword. The compiler will never silently insert refcount ops
behind your back; you write `Shared<T>` or `new shared T(...)`
exactly where you want them.

---

## TL;DR

```axle
class Cell {
    n : i32,
    constructor(v : i32) {
        self.n = v;
    }
}

fn main() : i32 {
    let p = new shared Cell(42);    // refcount = 1
    Console::println(p.n);
    return 0;
}                                    // scope exit → refcount = 0
                                     // → destructor (if any) → free
```

Three things to remember:

1. **Allocate** with `new shared T(...)`.
2. **Annotate** with `Shared<T>` when the type isn't inferred
   (fields, return types, generic args).
3. **Drop** is automatic — the compiler inserts the decrement
   at every scope exit; the runtime frees on the last drop.

---

## Why `Shared<T>` is a type and not a prefix

The other ownership keywords — `mut`, `own`, the default borrow —
are **prefixes** on parameter names. They share the same machine
representation (one pointer per parameter); only the calling
convention contract differs.

`Shared<T>` is fundamentally different. The runtime allocates a
**16-byte header** in front of every shared object:

```text
[ AtomicU32 strong | AtomicU32 weak | u64 size ] [ user payload, 16-B aligned ]
                                                 ^
                                                 you receive this pointer
```

That header is real memory. The **strong** count is atomically
incremented every time a new owner takes a reference and decremented
every time one drops out of scope; when it hits zero the runtime runs
the destructor (if the class declared one) and drops the payload. The
**weak** count follows the `std::sync::Arc` / `Weak` model: the strong
references collectively hold one implicit weak, so the backing block
itself is freed only once the weak count reaches zero — which, with no
`Weak<T>` alive, happens at the same moment as the last strong drop.

Because `Shared<T>` has a representation that's distinct from
plain `T`, it's spelled as a real type — capital `S`, generic
brackets — not a keyword qualifier. You'd write
`ArrayList<Shared<T>>` the same way you'd write
`ArrayList<Future<T>>`: a wrapper that changes both the storage
shape and the lifecycle.

---

## Allocating a `Shared<T>`

The constructor sugar `new shared T(args)` produces a fresh
shared allocation with `refcount = 1`:

```axle
let cache = new shared Cache();              // type inferred: Shared<Cache>
let p : Shared<Cell> = new shared Cell(42);  // type written explicitly
```

You can drop the annotation when the right-hand side is itself a
`new shared` — the type is inferred from the allocation. You
must write the annotation when:

- the binding gets its value from somewhere other than a `new`
  expression (a function return, a field load, a method call);
- the binding is a field, parameter, or return type, where Axle
  has no inference at the declaration site.

---

## Storing `Shared<T>` in fields

`Shared<T>` composes with the regular type system. The canonical
use case is one object with several long-lived owners:

```axle
class Cache {
    hits : i32,
    constructor() {
        self.hits = 0;
    }
}

class Service {
    cache : Shared<Cache>,

    constructor(own c : Shared<Cache>) {
        self.cache = c;
    }

    fn hit(self) : i32 {
        return self.cache.hits;
    }
}

fn main() : i32 {
    let c = new shared Cache();
    let s1 = new Service(c);
    let s2 = new Service(c);
    return s1.hit() + s2.hit();
}
```

A field store takes ownership of one reference, so the parameter
feeding the field is declared `own` — a default (borrowed)
parameter may not be stored into a field (E0513). Each `Service`
holds its own refcount on the cache; destroying a `Service`
releases its reference, and the last drop frees the `Cache`.

---

## Passing `Shared<T>` across threads

Refcount operations are atomic, so a `Shared<T>` is safe to send
through `spawn`:

```axle
fn worker(cache : Shared<Cache>) : void ! InterruptedException {
    while (true) {
        let key = next_key();
        let val = cache.lookup(key);
        process(val);
    }
}

fn main() : i32 ! InterruptedException {
    let cache = new shared Cache();
    let h : Task<i32> = spawn worker(cache);
    do_other_work(cache);    // both threads hold a live ref
    h.join();
    return 0;
}                            // main and worker both released
                             // → refcount drops to 0 → free
```

This is the one tier that crosses thread boundaries. Arena
allocations are per-thread (a value allocated in thread A's
arena cannot be referenced from thread B); heap-owned has no
synchronization on the drop side. If you need to share, use
`Shared<T>`.

---

## Returning a `Shared<T>` (transfer of ownership)

A function that returns a `Shared<T>` hands its refcount to the
caller. The compiler does **not** dec the local at function
exit when the return value is exactly that binding — the caller
inherits the existing count.

```axle
fn build_cache() : Shared<Cache> {
    let c = new shared Cache();     // refcount = 1
    c.warm_up();
    return c;                       // count NOT dec'd here —
                                    // ownership transferred
}

fn main() : i32 {
    let cache = build_cache();      // still refcount = 1
    use(cache);
    return 0;
}                                    // dec → 0 → drop
```

If you instead return `c.field` or any derived expression, the
binding the field belongs to stays alive until after the read —
the compiler proves the dec doesn't fire before the value is
materialised.

---

## Destructors

When the refcount reaches zero, the runtime invokes the class
destructor (if the class has one) before freeing. The destructor
runs exactly once.

Destructors are **synthesised by the compiler**: a class that
owns heap fields — a dynamic array `T[]`, an owned object field,
a `Shared<U>` or `Weak<U>` handle — gets a destructor that
releases each owned field. You never write the cleanup, and you
cannot forget it:

```axle
class Holder {
    data : i32[],                       // owned heap buffer

    constructor(n : i32) {
        self.data = malloc<i32>(n);
    }
}

fn main() : i32 {
    let h = new shared Holder(64);
    h.data[0] = 7;
    return h.data[0] - 7;
}                                        // last drop → the synthesised
                                         // destructor frees h.data,
                                         // then the Holder itself
```

Writing a destructor body of your own uses the reserved `drop()`
member (no parameters); it runs first, then the compiler appends the
cleanup it can prove — owned fields, refcounted handles. A class with
no `drop()` relies entirely on that synthesised cleanup. For external
resources (files, sockets), put the release in `drop()` or pair the
object with a `defer … close()`.

---

## Owned ↔ Shared transitions

You can promote a uniquely-owned value into a `Shared<T>` and —
when you hold the last reference — try to recover unique
ownership back.

```axle
class Cache {
    hits : i32,
    constructor() {
        self.hits = 0;
    }
}

fn promote() : Shared<Cache> {
    let owned = new Cache();             // uniquely owned (heap)
    return Shared::wrap(owned);           // → Shared<Cache>, refcount = 1
}

fn main() : i32 {
    let s = promote();
    let unique = Shared::try_unwrap(s);   // sole owner → value, else null
    if (unique != null) {
        return unique.hits;              // unique ownership recovered
    }
    return 1;
}
```

- **`Shared::wrap(x)`** takes a uniquely-owned value and always
  succeeds. The source binding is consumed — reading it after the
  wrap is a compile-time error (E0501).
- **`Shared::try_unwrap(s)`** returns the unique value if you held
  the sole strong reference, `null` otherwise — and **consumes
  `s` either way**: the call releases your reference, and reading
  `s` afterwards is a compile-time error (E0501). On the `null`
  outcome the surviving holders keep the object alive and free it
  at their own scope exits. The strong-count check is atomic, so
  the outcome is correct under concurrency.

Both transitions preserve the object's identity bit-for-bit — no
constructor re-runs, no fields are reinitialised. They are
metadata moves, not deep copies.

Both transitions are fully implemented — the recovery's
scope-exit cleanup frees the recovered value exactly once, with
no double-free. See [Refcount and transitions](./refcount-and-transitions.md)
for the header copy and atomic ordering.

---

## Current limitations

The everyday lifecycle patterns work. The one thing strong
refcounting cannot do on its own is reclaim a cyclic graph —
`Weak<T>` is the tool for that, and the user picks which edge to
weaken (the compiler does not detect cycles automatically).

### ✅ Works: single-binding lifecycle

```axle
fn main() : i32 {
    {
        let c = new shared Cell(42);
        use(c);
    }                              // dec → free
    {
        let c : Shared<Cell> = new shared Cell(7);
        use(c);
    }                              // dec → free
    return 0;
}
```

Allocation, scope-exit drop, dtor + free — the whole pipeline
fires correctly.

### ✅ Works: transfer through return

```axle
fn make() : Shared<Cell> {
    return new shared Cell(42);
}

fn main() : i32 {
    let c = make();                // refcount stays at 1
    use(c);
    return 0;
}                                   // dec → free
```

### ✅ Works: aliasing

```axle
fn main() : i32 {
    let p = new shared Cell(42);
    let q = p;                     // alias — refcount rises to 2
    let total : i32 = p.n + q.n;   // both reads see 42

    {
        let e = p;                 // third alias — refcount 3
        use(e);
    }                              // inner dec → back to 2

    use(p);
    use(q);
    return 0;
}                                   // two decs → 0 → free, exactly once
```

A second binding to a `Shared<T>` bumps the refcount; each
binding's scope-exit decrement brings it back down, and only the
last drop frees the object. Aliasing within a scope, passing the
handle as a parameter, and rebinding in a loop all keep the count
balanced.

### ⚠️ Pure-strong cycles leak

```axle
// Leaks: a strong cycle never reaches strong-count 0.
class Node {
    next : Shared<Node> | null,
    constructor() {
        self.next = null;
    }
}

fn main() : i32 {
    let a = new shared Node();
    let b = new shared Node();
    a.next = b;
    b.next = a;                    // cycle: a→b→a→…
                                   // neither will ever reach refcount 0
    return 0;
}
```

Strong refcounting doesn't break cycles: two `Shared<T>` values
that reference each other never reach strong-count 0 and leak
their backing storage.

### ✅ Breaking cycles with `Weak<T>`

A `Weak<T>` is a non-owning reference: it does **not** keep the
payload alive. Make the back edge weak with `Shared::downgrade(…)`,
and the payload is reclaimed when the strong owners drop. Recover
a usable handle with `Weak::upgrade(…)`, which returns
`Shared<T> | null` — `null` once the payload is gone.
`Weak::upgrade` takes a non-null `Weak<T>`, so narrow a nullable
field into a local first:

```axle
class Node {
    n : i32,
    next : Shared<Node> | null,
    parent : Weak<Node> | null,        // back edge is weak — no cycle
    constructor(v : i32) {
        self.n = v; self.next = null; self.parent = null;
    }
}

fn main() : i32 {
    let a = new shared Node(1);
    let b = new shared Node(2);
    a.next = b;                        // strong, forward
    b.parent = Shared::downgrade(a);    // weak, back — breaks the cycle

    let back = b.parent;
    if (back != null) {                // narrow the nullable field
        let p = Weak::upgrade(back);    // Shared<Node> | null
        if (p != null) {               // a still alive → non-null
            return p.n - 1;            // → 0
        }
    }
    return 1;
}                                       // a and b both reclaimed
```

The weak count keeps only the 16-byte block alive (so an upgrade
can safely observe "gone"), never the payload. The compiler does
not detect cycles, so choosing which edge to weaken is the user's
call.

---

## Performance notes

- **One atomic op per inc, one per dec.** On x86 that's a
  `lock`-prefixed instruction (~5–20 ns + a cache-line
  invalidation). On a hot single-threaded loop where every
  iteration touches a `Shared<T>`, that's measurable. Prefer
  the default tiers when you don't need cross-thread sharing
  or multiple owners.
- **Header overhead is 16 B per object.** For very small
  payloads (a few bytes) that's a real overhead ratio. Bundle
  small objects into a single shared container instead of
  refcounting each one.
- **The destructor + free path is branch-predicted false on
  every dec except the last.** The drop block only enters when
  the runtime's `i32` return signals "you just hit zero", so
  in steady state you pay one cmp + one branch in addition to
  the atomic op.

If you find yourself reaching for `Shared<T>` to avoid thinking
about ownership, stop and check: does the value actually outlive
its caller? Does it really cross thread boundaries? If not, the
default escape analysis is faster and just as correct.

---

## See also

- [Memory model](./memory.md) — the four storage tiers and how
  the compiler picks between them.
- [Language tour](../language/tour.md) — the ownership prefixes on
  parameters that pair with this page.
- [Reading compiler errors](../errors/errors.md) — E0501–E0508 cover
  the move/use diagnostics that interact with `Shared<T>`
  bindings.
- [Multithreading](../concurrency/multithreading.md) — the
  primary user of `Shared<T>` across thread boundaries.
- [Refcount and transitions](./refcount-and-transitions.md)
  — the 16-byte header, atomic ordering, and the
  `Shared::wrap` / `try_unwrap` lowering.
- [Concept index](../language/concept-index.md) — every shared-memory
  concept cross-linked.
