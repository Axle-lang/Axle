# Memory model

The Axle memory model on one page.

Axle rejects **both** GC and user-facing borrow checker. Instead:

- **Ownership** is expressed with 2 prefix keywords on parameters (`mut`, `own`) plus the `Shared<T>` type wrapper for refcounted handles. Default (no prefix) = borrowed read-only. See [`ownership/keywords.md`](ownership/keywords.md).
- The **storage tier** (stack / arena / heap / shared) is picked by the compiler via escape analysis.
- **Cleanup** is deterministic: RAII + `defer` + destructors, never a GC pause.

## The four tiers

| Tier | When | Allocator | Cleanup | Header |
|---|---|---|---|---|
| **Stack** | Object proven local (doesn't escape) | LLVM `alloca` | Frame pop | none |
| **Arena** | Request-scoped, ≥1 lifetime crossing | inlined bump pointer (`axle_arena_alloc_slow` on chunk exhaustion) | `axle_arena_reset_to_mark` (O(chunks-since-mark); codegen never emits the whole-pool `axle_arena_reset`) | none |
| **Heap (owned)** | `new T(...)` that's neither stack nor arena | `malloc` (single objects; large `T[]` buffers use the huge tier — see [`tiers/huge-alloc.md`](tiers/huge-alloc.md)) | `free` / dtor | none |
| **Shared** | Long-lived collections, threaded `spawn`, ctor return | `axle_shared_alloc` | refcount → `axle_shared_free(ptr)` | 16 B (strong + weak `AtomicU32` + payload `size`) |

The HIR has one variant per tier (`HirExprKind::{StackAlloc, ArenaAlloc, HeapAlloc, SharedAlloc}`). Codegen routes each through `alloc/heap.rs::lower_alloc`, which dispatches on an internal `AllocKind`.

## Navigation

- [`philosophy.md`](philosophy.md) — why no GC / no borrow checker
- [`tiers/`](tiers/) — one file per tier (stack, heap, huge-alloc, arena, shared-refcount) + overview
- [`ownership/`](ownership/) — keywords, escape analysis, flow lattice E0501-E0508, `own ↔ Shared<T>` transitions
- [`runtime/`](runtime/) — allocator routing, the block recycler, destructors + defer, ABI parameter attributes
- **Not allocating twice** — the tier a site got says which allocator it
  reaches, not how often it reaches it. A churn loop's `alloc` / `free` pairs
  are intercepted by a thread-local size-classed recycler shared by the
  `Shared<T>` tier and by string buffers:
  [`runtime/block-cache.md`](runtime/block-cache.md).
- **Not allocating at all** — an owned child that lives and dies with its
  parent needs no allocation of its own. Which ones qualify, and how the
  remaining fields are then packed:
  [`../sema/analyses/object-layout.md`](../sema/analyses/object-layout.md).
- **Measuring it** — the tier a site got is static and readable from the HIR;
  how many times that site *ran* is not. `axle build --alloc-stats` counts the
  produced program's allocations (stdlib and runtime included) and prints the
  tally at exit: [`../overview/introspection.md`](../overview/introspection.md).

## Pipeline guarantees

Each statement below is an invariant the memory subsystem upholds end-to-end :

- **Four storage tiers**, one HIR variant each (`StackAlloc` / `ArenaAlloc` / `HeapAlloc` / `SharedAlloc`). The tier is chosen by sema ; codegen transcribes.
- **Escape analysis** runs as a two-pass collector + promoter (`hir_passes::escape`). A shared `OriginMap` peels `Cast` / `Local` / `Field` / `SafeField` / `Index` / `Deref` / `AddrOf` / `Block`-tail chains, so both stack and arena promotion see the same alias graph. The arena frame-escape walker treats only the **function-body** block's tail as an implicit-return escape (`is_fn_body_tail`); a nested value-position block's tail is promotable when the binding it feeds does not itself escape — every value-out path that reaches a block is peeled to its tail by the `Block` arm of the alloc collector, so the refinement stays sound (no arena pointer leaves the frame).
- **Cleanup** for every owning binding is inserted by `hir_passes::drop_insertion` at each exit edge of its scope : fall-through, `Return`, `Throw`, `Break`, `Continue`. A source `defer` joins that same per-block list at the point it was written, so its body and the releases interleave in one reverse-registration order (see [`runtime/destructors.md`](runtime/destructors.md#defer)). Classification is driven by the binding's `HirType` and emits one of `HirExprKind::RefcountDec` (for `HeapShared`), `HirStmtKind::Free` (libc `free` on a dynamic `T[]` / heap object), `HirStmtKind::FreeArray { element_cleanup }` (a dynamic array whose elements carry an `ArrayElementCleanup` of `RefcountDec` / `DtorThenFree(class)` / `FreeString` / `None`), `HirStmtKind::StringFree`, `HirStmtKind::MutexDestroy`, `HirStmtKind::StackDtor` (a stack-promoted class with a `drop()`), `HirStmtKind::DropOwnedObject` (dtor-then-free on an owned heap object), `HirStmtKind::DropArray` (tier-aware heap-array teardown: libc `free` vs `__axle_runtime_huge_free`), or `HirExprKind::WeakDec` (a `Weak<T>` binding's weak-half release).
- **Refcount balance** : `hir_passes::refcount_balance` inserts `RefcountInc` at every alias site of a `HeapShared` binding — a `let q = p` decl whose init is a bare local or a *pure projection* of one (`let q = obj.shared` (`Field`), `let q = arr[i]` (`Index`), `let q = *p` (`Deref`)), a `q = p` reassignment (inc of the new referent + dec of the old one at the site), a **co-ownership store** into a `Field` / `Index` lvalue (`obj.f = p`, `arr[i] = p`), whose matching dec is the owner's field / element teardown, a struct literal field (`Holder { s: p }`, released by the struct's destructor), and a **`return`** of a parameter or a projection — the caller binds a call result as a sole owner and releases it, so the value handed back carries a count of its own; a returned local needs none, its scope-exit dec being skipped at that exit. `Walker::balance_assign` covers both a statement assignment and a store in a block's tail-**result** position (a single-expression constructor / method body), so the co-own inc never depends on statement shape. The projection forms each create a fresh strong reference that `drop_insertion` will `RefcountDec` at scope exit, so each needs a matching inc or the dec frees the object out from under the field / element it still lives in (premature free). A projection chain carrying a side effect (a `Call`) is left un-inc'd — it cannot be re-evaluated for the inc without re-running the effect, and a fresh-allocation init already starts the count at 1. The `ownership::flow` tracker counts per-binding retains/releases (`retain_counts` / `release_counts`, outside the `BindingState` lattice) and emits **E0508** when they don't balance.
- **Origin collapse** : `hir_passes::drop_insertion` resolves each new binding's init through the shared `OriginMap` ; bindings that alias an already-tracked origin do not receive an independent cleanup, eliminating the double-free on `let a : T[] = b`.
- **Per-loop arena scope** : loops whose body's `ArenaAlloc`s are provably iteration-local pack the arena mark inline at body entry and emit `axle_arena_reset_to_mark` at every exit edge of the body. Outer-function whole-pool release remains the catch-all.
- **`own ↔ Shared<T>` transitions** : `Shared::wrap(own x)` and `Shared::try_unwrap(s)` are dedicated HIR variants (`ShareOwned` / `TryUnwrapShared`). The flow lattice models **both** as consuming their operand (a later read surfaces E0501), and `drop_insertion` excludes a transition-consumed local from scope-exit cleanup (the lowering reclaims its storage), so the binding is released exactly once. Codegen emits both in `alloc/transitions.rs`.
- **`StackAlloc` destructors** : a user class with a `drop()` promoted to the stack runs its destructor at frame pop via the `StackDtor` cleanup kind. Codegen emits a direct `<class>::__dtor(ptr)` without `free`.
- **Enum payload inline union** : a payload-bearing `enum` is a value type — an inline tagged union `{ tag, storage }` sized to the largest variant, never heap-allocated. An owning (`string`) payload field is freed by a tag-keyed `HirStmtKind::DropEnumPayload` at scope exit (switch on the tag, free the active variant's owned fields). Drop-insertion registers the local as a single value-owner (the same origin-collapse that protects `T[]`), so a `let b = a` alias frees the inline string exactly once. An owning payload field — `string`, `HeapOwned<User>`, `Shared<U>`, `Weak<U>`, or a **dynamic** `T[]` — is routed to its own teardown by that tag switch; the owning set is the single predicate `HirType::enum_payload_owns_resource`.
- **Mutex registry hygiene** : the runtime mutex registry is self-evicting — each entry carries a `refs` liveness count and the final `axle_mutex_unlock` drops it to zero and evicts the entry, so the registry never grows past the set of locks held **concurrently**. `axle_mutex_destroy` is a defensive, idempotent removal, not synthesised at scope exit.
- **String FFI ownership** : strings returned from a `#[axle_native]` shim flagged `owns_ffi_string` (stamped by `hir_analyses::ffi_string_ownership`) are released by `axle_string_free` at scope exit and per loop iteration. The flag is conservatively dropped when the buffer moves out — an argument to an `own` parameter, to an unresolvable callee, or to **any method call** (a method may park the argument in a field it owns, with no ownership annotation to say so) ; a dropped flag leaks (memory-safe), never dangles. A reassigned local is refused the flag, and the one reassigned shape whose values are all provably its own — a **string accumulator** (`s = s + x`) — is `drop_insertion`'s instead (`string_reclaim`): each store releases the value it superseded once the new one is computed, and the final value is released at scope exit (`StringFree`) unless a `return` hands it out.
- **Refcounted / dtor-bearing / owned-string array elements** : `T[]` whose element is `Shared<U>` or a user class with a `drop()` walks the elements before `libc::free(arr)` ; refcount headers and destructors fire per slot. A collection's stamped owned `string[]` backing field (`HirProgram::owned_string_array_fields`) walks the same way with an `axle_string_free` per non-null slot (`ArrayElementCleanup::FreeString`); a displaced element (overwrite of a live slot in a mutator) is dropped by a `HirStmtKind::ReclaimSlot` carrying the same disposition.
- **Launch arguments** : a task owns or co-owns every argument for its whole run. A `Shared<T>` is co-owned (raised at the launch, dropped by the worker); an owned value the launching frame never names again is handed over (the worker releases it, the frame's release is withheld); a stdlib handle is left open; anything else stays with the frame. One stamp, `HirSpawn::handover`, written by `hir_passes::escape` and read by `drop_insertion` and codegen — see [`../codegen/lowering/concurrency.md`](../codegen/lowering/concurrency.md#the-task-owns-its-arguments-for-its-whole-run).
- **Unwind-edge cleanup stamps** : every throwing call site — plus every ctor-invoking allocation expression, every `Await` / `AwaitTimeout` (an await polls for a task's or a coroutine's throw exactly like a throwing call) and every launch (a task or `Thread::run` launch the platform refuses raises) — carries its active owned-local cleanups on **its own unwind edge** (stamped by `walker_ops::stamp_throwing_calls` onto the `CallEffect` of a call and the node's `UnwindEdge` for the rest) ; codegen re-emits them on the no-enclosing-`try` unwind edge so a propagated exception releases what the abandoned scope owned. See [`runtime/destructors.md`](runtime/destructors.md#owned-local-cleanup-on-a-propagated-exception).

## Allocation / liberation pipeline

```
sema.escape → HIR alloc-kind → codegen.lower_alloc → runtime allocator
                   │                                          │
                   ├── StackAlloc  → alloca                  ─→ frame pop
                   ├── ArenaAlloc  → inlined bump            ─→ axle_arena_reset_to_mark (per-fn + per-loop rewind) / axle_arena_free_all (process exit, unhandled throw)
                   ├── HeapAlloc   → malloc                  ─→ free / dtor
                   └── SharedAlloc → axle_shared_alloc (16 B refcount header)        ─→ refcount_dec → axle_shared_free
```

Escape analysis runs as a two-pass collector + promoter in `crates/2-sema/axle_sema/src/hir_passes/memory/escape/`. The shared `OriginMap` peels `Cast` / `Local` / `Field` / `SafeField` / `Index` / `Deref` / `AddrOf` / `Block`-tail chains, so `let x = obj.field.subfield` (and `let x = { …; new T() }`) does not by itself prevent promotion of the inner alloc.

## Known incomplete paths

Items intentionally outside the current memory subsystem :

- **Automatic cycle detection** — strong refcounting alone does not break cycles, and the compiler does not detect them. A cycle whose every edge is `Shared<T>` (strong) leaks its backing storage. The tool to break a cycle by hand exists — `Weak<T>` (see below) — but choosing the weak edge is the user's responsibility; there is no automatic cycle collector.
- **`Weak<T>` references** — implemented (`HirType::HeapWeak`, `crates/4-runtime/axle_runtime/src/mem/shared/refcount.rs`). The 16-byte header is `[strong: AtomicU32 | weak: AtomicU32 | size: u64]` — both counts fit in `u32`, so the weak slot was added at **zero ABI cost**. `shared.downgrade()` mints a non-owning `Weak<T>` (`axle_shared_downgrade`); `weak.upgrade()` returns `Nullable<Shared<T>>` (`axle_weak_upgrade`, null once the payload dropped); the block is reclaimed when both counts reach 0. See [`tiers/shared-refcount.md`](tiers/shared-refcount.md).
- **Auto-promotion of long-lived collection elements to `Shared<T>`** — collections that outlive their container's frame would benefit from automatic refcount conversion of their elements. The current contract requires the user to opt in via the `Shared<T>` annotation or `new shared T(...)` constructor.
- **Per-scope arena pinning** — `arena { … }` nested blocks (sub-arena with its own reset boundary) are not implemented. The granularity is per-function and per-loop only.
- **Destructors on arena objects** — `axle_arena_reset` is a bulk free by design ; per-object dtors do not run on reset. Classes owning OS resources must use `Shared<T>` or explicit `defer …close()`.
- **`try-resources`** — `try (a : T = init; …) { … }` is lowered by a desugar, `{ let a = init; defer a.close(); … body }`, so its closes are ordinary `defer` bodies that `drop_insertion` splices at every exit of the block (reverse declaration order, the throw path included). No `TryResources` node is built; one reaching codegen is a sema↔codegen drift, surfaced as a typed `internal_err(msg::TRY_RESOURCES_LEAKED_PAST_SEMA)` — never `CodegenError::Unsupported`.

## Runtime safety guarantees

- **Refcount increment** saturates or aborts on overflow — never silent wrap.
- **Last refcount drop** emits an `Acquire` fence before the destructor / free, blocking racy reads of soon-to-be-freed memory.
- **`NEXT_SEQUENCE`** (the global handle sequence) is overflow-checked.
- **`axle_shared_alloc`** uses `checked_add(HEADER_SIZE, user_size)`; the header offset cannot wrap. OOM **aborts** the process (`handle_alloc_error`) — the policy `Box::new` / `Rc::new` use — so it never returns a null the caller must test. A `new shared` OOM is unrecoverable by construction, and the abort is what lets the allocation fold in as an inlinable native-IR leaf with no post-alloc exception poll.
- **Arena OOM aborts too.** `axle_arena_alloc_slow` answers a refused chunk with null (raising `IllegalStateException` first, which the abort leaves unobserved), and codegen routes the slow-path call through the same checked-allocation door as `malloc`: a null aborts with `arena allocation: out of memory` before the constructor stores through it. Recovering would need a poll after the slow call, which would make every arena-allocating function one that may throw.
- **`axle_shared_free(ptr)`** recovers the original allocation size from the header. The codegen call site carries no `size` argument, so it cannot drift from the alloc-time value.
- **`axle_native_throw`** keeps the class name when the registry cannot place it, so the terminal report still names the exception, rather than entering UB. A miss against an *empty* registry is a program with no handler of its own — codegen emitted no prologue for it — and says nothing on stderr; a miss against a populated one is the gap, and says so.
- **`axle_unhandled_exception`** calls `axle_arena_free_all` before `exit(1)` — no thread-local arena chunks leak at abnormal termination.
- **Refcount header** is 16 B: a strong `AtomicU32`, a weak `AtomicU32`, and the user-payload `size` (`u64`, used to rebuild the dealloc `Layout`). The strong refs collectively hold one implicit weak (the `Arc` / `Weak` model): the payload is dropped at strong 0, the block freed at weak 0. See [`tiers/shared-refcount.md`](tiers/shared-refcount.md).
- **`axle_string_free(ptr)`** releases buffers produced by `AxleString::from_rust`. The owned vs. borrowed direction is split at the FFI signature, not at runtime — codegen emits the call site for owned returns.
- **`axle_arena_reset`** recycles the tracked chunks (held in a `Vec` / freelist on the Rust side, not an in-band linked list) and resets the bump cursor; it is safe to call on an empty arena.
- **`huge_calloc`** honours `zeroed: true` on its `malloc` fallback path.
- **Ownership walker** descends into the bodies of `Throw`, `TryCatch`, `TryResources`, `Synchronized`, `SuperCall` and `Defer`.
- **`axle_arena_allocate(0)`** returns `null`; no header is consumed.
- **Test-only state.** `last_raised::set` is gated behind `#[cfg(test)]`; no test-helper symbol ships in production artefacts.

