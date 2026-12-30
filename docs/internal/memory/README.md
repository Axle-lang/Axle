# Memory model

**What.** How an Axle program gets its memory and gives it back: what the
programmer writes, what the compiler decides, and what the runtime guarantees.

**Why.** Axle has no garbage collector and no user-facing borrow checker, so the
compiler carries the whole burden: it places every object and inserts every
release. [`philosophy.md`](philosophy.md) argues that choice.

**How to read it.** This page is the map. It gives each rule in a line or a table
and links the page that holds the mechanism. To find a page from a question, go to
[*Where to read next*](#where-to-read-next).

## The idea in three lines

| Question | Who answers | How |
|---|---|---|
| Who owns this value? | the programmer | `mut` and `own` on a parameter, `Shared<T>` for a counted handle; a parameter with no word is borrowed and read-only ([keywords](ownership/keywords.md)) |
| Where does it live? | the compiler | escape analysis picks the stack, the arena, the heap or the shared tier |
| When is it released? | the compiler | at a known point: a scope exit, a `defer`, a destructor. There is no GC pause |

```text
      source                  sema: decides                 codegen: transcribes        runtime
 ┌──────────────┐   ┌────────────────────────────────┐   ┌──────────────────────┐   ┌───────────┐
 │ new T(...)   │   │ escape            which tier   │   │ alloc/heap.rs        │   │ malloc    │
 │ own, mut     ├──►│ ownership::check  E05xx        ├──►│   lower_alloc        ├──►│ arena     │
 │ share, drop  │   │ refcount_balance  increments   │   │ stmt/, alloc/        │   │ counts    │
 │ defer        │   │ drop_insertion    releases     │   │   one per statement  │   │ strings   │
 └──────────────┘   └────────────────────────────────┘   └──────────────────────┘   └───────────┘
```

Codegen never re-decides a tier or a release: it reads what sema wrote on the HIR.

## The four tiers

| Tier | An object lands there when | Allocator | Released by | Header |
|---|---|---|---|---|
| **Stack** | it never leaves its block | LLVM `alloca` | frame pop | none |
| **Arena** | it leaves its block but not its frame | inlined bump pointer | `axle_arena_reset_to_mark` | none |
| **Heap (owned)** | neither of the above | `malloc` | the destructor, then `free` | none |
| **Shared** | the program writes `share new T(...)` | `axle_shared_alloc` | count at zero, the destructor, then `axle_shared_free` | 16 B |

Four precisions the table leaves out:

- **Arena.** The object's class must have a teardown that can be registered. A
  confined `new T[n]` of plain scalars lands there too (`ArenaBump`). A chunk that
  runs out goes through `axle_arena_alloc_slow`.
- **Heap.** A large `T[]` buffer uses the huge tier
  ([`tiers/huge-alloc.md`](tiers/huge-alloc.md)).
- **Shared.** Only `share new` chooses the tier. A plain `new T(...)` put into a
  `Shared<T>` slot is refused (E0034).
- **Rewind.** Its cost is the chunks taken since the mark. Codegen never emits the
  whole-pool `axle_arena_reset`.

### Lifecycle of one allocation

```text
                          new T(...)                         share new T(...)
                              │                                     │
                    escape analysis (sema)                          │
          ┌───────────────────┼───────────────────┐                 │
          ▼                   ▼                   ▼                 ▼
  HIR  StackAlloc         ArenaAlloc          HeapAlloc         SharedAlloc
          │                   │                   │                 │
          │     codegen: lower_alloc, dispatched on AllocKind       │
          ▼                   ▼                   ▼                 ▼
       alloca            bump pointer          malloc        axle_shared_alloc
          │                   │                   │           (16 B header)
          ▼                   ▼                   ▼                 ▼
      frame pop         reset_to_mark       destructor,      strong 0: destructor
   StackDtor first,   finalizers first,      then free       weak 0:     block freed
   if T has drop()      last in first out
```

Each column is one variant: `HirExprKind::{StackAlloc, ArenaAlloc, HeapAlloc, SharedAlloc}`.
[`tiers/overview.md`](tiers/overview.md) follows the arrows in detail.

### How the tier is picked

Two passes of `hir_passes::escape` do it: a collector that marks every allocation
forced to outlive its scope, then a promoter that rewrites the others.

| Rule | Consequence |
|---|---|
| Both promotions read one alias map, `OriginMap` | the stack and the arena agree on which allocation a name reaches |
| The map sees through `Cast`, `Local`, `Field`, `SafeField`, `Index`, `Deref`, `AddrOf`, the tail of a block, and every arm of a choice | `let x = obj.field.subfield` or `let x = { ...; new T() }` does not by itself stop a promotion |
| Only the tail of the function's own body is an implicit return (`is_fn_body_tail`) | the tail of a nested block can still be promoted, when the name it feeds stays in the frame |
| A loop whose arena allocations die with the iteration gets its own mark | it rewinds at every exit edge of its body; the function's rewind covers the rest |

Any other way a value leaves a block is followed to the tail of that block, so no
arena pointer leaves the frame.

## Releases

`hir_passes::drop_insertion` writes a release for each owning name at **every** exit
of its scope: the end of the block, `return`, `throw`, `break` and `continue`.

```text
 {                              names owned here
     let a = new Node();        [a]
     defer log("bye");          [a, defer]
     let b = new Node();        [a, defer, b]
     if (stop) { return; }      ──► release b, run the defer, release a
 }                              ──► release b, run the defer, release a
```

A `defer` joins the same list where it was written, so its body and the releases
run in one reverse order ([`runtime/defer.md`](runtime/defer.md)).

### Which statement releases what

The binding's `HirType` chooses the statement.

| Statement or expression | Releases |
|---|---|
| `HirStmtKind::DropOwnedObject` | an owned heap object: destructor, then free |
| `HirStmtKind::DropTraitObject` | a `Trait` value: dispatch on `__type_id`, then the same two steps |
| `HirStmtKind::StackDtor` | a stack object whose class has a `drop()`; a struct local whose fields hold storage, over its address. Nothing is freed |
| `HirStmtKind::DropEnumPayload` | the payload of an enum local, chosen by its tag |
| `HirStmtKind::FreeArray { element_cleanup }` | a dynamic array whose elements owe something, then its buffer |
| `HirStmtKind::DropArray` | a dynamic array of plain values, by libc `free` or `__axle_runtime_huge_free` |
| `HirStmtKind::StringFree` | an owned string |
| `HirExprKind::RefcountDec`, `HirExprKind::WeakDec` | one strong or one weak count |
| `HirStmtKind::CloseStdlibHandle`, `HirStmtKind::CancelFutureHandle` | a stdlib handle; the handle of a task nobody awaits |
| `HirStmtKind::Free` | what the program releases by hand, `drop x;` |

`ArrayElementCleanup` says what each element gets before its buffer goes:

| Element | Variant |
|---|---|
| `Shared<U>`, `Weak<U>` | `RefcountDec`, `WeakDec` |
| a class, with or without a `drop()` | `DtorThenFree(class)` |
| a `Trait` | `TraitObject(trait)` |
| a struct whose fields hold storage | `ValueDtor(struct)`, on the slot's address |
| an owned `string` | `FreeString` |
| an inner `T[]` the array alone reaches | `FreeBuffer` |
| anything else | `None` |

[`tiers/element-cleanup-walk.md`](tiers/element-cleanup-walk.md) holds the proof each
variant needs.

### Why a value is released once

Every release is filed in one ledger, on the **storage** and not on the name. The
ledger grants at most one release for each storage
([`../sema/ownership-engine.md`](../sema/ownership-engine.md)).

| Case | What keeps it to one release |
|---|---|
| `let a : T[] = b` | `a` joins the storage of `b`, and files no release of its own |
| an enum copied by `let b = a` | the pair is one value with one owner, so its payload is released once |
| a store into an enum local | the payload it displaces is released by its **old** tag, from a copy taken before the store ([*Local reclaim*](../sema/transforms/drop-insertion/reclaim.md)) |
| a tail store in a `void` function | the store goes back among the statements (`HirBlock::settle_result_as_statement`), so it is not read as a value the exit must keep |
| an object stored into a field | the container releases it. Where a second holder is possible, the whole class family is counted ([sharing](../sema/ownership-engine.md#multiplicity-what-the-ceiling-cannot-see), [the verdict](../sema/analyses/lowering-stamps/layout-and-dispatch.md)) |

A `Shared<T>` stays off that ledger, because it is released as many times as it is
held. Its rule is the next section.

### What an exception releases

Every site that can raise carries, on its own unwind edge, the releases owed at that
point. `walker_ops::stamp_throwing_calls` takes the snapshot, and codegen replays it.

| Site | Where the releases are stamped |
|---|---|
| a call | its `CallEffect` |
| an allocation that runs a constructor | the node's `UnwindEdge` |
| an `Await` or an `AwaitTimeout` | the node's `UnwindEdge` |
| a launch the platform refuses | the node's `UnwindEdge` |

| The exception goes | Released |
|---|---|
| to a `try` of the same function | what the body of that `try` declared ([`runtime/unwind-floor.md`](runtime/unwind-floor.md)) |
| out of the function | everything the frame still owns ([`runtime/propagated-exception.md`](runtime/propagated-exception.md)) |

`try (a : T = init; ...) { ... }` has no statement kind of its own. Lowering writes
`{ let a = init; defer a.close(); ... body }`, so its closes are ordinary `defer`
bodies: reverse order, on every exit, a `throw` included.

## `Shared<T>`: one count per holder

`refcount_balance` writes the increments, then `drop_insertion` writes the
decrements. Each new holder gets a count, because each holder gives one back.

| The handle is | Increment | Matching decrement |
|---|---|---|
| bound: `let q = p`, `let q = obj.shared`, `arr[i]`, `*p` | at the `let` | the scope exit of `q` |
| reassigned: `q = p` | on the new value, before the old one is decremented | the scope exit of `q` |
| stored: `obj.f = p`, `arr[i] = p` | at the store | the teardown of the field or the element |
| put in a struct literal or an enum payload | at the literal | the release of the struct or the enum |
| returned, from a parameter or a projection | at the `return` | the caller's, who owns a call's result |
| returned, from a local | none | none: that exit skips the local's decrement |
| fresh: `share new T(...)`, a call's result | none, it starts at 1 | the scope exit of its holder |

A store counts the same whether it is a statement or the tail of a block, such as a
constructor with one line (`Walker::balance_assign`).

### Values that no statement can count ahead of time

| Value | Why | Becomes |
|---|---|---|
| `flag ? a : b`, `a ?? b`, `match`, `match type` | the handle taken is known at run time | each arm raises its own |
| `slots[next()]` | writing it twice would run `next()` twice | `{ let t = slots[next()]; RefcountInc(t); t }` |

The arms are the ones `HirExpr::value_leaves` names, through any nesting. A widening
to `Shared<T> | null` around the choice is seen through:

```text
slot.tag = (flag ? a : b) as Shared<T> | null
                               │
           own_value ──► the cast ──► the choice ──► each arm:  a ──► inc(a); a
                                                                b ──► inc(b); b
```

Without a count from the arm, the scope exit would give back a count that belongs to
`a` or to `b`, and the object would be freed under its holder. The rule is in
`crates/2-sema/axle_sema_passes/src/hir_passes/memory/refcount_balance/owned_value.rs`.

The pairing holds by construction: no pass counts increments against decrements.

Guard: the `ALLOC_BALANCED` samples of the integration corpus.

## Moving between owners

**`own` and `Shared<T>`.** `share x` and `unshare s` are the HIR variants
`ShareOwned` and `TryUnwrapShared`, emitted by `alloc/transitions.rs`. Both consume
their operand:

- a later read of it is refused (E0501);
- `drop_insertion` files no release for it, because the lowering reclaims its storage.

**Enums.** A payload-bearing `enum` is a value: an inline `{ tag, storage }` sized to
its largest variant, never allocated on the heap. `HirType::enum_payload_owns_resource`
is the one predicate that says which payloads owe a release: `string`,
`HeapOwned<User>`, `Shared<U>`, `Weak<U>` and a dynamic `T[]`.

**Destructors outside the heap.** Both run the class's destructor without a `free`:

| Object | When |
|---|---|
| on the stack | at frame pop, by a direct call to `<class>::__dtor(ptr)` |
| in the arena | at the rewind, before the chunks are recycled |

An arena object is registered with `axle_arena_push_finalizer` once its constructor
has run, and the list drains last in, first out. Plain data registers nothing
([`tiers/arena.md`](tiers/arena.md#destructors-on-rewind--a-registration-not-a-walk)).

### Strings

A `string` made by a `#[axle_native]` function belongs to its caller.
`hir_analyses::ffi_string_ownership` stamps `owns_ffi_string` on the local, and
`axle_string_free` runs at the scope exit and at each turn of a loop.

| What happens to the string | The flag |
|---|---|
| read, or lent to a callee proven not to keep it | kept |
| given to an `own` parameter, stored, or returned | withheld |
| handed to a callee nothing is known about | withheld |
| its local is reassigned | withheld |

- A withheld flag leaks. It never leaves a dangling pointer.
- One reassigned shape is still released: the **accumulator**, `s = s + x`.
  `drop_insertion` releases the value each store replaces, and the last one at the
  scope exit (`StringFree`) unless a `return` hands it out.

Which callee is trusted, and why:
[`ffi-string-ownership.md`](../sema/analyses/effects/ffi-string-ownership.md).

A collection's `string[]` field releases its elements when it is listed in
`HirProgram::owned_string_array_fields`. An element that a mutator overwrites is
released by `HirStmtKind::ReclaimSlot`, with the same `ArrayElementCleanup`.

### Launches

A task owns or co-owns each argument for its whole run, or the frame waits for it.

| Argument | Who releases it |
|---|---|
| a `Shared<T>` | both: the count is raised at the launch, and the worker gives it back |
| an owned value the frame never names again | the worker; the frame's release is withheld |
| a field of an owned object, `spawn work(j.ds)` | the worker releases the whole object, when the launch is its only use and the target keeps nothing of it; otherwise the object is lent |
| a stdlib handle | nobody: it is left open, unless the frame awaits its tasks |
| an object or a handle whose tasks are awaited on every path to a normal exit | the frame, after the awaits (`AllocEscape::EscapesToJoinedTasks`); a path that raises leaves it unreleased |
| anything else | it stays with the frame |

One stamp carries the answer: `HirSpawn::handover`, written by `hir_passes::escape`,
read by `drop_insertion` and by codegen. The exact conditions are in
[`concurrency.md`](../codegen/lowering/concurrency.md#the-task-owns-its-arguments-for-its-whole-run).

## What the runtime guarantees

### When something goes wrong

| Event | Answer |
|---|---|
| a strong or weak count overflows or underflows | abort, in every build; a count never wraps |
| `axle_shared_alloc`: the size wraps, or memory runs out | abort. It never returns null, so the allocation folds into the caller with no exception check after it |
| `axle_arena_alloc_slow`: a chunk is refused | null, and codegen aborts with `arena allocation: out of memory` before the constructor stores through it |
| the task handle sequence runs out (`NEXT_SEQUENCE`, minted only by `handle_bind::mint_handle`) | abort with a diagnostic; an id a program holds is never reused |
| an exception nobody catches | `axle_unhandled_exception` prints the class and the message, frees the arena (`axle_arena_free_all`), then calls `exit(1)` |

A refused arena chunk also raises `IllegalStateException`, which the abort leaves
unobserved. Recovering from it would need a check after the slow call, and that would
make every function using the arena one that may throw.

### Entry by entry

| Entry | Guarantee |
|---|---|
| the last strong release | an `Acquire` fence runs before the destructor and the free, so no thread still writes to that memory |
| `axle_shared_free(ptr)` | reads the size from the header; the call passes none, so the two cannot disagree |
| `axle_string_free(ptr)` | releases what `AxleString::from_rust` made; the signature says owned or borrowed, and codegen emits the call for owned results only |
| `__axle_runtime_huge_calloc(nmemb, size)` | answers zeroed memory, from `mmap` or from libc `calloc`; the product is checked |
| `axle_native_throw` | keeps the class name even when the registry does not know the class. Its own line on stderr needs the verbose flag; the report of an uncaught exception does not |
| `axle_arena_reset`, `axle_arena_allocate` | for Rust-side callers only. The reset is safe on an empty arena, and `axle_arena_allocate(0)` answers null |
| `last_raised` | a test readback, compiled under `cfg(any(test, debug_assertions))`; a release archive does not hold it |

### The shared header

```text
[ strong : AtomicU32 │ weak : AtomicU32 │ size : u64 ] [ payload ... ]
  └─ 0: destructor     └─ 0: block freed   └─ rebuilds the deallocation Layout
```

All the strong references together hold one weak count, so the block outlives its
payload while a `Weak<T>` remains
([`tiers/shared-refcount.md`](tiers/shared-refcount.md)).

### Locks

The registry behind `synchronized` cleans itself. Each entry counts the acquisitions
still open (`refs`), and the last `axle_mutex_unlock` removes it, so the registry
holds only the locks in use. `axle_mutex_destroy` removes an entry nobody holds. No
sema pass emits `HirStmtKind::MutexDestroy`, the statement that would call it.

## Where to read next

### `tiers/`: where an object lives

| Page | Answers |
|---|---|
| [`tiers/overview.md`](tiers/overview.md) | how the four tiers compare, and how one is picked |
| [`tiers/stack.md`](tiers/stack.md) | what a frame slot can hold |
| [`tiers/arena.md`](tiers/arena.md) | the bump allocator, its marks and its finalizers |
| [`tiers/heap.md`](tiers/heap.md) | an owned object, from `malloc` to `free` |
| [`tiers/huge-alloc.md`](tiers/huge-alloc.md) | large buffers on huge pages |
| [`tiers/shared-refcount.md`](tiers/shared-refcount.md) | `Shared<T>` and `Weak<T>` |
| [`tiers/dynamic-arrays.md`](tiers/dynamic-arrays.md) | the shapes of `new T[n]` |
| [`tiers/element-cleanup-walk.md`](tiers/element-cleanup-walk.md) | what each element gets before its buffer is freed |
| [`tiers/parameter-buffer-release.md`](tiers/parameter-buffer-release.md) | who releases a buffer a parameter names |
| [`tiers/inline-array-stores.md`](tiers/inline-array-stores.md) | a `T[N]` stored into a slot |

### `ownership/`: who holds it

| Page | Answers |
|---|---|
| [`ownership/keywords.md`](ownership/keywords.md) | `mut`, `own`, borrowed |
| [`ownership/flow-lattice.md`](ownership/flow-lattice.md) | the state of a name along the flow, and E0501 to E0506 |
| [`ownership/transitions.md`](ownership/transitions.md) | `share` and `unshare` |
| [`ownership/aggregates.md`](ownership/aggregates.md) | how a struct, an array or an object is owned, lent and shared; its header marks which part is code |
| [`ownership/escape-analysis.md`](ownership/escape-analysis.md) | what goes on the stack |
| [`ownership/arena-promotion.md`](ownership/arena-promotion.md) | what goes in the arena |
| [`ownership/call-retention.md`](ownership/call-retention.md) | what a callee keeps |
| [`ownership/fresh-call-results.md`](ownership/fresh-call-results.md) | what a call's result owns |

### `runtime/`: what happens on the way out

| Page | Answers |
|---|---|
| [`runtime/destructors.md`](runtime/destructors.md) | index of teardown: who releases what, and where |
| [`runtime/synthesised-destructors.md`](runtime/synthesised-destructors.md) | the destructor a class gets without writing one |
| [`runtime/explicit-drop.md`](runtime/explicit-drop.md) | `drop x`: what it accepts and what it refuses |
| [`runtime/defer.md`](runtime/defer.md) | `defer` and its order among the releases |
| [`runtime/exit-chain.md`](runtime/exit-chain.md) | the steps of a clean function exit |
| [`runtime/unwind-floor.md`](runtime/unwind-floor.md) | which `try` receives an exception, and how far a site releases |
| [`runtime/propagated-exception.md`](runtime/propagated-exception.md) | what an exception leaving a `try` or the frame owes |
| [`runtime/task-and-thread-results.md`](runtime/task-and-thread-results.md) | launch arguments and results |
| [`runtime/allocator-routing.md`](runtime/allocator-routing.md) | which allocator a tier reaches |
| [`runtime/block-cache.md`](runtime/block-cache.md) | the thread-local block recycler |
| [`runtime/abi-attributes.md`](runtime/abi-attributes.md) | the attributes a pointer parameter earns |

### Beside this folder

| Question | Page |
|---|---|
| How is a double free made impossible? | [`../sema/ownership-engine.md`](../sema/ownership-engine.md) |
| Can an allocation be recycled? Yes, for `Shared<T>` blocks and string buffers | [`runtime/block-cache.md`](runtime/block-cache.md) |
| Can it be avoided? Yes, for a child that lives and dies with its parent | [`../sema/analyses/object-layout.md`](../sema/analyses/object-layout.md) |
| How many allocations did my program make? `axle build --alloc-stats` prints the tally at exit | [`../overview/introspection.md`](../overview/introspection.md) |

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Automatic cycle detection | Not implemented. A cycle made only of `Shared<T>` edges leaks; the user breaks it with `Weak<T>` | A sema analysis that stamps weak edges |
| Promotion of long-lived collection elements to `Shared<T>` | Not implemented. The user writes `share new T(...)` | A sema analysis over collection lifetimes, feeding the `SharedAlloc` tier |
| An arena scope of the program's own (`arena { ... }`) | Not implemented. The arena rewinds per function and per loop only | A block form in the parser, then a mark per block in `hir_passes::escape` and `loop_arena_scope` |
| A refcount imbalance reported at compile time | None. The final reading of finished bodies ([`final_release`](../sema/ownership-engine.md)) makes no storage for a counted handle, so it does not judge one | A balance rule per name in that reading, which returns and `Consumes` parameters respect |
