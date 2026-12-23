---
title: "Task, ownership and copy diagnostics"
description: "The compiler errors raised by spawn, await, async functions, synchronized blocks, share, copy and mut: which construct earns each one, and the fix."
tags: ["errors", "diagnostics", "concurrency", "async", "ownership", "copy"]
---

# Task, ownership and copy diagnostics

**What.** The errors raised where a program starts a task, waits on one, shares an object or copies a value. Each entry gives the shape that triggers it and the fix.

**Why.** These errors follow the task model and the memory model, so they need that context to make sense. They are kept apart from [Declaration and trait diagnostics](./declaration-diagnostics.md), which a reader meets while writing a class.

**How.** Look up the code from the message. Each heading below is that code, and the table of [code ranges](./errors.md#code-ranges) says which family a code belongs to.

## E0031 — `share new` of a stdlib handle class

Stdlib handle classes (locks, channels, atomics, …) are integer
handles onto state the stdlib's native half owns, not heap structs, so they can't be wrapped in a
refcounted `Shared<…>`:

```axle
use std::concurrent::AtomicI32;

fn main() : i32 {
    let a = share new AtomicI32(0);   // ✗ E0031
    return 0;
}
```

**Fix:** allocate it plainly and share it by passing the handle
directly — a handle method is safe to call from a task:

```axle
use std::concurrent::AtomicI32;

fn worker(a : AtomicI32) : void {
    a.addAndGet(1);
}

fn main() : i32 {
    let a = new AtomicI32(0);
    let t = spawn worker(a);           // pass the handle to the task
    await t;
    println(a.get().toString());
    return 0;
}
```

(`Shared<UserClass>` of your own class is fine — the restriction is
specific to stdlib handle classes.)

## E0729 — you can only `spawn` / `await` / `await t.timeout(ms)` a portable result

`spawn`, `await` and `await t.timeout(ms)` carry a result across a task or coroutine
boundary, so the result type must fit the uniform handle transport.

Integers,
floats, strings, every pointer (heap, borrow, arena, raw), class values, stdlib
handles, tuples and arrays all round-trip. A SIMD vector, a function value, a
`Range`, a nullable, or a nested `Future<T>` does not.

An ordinary
`Thread::run` / `Thread::create` entry is not checked: `.join()` hands no value
back, so the entry's result never crosses the handle. An `async fn` entry is
checked: the thread drives the coroutine, whose result does cross its own
handle on the way.

```axle
fn computeVector() : f32x4 {
    let one : f32 = 1.0;
    return f32x4::splat(one);
}

fn main() : i32 {
    let t = spawn computeVector();   // ✗ E0729 — a SIMD vector cannot leave the task
    return 0;
}
```

**Fix:** box the value behind a heap pointer (or a small class) and
spawn / await that.

The same code refuses a `Future<T>` handed to `spawn` or `Thread::run` — as
an argument, or inside an object passed to it, such as a field of a
`Shared<T>`. A handle is a key into the table of the task that minted it, and
the spawned task may run on another carrier. Await it where it was launched
and pass the value instead.

## E0767 — an `async fn` that reaches a wait which parks its frame

An `async fn` body is a state machine running on the stack of whoever resumes
it. A call that parks — a lock, a channel, a latch, a `Thread.join`, a blocking
socket call or name lookup, the prelude `sleep(ms)`, `Process.waitFor`, or any
function that reaches one of them at any distance — would park that stack with
the machine on it:

```axle
async fn tick() : i32 {
    sleep(10);                       // ✗ E0767 — `sleep` parks the frame
    await Async::sleep(10);
    return 0;
}
```

**Fix:** use the `…Async` form and `await` it (`await Async::sleep(10)`),
reach the call through `spawn`, which runs it in a task of its own,
or move it out of the `async` body. A plain function — `main` included — may
make any of these calls.

The rule is about the stack under an `async fn`, so it does not change what a
task may do. [How a coroutine works](../concurrency/coroutines.md) explains why
an `async fn` has no stack of its own.

The same code refuses **every call through a function value** in an `async
fn` body — a lambda or a named function held in a variable, whether it
captures anything or not. The value names no body, so whether the call parks
cannot be checked. Call the function by name, or `spawn` a plain function that
makes the call through the value.

**A destructor is a call too.** The cleanup the compiler inserts where a value
goes out of scope runs the class's `drop()` on the machine's stack. A `drop()`
that parks — it takes a lock, waits on a channel — is refused at the scope exit
of the `async fn` that would run it, the same way a direct call is:

```axle
use std::concurrent::ReentrantLock;

class Guard {
    l : ReentrantLock;
    constructor(l : ReentrantLock) { self.l = l; }
    drop() { self.l.lock(); }                 // parks
}

async fn f(l : ReentrantLock) : i32 {
    let g : Guard = new Guard(l);            // ✗ E0767 — `g`'s `drop()` parks at the end of `f`
    await Async::sleep(1);
    return 0;
}
```

**Fix:** make `drop()` non-parking, or build and drop the value in a plain
function reached through `spawn`.

## E0769 — a task that outlives a value it borrows

A task borrows an argument the launching function keeps — the function names it
again, or the task may hand back part of it. The function owns that value, and
the task may still be reading it after the function returns.

If the task's
handle leaves the function — returned, stored in a field or in an array the
caller holds, put in a struct, or passed to a function that keeps it — whoever
awaits it does so after the owner is gone, while the task may still be reading
the value:

```axle
class Holder {
    pub n : i32[];
    constructor(n : i32[]) { self.n = n; }
}

fn child(h : Holder) : i32[] { return h.n; }

fn start() : Future<i32[]> {
    let h : Holder = new Holder(new i32[1]);
    return spawn child(h);            // ✗ E0769 — `h` outlives `start` in the task
}
```

**Fix:** hand the value to the task — declare the target's parameter `own` — or
`await` the handle before the function returns.

**A handle that never leaves is the same defect.**

Nothing joins a task whose handle is read on no path out of the function: the
handle dies with the frame, and the frame releases the borrowed value on its way
out while the task may still be reading it.

An early `return`, a `throw` outside
every `try` and the end of the body each end the frame, so the handle must be
read on all of them. One `await` per path is enough, and a branch that returns
early needs its own:

```axle
class Holder {
    pub n : i32[];
    constructor(n : i32[]) { self.n = n; }
}

fn child(h : Holder) : i32[] { return h.n; }

fn early(skip : bool) : i32 {
    let h : Holder = new Holder(new i32[1]);
    let f : Future<i32[]> = spawn child(h);
    if (skip) { return 0; }           // ✗ E0769 — this path abandons `f`, and `h` with it
    let a : i32[] = await f;
    return a[0];
}
```

Any reading settles the handle — an `await`, a hand-over to a callee, a copy, a
store, a `return` — because each leaves it with someone who can join the task.
What is refused is a handle nothing touches again. A handle held only in a
field, and a task that borrows nothing, are not refused: the first cannot be
traced, and the second owns what it holds.

**A direct call to an `async fn` is a launch too.** It carries no handover stamp,
but the coroutine frame the call builds keeps a pointer to an argument the
caller still owns for as long as the handle lives. Returning that handle is the
same defect as returning a `spawn`'s, and the same `Fix` applies.

## E0770 — a `synchronized` operand that is not a reference

A `synchronized` block's monitor is keyed on the **address** its operand
evaluates to, so the operand has to be something with an address: an object.
A primitive, a `string` or an array slot has none, and the block would take a
monitor nothing else can reach — exclusion that looks real and is not:

```axle
fn bump(n : i32) : i32 {
    synchronized (n) {              // ✗ E0770 — `n` names no address
        n = n + 1;
    }
    return n;
}
```

The same mistake is easy to make with a lock object, and is worth knowing
about because it *looks* right. `ReentrantLock`, `ReadWriteLock` and
`Semaphore` are handle classes: their value is a handle, not a reference, so
`synchronized (myLock)` would key on the handle rather than on the lock that
`myLock.lock()` takes. Two such blocks in two functions would be two different
monitors, and neither would be the lock:

```axle
use std::concurrent::ReentrantLock;

fn main() : i32 {
    let m : ReentrantLock = new ReentrantLock();
    synchronized (m) {              // ✗ E0770 — take `m.lock()` instead
        println("held");
    }
    return 0;
}
```

**Fix:** guard the object the section protects — `synchronized (self.counter)`
— or, for a lock object, take it through its own `lock()` / `unlock()`.

**And a monitor nothing can reach costs nothing.** When the guarded object
cannot leave the frame that allocated it — a plain local, never re-pointed,
whose address never escapes — the compiler proves no thread, task or coroutine
can name it and emits **no lock at all**. Guarding anything shared keeps the
real lock.

## E0787 — `new unzeroed` outside an `unsafe` block

`new unzeroed T[n]` leaves its slots exactly as the allocator returned them, so reading one you never
wrote is reading leftover bytes. The form is a promise that every slot is written before it is read,
and the compiler wants it signed for:

```axle
fn main() : i32 {
    let a : i32[] = new unzeroed i32[4];   // ✗ E0787
    a[0] = 1;
    return a[0] - 1;
}
```

```
✗ E0787 — `new unzeroed` leaves its slots unwritten and is only allowed inside an `unsafe { … }` block
  Help: write `new T[n]` for slots that start zeroed, or wrap the allocation in `unsafe { … }` once every slot is written before it is read.
```

**Fix:** drop the modifier (plain `new T[n]` starts zeroed), or put the allocation in an `unsafe` block.
A buffer of owning elements (`string`, objects with a destructor) is zeroed anyway, because releasing it
visits every slot. See [Memory model — skipping the clearing](../memory/memory.md).

## E0788 — a field moved out of an `own self` receiver whose class has a `drop()`

A method taking `own self` consumes the object. Returning one of its fields takes that storage out of the
object, so the object is not torn down at the end of the method (the buffer would be freed twice
otherwise). When the class declares a `drop()` — or inherits one — that teardown is the place the
`drop()` runs, so the move would silently skip it: a `drop()` that closes a file or a socket would leak it.

```axle
class Handle {
    pub(file) buf : i32[];
    constructor() { self.buf = new i32[2]; }
    drop() { println("closing"); }
    pub fn take(own self) : i32[] {
        return self.buf;   // ✗ E0788
    }
}
```

```
✗ E0788 — `self.buf` is moved out of `self`, and its class's `drop()` would never run
  Help: Returning a field from a method taking `own self` hands that storage on without tearing the object down, so the user-written `drop()` is skipped. Return a value created for the caller instead of the field, give this owner a value of its own, or hold the field as a `Shared<T>`.
```

**Fix:** return a value built for the caller, or hold the field as a `Shared<T>`. A class without a
`drop()` may return a field of a consumed receiver, and an `own self` method that moves nothing out still
runs the `drop()`.

## E0789 — `share` over a `struct` or an `enum`

`share` hands one *object* to several owners. A `struct` or an `enum` bound by value is copied at every
assignment, so there is no object to count references to. A struct allocated with `new` is an object and
shares like a class.

```axle
struct Point { x : i32; y : i32; }

fn main() : i32 {
    let p : Point = Point { x: 1, y: 2 };
    let s = share p;   // ✗ E0789
    return 0;
}
```

```
✗ E0789 — `Point` is a struct or an enum value, which has a single owner and cannot be shared
  Help: Declare it as a `class` to share it: `share` and `Shared<T>` hand one object to several owners, and a `struct` or `enum` value is copied at every assignment instead.
```

**Fix:** declare the type as a `class`. Sharing a scalar, a `string`, a class or a freshly allocated array is
unchanged.

## E0794 — a struct that holds an array, copied without saying so

A struct that holds an array, an object or a `Shared<T>` is never copied in silence: two values would name one
array, and a write through either would show through the other. The line has to say which it means.

```axle
struct Buf { pub data : i32[]; pub len : i32; }

fn main() : i32 {
    let a = Buf { data: [1, 2], len: 2 };
    let b = a;      // ✗ E0794
    return b.len;
}
```

```
✗ E0794 — `Buf` holds an array, an object or a `Shared<T>`, so this line must say what happens to it
  Help: Write `copy <value>` to duplicate it and keep the original readable, or `own <value>` to hand it over and stop using the original.
```

**Fix:** `let b = copy a;` for a second, independent value, or `let b = own a;` to move it. The same error is
raised by a store (`h.buf = a;`), a returned field, a member of a literal and an argument to an `own` parameter.
A struct of plain data is not concerned: `let b = a;` copies it.

## E0795 — `copy` or `own` where it has nothing to say

The two words are for a struct that changes hands. They are refused where nothing does.

```axle
struct Buf { pub data : i32[]; pub len : i32; }

fn total(b : Buf) : i32 { return b.len; }

fn main() : i32 {
    let a = Buf { data: [1, 2], len: 2 };
    return total(copy a);      // ✗ E0795
}
```

```
✗ E0795 — `copy` is written for the parameter `b`, which only reads its argument
  Help: Remove `copy`: the function does not keep the value. Declare the parameter `own` if it should, or write `drop` on the variable after the call to end the value's life.
```

**Fix:** pass `a` as it is. The same code is raised by `mut` or `own` written for a parameter that claims the
other right (or none), by a marker in front of a temporary or outside a call, by `copy` on a value that is not a
struct, and by `own` on a struct's field or an array element — only a variable can be dead afterwards:

```
✗ E0795 — `own` takes a variable or an `own` parameter, not a field or an element
  Help: A field handed on would stay inside a value that still releases it. Write `copy` to duplicate it, or hand over the whole value.
```

## E0796 — a `copy` of a struct with a field that has no copy

`copy` duplicates a struct field by field. A field with no duplicate stops it.

```axle
class Cell {
    pub v : i32;
    constructor(v : i32) { self.v = v; }
}

struct Holder { pub cell : Cell; pub n : i32; }

fn main() : i32 {
    let h = Holder { cell: new Cell(11), n: 1 };
    let g = copy h;      // ✗ E0796
    return g.n - h.n;
}
```

```
✗ E0796 — This struct cannot be copied: its field `cell` is a `Cell*`, which has no duplicate
  Help: A class says how its objects are duplicated by declaring `clone()`. Otherwise build the new value field by field, hand the original over with `own`, or hold the field as a `Shared<T>` so both values can name it.
```

**Fix:** give the class a `pub fn clone(self) : Cell` (or `@derive(Clone)`), and `copy` calls it. A function
value, a `Weak<T>` and a nullable struct have no copy; hand such a struct over with `own`. See [Structs: `copy` and `own`](../memory/structs-copy-and-own.md).

## E0797 — `mut` on a number, a string or an enum

`mut` says the callee writes what the caller passed: its struct, its object,
its array. A number, a `bool`, a `char` or a `string` is handed over as a
value, so nothing the callee does reaches the caller.

```axle
fn grow(mut n : i32) : void {   // ✗ E0797
    n = n + 1;
}
```

```
✗ E0797 — the parameter `n` is declared `mut`, and a `i32` has nothing a callee can write through
  Help: `mut` says the callee writes the caller's struct, object or array. Remove it: the callee reads the `i32`, and copies it into a `var` to change it.
```

**Fix:** remove `mut`. To work on a changing copy, write `var left = n;` at the
top of the body — a parameter itself is never reassigned (E0004). To hand a
new value back, return it.

## E0798 — a call that does not grant what its parameter claims

A parameter declared `mut` writes the caller's value, and one declared `own` takes it. The call site says
the same thing in front of the argument, whenever the argument is a variable, a parameter, a field or an
element the caller still holds.

```axle
struct Point { pub x : i32; pub y : i32; }

fn reset(mut p : Point) : void { p.x = 0; }

fn main() : i32 {
    var p = Point { x: 1, y: 2 };
    reset(p);                    // ✗ E0798
    return p.x;
}
```

```
✗ E0798 — `reset` writes its argument `p`: write `mut` before it at the call site
  Help: The parameter `p` is declared `mut`, so the caller grants it the same way: `reset(mut value)`.
```

**Fix:** write the word in front of the argument: `reset(mut p)`, or `keep(own c)` for an `own` parameter of an
object, an array or a `Trait`. A `Shared<T>` takes no marker: the callee takes a reference of its own. A value built in the argument (`keep(new Cell(1))`) takes no
marker. The reverse mistake — `mut` or `own` written for a parameter that does not claim it — is E0795.

## E0799 — a write into a silent copy

A struct read out of an element, a field or a parameter is a copy. Changing part of that copy leaves the place
as it was, which reads like a change to the place.

```axle
struct Item { tag : i32; }

fn main() : i32 {
    let items : Item[] = new Item[1];
    var it = items[0];
    it.tag = 7;                  // ✗ E0799
    return items[0].tag;
}
```

```
✗ E0799 — `it` is a copy of the place it was read from, and this write changes the copy only
  Help: Say which one you mean: `var it = copy …;` for a copy of your own, or write the place itself
  (`items[i].x = …`) to change it.
```

**Fix:** `var it = copy items[0];` keeps a copy you change; `items[0].tag = 7;` changes the element. Replacing
the whole value (`it = Item { tag: 7 };`) is never refused.
