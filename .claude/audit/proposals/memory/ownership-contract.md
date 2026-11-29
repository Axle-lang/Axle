# The target memory contract — ownership, sharing, release, tier

> Last review: 2026-11-29

> **Status: partly delivered, under other spellings.** Extracted on 2026-11-07 from `reviews/axle-api-incoherences-2026-11.md` (§8–§9), where it stood in for the "target". The allocation, sharing and manual release sub-sections, having become documentation, have been removed: the behaviour is in `docs/src/memory/shared.md` and `.claude/docs/memory/ownership/transitions.md`.
>
> **Still open**: the `own x` marker at the call site (decided removed, `§484`), `own` on a `Shared<T>` parameter (should be an error, `§484`), `new T[n](v)` with filling, `drop a;` on a buffer of owning elements (`§484`), `new stack|arena|heap T(…)` (M-13 of the long review) and the `arena { … }` block, below.

## 8. The target memory contract: share, own, malloc, free

Four questions, four answers. The rest of the surface must bend to them.

| Question | Verb | Consumes? |
|---|---|---|
| allocate an owned value | `new T(…)` / `new T[n]` | — |
| pass ownership | `own p : T` (callee); `own x` at the site (optional) | yes, the source binding |
| share | `share x` | yes, the source value |
| take back the unique | `unshare s` | yes, the handle |
| release now | `drop x` | yes, the binding |
| release at block exit | `defer` | at run time |
| `malloc` / `free` | **absent from the surface** | — |

### 8.2 Ownership — `own` is a parameter contract, not an operator

```axle
fn read(p : Point) : i32        { … }   // borrow (default)
fn update(mut p : Point)        { … }   // mutable borrow, write visible
fn consume(own p : Point)       { … }   // takes ownership
class C { fn close(own self) { … } }    // consumes the receiver

let p = new Point(1, 2);
consume(p);              // moves p; any later read is E0501
consume(own p);          // ✓ verified site marker (same call, explicit)
read(own p);             // ✗ E0xxx: `read` does not take ownership
```

`own(x)` **does not exist**: an owned value is already owned, and forcing a
`Shared` to become owned again can fail — that is `unshare`, not a
cast.

**On return, no `own`**: a return is already owned by the caller.

```axle
fn make() : Cache        { return new Cache(); }   // the caller owns
fn makeShared() : Shared<Cache> { … }              // the caller co-owns

fn takeBuf(own self) : i32[] { return self.buf; }  // moving a field out = consuming the receiver
```

A `fn f() : own T` would be at best a no-op, at worst a lie: it
would suggest a distinction that the type does not make.

#### How `arena { }` is wired

```axle
arena {
    let tmp = new arena Buffer(4096);
    process(tmp);
}   // finalizers in reverse order, then reset to the mark
```

- **Entry**: `axle_arena_mark()` returns a mark slot (a stack of marks per
  thread, already used by the function arena).
- **Exit**: on fall-through, `return`, `throw`, `break` or `continue`, the
  finalizers registered in the region run in reverse order, then
  `axle_arena_reset_to_mark(mark)`.
- **Nesting**: each block pushes its mark; a `return` crosses all the open
  blocks, and the marks are popped LIFO.
- **Placement**: `new arena T(…)` is placed in the region; `new heap` and
  `share` leave it and are not released by the reset. An arena value cannot
  escape the block — the same rule as the function arena, with a
  diagnostic if it is pinned `new arena`.
- **Cost**: one mark + one reset per block (both calls already exist); the
  compiler omits them if the block allocates nothing in the arena.

**Foreign memory is not owned**: it is not released with a word of the
language; one calls the allocator that produced it, inside `unsafe`.

```axle
@link(symbol = "free")
extern "C" fn c_free(p : ptr<i8>) : void;

unsafe { c_free(p); }     // an explicit foreign call, not a `free` keyword
```

### 8.5 All together

```axle
class Buffer {
    data : i32[];
    owner : Shared<Registry>;

    constructor(n : i32, owner : Shared<Registry>) {
        self.data = new i32[n];
        self.owner = owner;
    }

    drop() { … }                     // owned fields are released by the synthesised teardown

    pub fn fill(mut self, v : i32) : void {
        for (i of 0..self.data.length) { self.data[i] = v; }
    }
}

fn consume(own b : Buffer) : void { … }
fn inspect(b : Buffer) : i32 { return b.data.length; }

fn main() : i32 {
    let reg = share new Registry();

    let b = new Buffer(1024, reg);   // `reg` co-owned in the field
    b.fill(7);                        // mut self, on a `let`: the signature carries the permission
    inspect(b);                       // borrow

    let s = share b;                  // own → Shared, consumes `b`
    let u = unshare s;                  // unique → Buffer, else null and `s` released
    if (u != null) {
        drop u;                       // releases now, destructor included
    }

    let a = share new i32[4096];      // Shared<i32[]>, elements without resources
    // `a` is released at scope exit; `unshare a` to take the array back.
    return 0;
}
```

### 8.6 The rules, in six lines

```axle
new T(…)       // allocates an owned value; the tier is inferred
new T[n]       // allocates an owned buffer
own p : T      // the callee becomes the owner; `own x` at the site is a verified marker
share x        // own → Shared; `share new T(…)` allocates directly shared
unshare s      // Shared → own | null; consumes the handle in both cases
drop x         // releases now, destructor included; `free` and `malloc` no longer exist
```

The consistency criterion: **no verb hides an allocation, a copy or a
release**. `share new T(…)` is the only fusion (one allocation, zero
copy), and it is visible in the code.

---

## 9. The target surface, in one file

The coherent contract fits in this program. It is not yet compilable Axle —
it is the target to validate before writing code.

```axle
// ── ownership ────────────────────────────────────────────────
fn read(p : Point) -> i32                // read, the caller keeps
fn shift(mut p : Point) -> void          // write visible at the caller
fn take(own p : Point) -> void           // the caller loses it
fn keep(c : Shared<Cache>)               // counted handle, co-owned

// ── sharing ──────────────────────────────────────────────────
let p = share new Cell(42)               // one shared allocation
let q = share owned                      // own → Shared
let u = unshare s                          // Shared → own | null, consumes s
let w = downgrade s
let b = upgrade w
let a = share new i32[4096]              // shared array

// ── tier and destruction ────────────────────────────────────
let x = new Point(3, 4)                 // inference
let y = new heap Point(3, 4)            // forced, verified
let z = new stack Point(3, 4)           // error if it escapes
let buf = new i32[4096]                 // owned buffer (no more malloc)
arena { … }
drop buf                                // destructor, then release
// free/malloc are no longer user words

// ── equality and absence ───────────────────────────────────
if (a == b) { … }                       // structural, same type
if (a is b) { … }                       // identity
let v = xs.get(10)                      // T | null
let r = read(p)                         // T ! IOException
panic("bug")                            // Never

// ── flow ─────────────────────────────────────────────────────
let level = if (lum > 0.5) { 7 } else { 3 }
outer: for (r of rows) { for (c of r.cells) { if (…) { break outer; } } }
for (c of s) { … }                      // char
for (i of r) { … }                      // named range

// ── declaration ──────────────────────────────────────────────
enum Level(i8) : Area { Low, High }
type UserId = i64                       // transparent alias
newtype OrderId = i64                   // nominal type
const PAGE : i32 = 2 * 8
```

The criterion of success: each line above must be explained to a developer coming from TypeScript **without opening the documentation**, and must produce the same behaviour whatever the rest of the project.
