# Dynamic arrays — `new T[n]` / `drop arr`

**What.** `new T[n]` is the one spelling of a dynamic buffer, a libc-backed block of `count` slots with a `[ capacity | length ]` header.

**Why.** It is the building block under every pure-Axle collection, fully manual and predictable.

**How to read it.** The table gives who releases each shape; the sections follow the life of a buffer.

| Question | Section |
|---|---|
| Frame, arena or heap? | [At a glance](#at-a-glance), [frame](#the-frame-resident-buffer), [arena](#the-arena-resident-buffer) |
| What do the elements owe? | [Element-type safety matrix](#element-type-safety-matrix) |
| Aliasing and reassignment | [Aliasing](#aliasing--let-a--b-on-a-dynamic-array), [reassignment](#reassignment-without-double-free) |

## In the code

| Step | File (under `crates/`) |
|---|---|
| Release plan | `2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/` |
| Index-only test | `2-sema/axle_sema_facts/src/ownership/locals/index_only.rs` (`IndexOnlyLocals`) |
| Frame and arena emission | `3-codegen/axle_codegen_lowering/src/mem/` (`frame_buffer.rs`, `new_array/`) |

## Lowering

It lowers to a
`NewArray` node whose slots are zero before the first write: its `data_init`
stamp is `DataInit::Zeroed` unless `unzeroed_alloc` proved the buffer overwritten
first (a plain-scalar buffer only — see [Skipping the clearing
pass](#skipping-the-clearing-pass)), and the per-element teardown in [the element cleanup walk](element-cleanup-walk.md) can rely
on it for every owning element. The language has no `malloc` expression, in user code or in the stdlib: `malloc` here is only the name of the libc allocator behind the heap tier.

`new T[count]` (`count : i64`, any integer expression) allocates a libc-backed contiguous buffer of
`count` `T` slots. It is the building block under every pure-Axle collection
(SwissTable `HashMap`, `ArrayList`, …) — fully manual, fully predictable, no
auto-promotion.

## At a glance

How a `T[]` buffer is released at scope exit depends on what is known about its
allocator and about its elements:

| Buffer | Allocator known from | Release | Why |
|---|---|---|---|
| Local with a **constant count** whose region (`ARRAY_HEADER_SIZE` + data) fits `STACK_ALLOC_BYTES_MAX`, **never bound again**, **only indexed or measured**, plain **scalar** elements | its initialiser | none — an entry-block slot in the frame | Nothing outside the frame can reach it, so it needs no allocator call and no free. See [The frame-resident buffer](#the-frame-resident-buffer) |
| Local of **any other count** (run-time, or a region past that bound), **never bound again**, **only indexed, measured or lent**, plain **scalar** elements, declared outside every loop or in the body of a loop whose turn rewinds | its initialiser | none — an arena bump the function's or the turn's rewind reclaims | See [The arena-resident buffer](#the-arena-resident-buffer) |
| Local with a **constant count** past that bound and below the huge threshold, **never bound again**, **only indexed or measured**, **POD** elements, not placed in the arena | its initialiser | libc `drop base` | The `malloc` it pairs with is visible to LLVM, which deletes the pair when nothing observes the buffer |
| Local or field `T[]` of any other shape | the buffer's own header, at runtime | `__axle_runtime_huge_free(base, n)` | The slot may hold a libc or an mmap'd huge buffer; the dispatcher `munmap`s the one and `libc::free`s the other |
| Local with a constant count at or above the huge threshold | its initialiser | `__axle_runtime_huge_free(base, total)` | The huge tier is stamped, so the exact size is known |
| Elements that own something (`Shared<U>`, a class with `drop()`, an owned `string`) | — | per-element walk, then the buffer free above | See [Element cleanup walk](element-cleanup-walk.md) |

Whether a bare `drop arr` alone is safe therefore depends on `T`. Which shape
each element gets is classified once by `drop_insertion`'s
`Walker::classify_array_element`; the refcount slot path is codegen's
`alloc::refcount::emit_dec_is_last`. The dispatcher is described in
[`heap.md`](heap.md) §"Free path".

### The constant-count local

A `T[]` initialised by a `new T[k]` whose count is a compile-time constant
below the huge threshold holds exactly the libc buffer its initialiser made.
`drop_insertion` files its buffer plan (`classify_constant_libc_buffer`) and the
release is the libc `free` that pairs with the `malloc`.

The plan is withheld in four cases, each of which keeps the dispatcher:

- the local is **bound again** — the buffer it holds at exit is the last
  binding's, not the initialiser's;
- the local is **named beyond indexing** — a `let` initialiser, an assignment
  source, an argument, a return, a capture or an element's address (`&buf[i]`)
  may hand the storage to a name with a different lifetime, and a libc `free`
  that LLVM can see would turn a read through that name into undefined behaviour
  the opaque dispatcher hides;
- the count is **dynamic** or the total reaches the huge threshold;
- the elements **need a per-slot walk** — that release is a `FreeArray`.

"Never bound again, and only indexed or measured" is one answer for the whole
compiler, `axle_sema_facts::ownership::locals::index_only::IndexOnlyLocals`: the escape
stamp below and the release plan above read it, so the two cannot disagree about
a local.

### The frame-resident buffer

A buffer whose local passes that test **and** whose shape fits a frame slot never
leaves its frame, so it is not allocated at all:

- **Shape.** A literal non-negative count, plain scalar elements (`bool`, `char`,
  the integer and float widths — no `string`, no class, no struct, no pointer),
  and a region of `ARRAY_HEADER_SIZE + count * sizeof(T)` bytes within
  `limits::STACK_ALLOC_BYTES_MAX`. `HirNewArray::frame_region_bytes` answers it.
- **Verdict.** `hir_passes::escape` stamps `HirNewArray::confinement`
  ([`FrameConfinement`](/crates/0-base/axle_hir_core/src/verdict/memory/allocation/confinement.rs))
  `Confined` for such a declaration, in the same mandatory row as the `HeapAlloc`
  escape stamp. Anything it cannot prove stays `Escapes`: the buffer is then the
  heap buffer the rest of this page describes. A body that is not the author's
  synchronous one — a carried generic body, a machine — is left unstamped.
- **One classifier.** `HirNewArray::lives_in_frame` (verdict and shape) is read
  by `decide_new_array`, which `alloc_routing` calls at the allocation site and
  `drop_insertion` calls (through `reclaimed_with_frame`) at the release site. The
  tier is `StackAlloca` and the declaration files **no release** — a `free` of a
  frame slot would hand a stack address to the allocator.
- **Codegen.** `mem::frame_buffer` reserves one entry-block slot of the whole
  region and lays the `[capacity | length]` header down at the **allocation
  site**, then returns the pointer past it. The slot is shared by every iteration
  of an enclosing loop and its header is written again on each; the slot is
  cleared by one `memset` before the header is laid, unless the site is written
  `new unzeroed T[n]` (`DataInit::Unzeroed`), which leaves it uninitialised. The header is laid out for any reader of
  the user pointer, but none reads it: `hir_analyses::len_source` states every
  length of a frame-resident buffer — an index guard and `.length` alike — as the
  constant count. The slot's header is rewritten on every iteration, so a header
  load would be ordered against a store that runs again, and the constant leaves
  no load to order.

An explicit `drop buf` names the local, so such a buffer is never confined: a
hand-freed buffer stays on the heap.

### The arena-resident buffer

A buffer whose local passes the same test but whose shape no frame slot holds —
a count known only at run time, or a region past `STACK_ALLOC_BYTES_MAX` — is
bumped in the arena (`HirNewArray::lives_in_arena`, tier `ArenaBump`), of plain
scalar elements and never grown (`supersedes` unset). It too files **no
release**: a rewind reclaims it, and a `free` of an arena address would hand the
allocator a block it never issued.

The bump runs once per execution of its declaration, so it is confined only
where a rewind closes every run:

| Declared | Reclaimed by | Confined when |
|---|---|---|
| outside every loop | the function's rewind | always |
| in the body of a loop | that loop's rewind, at the end of each turn | the turn keeps its arena storage to itself (`loop_arena_scope::IterationArena`) |
| a `for` init, a block-valued expression under a loop | nothing before the function returns | never |

A loop-body buffer of a loop that cannot rewind keeps the heap and its release
at every turn's end. The escape pass decides this before `drop_insertion` runs,
through the same engine and descent `loop_arena_scope` stamps the rewind with;
[`arena.md`](arena.md#scratch-buffers--new-tn-in-the-arena) has the two
readings and why the early one implies the late one.

Codegen (`mem/new_array/arena.rs`) bumps the heap path's byte size, overflow
check included, aligned to `ARENA_ALIGN`, clears it when the site asked for
zeros (arena bytes are recycled, not fresh), and lays the same
`[capacity | length]` header, so every reader of the user pointer sees the
heap's coordinates.

## The header word is not invariant

The `[capacity | length]` word is written after the allocator hands the block back, and again by a grow. The length load therefore states `!range` (a count is never negative) and **never** `!invariant.load`: that metadata promises the word is unchanged at every point where it is dereferenceable, which a block is from the allocator's return, before the header is laid.

LLVM acted on the promise by answering the first length read from a zeroing allocation's zero and deleting the header stores, so a buffer grown from such a header was copied with length 0. The sema-side proofs that reuse a length (`bounds_dom`, `len_source`) rest on the place being unrewritten between two reads, not on any metadata.

Detail: [`../../codegen/optimization/metadata.md`](../../codegen/optimization/metadata.md).

## Surface syntax

```axle
let buf : i64[]    = new i64[16];     // contiguous 16 × i64 slot
let ks  : string[] = new string[64];  // 64 × i64 string handle
buf[0] = 42;
buf[1] = buf[0] * 2;
drop buf;                                // explicit, or auto at scope exit
```

`drop arr` is also inserted automatically by
[`hir_passes::drop_insertion`](/crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion)
at scope exit for any local typed `HirType::Array { size: Dynamic, .. }`.

Static-size arrays (`i32[5]`) skip the auto-free: they live on the stack, and
freeing a stack address corrupts the allocator.

## Element-type safety matrix

A hand `drop arr` takes the row's **scope-exit** release (a local operand reaches
the very statement the scope exit would have emitted). A hand `drop arr[i]`
releases the one element and empties its slot, so the walk in [Element cleanup walk](element-cleanup-walk.md) still visits
the siblings and skips it; see [`../runtime/explicit-drop.md`](../runtime/explicit-drop.md).

| `T` in `new T[n]` | `arr[i] = x` | `drop arr` | Notes |
|---|---|---|---|
| `i8` / `i16` / `i32` / `i64` / `bool` / `char` | safe | safe | POD bytes, no inner ownership |
| `f32` / `f64` | safe | safe | POD bytes |
| a struct of plain data | safe | safe | The slot is the value; nothing to release |
| a struct whose fields hold storage, in a buffer this scope alone owns the elements of | the value is written over the slot; what the slot held is released first when the buffer passes `element_reclaim`, and left allocated otherwise | walk runs the struct's destructor on each slot's **address** before `libc::free(arr)`; an unwritten slot is a struct of null handles and releases nothing | `HirStmtKind::FreeArray { element_cleanup: ValueDtor(struct) }`; the stored value must be a literal over fresh storage or a call that hands its result over ([`../ownership/aggregates.md`](../ownership/aggregates.md#an-array-of-structs)) |
| a struct whose fields hold storage, in any other buffer | safe | safe **against a double free**, and it leaks the elements' storage | The buffer is not proven the elements' only route |
| `string` — a local `string[]` this scope allocated and fills with fresh payloads | safe | walk `axle_string_free`s each non-null slot before `libc::free(arr)` | Upgraded by `string_array_release` when the four conditions below hold; `HirStmtKind::FreeArray { element_cleanup: FreeString }` |
| `string` — any other plain user `string[]` | safe | safe **against a double free**, and it leaks the payloads | The array is *borrowed*: its slots may hold literals, borrows, or payloads a container owns, so no per-slot cleanup |
| `string` — a collection's stamped backing `string[]` | safe | walk `axle_string_free`s each non-null slot before `libc::free(arr)` | `HirStmtKind::FreeArray { element_cleanup: ArrayElementCleanup::FreeString }`; owned elements freed once, no leak |
| `Shared<MyClass>` (`HeapShared<T>`) | `RefcountInc(new)` on every store (co-own); a displaced live referent is decremented at the store once the buffer is proven **written-only** (`element_reclaim`), and conservatively leaked otherwise | walk decrements each non-null slot; on the last-strong drop it runs U's destructor (when U has one registered) then `axle_shared_free(slot)`, before `libc::free(arr)` | `HirStmtKind::FreeArray { element_cleanup: ArrayElementCleanup::RefcountDec(class) }`; no leak at teardown |
| `User<MyClass>` (`new`-allocated, not `shared`) with a `drop()`, in a buffer this scope alone owns the objects of | copy of the incoming handle; a displaced slot is released at the store once the buffer is proven **written-only** (`element_reclaim`), and conservatively leaked otherwise | walk calls `<class>::__dtor(slot)` + `libc::free(slot)` per non-null slot before `libc::free(arr)` | `HirStmtKind::FreeArray { element_cleanup: ArrayElementCleanup::DtorThenFree(class) }`; no leak at teardown |
| `User<MyClass>` with **no** `drop()`, in a buffer this scope alone owns the objects of | copy of the incoming handle; a displaced slot is released at the store once the buffer is proven **written-only** (`element_reclaim`), and conservatively leaked otherwise | walk calls `libc::free(slot)` per non-null slot before `libc::free(arr)` — the object is a heap allocation, the destructor merely absent | `HirStmtKind::FreeArray { element_cleanup: ArrayElementCleanup::DtorThenFree(class) }`; codegen skips the absent destructor. A struct or enum element is stored inline and is **not** this row |
| `User<MyClass>` with a `drop()`, in any other buffer | safe | safe **against a double free**, and it leaks the objects | The buffer is not proven the objects' only route, so no per-slot cleanup — see [Element cleanup walk](element-cleanup-walk.md) |
| `Trait` (`User<trait>`), in a buffer this scope alone owns the objects of | copy of the incoming handle; a displaced slot is released at the store once the buffer is proven **written-only** (`element_reclaim`) | walk dispatches on each non-null slot's `__type_id`: the declarer's destructor (when it has one) then `libc::free(slot)` | `HirStmtKind::FreeArray { element_cleanup: ArrayElementCleanup::TraitObject(trait) }`; a `Trait[]` **field** is walked by the class's synthesized destructor, and a generic container's move-in store is stamped `Consumes` |
| `Trait` in any other buffer | safe | safe **against a double free**, and it leaks the objects | No proof the slots are the objects' only route |
| `U[]` (a `T[][]`) whose `U` owes no slot walk, in a local buffer this scope alone owns the inner buffers of | copy of the incoming pointer; a displaced inner buffer is released at the store once the buffer is proven **written-only** (`element_reclaim`), and conservatively leaked otherwise | walk releases each non-null slot through the tier dispatcher (`ptr - ARRAY_HEADER_SIZE`) before `libc::free(arr)`; a slot a hand `drop arr[i]` emptied is skipped | `HirStmtKind::FreeArray { element_cleanup: ArrayElementCleanup::FreeBuffer }`; every store a fresh `new U[n]` (or a clean temp, or a call that hands its buffer over), every other use a scalar read or write through a slot (`arr[i][j]`, `arr[i].length`) |
| `U[]` (a `T[][]`) in any other buffer — a re-bound or aliased name, a slot handed on, a class field, an enum payload, or a `Shared<V>[][]` | safe | safe **against a double free**, and it leaks the inner buffers | The inner buffers stay the author's to free with `drop arr[i]`. A field or payload proof speaks for objects only (`ElementOwnership::buffers` stays `Borrowed`): a `drop()` may free its rows by hand |
| `Future<U>`, in a local buffer nothing else can await the tasks of | copy of the handle; the displaced task is given up at the store once the buffer is proven **written-only** (`element_reclaim`) | walk gives up the task of each slot before `libc::free(arr)`; one already awaited is skipped by the runtime | `HirStmtKind::FreeArray { element_cleanup: ArrayElementCleanup::CancelTask }` |
| `Future<U>` in any other buffer | safe | safe, and the result of a task nobody awaits leaks | Somebody else may still await it |
| Pointer / `ptr<T>` / opaque handles | safe | safe | The array owns the handle bytes, not what they point at |

### How a `string[]` owns its payloads

A `string` value is a single pointer to a length-prefixed, NUL-terminated UTF-8
payload: the `i64` byte length lives at `ptr - 8` (see
[`../../codegen/types/type-mapping.md`](../../codegen/types/type-mapping.md)
§"String representation"), and there is no per-value refcount. A `string[]`
slot stores only that pointer — the array owns the handle bytes, not the
payload.

Whether the array *also* owns the payloads is a sema stamp:

| Array | Ownership | Consequence at `free` |
|---|---|---|
| **Plain user `string[]`** (a local, a non-generic field) | *borrowed* — elements may be literals, borrows, or aliased into another owner | Releases the buffer and never the strings; storing one pointer in two such arrays and freeing both does **not** double-free |
| **Collection's backing `string[]`** (`HashMap<string, _>.keys`, `HashMap<_, string>.values`, `ArrayList<string>.data`, `HashSet<string>.keys`) | *owned* — each element is moved in and belongs to the instance | The synthesised destructor frees each live slot via `axle_string_free` (see the `FreeString` leaf below) |

The distinction for a collection is a per-instance stamp,
`HirProgram::owned_string_array_fields`, posted at generic instantiation for a
monomorphised `T[] → string[]` field: `hir_builder::stdlib_class::instantiate`
sets it and `synth_destructors` reads it.

#### Which way *borrowed* runs

*Borrowed* runs both ways:

- it protects against a double free;
- it **leaks** whenever the elements were heap strings nobody else owned.

That leak is why a third case sits between the two: a local `string[]` **this
scope allocated and filled with fresh payloads** does walk its slots.
`hir_passes::string_array_release` upgrades its release when
four things hold:

1. the buffer came from a `new string[n]` or an array literal here, whose elements count
   as stores — never an alias (a
   container's rehash binds `let oldKeys = self.keys` and moves the payloads
   on);
2. every store is a fresh producer or a literal *whose own value is discarded*;
3. the array itself is never handed to a callee;
4. no element read reaches a retaining position. A name bound to one is judged by
   each of its uses, which is how a rehash hands its elements on.

| Use of `arr[i]`, or of a name bound to it | The array |
|---|---|
| `f(arr[i])`, the parameter proven not to keep it | still owns it |
| `"x" + arr[i]`, `"${arr[i]}"` | still owns it: the bytes are copied |
| `arr[i] == s`, `match arr[i] { "a" => … }` | still owns it: compared and dropped |
| `return arr[i]`, `obj.f = arr[i]`, `other[j] = arr[i]` | frees its buffer alone |

Anything unproven keeps the bare free, so the failure direction stays "leaks"
rather than "double-frees".

#### The store qualifier

The qualifier on the store is the one that is easy to miss. An assignment is an
expression, and its value is the pointer it just parked in the slot. Written as
a block's tail —

```axle
fn f() : string { let pool = new string[4]; pool[0] = n.toString() }
```

— that pointer is also the caller's, and the per-slot walk frees it out from
under them. Only a store in *statement* position, whose value goes nowhere,
clears condition 2.

#### Cost and soundness of the walk

- **The leak it prevents.** The per-slot walk is what keeps a local `string[]`
  from leaking when the scope abandons it: freed bare, the buffer goes and
  every element's string survives. The leak is proportional to the element
  count, so it grows with both the number of strings produced and the number of
  visits — at `-O0`, where the abandoned allocation is still made; `-O3`
  deletes the dead allocation and the question does not arise.
- **Literals are safe.** `axle_string_free` no-ops on the static length-tag at
  `ptr - 8` (`axle_runtime::marshal`), so freeing a stored literal key is a
  no-op, not a crash.
- **Rehash stays sound because it is a *move*.** `__rehashInto` copies each
  key/value slot old → new (an `Index`-valued store, never re-owned) and the old
  buffer is freed **bare** — a `DropArray` / `FreeArray(None)` with no per-slot
  walk. Each payload therefore lives in exactly one buffer, and only the
  current `self.keys` / `self.values` / `self.data` buffer frees its slots at
  collection drop.

## Skipping the clearing pass

A `new T[n]` is `DataInit::Zeroed` by default: the header records
`length = count`, so every later reader — the bounds guard, the element walk,
the program itself — may assume a slot nobody wrote reads `0` or null. How the
zeros are paid for depends on the tier `alloc_routing` stamped:

| Tier | Zeroed (default) | Uninitialised (proved) |
|---|---|---|
| libc heap | `malloc` + `memset` | `malloc` |
| frame slot | `alloca` + `memset` | `alloca` |
| huge (constant total over the huge threshold) | `HugeZeroed`: the kernel's fresh pages are the zeros, no `memset` touches them | `HugeUnzeroed` |
| shared | `axle_shared_alloc` + `memset` | `axle_shared_alloc` |

`DataInit` is orthogonal to the tier, and the two meet in exactly one place: the
huge tier picks its allocator from the stamp (`decide_new_array`), and codegen
clears the buffer itself only when the stamped tier does not
(`HirAllocStrategy::zeroes_on_allocation`).

`unzeroed_alloc` relaxes the stamp, and only on a proof. The shape it accepts is a
declaration followed by the loop that fills it:

```axle
let squares = new i64[n];
for (i of 0..n) { squares[i] = i * i; }   // every slot written, none read first
```

- the loop's range is the buffer's own count: a literal, or a local or parameter
  that nothing between the allocation and the loop writes (`0..n`, not `0..=n-1`),
  and whose address the function never takes: a store through a pointer to `n`
  changes the count where no statement names it;
- the store is at the top level of the body, once per index, over a right-hand
  side that cannot leave the iteration and does not read the buffer: its calls
  are all direct calls to functions that declare no exception (a callee that raises would leave the tail of the buffer raw for a
  `catch`);
- nothing between the declaration and the loop mentions the buffer or can leave
  the block;
- the element is a plain scalar. An owning element keeps its zeros whatever the
  loop does: storing a string into a slot nobody wrote would release a garbage
  previous occupant.

What the proof does not reach stays zeroed: a collection that allocates more
capacity than it fills (`ArrayList`, `HashMap`, `StringBuilder`), because the
loop bound is the length and the buffer holds the capacity.

## Bounds safety

Index bounds enforcement is split by array kind:

| Array kind | Header | Bounds check |
|---|---|---|
| **Static `T[N]`** (e.g. `i32[5]`) | None (stack) | Sema-stamped `BoundsCheckPolicy`. If range proves `0 ≤ idx < N`, stamp `Elided` and emit a bare GEP. Else `Checked`: codegen emits `icmp uge idx, N` trapping through `axle_panic_oob` (`axle_common::abi::symbol::PANIC_OOB`) |
| **`new T[N]` / dynamic `T[]`** | 16-byte `[ capacity \| length ]` at `ptr - ARRAY_HEADER_SIZE` (the user pointer is past it) | Constant `N`: guard against that `N` (LLVM SCEV can drop it in loops). Dynamic or variable length: load at `ptr - 8` and trap on `idx ≥ len`. **Which is used is stamped**, not re-derived: `hir_analyses::len_source` folds it into `HirLenSource` |
| **SIMD `i8x16::load`** | — | Intentionally `Elided` (no guard) |

The guard logic lives in:

- `axle_codegen_lowering::mem::index` — static arrays;
- `axle_codegen_lowering::mem::index::gep` — dynamic length source;
- the free path, which reads `ptr - ARRAY_HEADER_SIZE` to recover the libc base
  (user code points past the header).

A buffer whose elements own something is released by a per-element walk before its free. The walk is in [Element cleanup walk](element-cleanup-walk.md).

## Refcount on element assignment

`arr[i] = x` for a `Shared<U>` element is **co-ownership**:

- **On assignment:** `hir_passes::refcount_balance` prepends `RefcountInc(x)`
  before the store.
- **At scope exit:** the container's per-element `FreeArray { RefcountDec }`
  walk decrements.
- **Net:** N stores of one `Shared` raise the count by N; the N slot decs plus
  the source's own scope-exit dec bring it to zero exactly once (shared
  ownership).

The OLD slot referent is dec'd when overwritten only under the element-store
proof (see [Element store reclaim](element-cleanup-walk.md#element-store-reclaim-user-code)):

- an owning buffer is zeroed at allocation (`DataInit::Zeroed`), so fresh slots are null;
- a buffer whose slots are written, never read, takes a `ReclaimSlot` with
  `RefcountDec` / `WeakDec` before each store, so the prior referent is released;
- any other buffer conservatively **leaks** the prior referent (memory-safe,
  never a double-free);
- collection mutators are different: `instantiate::element_reclaim::insert_reclaim_and_mark_moves`
  inserts `ReclaimSlot` **before** the store to drop the displaced element.

## Aliasing — `let a = b` on a dynamic array

`hir_passes::drop_insertion` resolves the init expression of every `let` through
the shared `OriginMap`. When the resolved origin matches an already-tracked
binding, the new binding is registered as an alias and does not receive its own
cleanup; a single `libc::free(arr)` fires at scope exit, regardless of how many
local names refer to the buffer.

```axle
let buf : i64[] = new i64[16]
let alias : i64[] = buf
// Single `Free(...)` emitted at scope exit, attributed to the
// origin of `new i64[16]`. `buf` and `alias` are sibling views.
```

## Reassignment without double-free

The alias collapse above keys on the `let` initialiser; a later **reassignment**
`a = c` between two owned-array locals needs a separate guard. Without it, both
`a` and `c` stay registered for a scope-exit `free`, but after the store they
hold the *same* buffer — `a`'s free releases `c`'s buffer, then `c`'s free
releases it again (double-free).

Both are the same fact, and `drop_insertion` states it once. Every single-owner release is filed against the **backing** — the storage — rather than against the binding that names it, in the kernel's `ownership::ReleaseLedger`.

A `let b = a` and a `let b = obj.buf` projection each merge two names onto one backing, and the second filing is refused rather than created, so the buffer is freed exactly once however many names reach it.

### A declaration merges; a reassignment moves one name

`let b = a` and `a = c` look alike and are opposites, and the ledger has an
operation for each:

| Operation | Source form | Effect |
|---|---|---|
| `alias` | the declaration `let b = a` | Really does make one storage out of two names |
| `repoint` | the reassignment `a = c` | `a` reaches `c`'s storage from here on; every other name that reached `a`'s previous backing **keeps reaching it** — `b` still holds the old buffer's address in machine terms |

`defuse_realiased_assigns` calls `repoint`, at a top-level store and at one
nested inside a larger expression alike, and at a store parked in a block's
*result* (`if (cond) { a = c; }` is that shape, and it is the only way such a
store is ever seen).

The release does not travel with the name. Three outcomes, each read off the
ledger's report rather than recognised by the walker:

- the moved name held the old backing's release and another name still reaches
  it — the release passes to that name (`Repointed::successor`) and is
  registered in **its declaring block**, which is where it is owed and nowhere
  else. A block that has already closed declines, and the buffer leaks;
- nothing reaches the old backing any more (`Repointed::abandoned`) — no name
  can emit its release, and the buffer leaks unless `local_reclaim` proves the
  overwrite safe to reclaim before the store. The same shape as `a = new T[n]`
  overwriting a live pointer;
- the name was rebound to storage it already reached — a machine no-op, and the
  ledger is left exactly as it was.

A store whose value is not a name (`a = mk();`) moves `a` only when a statement
of `a`'s own block runs it and a second name still reaches the old value: that
name files the old release, and `a` files its new value as a declaration would
(`reclaim/alias_handoff.rs`).

Two refusals keep the successor from becoming a second release:

- **The reclaim before the store stands down when the release was handed on.**
  The buffer has a releaser, and the name holding it reads the buffer below the
  store, so reclaiming would be a use-after-free before it is a double free.
- **A release the author writes by hand follows the *name*.** A `drop a`, a
  move into a callee, an `own ↔ Shared` transition — `drop a` releases whatever
  `a` holds when it runs, which after the store is the storage it just joined.
  That one is keyed per name and not per backing, because `let b = a` puts two
  names on one storage and the ledger's own withholding cannot say which
  of them the author wrote the free against.

The ledger is also where "released elsewhere" lives: a buffer moved into a
callee, freed by hand, or consumed by an `own ↔ Shared` transition is
**withheld** before the walk starts, so the claim a declaration files comes back
refused whichever order the two facts were discovered in.

A buffer a parameter names belongs to the caller unless the parameter is `own`. See [Who releases a buffer a parameter names](parameter-buffer-release.md).

## Owned `T[]` *fields* — synthesised destructor

`drop_insertion` frees dynamic-array **locals**, never a class's own fields. A
class that stores `T[]` (or `Shared<U>`) fields and declares no explicit
`drop()` would therefore leak those buffers when an instance is destroyed.
`hir_passes::synth_destructors` closes that gap: for every such class it appends a
`Destructor`-kind `HirFunction` whose body frees each owned field, in reverse
declaration order.

| Field | Release emitted |
|---|---|
| `T[]` | `HirStmtKind::FreeArray { ptr: self.field, element_cleanup }` — the same element classification as the local-cleanup walk |
| `Shared<U>` | `RefcountDec` |
| single-object `HeapOwned<U>` | null-guarded `DropOwnedObject { nullable: true }`: `<U>::__dtor` then `free` when `U` has a dtor, else a bare null-safe `Free` |
| `Weak<U>` | `WeakDec` |

How the synthesised destructor is built and called:

- The receiver crosses the ABI as a pointer (typed
  `HirType::heap_owned_class`), like every method, so the StackDtor /
  refcount-drop call sites can pass the object pointer.
- **Multi-level inheritance** is handled by chaining: each dtor releases its
  class's own flattened-layout fields, then tail-invokes the nearest ancestor
  dtor (`StackDtor`, dtor-only). A POD subclass of a dtor-bearing base still
  gets a chain-only dtor.
- A class with an **explicit destructor** keeps its user body — the registry
  allows one dtor per class, and the explicit body owns its own field cleanup —
  with the base-chain statement appended as its tail.
- The pass runs after the naming table is frozen: the appended function takes a
  fresh `FunctionId`, shifting no existing id.
- A generic template (`type_params` non-empty) is skipped — only its
  monomorphised instantiations get dtors.

**Stdlib handle classes** (whose `new` returns an opaque FFI handle, so a
synthesised dtor would never be invoked from user code) remain the one genuine
gap — see `.claude/roadmap/README.md`.

A `T[N]` constructor or literal written into a dynamic slot takes its header there. See [Inline arrays stored into a slot](inline-array-stores.md).

## Why not the arena for every buffer?

Dynamic arrays from `new T[n]` are often long-lived — collection backing
buffers that survive across many function calls. A rewind would free such a
buffer the moment the frame that bumped it returns, so only a buffer the frame
alone reaches is bumped ([The arena-resident buffer](#the-arena-resident-buffer));
every other one keeps the heap and its release.

A `Shared<T[]>` (refcounted array wrapper) alternative is rejected because it
doubles the allocation count (header for the array + header for each refcounted
element) and makes the dec-path recursive.

Plain `new T[n]` + explicit / auto `drop arr` is the simplest contract that
maps cleanly to libc and lets the collection author own the memory lifecycle
explicitly.

## See also

- [`heap.md`](heap.md) — owned `new T(...)` allocations (single-object cousin)
- [`element-cleanup-walk.md`](element-cleanup-walk.md) — the per-element release a buffer of owning elements runs before its free
- [`parameter-buffer-release.md`](parameter-buffer-release.md) — who releases a buffer a parameter names
- [`inline-array-stores.md`](inline-array-stores.md) — the buffer an inline constructor gets when stored into a slot
- [`shared-refcount.md`](shared-refcount.md) — what `Shared<T>` is and the refcount header the per-element walk decrements
- [`../runtime/destructors.md`](../runtime/destructors.md) — destructor invocation contract used by the `DtorThenFree` array-element walk
