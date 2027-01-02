# Element cleanup walk

**What.** The per-element release a dynamic buffer runs before its free, when its elements own something: a `Shared` refcount decrement, a destructor call, or a trait-object release.

**Why.** Freeing the buffer alone would leak what each element owns. The walk is emitted only for an element that sema has classified as owning, and an unclassified element gets no walk.

**How to read it.** `drop_insertion` classifies the element into an `ArrayElementCleanup` stamped on `HirStmtKind::FreeArray { ptr, element_cleanup }`; codegen (`alloc::array_free::lower_free_array_ptr`) emits the per-slot walk, then the tier-correct buffer free.

| Question | Section |
|---|---|
| Which walk does an element type get? | [Classification and dispatch](#classification-and-dispatch) |
| Who grants ownership of the slots? | [Why two arms need evidence](#why-the-two-releasing-arms-need-evidence) |
| A store that displaces an element | [Slot reclaim](#slot-reclaim-collection-mutators), [user stores](#element-store-reclaim-user-code) |

## In the code

| Step | File (under `crates/`) |
|---|---|
| Classification | `ArrayElementCleanup::classify`; `2-sema/axle_sema_passes/src/hir_passes/memory/slot_tables.rs` (`SlotTables::cleanup_of`) |
| Element-ownership proof | `2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/elements/` |
| Emission | `3-codegen/axle_codegen_lowering/src/alloc/array_free.rs` |

## Classification and dispatch

`ArrayElementCleanup::classify_with_facts` decides the cleanup shape. It is given the program's type table, which tells a heap class from an inline struct, an enum and a stdlib handle. `classify` asks the same without that table, for the reader that holds a type alone: what a launch hands back.

Every sema pass asks it through one door, `SlotTables::cleanup_of` (`hir_passes/memory/slot_tables.rs`), so a destructor, a scope exit and the proof behind both read the same tables:

| Element type | Evidence | `ArrayElementCleanup` | Emitted walk |
|---|---|---|---|
| `HeapShared<U>`, `\| null` or not | none needed | `RefcountDec(class)` | Per non-null slot: `axle_refcount_decrement`; on strong == 1: `U::__dtor()` (if registered), then `axle_shared_free` |
| `HeapWeak<U>`, `\| null` or not | none needed | `WeakDec` | Per non-null slot: `axle_weak_decrement` — never a strong release |
| User class with `drop()` | `objects: Owned` | `DtorThenFree(class)` | Per non-null slot: `U::__dtor()` (if registered), then `libc::free` |
| Heap class with no `drop()` | `objects: Owned` | `DtorThenFree(class)` | Per non-null slot: `libc::free` — the slot owns an allocation whether or not the type registered a destructor |
| `Trait` (`User<trait>`) | `objects: Owned` | `TraitObject(trait)` | Per non-null slot: a `switch` on `__type_id`, the declarer's `__dtor()` (if registered), then `libc::free` |
| User class or `Trait` | `objects: Borrowed` | `None` | No per-slot work (prevents a double free, accepts a leak) |
| Struct whose fields hold storage | `objects: Owned` | `ValueDtor(struct)` | Per slot: the struct's synthesised destructor on the slot's **address**. No load, no null test, no `libc::free` — the slot is the value, and an unwritten slot is a struct of null handles the destructor skips field by field |
| Struct, any other case (plain data, `objects: Borrowed`, a nullable struct slot) | — | `None` | No per-slot work. Asked before the class rows: a struct id read as a class would have its slot's first word freed as an object pointer |
| `string` | `strings: Owned` | `FreeString` | Per non-null slot: `axle_string_free` |
| `string` | `strings: Borrowed` | `None` | No per-slot work (prevents a double free, accepts a leak) |
| `U[]` whose own slots owe nothing without evidence (any `U` but `Shared<V>` / `Weak<V>`) | `buffers: Owned` | `FreeBuffer` | Per non-null slot: the inner buffer's tier-correct free at `slot - ARRAY_HEADER_SIZE` (`emit_free_buffer_slot`), no inner walk |
| `U[]`, any other case (`buffers: Borrowed`, a `Shared<V>[]` / `Weak<V>[]` inner buffer, a nullable slot) | — | `None` | No per-slot work: one walk does not reach into another, and an inner decrement nobody proved would free a buffer whose counts stay unbalanced |
| `Future<U>` | `tasks: Owned` | `CancelTask` | Per slot: `axle_coro_cancel(handle)`. No null test: the zero of an unwritten slot and a task already awaited have no row, and the runtime skips them |
| `Future<U>` | `tasks: Borrowed` | `None` | No per-slot work: somebody else may still await the task |
| Everything else | — | `None` | No per-slot work |

## Why the two releasing arms need evidence

The first two rows are **arithmetic**, not releases: a decrement balances a
count the store itself incremented, so running one on a slot two arrays share
costs nothing. The `DtorThenFree`, `TraitObject`, `FreeString` and `FreeBuffer`
rows **release storage**, and running one on a slot another owner still holds is
a double free. `CancelTask` gives up a result that owner would await.

That release passes through no ledger:

- the kernel's `ReleaseLedger` guarantees one release per backing for everything
  filed against a backing;
- a slot's pointer is a runtime value no static claim can name, so the
  mechanism that makes a second release impossible does not reach the per-slot
  walk.

The arity has to be proven about the **buffer** instead: the walk is emitted
only when nothing outside the binding can reach what its slots hold.

`ArrayElementCleanup::classify` therefore takes an `ElementOwnership`, one `SlotOwnership` per releasing kind (`strings`, `objects`, `buffers`, `tasks`), and cannot name a release without the matching one. Two element shapes are not storage releases and so need no evidence: the `Shared<U>` / `Weak<U>` decrements, and a `HeapWeak` slot's weak release.

A **heap** class with no destructor still needs the object evidence: its slot holds an allocation, and only the type table can tell that class from an inline struct, an enum or a stdlib handle — `classify_with_facts` is the door that carries the answer. Where each caller's answer comes from:

| Caller | `strings` | `objects` | `buffers` | `tasks` |
|---|---|---|---|---|
| `hir_passes::drop_insertion` (a local `T[]`) | `Borrowed` — a local's payloads may be literals, borrows, or a container's | `drop_insertion::elements::elem_ownership`, per binding | the same proof, per binding | the same proof, per binding |
| `hir_passes::drop_insertion`'s element store (`walk/element_store.rs`) | `Borrowed` | `Owned` | `Owned` — both name the shape only; the reclaim proof the store asks next is what licenses the release | `Owned`, likewise |
| `hir_passes::synth_destructors` (an array field, `T[]` or `T[N]`) | the instantiation stamp | `Owned`, unless the decision `synth_destructors/field_payloads.rs` stamps (`slots_may_be_shared`, from `synth_destructors/shared_slots.rs`'s list) names the field: some element store writes a value that is not a unique owner (an element read, a borrowed parameter, a call not proven to hand its result over), so two fields may hold one object and the walk is withheld — the buffer is freed and the objects leak | `Borrowed` — no field proof reaches a `T[][]`'s inner buffers, and a `drop()` may free them by hand | `Borrowed` — a field cannot tell who else awaits its tasks |
| `HirProgram::derive_enum_teardown` (an enum payload `T[]`) | `Borrowed` — an enum carries no instantiation stamp | `Owned`, unless `drop_insertion::elements::payload_arrays` found an array given to the payload that shares an object (`shared_payload_arrays`) | `Borrowed` | `Borrowed` |
| `hir_analyses::alloc_routing` (the zeroing decision) | `Borrowed` — `string` is zeroed unconditionally one line above | `Owned` — this decides whether the buffer is *zeroed*, and it must assume the widest walk a later caller could earn | — a `T[][]` buffer is always zeroed: its element is not a value primitive (`HirNewArray::may_start_unzeroed`) | — likewise |

### `elem_ownership` is deny-by-default

`drop_insertion::elements::elem_ownership` grants `Owned` only when all of these hold:

- the binding's initialiser is a buffer this scope allocated, or a call to a
  callee `elements/owned_array_producers` proved hands back a fresh array whose
  live slots nobody else owns — and so is every value a statement-position
  re-binding gives it, provided no `let k = arr[i]` names one of the objects the
  store displaces; an `own` parameter qualifies instead when every caller hands
  it such a buffer (`elements/unique_array_params`), and an immutable `let b =
  arr` when `arr` does, the two names judged as one group;
- every store moves in an object nothing else owns — for a `T[][]`, a fresh
  `new U[n]` or an array literal, freed as a buffer whatever its own slots hold;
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

### The producer verdict

`elements/owned_array_producers` is the per-callee fixpoint behind the call case: it is `true` when every return path of a function yields a buffer the function's own `sole_object_owners` proved, a direct allocation (whose unset slots are null), or a call to another proven producer.

It is also the third producer fact an exit reads: a result that is one cannot name the storage of any operand, so `walk::exit_retention` releases them (`return parse(table, …)` frees `table`). A callee that builds its result from an operand, parks a local anywhere, or fills a slot with a projection is not in the set — a leak, never a double free.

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

### Why the walk is null-safe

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

## Code shape

After the per-slot work, the buffer is freed at its base
`ptr - ARRAY_HEADER_SIZE` (the actual malloc address).

- **Tier.** For a buffer whose allocator is not its initialiser's, the tier is
  determined at runtime via `__axle_runtime_huge_free`, which `munmap`s if size
  ≥ `HUGE_PAGE_MIN_BYTES` and `libc::free`s otherwise.
- **Shared elements.** `axle_shared_free` only releases the block — it never
  invokes the user's destructor — so `RefcountDec` walks call the dtor
  themselves on the last-strong drop, mirroring the single-object path.

## Slot reclaim (collection mutators)

A local `T[]` has its scope-exit cleanup emitted by `drop_insertion`; a class
field has its cleanup emitted by `synth_destructors`.

**Slot reclaim.** When a collection mutator overwrites an owned slot,
`instantiate::element_reclaim::insert_reclaim_and_mark_moves` inserts
`HirStmtKind::ReclaimSlot { place, cleanup }` **before the store** to drop the
displaced element.

- It uses the same per-slot emitters and `ArrayElementCleanup` dispositions as
  the full array walk — one iteration: load, null-skip, apply cleanup, no loop.
- Codegen lowers it in `axle_codegen_lowering::mem::reclaim_slot`.
- The disposition is stamped by sema (CONV-001), never re-derived.

## Element store reclaim (user code)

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
  only while `k` cannot escape the frame and nothing that runs while it may be read
  can release the object (`caller_reach/view_life.rs`); an element passed or returned, or a
  storage-naming field read, refuses the place. Two sets
  carry it: `LocalElementOwners` (refining the body's teardown proof) and
  `FieldElementOwners` (a class's field, proved program-wide under the class that placed it).
- **Order.** The store's value is materialised into a pass temporary first, so a
  throwing constructor unwinds while the slot still owns what it holds.
- **Counted slots need no proof.** Each store into a `Shared<T>[]` brings a count, and
  whoever reads a handle out takes one more, so a store always gives back the count it
  displaces:

  ```text
  slots[0] = share new Node(2);

  let new = share new Node(2);     Node(2): count 1, for the slot
  dec(slots[0]);                   Node(1): its slot's count goes, a reader keeps its own
  slots[0] = new;
  ```

- **Refused shapes leak.** A refused buffer keeps its teardown walk and abandons
  whatever a store overwrites — never a second release.

## See also

- [`dynamic-arrays.md`](dynamic-arrays.md): the buffer shapes, and where the walk sits among their releases.
- [`parameter-buffer-release.md`](parameter-buffer-release.md): who releases a buffer a parameter names, which decides whether the walk runs in the callee at all.
- [`shared-refcount.md`](shared-refcount.md): the refcount header the `RefcountDec` arm decrements.
- [`../runtime/destructors.md`](../runtime/destructors.md): the destructor contract the `DtorThenFree` arm calls.
