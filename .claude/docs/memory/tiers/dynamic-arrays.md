# Dynamic arrays — `new T[n]` / `drop arr`

`new T[n]` is the one spelling of a dynamic buffer. It lowers to a
`NewArray` node whose slots are zero before the first write: its `data_init`
stamp is `DataInit::Zeroed` unless `unzeroed_alloc` proved the buffer overwritten
first (a plain-scalar buffer only — see [Skipping the clearing
pass](#skipping-the-clearing-pass)), and the per-element teardown below can rely
on it for every owning element. The expression `new T[n]` does not exist — not in user code, not in the stdlib —
and `malloc` is the name of the libc allocator behind the heap tier, nothing more.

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
| Elements that own something (`Shared<U>`, a class with `drop()`, an owned `string`) | — | per-element walk, then the buffer free above | See [Element cleanup walk](#element-cleanup-walk) |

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
  the opaque dispatcher used to hide;
- the count is **dynamic** or the total reaches the huge threshold;
- the elements **need a per-slot walk** — that release is a `FreeArray`.

"Never bound again, and only indexed or measured" is one answer for the whole
compiler, `axle_hir_facts::ownership::index_only::IndexOnlyLocals`: the escape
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
  ([`FrameConfinement`](../../../../crates/0-base/axle_hir/src/verdict/confinement.rs))
  `Confined` for such a declaration, in the same mandatory row as the `HeapAlloc`
  escape stamp. Anything it cannot prove stays `Escapes`: the buffer is then the
  heap buffer the rest of this page describes. A body that is not the author's
  synchronous one — a carried generic body, an `async` function, a declaration
  inside an `async` block — is left unstamped.
- **One classifier.** `HirNewArray::lives_in_frame` (verdict and shape) is read
  by `decide_new_array`, which `alloc_routing` calls at the allocation site and
  `drop_insertion` calls (through `reclaimed_with_frame`) at the release site. The
  tier is `StackAlloca` and the declaration files **no release** — a `free` of a
  frame slot would hand a stack address to the allocator.
- **Codegen.** `mem::frame_buffer` reserves one entry-block slot of the whole
  region and lays the `[capacity | length]` header down at the **allocation
  site**, then returns the pointer past it. The slot is shared by every iteration
  of an enclosing loop and its header is written again on each; the contents are
  uninitialised, as a `malloc`'s are, unless the site is a `new T[n]`, whose
  slot is cleared by one `memset` before the header is laid. The header is laid out for any reader of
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

The `[capacity | length]` word is written after the allocator hands the block
back, and again by a grow. The length load therefore states `!range` (a count is
never negative) and **never** `!invariant.load`: that metadata promises the word
is unchanged at every point where it is dereferenceable, which a block is from
the allocator's return, before the header is laid. LLVM acted on the promise by
answering the first length read from a zeroing allocation's zero and deleting the
header stores, so a buffer grown from such a header was copied with length 0. The
sema-side proofs that reuse a length (`bounds_dom`, `len_source`) rest on the
place being unrewritten between two reads, not on any metadata. Detail:
[`../../codegen/optimization/metadata.md`](../../codegen/optimization/metadata.md).

## Surface syntax

```axle
let buf : i64[]    = new i64[16];     // contiguous 16 × i64 slot
let ks  : string[] = new string[64];  // 64 × i64 string handle
buf[0] = 42;
buf[1] = buf[0] * 2;
drop buf;                                // explicit, or auto at scope exit
```

`drop arr` is also inserted automatically by
[`hir_passes::drop_insertion`](../../../../crates/2-sema/axle_sema/src/hir_passes/memory/drop_insertion)
at scope exit for any local typed `HirType::Array { size: Dynamic, .. }`.

Static-size arrays (`i32[5]`) skip the auto-free: they live on the stack, and
freeing a stack address corrupts the allocator.

## Element-type safety matrix

A hand `drop arr` takes the row's **scope-exit** release (a local operand reaches
the very statement the scope exit would have emitted). A hand `drop arr[i]`
releases the one element and empties its slot, so the walk below still visits
the siblings and skips it; see [`../runtime/explicit-drop.md`](../runtime/explicit-drop.md).

| `T` in `new T[n]` | `arr[i] = x` | `drop arr` | Notes |
|---|---|---|---|
| `i8` / `i16` / `i32` / `i64` / `bool` / `char` | safe | safe | POD bytes, no inner ownership |
| `f32` / `f64` | safe | safe | POD bytes |
| a struct of plain data | safe | safe | The slot is the value; nothing to release |
| a struct whose fields hold storage, in a buffer this scope alone owns the elements of | the value is written over the slot; what the slot held is released first when the buffer passes `element_reclaim`, and left allocated otherwise | walk runs the struct's destructor on each slot's **address** before `libc::free(arr)`; an unwritten slot is a struct of null handles and releases nothing | `HirStmtKind::FreeArray { element_cleanup: ValueDtor(struct) }`; the stored value must be a literal over fresh storage or a call that hands its result over ([`../ownership/aggregates.md`](../ownership/aggregates.md#an-array-of-structs)) |
| a struct whose fields hold storage, in any other buffer | safe | safe **against a double free**, and it leaks the elements' storage | The buffer is not proven the elements' only route |
| `string` — a local `string[]` this scope allocated and fills with fresh payloads | safe | walk `axle_string_free`s each non-null slot before `libc::free(arr)` | Upgraded by `ffi_string_ownership::array_elems` when the four conditions below hold; `HirStmtKind::FreeArray { element_cleanup: FreeString }` |
| `string` — any other plain user `string[]` | safe | safe **against a double free**, and it leaks the payloads | The array is *borrowed*: its slots may hold literals, borrows, or payloads a container owns, so no per-slot cleanup |
| `string` — a collection's stamped backing `string[]` | safe | walk `axle_string_free`s each non-null slot before `libc::free(arr)` | `HirStmtKind::FreeArray { element_cleanup: ArrayElementCleanup::FreeString }`; owned elements freed once, no leak |
| `Shared<MyClass>` (`HeapShared<T>`) | `RefcountInc(new)` on every store (co-own); a displaced live referent is decremented at the store once the buffer is proven **written-only** (`element_reclaim`), and conservatively leaked otherwise | walk decrements each non-null slot; on the last-strong drop it runs U's destructor (when U has one registered) then `axle_shared_free(slot)`, before `libc::free(arr)` | `HirStmtKind::FreeArray { element_cleanup: ArrayElementCleanup::RefcountDec(class) }`; no leak at teardown |
| `User<MyClass>` (`new`-allocated, not `shared`) with a `drop()`, in a buffer this scope alone owns the objects of | copy of the incoming handle; a displaced slot is released at the store once the buffer is proven **written-only** (`element_reclaim`), and conservatively leaked otherwise | walk calls `<class>::__dtor(slot)` + `libc::free(slot)` per non-null slot before `libc::free(arr)` | `HirStmtKind::FreeArray { element_cleanup: ArrayElementCleanup::DtorThenFree(class) }`; no leak at teardown |
| `User<MyClass>` with **no** `drop()`, in a buffer this scope alone owns the objects of | copy of the incoming handle; a displaced slot is released at the store once the buffer is proven **written-only** (`element_reclaim`), and conservatively leaked otherwise | walk calls `libc::free(slot)` per non-null slot before `libc::free(arr)` — the object is a heap allocation, the destructor merely absent | `HirStmtKind::FreeArray { element_cleanup: ArrayElementCleanup::DtorThenFree(class) }`; codegen skips the absent destructor. A struct or enum element is stored inline and is **not** this row |
| `User<MyClass>` with a `drop()`, in any other buffer | safe | safe **against a double free**, and it leaks the objects | The buffer is not proven the objects' only route, so no per-slot cleanup — see §"Element cleanup walk" |
| `dyn Trait` (`User<trait>`), in a buffer this scope alone owns the objects of | copy of the incoming handle; a displaced slot is released at the store once the buffer is proven **written-only** (`element_reclaim`) | walk dispatches on each non-null slot's `__type_id`: the implementer's destructor (when it has one) then `libc::free(slot)` | `HirStmtKind::FreeArray { element_cleanup: ArrayElementCleanup::TraitObject(trait) }`; a `dyn Trait[]` **field** is walked by the class's synthesized destructor, and a generic container's move-in store is stamped `Consumes` |
| `dyn Trait` in any other buffer | safe | safe **against a double free**, and it leaks the objects | No proof the slots are the objects' only route |
| `U[]` (a `T[][]`) whose `U` owes no slot walk, in a local buffer this scope alone owns the inner buffers of | copy of the incoming pointer; a displaced inner buffer is released at the store once the buffer is proven **written-only** (`element_reclaim`), and conservatively leaked otherwise | walk releases each non-null slot through the tier dispatcher (`ptr - ARRAY_HEADER_SIZE`) before `libc::free(arr)`; a slot a hand `drop arr[i]` emptied is skipped | `HirStmtKind::FreeArray { element_cleanup: ArrayElementCleanup::FreeBuffer }`; every store a fresh `new U[n]` (or a clean temp, or a call that hands its buffer over), every other use a scalar read or write through a slot (`arr[i][j]`, `arr[i].length`) |
| `U[]` (a `T[][]`) in any other buffer — a re-bound or aliased name, a slot handed on, a class field, an enum payload, or a `Shared<V>[][]` | safe | safe **against a double free**, and it leaks the inner buffers | The inner buffers stay the author's to free with `drop arr[i]`. A field or payload proof speaks for objects only (`ElementOwnership::buffers` stays `Borrowed`): a `drop()` may free its rows by hand |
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
sets it and `synth_dtor` reads it.

#### Which way *borrowed* runs

*Borrowed* runs both ways:

- it protects against a double free;
- it **leaks** whenever the elements were heap strings nobody else owned.

That leak is why a third case sits between the two: a local `string[]` **this
scope allocated and filled with fresh payloads** does walk its slots.
`hir_analyses::ffi_string_ownership::array_elems` upgrades its release when
four things hold:

1. the buffer came from a `new string[n]` here — never an alias (a
   container's rehash binds `let oldKeys = self.keys` and moves the payloads
   on);
2. every store is a fresh producer or a literal *whose own value is discarded*;
3. the array itself is never handed to a callee;
4. no element read reaches a retaining position — *including being bound to a
   `string` local*, which is how a rehash launders its elements before moving
   them.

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
| huge (constant total over the huge threshold) | `HugeCalloc`: the kernel's fresh pages are the zeros, no `memset` touches them | `HugeAlloc` |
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
  are all direct calls to functions that declare no exception and are not
  `async` (a callee that raises would leave the tail of the buffer raw for a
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
| **SIMD `i8x16.load`** | — | Intentionally `Elided` (no guard) |

The guard logic lives in:

- `axle_codegen::hir_codegen::mem::index` — static arrays;
- `axle_codegen::hir_codegen::mem::index::gep` — dynamic length source;
- the free path, which reads `ptr - ARRAY_HEADER_SIZE` to recover the libc base
  (user code points past the header).

## Element cleanup walk

For element types that carry ownership, cleanup is
`HirStmtKind::FreeArray { ptr, element_cleanup }`.

### Classification and dispatch

`ArrayElementCleanup::classify` (called by `hir_passes::drop_insertion` and
`synth_dtor`) decides the cleanup shape. A caller holding the program's type
table answers the fuller question through `classify_with_facts`, whose
`is_heap_class` tells a heap class from an inline struct, an enum and a stdlib
handle:

| Element type | Evidence | `ArrayElementCleanup` | Emitted walk |
|---|---|---|---|
| `HeapShared<U>` | none needed | `RefcountDec(class)` | Per non-null slot: `axle_refcount_decrement`; on strong == 1: `U::__dtor()` (if registered), then `axle_shared_free` |
| `HeapWeak<U>` | none needed | `WeakDec` | Per non-null slot: `axle_weak_decrement` — never a strong release |
| User class with `drop()` | `objects: Owned` | `DtorThenFree(class)` | Per non-null slot: `U::__dtor()` (if registered), then `libc::free` |
| Heap class with no `drop()` | `objects: Owned` | `DtorThenFree(class)` | Per non-null slot: `libc::free` — the slot owns an allocation whether or not the type registered a destructor |
| `dyn Trait` (`User<trait>`) | `objects: Owned` | `TraitObject(trait)` | Per non-null slot: a `switch` on `__type_id`, the implementer's `__dtor()` (if registered), then `libc::free` |
| User class or `dyn Trait` | `objects: Borrowed` | `None` | No per-slot work (prevents a double free, accepts a leak) |
| Struct whose fields hold storage | `objects: Owned` | `ValueDtor(struct)` | Per slot: the struct's synthesised destructor on the slot's **address**. No load, no null test, no `libc::free` — the slot is the value, and an unwritten slot is a struct of null handles the destructor skips field by field |
| Struct, any other case (plain data, `objects: Borrowed`, a nullable struct slot) | — | `None` | No per-slot work. Asked before the class rows: a struct id read as a class would have its slot's first word freed as an object pointer |
| `string` | `strings: Owned` | `FreeString` | Per non-null slot: `axle_string_free` |
| `string` | `strings: Borrowed` | `None` | No per-slot work (prevents a double free, accepts a leak) |
| `U[]` whose own slots owe nothing without evidence (any `U` but `Shared<V>` / `Weak<V>`) | `buffers: Owned` | `FreeBuffer` | Per non-null slot: the inner buffer's tier-correct free at `slot - ARRAY_HEADER_SIZE` (`emit_free_buffer_slot`), no inner walk |
| `U[]`, any other case (`buffers: Borrowed`, a `Shared<V>[]` / `Weak<V>[]` inner buffer, a nullable slot) | — | `None` | No per-slot work: one walk does not reach into another, and an inner decrement nobody proved would free a buffer whose counts stay unbalanced |
| Everything else | — | `None` | No per-slot work |

### Why the two releasing arms need evidence

The first two rows are **arithmetic**, not releases: a decrement balances a
count the store itself incremented, so running one on a slot two arrays share
costs nothing. The `DtorThenFree`, `TraitObject`, `FreeString` and `FreeBuffer`
rows **release storage**, and running one on a slot another owner still holds is
a double free.

That release passes through no ledger:

- the kernel's `ReleaseLedger` guarantees one release per backing for everything
  filed against a backing;
- a slot's pointer is a runtime value no static claim can name, so the
  mechanism that makes a second release impossible does not reach the per-slot
  walk.

The arity has to be proven about the **buffer** instead: the walk is emitted
only when nothing outside the binding can reach what its slots hold.

`ArrayElementCleanup::classify` therefore takes an `ElementOwnership`, one
`SlotOwnership` per releasing kind (`strings`, `objects`, `buffers`), and cannot
name a release without the matching one.
Two element shapes are not storage releases and so need no evidence: the
`Shared<U>` / `Weak<U>` decrements, and a `HeapWeak` slot's weak release.
A **heap** class with no destructor still needs the object evidence: its slot
holds an allocation, and only the type table can tell that class from an inline
struct, an enum or a stdlib handle — `classify_with_facts` is the door that
carries the answer.
Where each caller's answer comes from:

| Caller | `strings` | `objects` | `buffers` |
|---|---|---|---|
| `hir_passes::drop_insertion` (a local `T[]`) | `Borrowed` — a local's payloads may be literals, borrows, or a container's | `drop_insertion::elements::elem_ownership`, per binding | the same proof, per binding |
| `hir_passes::drop_insertion`'s element store (`walk/element_store.rs`) | `Borrowed` | `Owned` | `Owned` — both name the shape only; the reclaim proof the store asks next is what licenses the release |
| `hir_builder::synth_dtor` (a class's `T[]` field) | the instantiation stamp | `Owned`, unless the decision `synth_dtor/field_payloads.rs` stamps (`slots_may_be_shared`, from `synth_dtor/shared_slots.rs`'s list) names the field: some element store writes a value that is not a unique owner (an element read, a borrowed parameter, a call not proven to hand its result over), so two fields may hold one object and the walk is withheld — the buffer is freed and the objects leak | `Borrowed` — no field proof reaches a `T[][]`'s inner buffers, and a `drop()` may free them by hand |
| `axle_codegen`'s `DropEnumPayload` (an enum payload `T[]`) | `Borrowed` — an enum carries no instantiation stamp | `Owned` — constructing the variant moves the array in | `Borrowed` |
| `hir_analyses::alloc_routing` (the zeroing decision) | `Borrowed` — `string` is zeroed unconditionally one line above | `Owned` — this decides whether the buffer is *zeroed*, and it must assume the widest walk a later caller could earn | — a `T[][]` buffer is always zeroed: its element is not a value primitive (`HirNewArray::may_start_unzeroed`) |

#### `elem_ownership` is deny-by-default

`drop_insertion::elements::elem_ownership` grants `Owned` only when all of these hold:

- the binding's initialiser is a buffer this scope allocated, or a call to a
  callee `elements/owned_array_producers` proved hands back a fresh array whose
  live slots nobody else owns — and so is every value a statement-position
  re-binding gives it, provided no `let k = arr[i]` names one of the objects the
  store displaces; an `own` parameter qualifies instead when every caller hands
  it such a buffer (`elements/unique_array_params`), and an immutable `let b =
  arr` when `arr` does, the two names judged as one group;
- every store moves in an object nothing else owns — for a `T[][]`, a fresh
  `new U[n]`, whose own slots are null until written;
- every appearance of the buffer is one of a short list: the store,
  `arr.length`, a field read or written through a slot, a scalar read or
  written through the buffer a `T[][]` slot holds (`arr[i][j]`,
  `arr[i].length`, `arr[i][j] = v`), a slot handed to a parameter the callee
  only borrows, the whole buffer handed to one when its
  slots hold values rather than pointers, a `let k = arr[i]` alias judged by
  those same rows, or a `return arr[i]` at a stable slot, which takes the object
  out of its slot before the teardown.

A heap class with no destructor earns the same walk. `alloc_routing` zeroes a
`new T[n]` buffer whenever the shared element classifier names a per-slot
cleanup, so an unwritten slot is null and the walk skips it — the proof admits
the malloc without reading a stamp that analysis runs too late to have written.
A literal writes every slot at construction and is admitted the same way.

`ArrayRepeat` and `ArrayConcat` are not accepted initialisers even though each
mints a buffer: the first writes one object into every slot, the second copies
element pointers out of two source arrays, and both make the slots aliases.

#### The producer verdict

`elements/owned_array_producers` is the per-callee fixpoint behind the call
case: it is `true` when every return path of a function yields a buffer the
function's own `sole_object_owners` proved, a direct allocation (whose unset
slots are null), or a call to another proven producer. It is also the third
producer fact an exit reads: a result that is one cannot name the storage of any
operand, so `walk::exit_retention` releases them (`return parse(table, …)`
frees `table`). A callee that builds its result from an operand, parks a local
anywhere, or fills a slot with a projection is not in the set — a leak, never a
double free.

The verdict is asked of every function returning a `T[]` of class objects,
destructor or not: it is about what the result can *name*, so a `ProcInfo[]`
built over fresh objects frees its caller's operands the same as an `Item[]`
with a `drop()`. The element-ownership proof it leans on is asked in that mode
only here; a binding's own scope-exit walk still asks about arrays that owe a
per-slot teardown.

A fill from a trait method (`out[i] = rows[i].copy()` in a generic
`List<T : Copy>`) reaches the proof as a call to the one body the dispatch can
run, because `hir_passes::dispatch::bound_dispatch` makes that call static once
the type parameter is a class nothing overrides the method in.

#### Why the walk is null-safe

A `FreeString` or `DtorThenFree` walk is null-safe over unwritten capacity
because such a buffer is zero-filled (`HirNewArray.data_init` is
`DataInit::Zeroed`), so every slot past the logical length is null and skipped.

A program can also ask for the unwritten buffer itself: `unsafe { new unzeroed
T[n] }` stamps `DataInit::Unzeroed` at the source. It is a request, not a
stamp: `alloc_routing` settles it per element
(`HirNewArray::settle_unzeroed_request`), so an owning element is zeroed all the
same, and a generic body keeps it until its instances are routed.

The stamp and the walk cannot drift apart because the writers that relax
it, `unzeroed_alloc` and that request, refuse any element that is not a plain scalar
(`HirNewArray::may_start_unzeroed`): a buffer whose walk could visit a slot
nobody wrote is never left uninitialised.

Both that classifier and its twin `slot_ownership::classify` — the one that
names the per-slot disposition a collection mutator reclaims with — are
exhaustive on `HirType`, so a new element type is answered in each or compiles
in neither. A type that fell through one of them to "releases nothing" would get
a walk over bytes the allocator never cleared.

### Code shape

After the per-slot work, the buffer is freed at its base
`ptr - ARRAY_HEADER_SIZE` (the actual malloc address).

- **Tier.** For a buffer whose allocator is not its initialiser's, the tier is
  determined at runtime via `__axle_runtime_huge_free`, which `munmap`s if size
  ≥ `HUGE_PAGE_MIN_BYTES` and `libc::free`s otherwise.
- **Shared elements.** `axle_shared_free` only releases the block — it never
  invokes the user's destructor — so `RefcountDec` walks call the dtor
  themselves on the last-strong drop, mirroring the single-object path.

### Slot reclaim (collection mutators)

A local `T[]` has its scope-exit cleanup emitted by `drop_insertion`; a class
field has its cleanup emitted by `synth_dtor`.

**Slot reclaim.** When a collection mutator overwrites an owned slot,
`instantiate::element_reclaim::insert_reclaim_and_mark_moves` inserts
`HirStmtKind::ReclaimSlot { place, cleanup }` **before the store** to drop the
displaced element.

- It uses the same per-slot emitters and `ArrayElementCleanup` dispositions as
  the full array walk — one iteration: load, null-skip, apply cleanup, no loop.
- Codegen lowers it in `hir_codegen::mem::reclaim_slot`.
- The disposition is stamped by sema (CONV-001), never re-derived.

### Element store reclaim (user code)

A store the user writes — `k[0] = new Big()` on a local `new T[n]` buffer, or
`self.cells[i] = new Big()` on a `T[]` field — gets the same `ReclaimSlot`
through `drop_insertion`'s `walk/element_store.rs`, under a proof stricter than
the teardown walk's.

- **Why stricter.** The teardown walk runs at scope exit, when every read of a
  slot has already happened. A release at the store runs mid-scope, so anything
  that still names the displaced object would dangle from that statement on.
- **The fact.** `elements/element_reclaim.rs` admits a buffer only when its slots
  are **written, never read**: `arr.length`, scalar field reads, writes through
  a slot, scalars read or written through a `T[][]` slot's buffer,
  statement-position stores of fresh unique owners (a `new U[n]` for a
  `T[][]`), and (for a field) a
  whole-field store of a fresh slot-owning buffer. A `let k = arr[i]` is admitted
  only while `k` cannot escape the frame and no code runs while it is live
  (`elements/binding_life.rs`); an element passed or returned, or a
  storage-naming field read, refuses the place. Two sets
  carry it: `LocalElementOwners` (refining the body's teardown proof) and
  `FieldElementOwners` (a standalone class's field, proved program-wide).
- **Order.** The store's value is materialised into a pass temporary first, so a
  throwing constructor unwinds while the slot still owns what it holds.
- **Refused shapes leak.** A refused buffer keeps its teardown walk and abandons
  whatever a store overwrites — never a second release.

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
proof (see [Element store reclaim](#element-store-reclaim-user-code)):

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

Both are the same fact, and `drop_insertion` states it once. Every single-owner
release is filed against the **backing** — the storage — rather than against the
binding that names it, in the kernel's `ownership::ReleaseLedger`. A `let b = a`
and a `let b = obj.buf` projection each merge two names onto one backing, and the
second filing is refused rather than created, so the buffer is freed exactly
once however many names reach it.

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
  names on one storage and the ledger's own withholding can no longer say which
  of them the author wrote the free against.

The ledger is also where "released elsewhere" lives: a buffer moved into a
callee, freed by hand, or consumed by an `own ↔ Shared` transition is
**withheld** before the walk starts, so the claim a declaration files comes back
refused whichever order the two facts were discovered in.

## The caller's buffer, named inside the callee

A parameter is one of those names. Storage reached through one was allocated by
the caller, and who releases it is settled by the parameter's convention:

| Convention | Reads as | Release owed by the callee |
|---|---|---|
| `Borrowed` | caller retains ownership | none |
| `Mutable` | caller retains ownership | none |
| `own` | ownership transfers | yes — one, at scope exit |

Every non-`own` parameter is therefore **withheld** at the same moment the three
facts above are, before any claim exists:

```axle
fn sum(xs : i64[]) : i64 {
    let b = xs;              // an alias of the CALLER's buffer
    return b[0];             // …and no release is owed here
}

fn consume(own xs : i64[]) : i64 {
    let b = xs;              // this scope IS the owner
    return b[0];             // …one release, at its scope exit
}
```

What made the borrowed case a double free was not a missing skip but a missing
*name*: the peeler that answers "which storage does this initialiser reach"
knew locals and fields and returned nothing for a parameter, so `let b = xs`
found no backing to collapse onto and was granted a release of its own. The
buffer was then freed once in the callee and once by the caller at its scope
exit, and the crash landed in the caller, on a line that did nothing wrong.
`Backed::Param` is that name; `self` resolves to it too, so the receiver and the
parameter it is cannot reach two backings.

### The `own` half

The `own` half of the same question is the mirror. There the callee *is* the
owner — the caller drops its release at the argument — but it owed that release
only through a **local**, since the ledger is filed at declarations and the
scope stack is keyed by `LocalId`. A parameter the body never binds was released
by nobody: `fn take(own xs : i64[]) : i64 { return xs[0]; }` allocated its
backing buffer and freed it never, and the same held for an owned object.

So a parameter this scope *solely* owns is given the binding its ownership
already means, at function entry:

```axle
fn take(own xs : i64[]) : i64 {
    // let __owned_xs = xs;   ← synthesised; the release is filed from here
    return xs[0];
}
```

"Solely" is the shared
[`ownership::param::capture`](../../sema/analyses/lowering-stamps/abi.md#param_ref_attrs)
verdict: the parameter owes the release only when its pointer never reaches a
position that is not a pure load-through.

- Every give-away is one of those positions — `drop xs`, `return xs`,
  `sink(own xs)`, `new Holder(xs)`, `spawn` — and so is a `let b = xs` re-bind,
  which is right rather than merely safe: that binding claims the release
  itself.
- A shape the walk cannot model reads as captured and the parameter is left
  exactly as it was, which is a leak and never a second release.

One consequence is worth stating because no `LocalId`-keyed test can see it: the
entry binding aliases a *parameter*, so a read of the parameter in an exit
expression is invisible to `collect_locals` and to
`ExitRetention::locals_kept_by`. A scalar result is therefore hoisted into a temp
before the releases (always sound — a copy aliases nothing), and any other
result keeps the entry bindings alive, which leaks them exactly as before they
existed.

### The hand-off is filed the same way

And the hand-off is filed the same way, against the same backing. Every producer
that recognises one — `collect_moved_out`, `collect_explicit_freed`,
`ReleasedElsewhere::consumed_by_transition` — records it under a `LocalId`, and a parameter has
none, so nothing was recorded and a `let c = xs` re-bind was granted a release of
storage the hand-off had already given away:

```axle
fn take(own xs : i64[]) : i64 {
    let c = xs;
    let v = c[0];
    drop xs;       // exit 127: two releases of one buffer
    return v;
}
```

`own_params` writes the verdict into the ledger under `Backed::Param` before the
walk begins — a **claim** plus its entry binding when this scope is the sole
owner, a **withholding** when the body hands it on — so a later name collapses
onto that backing and gets whichever of the two it is. The re-bind stops being a
decision and becomes a lookup.

### A written `own` parameter

A solely-owned parameter the body **writes** — `xs = new i64[4]` — is one
name holding several values, and a reclaim that reads only locals would release
none of them past the transferred one. `own_params` retargets such a parameter
onto its entry binding:

- every read and store of `xs` becomes one of `__owned_xs`, which is mutable,
  and the slot is read once, at entry;
- from there the binding is an ordinary owned local whose initialiser is the
  transfer, so `local_reclaim` releases each value a store supersedes and scope
  exit releases the last.

Which parameters are written — a store to the slot, or its address handed out —
is `HirBlock::binding_writes`' answer, the same scan `returns_fresh`
reads.


### An `own` parameter an exit does not name

Every claimed `own` parameter is read through its entry binding, written or not, so what an
exit hands out names a *local* and the exit's local-keyed tests answer for it like for any
other: `ExitRetention::locals_kept_by` keeps the binding a value names, and
`bindings::borrow_alias` carries `let s = xs[0]; return s;` back to it. A grow helper that
copies `b[i]` into a fresh buffer and returns that buffer therefore releases `b`; one that
returns `b`, an element of it, or a call that may name it, still withholds it. A scalar result
is hoisted before the release.

An element or field address taken under `unsafe` (`&b[0] as ptr`) is not a hand-off of the
parameter. The capture walk reads it as its place for this pass alone
(`InteriorAddress::FollowedByTheLedger`, in
[`abi.md`](../../sema/analyses/lowering-stamps/abi.md#param_ref_attrs)), and the pointer is then
an alias of the entry binding, as for a local: read before the exit, the parameter is released
after the read; handed out, it is kept. `&b` itself still hands the parameter on.

An unwritten parameter keeps an immutable binding and no reclaim; a written one keeps the
mutable binding and the reclaim above. Guards:
`tests/samples/compile_pass/memory/own_array_param_read_as_numbers_released_by_callee.axle`,
`tests/samples/compile_pass/memory/own_string_array_param_read_as_a_length_released_by_callee.axle`,
`tests/samples/compile_pass/memory/own_param_interior_address_read_under_unsafe_is_released.axle`
and the `test_own_array_param_*` cases of `own_params`.

### A written borrowed parameter

A borrowed parameter names storage the caller owns and releases. Source code
never re-binds a parameter (E0004): a body that evolves one copies it into a
`var`, and a value stored into that copy is this body's, which nobody else will
release:

```axle
fn f(a : i32[]) : i32 {
    var cur = a;        // starts on the caller's array
    var b = cur;
    cur = new i32[1];   // owned by `f`, released at its exit
    return b[0];        // still the caller's array
}
```

`bindings/caller_owned_params` treats such a copy as the parameter's entry
binding: it starts on the **caller-owned backing** and releases nothing. The
author's `var` is adopted as that binding (`HirBlock::param_copies`); a
parameter a pass writes in the HIR gets a synthesised one, as a written `own`
parameter does. A store moves it onto a backing of its own
(`rebind`, then the ordinary filing door) only when it is

- a statement of the block that declares the binding, so no path reaches the
  exit the release is emitted at without running it, and
- a heap array, a heap object or a call that hands its result over.

From there `local_reclaim` releases each value a later store supersedes and scope
exit the last. A store under a branch or a loop leaves the binding on the
caller's backing — a release at the exit would free the caller's value on the path
that skipped the store — so its value leaks, the safe direction. A parameter the
body hands on in any form (returns it, parks it, passes it to a retaining callee,
drops it) gets no binding: the receiver of that hand-off releases it, and a
release here would be a second one. An `async` body, a receiver and a `mut`
parameter are not rebound.

### The caller's side of a hand-off

And the caller's side of a hand-off reads the same convention. A callee that
hands an `own` parameter straight back leaves the storage owned by nobody: the
caller withheld its release at the argument, and the callee withholds its own
because returning it *is* the hand-off. The caller binding the result is again
its only owner and owes the one release:

```axle
fn hand_back(own n : Node) : Node { return n; }
let b = hand_back(make(1));      // `b` is the sole owner
```

### A function whose body this program cannot see

Such a function starts from the verdict its own build proved:

1. A stdlib method is compiled with its body once, by the stdlib build, which
   copies the `returns_fresh_alloc` stamp `drop_insertion` put on the body into
   `HirFunctionExport::returns_fresh_alloc`.
2. Every program receives the method as a body-less `native` declaration
   stamped by `HirFunctionExport::returns_fresh_alloc_stamp`.
3. `returns_fresh::imported_verdict` seeds the fixpoint with it, and
   `drop_insertion` leaves the stamp as it came rather than re-deciding it over
   a body it does not have.

The parameters cross the same way, in the other direction: what the body does
with each argument travels as `HirFunctionExport::kept_params`, so a caller
does not release a buffer the callee stored
([`../ownership/escape-analysis.md`](../ownership/escape-analysis.md), "A body
compiled elsewhere").

Without that transport the declaration starts at `Unproven` and every object a
stdlib factory returns — `Json::parse` — is bound by a caller that registers no
release. The default runs toward the leak: an export that does not carry the bit
is never freed twice.

### What `returns_fresh` answers

`returns_fresh` answers that question, and it used to answer it from one
provenance only: *was this allocated here*. A returned `own` parameter is the
second, and reading only the first left every object that went through such a
function leaking from both sides at once — the caller saw a call it could not
prove fresh, the callee saw a parameter it had given away. The `T[]` shape did
not share it, because the array declaration path claims unconditionally rather
than on a provenance.

The refusal the widening leaves standing is `return self`. A returned
*borrowed* parameter and a returned field are both
[E0513](../../errors/codes/ownership-and-bounds.md), so the alias shapes have
largely stopped being expressible — but builder chaining has not, the receiver
is the caller's object, and a release at the binding of the result would be its
second. The receiver is therefore excluded from the transfer whatever its
declared ownership says.

A returned local that is **rewritten** keeps its verdict only when every write
is a plain `a = <value>` and every value is itself proven (an allocation, or a
call that hands its result over). The weakest of the initialiser and the stores
is the verdict. Anything else leaves it `Unproven`, the leak side: a compound
write, `++`, an address taken, a store from a parameter or another name, a
`match`, or a value that reads the local it overwrites (`a = new Node(a)`).

### Why a re-bind is an alias

The relaxation that makes `let b = xs` an alias rather than a hand-off is
[`CapturePolicy::decl_rebind_is_alias`](../../sema/analyses/lowering-stamps/abi.md#param_ref_attrs),
and the ledger is what pays for it: a second name is `alias`d onto the backing,
and a backing carries at most one release, so a re-bind cannot *become* a second
releaser. Counting it as a hand-off protected nothing and hid the parameter from
the only producer that could have filed for it — which is why `let c = b;` on an
`own` object leaked while the same shape on an `own i64[]` did not.

```axle
let buf : i64[] = new i64[16]
buf = new i64[32]    // old 16-elem buffer leaks; no double-free at exit
```

## Owned `T[]` *fields* — synthesised destructor

`drop_insertion` frees dynamic-array **locals**, never a class's own fields. A
class that stores `T[]` (or `Shared<U>`) fields and declares no explicit
`drop()` would therefore leak those buffers when an instance is destroyed.
`hir_builder::synth_dtor` closes that gap: for every such class it appends a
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

## Inline `T[N]` stored into a `T[]` slot — the header routing

A dynamic `T[]` slot (a class field, or any place a `FreeArray` / `DropArray`
releases) assumes the `[ capacity | length ]` header:

- its free base is `ptr - ARRAY_HEADER_SIZE`;
- a `Checked` index reads the length at `ptr - 8`.

A `new T[n]` buffer always carries that header — `decide_new_array`
routes the site to the libc or the huge tier, or to a frame slot, and all three
hold `payload + ARRAY_HEADER_SIZE` — so a `malloc` binding *is* a `T[]` and
keeps that type.

An inline `T[N]` constructor is the case that needs routing, because it carries
no header of its own — *until a `T[]` slot asks it to*. The slot is what
decides, and it decides once, in `array_repeat::array_repeat_impl`:

| The constructor reaches… | Result |
|---|---|
| a dynamic `T[]` (a local's declared type, a field, a parameter) | built `headered`, skips stack promotion, and **is** a `T[]`: `x.length` answers, a `T[]` parameter accepts it, and the scope-exit `FreeArray` releases at `ptr - ARRAY_HEADER_SIZE`, which is where the allocation starts |
| anything else | stays the headerless `HeapOwned<T>`, whose `DropArray` frees at `ptr`; `promote_array_size` carries that spelling onto the binding |

A `T[N]` that is already a **value** — a local, a field read — is not this
case: it was laid out where it was declared and no slot can give it a header
afterwards. Stored into a `T[]` place it is refused (E0001,
[`assignability.md`](../../sema/typing/assignability.md#arrays)); `[...value]`
copies its elements into a headered buffer the place then owns.

The two answers are one decision read twice — the type the node carries and the
header the allocation gets — and they are taken together for that reason. Split,
the local was demoted to `HeapOwned<T>` while its buffer was allocated with the
header: `.length` had nowhere to read from, a `T[]` parameter refused the value,
and the free base and the allocation base were sixteen bytes apart.

## Inline `T[N]` stored into a `T[N]` place — the one answer with no buffer

There is a third slot a constructor can reach, and it takes neither of the two
forms above: a **static `T[N]` place**. A class or struct field declared `T[N]`
holds its N elements inside the enclosing object, so its declaration *is* its
layout — there is no pointer slot to store into, nothing to allocate and nothing
to free.

Handing such a place a buffer pointer writes over its first elements while every
later `place[i]` still addresses the place. The constructor is instead lowered
to the place's own N elements — an `ArrayInit`, exactly the shape `[v, v, …]`
has always built for such a place, at any N.

Which slot a constructor reached is decided once, in
`array_repeat::array_repeat_impl`, from `coerce::into_slot::SlotKind`:

| Reached | `SlotKind` | Consequence |
|---|---|---|
| a field | `Place` | storage is the place's own layout |
| a struct literal's slot | `Place` | storage is the place's own layout |
| a call argument's parameter | `Place` | storage is the place's own layout |
| a local binding's annotation | `Binding` | fixes the value's type and leaves storage to the compiler: `let a : u8[128] = u8[128](0)` still demotes to a heap buffer through `promote_array_size` |

The difference is the whole reason the question is asked: a field cannot be
demoted, and a binding can.

Because the elements are N copies of one lowered value, only a fill that does
not read or call qualifies. Any other is refused with **E0773**, which names the
index loop that says what the author meant. Held end-to-end by:

- `tests/samples/compile_pass/arrays/inline_array_field_filled_in_place.axle` —
  which straddles the size at which the initialiser used to spill to a heap
  buffer;
- `tests/samples/compile_fail/arrays/inline_array_field_needs_constant_fill.axle`.

### The fill is typed by the slot's element

`T[N](v)` names no element type of its own in the HIR: the buffer's stride is
the fill's type. When the declaration states an element, `array_repeat_impl`
types the fill through `into_slot::lower_scalar_constant` — the function a bare
`let x : i64 = -5` goes through — so `-5`, `-1.5` and `0 - 5` become an `i64`,
an `f64` and an `i64` constant in an `i64[N]` / `f64[N]` slot, and a small
constant fill still lowers to `ArrayInit`. Left untyped, the prefix operator hid
the literal from the slot: the fill stayed an `i32`, the heap form no longer
matched the declared `i64[N]`, and an inline slot received a pointer.

A fill whose value is not a constant keeps its own type, and a heap buffer built
from a different numeric element is refused at the binding (E0001):
`array_compatible_for_init` holds a numeric element to identity, because the
buffer keeps the stride it was built with.

### Unless the local is re-bound

Every demotion `promote_array_size` performs states the slot's shape from the
*initialiser*, and that is only what the binding means for as long as the
binding is never rewritten. A later `x = <heap buffer>` has to fit the slot the
declaration produced:

- **Narrowing `T[]` to the initialiser's inline `T[N]`** gives it inline
  storage, where the store writes a pointer over the first elements and every
  later `x[i]` still addresses the inline array — nothing refused, nothing
  crashed, the buffer leaked and the reads answering from the wrong memory.
- **Adopting `HeapOwned<T>`** is a pointer slot and so stores correctly, but
  re-spells the type: `new T[n]` is a `T[]`, which assignability refuses
  into a `T*`.

So a binding the body re-binds keeps exactly the type its declaration wrote, and
its initialiser is lowered through `lower_rhs_for_slot` — the same function a
store into a field of that type goes through, for the same reason: the slot's
storage contract does not depend on whether the write is a declaration or an
assignment. The local then holds a headered buffer in a `T[]` slot, which is the
pairing the rest of this section describes.

The widening arm (a declared `T[N]` adopting a dynamic initialiser) is *not*
gated — refusing it would leave an inline slot holding a heap pointer, which is
the same fault with the two sides swapped.

The question is asked by
[`hir_builder::rebound`](../../../../crates/2-sema/axle_sema/src/hir_builder/rebound.rs)
off the AST, before the body is lowered, because the reader decides a slot and a
slot is emitted rather than revised. Its answer is by name, so two bindings
sharing a name in sibling scopes share it — a false *yes* costs a promotion, a
false *no* costs the fault above. Held end-to-end by
`compile_pass/optimize/rebound_array_writes_the_new_buffer.axle`, which asserts
the *value* read back through the other name.

### The `headered` flag

An inline `T[N]` is otherwise headerless, and for a small / byte-replicable fill
it is *stack-promoted* (an `alloca` that also dangles once the constructor frame
pops). Freeing such a buffer as if headered (`ptr - 16`) corrupts the heap.

So `hir_builder` stamps `HirExprKind::ArrayRepeat.headered = true` when the
constructor flows into a dynamic `T[]` slot
(`hir_builder::expr::assignment::lower_rhs_for_slot` →
`array_repeat::array_repeat_impl` → codegen's `array_repeat_headered`). A
`headered` `ArrayRepeat`:

- skips stack promotion in `hir_builder` (always heap);
- routes to `HirAllocStrategy::LibcMalloc` in `alloc_routing`
  (`decide_array_repeat`) — never stack / calloc (a headered constructor-flow
  repeat is a bounded libc buffer). `FreeArray` is tier-agnostic regardless: it
  reads the `[capacity|length]` header and dispatches the matching free (see
  above);
- lays out the `[ capacity | length ]` header in codegen exactly like
  `new T[n]` (`aggregates::array::array_repeat` reuses `mem::new_array`),
  returning the user pointer past the header.

The allocation base and the field's `FreeArray` base then match. A bare inline
`[a, b, c]` literal (`ArrayInit`) is a distinct shape and is not routed here —
fill a `T[]` field with `new T[n]`.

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
- [`shared-refcount.md`](shared-refcount.md) — what `Shared<T>` is and the refcount header the per-element walk decrements
- [`../runtime/destructors.md`](../runtime/destructors.md) — destructor invocation contract used by the `DtorThenFree` array-element walk

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| `collect_explicit_freed` is one of the producers that file a hand-off under a `LocalId` | No such symbol; a `drop` inside `defer`/`finally` is collected by `ReleasedElsewhere` (`collect_frees_in_stmt`), any other `drop` files `Withheld::ReleasedByHand` in `Walker::free_stmt` | stale | `crates/2-sema/axle_hir_facts/src/ownership/released_elsewhere.rs`, `ReleasedElsewhere` |
