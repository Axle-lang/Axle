# Memory model

Axle has no garbage collector and no user-facing borrow checker. This page is
the map of how memory is managed: what the programmer writes, what the
compiler decides, and what the runtime guarantees.

## The idea in three lines

- **Ownership** is written with two prefix keywords on parameters (`mut`,
  `own`) plus the `Shared<T>` wrapper for refcounted handles. A parameter with
  no prefix is borrowed and read-only. See
  [`ownership/keywords.md`](ownership/keywords.md).
- **The storage tier** (stack, arena, heap or shared) is picked by the
  compiler through escape analysis. The programmer does not choose it.
- **Cleanup** is deterministic: RAII, `defer` and destructors run at a known
  point. There is no GC pause.

Why there is no GC and no borrow checker is argued in
[`philosophy.md`](philosophy.md).

## The four tiers

| Tier | When | Allocator | Cleanup | Header |
|---|---|---|---|---|
| **Stack** | Object proven local (does not escape) | LLVM `alloca` | Frame pop | none |
| **Arena** | The object escapes its block but not its frame, on a class whose teardown can be registered; a confined `new T[n]` of plain scalars too (`ArenaBump`) | inlined bump pointer (`axle_arena_alloc_slow` on chunk exhaustion) | `axle_arena_reset_to_mark` (cost is the chunks since the mark; codegen never emits the whole-pool `axle_arena_reset`) | none |
| **Heap (owned)** | `new T(...)` that is neither stack nor arena | `malloc` for single objects; large `T[]` buffers use the huge tier, see [`tiers/huge-alloc.md`](tiers/huge-alloc.md) | `free` / destructor | none |
| **Shared** | The program asks for refcounted ownership: `share new T(...)`; a `Shared<T>` annotation alone does not choose the tier, and a plain `new T(...)` put into such a slot is refused (E0034) | `axle_shared_alloc` | refcount, then `axle_shared_free(ptr)` | 16 B (strong and weak `AtomicU32` and payload `size`) |

The HIR has one variant per tier: `HirExprKind::{StackAlloc, ArenaAlloc,
HeapAlloc, SharedAlloc}`. Codegen routes each one through
`alloc/heap.rs::lower_alloc`, which dispatches on an internal `AllocKind`.

Lifecycle of one allocation:

```
                    sema: escape analysis picks the tier
                                   │
      ┌──────────────┬─────────────┼──────────────┬──────────────────┐
      ▼              ▼             ▼              ▼                  │
  StackAlloc     ArenaAlloc    HeapAlloc     SharedAlloc            │
  alloca         bump pointer  malloc        axle_shared_alloc      │
      │              │             │         (16 B header)          │
      ▼              ▼             ▼              ▼                  │
  frame pop      reset_to_mark  free / dtor  refcount 0 ─► free     │
                                                                    │
  codegen transcribes the tier; it never re-decides it  ◄───────────┘
```

## Navigation

- [`philosophy.md`](philosophy.md) explains why there is no GC and no borrow
  checker.
- [`tiers/`](tiers/) has one page per tier (stack, heap, huge-alloc, arena,
  shared-refcount), an overview, and four pages for `new T[n]` buffers:
  [`dynamic-arrays.md`](tiers/dynamic-arrays.md) for the shapes,
  [`element-cleanup-walk.md`](tiers/element-cleanup-walk.md) for the elements,
  [`parameter-buffer-release.md`](tiers/parameter-buffer-release.md) for a
  buffer a parameter names, and
  [`inline-array-stores.md`](tiers/inline-array-stores.md) for a `T[N]` stored
  into a slot.
- [`ownership/`](ownership/) covers the keywords, the flow lattice (E0501 to
  E0506) and the `own` to `Shared<T>` transitions. Escape analysis has four
  pages: [the stack](ownership/escape-analysis.md),
  [the arena](ownership/arena-promotion.md),
  [what a callee keeps](ownership/call-retention.md) and
  [what a call's result owns](ownership/fresh-call-results.md).
  [`ownership/aggregates.md`](ownership/aggregates.md) is the specification of
  how a struct, an array or an object is owned, lent and shared; its header
  marks which part is code.
- [`runtime/`](runtime/) covers what happens at run time and on the way out of
  a scope:

  | Page | Answers |
  |---|---|
  | [`runtime/allocator-routing.md`](runtime/allocator-routing.md) | which allocator a tier reaches |
  | [`runtime/block-cache.md`](runtime/block-cache.md) | the thread-local block recycler |
  | [`runtime/abi-attributes.md`](runtime/abi-attributes.md) | the attributes a pointer parameter earns |
  | [`runtime/destructors.md`](runtime/destructors.md) | index of teardown: who releases what, and where |
  | [`runtime/synthesised-destructors.md`](runtime/synthesised-destructors.md) | the destructor a class gets without writing one |
  | [`runtime/explicit-drop.md`](runtime/explicit-drop.md) | `drop x`: what it accepts and what it refuses |
  | [`runtime/defer.md`](runtime/defer.md) | `defer` and its order among the releases |
  | [`runtime/exit-chain.md`](runtime/exit-chain.md) | the steps of a clean function exit |
  | [`runtime/unwind-floor.md`](runtime/unwind-floor.md) | which `try` receives an exception, and how far a site releases |
  | [`runtime/propagated-exception.md`](runtime/propagated-exception.md) | what an exception leaving a `try` or the frame owes |
  | [`runtime/task-and-thread-results.md`](runtime/task-and-thread-results.md) | launch arguments and results |
- **One object, several owners.** A class instance stored into a field is
  released by its container, which assumes the container is its only holder.
  Where that is not provable, the object's class family is counted. The sema
  verdict is in
  [`../sema/analyses/lowering-stamps/layout-and-dispatch.md`](../sema/analyses/lowering-stamps/layout-and-dispatch.md);
  the lattice it is decided on is the kernel's sharing ledger, in
  [`../sema/ownership-engine.md`](../sema/ownership-engine.md#multiplicity-what-the-ceiling-cannot-see).
- **Not allocating twice.** The tier a site got says which allocator it
  reaches, not how often it reaches it. A churn loop's alloc and free pairs
  are intercepted by a thread-local size-classed recycler, shared by the
  `Shared<T>` tier and by string buffers:
  [`runtime/block-cache.md`](runtime/block-cache.md).
- **Not allocating at all.** An owned child that lives and dies with its
  parent needs no allocation of its own. Which children qualify, and how the
  remaining fields are then packed, is in
  [`../sema/analyses/object-layout.md`](../sema/analyses/object-layout.md).
- **Measuring it.** The tier a site got is static and readable from the HIR.
  How many times the site ran is not. `axle build --alloc-stats` counts the
  produced program's allocations (stdlib and runtime included) and prints the
  tally at exit: [`../overview/introspection.md`](../overview/introspection.md).

## Pipeline guarantees

Each point below is an invariant the memory subsystem keeps end to end.

### Tier choice

- Sema picks the tier through the two-pass escape collector and promoter in
  `hir_passes::escape`. Codegen transcribes it.
- A shared `OriginMap` peels `Cast`, `Local`, `Field`, `SafeField`, `Index`,
  `Deref`, `AddrOf` and `Block`-tail chains. Stack and arena promotion
  therefore see the same alias graph.
- The arena frame-escape walker treats only the function-body block's tail as
  an implicit return (`is_fn_body_tail`). A nested value-position block's tail
  is promotable when the binding it feeds does not itself escape. Every
  value-out path that reaches a block is peeled to its tail by the `Block` arm
  of the alloc collector, so no arena pointer leaves the frame.
- **Per-loop arena scope.** A loop whose body's `ArenaAlloc`s are provably
  iteration-local packs the arena mark at body entry and emits
  `axle_arena_reset_to_mark` at every exit edge of the body. The outer
  function's whole-pool release remains the catch-all.

### Cleanup and refcount balance

- **Cleanup is inserted per binding.** `hir_passes::drop_insertion` inserts
  the release for each owning binding at every exit edge of its scope:
  fall-through, `Return`, `Throw`, `Break` and `Continue`. A source `defer`
  joins the same per-block list where it was written, so its body and the
  releases interleave in one reverse-registration order (see
  [`runtime/defer.md`](runtime/defer.md)).
- **A branching handle hands over a count from whichever arm runs.** A
  `Shared<T>`-typed `?:`, `match`, `match type` or `??` that a `let`, an assignment, a
  `return` or a body's tail takes gets a `RefcountInc` at each leaf that aliases a live
  handle (`crates/2-sema/axle_sema_passes/src/hir_passes/memory/refcount_balance/owned_value.rs`).
  The binding's scope-exit decrement then meets a count it owns.
  - The leaves are the ones `HirExpr::value_leaves` names, through any nesting and any block tail.
  - A widening to `Shared<T> | null` around the choice is seen through, so a nullable field that
    takes `flag ? a : b` holds a count of its own.

    ```text
    slot.tag = (flag ? a : b) as Shared<T> | null
                                   │
               own_value ──► the cast ──► the choice ──► each arm:  a ──► inc(a); a
                                                                    b ──► inc(b); b
    ```

  - Without it, `let c = flag ? a : b;` released one of `a` and `b` twice.
  - `let c = maybe ?? fallback;` did the same.
  - A handle written into a struct literal or an enum payload is counted by the same door,
    leaf by leaf.
- **A `void` body yields nothing.** Lowering parks a block's last statement as
  its result; a `void` function moves it back among the statements
  (`HirBlock::settle_result_as_statement`), so a tail store is not read as the
  value the exit keeps alive.
- **The release kind is read from the binding's `HirType`.** It emits one of:

  | Emitted statement or expression | Applies to |
  |---|---|
  | `HirExprKind::RefcountDec` | `HeapShared` |
  | `HirStmtKind::Free` | a dynamic `T[]` or heap object, by libc `free` |
  | `HirStmtKind::FreeArray { element_cleanup }` | a dynamic array, its elements freed per `ArrayElementCleanup` (`RefcountDec`, `DtorThenFree(class)`, `ValueDtor(struct)`, `FreeString`, `FreeBuffer`, `WeakDec`, `TraitObject(trait)`, `None`) |
  | `HirStmtKind::StringFree` | an owned string |
  | `HirStmtKind::StackDtor` | a stack-promoted class with a `drop()`; a struct local whose fields hold storage, over its address; each slot of a `T[N]` of such structs |
  | `HirStmtKind::DropOwnedObject` | dtor, then free, on an owned heap object |
  | `HirStmtKind::DropTraitObject` | dispatch on `__type_id`, the concrete class's dtor then free, on a `Trait` value |
  | `HirStmtKind::DropArray` | heap-array teardown, libc `free` or `__axle_runtime_huge_free` by tier |
  | `HirExprKind::WeakDec` | a `Weak<T>` binding's weak-half release |

- **Refcount balance.** `hir_passes::refcount_balance` inserts `RefcountInc`
  at every alias site of a `HeapShared` binding:
  - a `let q = p` whose init is a bare local or a pure projection of one
    (`obj.shared`, `arr[i]`, `*p`);
  - a reassignment `q = p`, which increments the new referent and decrements
    the old one at the site;
  - a co-ownership store into a `Field` or `Index` lvalue (`obj.f = p`,
    `arr[i] = p`), whose matching decrement is the owner's field or element
    teardown;
  - a struct literal field (`Holder { s: p }`), released by the struct's
    destructor;
  - a `return` of a parameter or a projection. The caller binds a call result
    as a sole owner and releases it, so the value handed back carries a count
    of its own. A returned local needs none, because its scope-exit decrement
    is skipped at that exit.

  `Walker::balance_assign` covers both a statement assignment and a store in a
  block's tail-result position (a single-expression constructor or method
  body). The co-own increment therefore does not depend on statement shape.
- **Why each projection needs an increment.** Each projection form creates a
  fresh strong reference that `drop_insertion` will release at scope exit. Without
  a matching increment, that release frees the object while the field or element
  still holds it.

  The increment of `slots[i]` spells the projection a second time. A projection that
  runs something (`slots[next()]`) cannot be spelled twice, so it is read once into a
  temporary, and the count is raised on that:
  `{ let t = slots[next()]; RefcountInc(t); t }`. A fresh-allocation init already
  starts the count at 1.
- **Balance is held by construction, not by a check.** `refcount_balance` inserts
  the increments and `drop_insertion` the decrements after the ownership walk has
  run, so no pass counts them against each other; the `ALLOC_BALANCED` samples in
  the integration corpus are what catch a pair that does not match.
- **Origin collapse.** `hir_passes::drop_insertion` resolves each new binding's
  init through the shared `OriginMap`. A binding that aliases an already
  tracked origin gets no independent cleanup. This prevents the double free on
  `let a : T[] = b`.

### Ownership transitions and enums

- **`own` to `Shared<T>` and back.** `share x` and
  `unshare s` are the dedicated HIR variants `ShareOwned` and
  `TryUnwrapShared`. The flow lattice treats both as consuming their operand,
  so a later read surfaces E0501. `drop_insertion` leaves a transition-consumed
  local out of scope-exit cleanup, because the lowering reclaims its storage.
  The binding is therefore released exactly once. Codegen emits both in
  `alloc/transitions.rs`.
- **Enum payloads are value types.** A payload-bearing `enum` is an inline
  tagged union `{ tag, storage }` sized to its largest variant. It is never
  heap-allocated. An owning payload field is released by the tag-keyed
  `HirStmtKind::DropEnumPayload` at scope exit. The owning set is the one
  predicate `HirType::enum_payload_owns_resource`. Owning fields are `string`,
  `HeapOwned<User>`, `Shared<U>`, `Weak<U>` and a dynamic `T[]`.
  Drop insertion registers the local as a single value owner, so a `let b = a`
  alias frees the inline string exactly once.
  Storing into such a local releases the payload it displaces by the old tag
  (`docs/internal/sema/transforms/drop-insertion/reclaim.md`, *Local reclaim*), from a copy taken before the store.
- **`StackAlloc` destructors.** A user class with a `drop()` that is promoted
  to the stack runs its destructor at frame pop, through the `StackDtor`
  cleanup kind. Codegen emits a direct `<class>::__dtor(ptr)` with no `free`.
- **Arena destructors run at rewind.** A rewind is a bulk free, so an arena
  object whose teardown is not trivial is registered with
  `axle_arena_push_finalizer` once its constructor has run. The rewind drains
  that list LIFO before it recycles the chunks. Plain data registers nothing.
  See [`tiers/arena.md`](tiers/arena.md#destructors-on-rewind--a-registration-not-a-walk).

### Strings, arrays and launches

- **String FFI ownership.** A string returned from a `#[axle_native]` shim
  with the `owns_ffi_string` flag (stamped by `hir_analyses::ffi_string_ownership`)
  is released by `axle_string_free` at scope exit and per loop iteration.
  - The flag is dropped when the buffer moves out: into an `own` parameter, an
    unresolvable callee, or any method call. A method may park the argument in
    a field it owns, and nothing in its signature says so.
  - A dropped flag leaks, which is memory-safe. It never dangles.
  - A reassigned local loses the flag. The one reassigned shape whose values
    are all provably its own is a **string accumulator** (`s = s + x`). That
    shape belongs to `drop_insertion` instead: each store releases the value it
    superseded, decided with every other local store, and the final value is released at scope
    exit (`StringFree`), unless a `return` hands it out.
- **Refcounted and owned-string array elements.** A `T[]` whose element is
  `Shared<U>` or a heap class (with or without a `drop()`) walks the elements
  before `libc::free(arr)`, so refcount headers and destructors fire per slot. A
  collection's stamped owned `string[]` backing field
  (`HirProgram::owned_string_array_fields`) walks the same way, with
  `axle_string_free` per non-null slot (`ArrayElementCleanup::FreeString`). A
  displaced element, overwritten in a mutator, is released by
  `HirStmtKind::ReclaimSlot` with the same disposition.
- **Launch arguments.** A task owns or co-owns every argument for its whole
  run:
  - a `Shared<T>` is co-owned, with the count raised at launch and dropped by
    the worker;
  - an owned value the launching frame never names again is handed over. The
    worker releases it and the frame's release is withheld;
  - an argument that reads a field of such an owned object (`spawn work(j.ds)`)
    hands the whole object over when the launch is the root's only use and the
    target keeps nothing of it: the block carries the root and the worker
    releases it after the target returns. Otherwise the root is lent
    ([conditions](../codegen/lowering/concurrency.md#the-task-owns-its-arguments-for-its-whole-run));
  - a stdlib handle is left open, unless the frame awaits its tasks;
  - anything else stays with the frame. An object or a handle the frame launches tasks on
    and awaits on every path to a normal exit is released by the frame after the
    awaits (`AllocEscape::EscapesToJoinedTasks`); a path that raises leaves it
    unreleased.

  One stamp, `HirSpawn::handover`, is written by `hir_passes::escape` and read
  by `drop_insertion` and codegen. See
  [`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md#the-task-owns-its-arguments-for-its-whole-run).
- **Unwind-edge cleanup.** Every throwing call site carries its active owned
  local cleanups on its own unwind edge. The same holds for every
  constructor-invoking allocation, every `Await` and `AwaitTimeout`, and every
  launch that the platform refuses. `walker_ops::stamp_throwing_calls` writes
  these onto the `CallEffect` of a call and onto the node's `UnwindEdge` for
  the rest. Codegen re-emits them on the unwind edge taken when no `try`
  encloses the site, so a propagated exception releases what the abandoned
  scope owned. See
  [`runtime/propagated-exception.md`](runtime/propagated-exception.md).
- **Mutex registry.** The runtime mutex registry evicts its own entries. Each
  entry carries a `refs` liveness count, and the final `axle_mutex_unlock`
  brings it to zero and removes the entry. The registry therefore holds only
  the locks held concurrently. `axle_mutex_destroy` is an idempotent removal.
  `HirStmtKind::MutexDestroy` lowers to that call, but no sema pass emits it
  at scope exit, so a mutex binding gets no release statement of its own.
- **try-resources.** `try (a : T = init; ...) { ... }` is desugared in lowering
  to `{ let a = init; defer a.close(); ... body }`. Its closes are then ordinary
  `defer` bodies, spliced by `drop_insertion` at every exit of the block, in
  reverse declaration order and on the throw path too. The HIR has no statement
  kind for it.

## Allocation / liberation pipeline

```
sema.escape ──► HIR alloc kind ──► codegen.lower_alloc ──► runtime allocator
                    │                                          │
                    ├── StackAlloc  → alloca                  ─→ frame pop
                    ├── ArenaAlloc  → inlined bump            ─→ axle_arena_reset_to_mark
                    │                                            (per function and per loop),
                    │                                            axle_arena_free_all
                    │                                            (process exit, unhandled throw)
                    ├── HeapAlloc   → malloc                  ─→ free / dtor
                    └── SharedAlloc → axle_shared_alloc       ─→ refcount_dec ─► axle_shared_free
                                      (16 B refcount header)
```

Escape analysis runs as a two-pass collector and promoter in
`crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/`. The shared `OriginMap`
peels the same chains listed above, so `let x = obj.field.subfield` and
`let x = { ...; new T() }` do not by themselves stop promotion of the inner
allocation.

## Known incomplete paths

Some things a reader may expect are not in the memory subsystem. They are
listed with where they would plug in in
[`## Limits / Uncabled`](#limits--uncabled) at the end of this page.

## Runtime safety guarantees

- **Refcount increment** aborts on overflow. It never wraps silently. Strong
  and weak underflow also abort, in every build.
- **Last refcount drop** emits an `Acquire` fence before the destructor or
  `free`. That blocks racy reads of memory about to be freed.
- **The handle sequence** (`NEXT_SEQUENCE`, minted only by
  `handle_bind::mint_handle`) aborts with a diagnostic once it runs out of
  bits. It never wraps into an id a program already holds.
- **`axle_shared_alloc`** computes its size with checked arithmetic, so a
  request whose header offset would wrap aborts. An allocation failure aborts
  the process as well, following the `Box::new` and `Rc::new` policy. It never
  returns null for the caller to test. A `share new` out-of-memory is
  unrecoverable by construction, and that abort is what lets the allocation
  fold in as an inlinable native-IR leaf with no post-allocation exception
  poll.
- **Arena out-of-memory aborts too.** `axle_arena_alloc_slow` returns null for a
  refused chunk, after raising `IllegalStateException`. The abort leaves that
  exception unobserved. Codegen routes the slow-path call through the same
  checked-allocation door as `malloc`. A null aborts with
  `arena allocation: out of memory` before the constructor stores through it.
  Recovering would need a poll after the slow call, which would make every
  arena-allocating function one that may throw.
- **`axle_shared_free(ptr)`** recovers the allocation size from the header. The
  codegen call site passes no `size` argument, so it cannot drift from the
  allocation-time value.
- **`axle_native_throw`** keeps the class name when the registry cannot place
  the class, so the terminal report still names the exception. The stderr
  mirror of a native throw is gated on the verbose flag. The unhandled-exception
  report is not: it always prints the class and the message.
- **`axle_unhandled_exception`** calls `axle_arena_free_all` before `exit(1)`,
  so no thread-local arena chunks leak at abnormal termination.
- **Refcount header** is 16 B: a strong `AtomicU32`, a weak `AtomicU32`, and the
  payload `size` (`u64`, which rebuilds the deallocation `Layout`). The strong
  references collectively hold one implicit weak reference, as in the `Arc` and
  `Weak` model. The payload is dropped at strong 0 and the block is freed at
  weak 0. See [`tiers/shared-refcount.md`](tiers/shared-refcount.md).
- **`axle_string_free(ptr)`** releases buffers produced by
  `AxleString::from_rust`. The owned and borrowed directions are split at the
  FFI signature, not at runtime. Codegen emits the call for owned returns only.
- **`axle_arena_reset`** recycles the tracked chunks, held in a `Vec` or
  freelist on the Rust side and not as an in-band linked list. It resets the
  bump cursor and is safe on an empty arena.
- **`__axle_runtime_huge_calloc(nmemb, size)`** returns zero-filled memory on
  its mmap path and on its libc `calloc` fallback. The multiplication is checked.
- **Ownership walker** descends into the bodies of `Throw`, `TryCatch`,
  `Synchronized`, `SuperCall` and `Defer`.
- **`axle_arena_allocate(0)`** returns `null`, and no header is consumed.
- **Test-only state.** The `last_raised` readback mirror is compiled only under
  `cfg(any(test, debug_assertions))`. Release archives never carry it, so no
  test helper symbol ships in production artefacts.

## Limits / Uncabled

Items below are either not implemented or implemented only in part. Each row
says where the missing piece would plug in.

| Item | State | Where it would plug in |
|---|---|---|
| Automatic cycle detection | Not implemented. Strong refcounting alone does not break cycles, and a cycle made only of `Shared<T>` edges leaks its backing storage. | A cycle collector would be a new sema analysis stamping weak edges. Today the user breaks a cycle with `Weak<T>`. |
| Automatic promotion of long-lived collection elements to `Shared<T>` | Not implemented. The user opts in with `share new T(...)`. | A sema analysis over collection lifetimes, feeding the existing `SharedAlloc` tier. |
| Per-scope arena pinning (`arena { ... }` nested blocks with their own reset boundary) | Not implemented. Granularity is per function and per loop only. | A new block form in the parser, then a per-block mark in `hir_passes::escape` and `loop_arena_scope`. |
| Reference-count imbalance as a compile-time diagnostic | None. The ownership walk runs before the passes that insert the counted nodes, and no later check compares them. | A verify pass after `drop_insertion` that proves the pairing per binding, which needs a per-binding balance rule that returns and `Consumes` parameters respect. The `ALLOC_BALANCED` samples are the guard today. |
