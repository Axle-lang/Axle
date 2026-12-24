# Shared — atomic refcount

**What.** The `Shared<T>` tier: a heap block with an atomic strong count and an
atomic weak count, in front of the payload. Several owners can hold the same
block, and the last strong release frees the payload.

**Why.** Some objects outlive the frame that made them and have several owners:
a node in a long-lived graph, a value passed through `spawn`, or a value returned
by a constructor. A refcount is the cheapest way to share them safely across
threads. The atomic counts keep the block from being freed under a reader, but
the payload itself is not synchronised (see the cross-thread table below).

**How.** `share new T(...)` allocates the block and sets both counts to one. Each
alias adds a strong count, and each scope exit drops one. The last strong drop
runs the destructor, and the block is freed when the weak count reaches zero.

## Surface syntax

`Shared<T>` is a **type-constructor** (capital S, not a keyword qualifier). Produce values via the constructor sugar `share new T(...)`:

```axle
let p : Shared<Cell> = share new Cell(42)
let q = share new Cell(7)              // type inferred as Shared<Cell>

class Pool {
    entries : List<Shared<Entry>>
}

fn process(cache : Shared<Cache>) { … }
```

Sema lowers `Shared<T>` to `HirType::HeapShared(T)` via `SHARED_TYPE_NAME` in [`naming.rs`](/crates/0-base/axle_hir_core/src/naming.rs); the `share new T(...)` form emits `HirExprKind::SharedAlloc`. `share` is a contextual verb, not an ownership qualifier, and `shared` is an ordinary name (cf. [`../ownership/keywords.md`](../ownership/keywords.md#shared-is-a-type-not-a-qualifier)).

### Canonical element form

The element `T` inside `HeapShared(T)` / `HeapWeak(T)` is the **bare** payload type — for a class, `User(id)`, **not** `HeapOwned(User(id))`. The `HeapShared` / `HeapWeak` wrapper *is* the reference wrapper for the class block; a second owning layer would be redundant, and it is not what the runtime value carries: `share new C` (`AllocShape::Shared`), `share`, and `downgrade` all stamp a bare `User(id)` inner.

The type-annotation resolver enforces the same form. A class name resolves to `HeapOwned(User(id))` because Axle classes are reference types, so a naïve `Shared<Node>` resolution would nest to `HeapShared(HeapOwned(User(Node)))` — rendered `Shared<Node*>`, with a parasitic `*`. `types::resolve_ctx::resolve_builtin_generic` peels that redundant owning wrap (`peel_class_owner`) for the `Shared` / `Weak` wrappers, so an annotated `Shared<Node>` / `Weak<Node>` field, parameter, return, or local carries the identical `HeapShared(User(Node))` / `HeapWeak(User(Node))` a value carries. Annotation and value therefore unify directly: a `Weak<Node>` slot accepts a `Weak<Node>` value, and `Shared<Node> | null` renders as written. Non-class inners (struct `User(id)`, primitive, raw `Ptr`) pick up no such wrap and are unchanged.

**A `Shared<T[]>`** is an array allocated in the shared tier: `share new T[n]` types the `NewArray` as the handle, and `alloc_routing` stamps it `HirAllocStrategy::SharedAlloc` from that type. The block is `[strong | weak | size]` (the allocator's) followed by the array's own `[capacity | length]` and the elements, and the handle addresses the **array header** — so the refcount header stays at `handle - 16`, where every refcount primitive reads it, and nothing on the refcount side knows the payload is an array. The elements sit at `handle + ARRAY_HEADER_SIZE`: `HirType::peel_indexable` refuses the handle, and sema inserts a `CastKind::SharedArrayPayload` view at `s[i]`, `s[i] = v` and `s.length` (`hir_builder::expr::mem::shared_array`) — a reader that does not ask is a type error, never a wrong address. The view is never bound, so no binding of array type owns it. Elements must own nothing (the last dec calls no destructor, `class_id: None`, and `axle_shared_free` releases the block), and ask for no more alignment than `SHARED_ALLOC_ALIGN` — the payload's, which the array header preserves, so a SIMD vector wider than it is refused (`shared_array::element_over_aligned`), and `unshare` is refused: it copies a class payload (E0766).

**Instance methods on a `Shared<T>` receiver** are the payload's own: the handle is the payload's address (the header sits in front, `limits::SHARED_HEADER_SIZE`), so `calls::method::shared_receiver` wraps the receiver in a `CastKind::SharedPayload` view typed as the payload — for a struct payload, as the pointer to it, since a struct method takes `self` by address and the handle already is that address — which codegen emits as nothing. The view is never bound, and the handle's own node keeps its `Shared<T>` type, so every pass that reads the receiver still sees a counted handle. The coercion is **receiver-scoped** and borrow-only: a `self` / `mut self` method borrows the object while the handle keeps it alive, and an `own self` method is refused (E0504) — a blanket `HeapShared → HeapOwned` assignability rule would let a `Shared<T>` flow into an `own T` parameter a callee may `free`, double-freeing the shared block. An `own` **parameter** of type `Shared<T>` is co-ownership, not a move: the callee's store — or its `return` of the parameter — raises the count and the caller's handle stays live, so the ownership facts read its declaration as `Keep::Retained` (`Keep::declared`).

## Layout

```
[ AtomicU32 strong | AtomicU32 weak | u64 size ] [ user payload, 16-B aligned ]
                                                 ^ pointer handed to user code
```

Total header: 16 bytes, aligned on 16. The pointer handed to the user points at the payload, not the header. The header is recovered by subtracting `HEADER_SIZE` from the user pointer.

- `strong` — atomic strong count; retain/release. Reaches 0 → destructor (payload dropped).
- `weak` — atomic weak count; the strong refs collectively hold **one** implicit weak, so it starts at 1 and each live `Weak<T>` adds one. The **block** is freed only when this reaches 0 (`std::sync::Arc`/`Weak` model). Cycle-breaking: make one edge `Weak<T>` and the block is reclaimed when the strong owners drop.
- `size` — user-payload size in bytes, written once by `axle_shared_alloc` and read back on dealloc to rebuild the matching `Layout` without trusting a caller-supplied size.

A class with no field has an empty payload, and its block is the header alone: `axle_shared_alloc(0)` answers a counted block like any other. A `Shared<T>` handle is non-null by type, so its counts are read with no null guard.

The counts are `u32` (4 billion refs is unreachable before OOM), so adding `Weak<T>` kept the header at **16 bytes** and the payload 16-byte aligned — **zero ABI cost** vs the strong-only header.

## Public ABI

```
axle_shared_alloc(size)         → cache_alloc(size + 16) (thread-local block cache, global alloc on a miss); strong = 1, weak = 1, size = size
axle_refcount_increment(ptr)    → strong.fetch_add(1, Relaxed); abort on overflow (prev == u32::MAX, the Arc::clone policy)
axle_refcount_decrement(ptr)    → strong.fetch_sub(1, Release); returns 1 when strong hit 0
axle_shared_free(ptr)           → release the implicit weak: weak.fetch_sub(1); dealloc when 0
axle_shared_downgrade(ptr)      → weak.fetch_add(1); returns the same pointer as a Weak<T>
axle_weak_decrement(ptr)        → Weak<T> drop: weak.fetch_sub(1); dealloc the block when 0
axle_weak_upgrade(ptr)          → CAS-bump strong iff non-zero; returns ptr (Some) or null (None)
```

`axle_shared_free` takes the pointer only — the original allocation size is recovered from the header, so codegen can't pass a stale size and trigger a `Layout` mismatch.

**One layout, three owners kept in lock-step.** The header field offsets are the single sensitive datum shared across the FFI boundary, so they live once in `axle_common::limits` as `SHARED_STRONG_OFFSET` (`-16`, header offset 0), `SHARED_WEAK_OFFSET` (`-12`, offset 4), `SHARED_SIZE_OFFSET` (`-8`, offset 8) — all user-pointer-relative. The runtime `Header` struct (`shared_obj.rs`) is tied to them field-by-field with `offset_of!` asserts (in `refcount.rs`), and codegen addresses every header field through `axle_codegen_lowering::mem::object_header`, whose accessors ride the kernel's bounds-checked `FnBuilder::header_slot` — never a hand-written `-16` / `-12` / `-8`. A divergence on any side fails the build (the `offset_of!` asserts) rather than silently addressing the wrong counter.

Source: `crates/4-runtime/axle_runtime/src/mem/shared/refcount.rs`, `crates/0-base/axle_common/src/limits.rs`.

Inc uses `Relaxed`: the caller already holds a live strong reference, so
the block can't be freed under it, and the increment publishes nothing
another thread needs to observe in order. The cross-thread happens-before
is carried entirely by the decrement side — `Release` on every dec plus
an `Acquire` fence on the last drop — so the destructor sees a quiescent,
fully-published block. This is exactly `std::sync::Arc<T>`'s ordering
(Relaxed clone, Release drop, Acquire fence), no extra indirection; the
weaker increment drops a needless barrier on AArch64.

**OOM in `axle_shared_alloc` aborts the process** (`handle_alloc_error`, the same policy as `Box::new` / `Rc::new`), rather than raising a catchable exception. `share new T()` is therefore non-throwing on the allocation itself (a throwing *ctor* is still polled), so codegen emits no post-alloc `axle_has_exception` check — and `axle_shared_alloc` folds in as a self-contained native-IR leaf (`shared_obj.rs`), **inlining** every allocation. This is what closes the gap to `new`/`Rc::new`: no per-alloc PLT call, no poll. A `share new` OOM is unrecoverable by construction, matching the libc-malloc heap tier and the arena big-alloc path.

**The alloc / free pair routes through a thread-local block recycler**, not the global allocator directly. `shared_cache.rs` is this tier's instance of the shared mechanism `BlockCache<ALIGN, STEP, N>` — the LIFO, the class rounding, the depth cap and the thread-exit drain live there, and what belongs here is the grain a `Shared<T>` block needs (`ALIGN = STEP = 16`, 64 classes, totals in `[16, 1024]`) plus the two ABI symbols the leaves call. Mechanism, invariants and the second instance: [`../runtime/block-cache.md`](../runtime/block-cache.md).

`axle_shared_alloc` calls `axle_shared_cache_alloc(total)` and the free leaves (`axle_shared_free`'s last-weak drop, `axle_shared_dealloc`) call `axle_shared_cache_free(base, total)`, where `total = HEADER_SIZE + size` is reconstructed from the header `size`. A freed block is pushed onto a per-thread LIFO free-list bucketed by size class; the next same-class allocation pops it — a handful of unlocked instructions instead of a `malloc`/`free`. A churn loop (`share new` per iteration, previous dropped) thus pays the allocator once to warm the class, then recycles. The two cache symbols are `#[no_mangle]` so the inlinable `shared_obj` leaf references them by stable name across the standalone-crate boundary exactly as it references `__rust_alloc` — a crate-local `thread_local!` could not be named that way. Reuse is sound because a class always allocates its rounded `class_bytes`, so every block in a class is physically interchangeable, and `axle_shared_alloc` re-initialises the full header on reuse. Totals above the pooled max, or a full class, fall straight through to `alloc`/`dealloc`. A cross-thread free lands in the freeing thread's cache (sound — a block reaching the free path is already dead), so storage migrates between per-thread caches within the per-class cap. **OOM aborts** on this instance, matching `Rc::new`; the string instance returns null instead, which is why the mechanism splits `alloc` from `try_alloc`.

## Codegen integration

Refcount HIR variants:

| HIR variant | LLVM emission |
|---|---|
| `HirExprKind::SharedAlloc(...)` | `axle_shared_alloc(sizeof T)` + ctor + RTTI stamp |
| `HirExprKind::RefcountInc(inner)` | inline increment on the `strong` field (`user_ptr - SHARED_HEADER_SIZE`), `u32::MAX` overflow-abort — `atomicrmw add ptr, i32 1 monotonic`, or a plain `load`+`add`+`store` when the node's `atomicity` is `Plain` (see [below](#thread-local-promotion)) |
| `HirExprKind::RefcountDec(inner)` | inline decrement on the `strong` field — `atomicrmw sub ptr, i32 1 release`, or a plain `load`+`sub`+`store` when `Plain` — then one branch on pre-dec `i32 <= 1` → `drop_bb { pre-dec `== 0` underflow-abort, fence acquire (skipped when `Plain`) + dtor? + free } / end_bb`. The `free` is `axle_shared_free` (atomic weak decrement + dealloc), or **`axle_shared_dealloc`** (a bare dealloc, no weak touch) when `HirProgram::program_weak_free` — a whole-program proof that no `Weak<T>` exists, so the weak count is always 1 (see [`shared_weak_usage`](../../sema/analyses/lowering-stamps/layout-and-dispatch.md#shared_weak_usage) in the layout-and-dispatch stamps). The `Acquire` fence is unchanged either way, so the choice never affects synchronisation. |
| `HirExprKind::Downgrade(inner)` | `axle_shared_downgrade(ptr)` — weak++, returns the same pointer typed `Weak<T>` |
| `HirExprKind::UpgradeWeak(inner)` | `axle_weak_upgrade(ptr)` — CAS-bump strong iff non-zero; returns `Nullable<Shared<T>>` (ptr or null) |
| `HirExprKind::WeakDec(inner)` | `axle_weak_decrement(ptr)` — `Weak<T>` drop: weak--, dealloc the block when 0 |
| `HirStmtKind::Free(ptr)` | `libc::free(ptr)` |

The three `Weak<T>` variants are lowered in `axle_codegen::…::alloc::transitions` / `refcount`; a `Weak<T>` local gets a scope-exit `WeakDec` from `hir_passes::drop_insertion` (`emit_dec.rs`), and `upgrade`'s `Nullable<Shared<T>>` recovery gets a `RefcountDec` — whose inline strong-count path is null-guarded, so the null a dead upgrade yields is a no-op exactly as the runtime call was. The weak / allocation / free calls (`axle_shared_downgrade`, `axle_weak_upgrade`, `axle_weak_decrement`, `axle_shared_free`) route via `runtime/call_builder.rs::RuntimeCall` (see [`../runtime/allocator-routing.md`](../runtime/allocator-routing.md)); the **strong** count inc/dec are emitted inline as a kernel `atomicrmw` (`axle_codegen::…::alloc::refcount`), keeping the `axle_refcount_increment` / `axle_refcount_decrement` runtime symbols as the cold / cross-FFI fallback. The inline orderings mirror the runtime bodies exactly: `monotonic` on the increment (the runtime's `Relaxed`), `release` on the decrement with an `Acquire` fence on the last-drop edge before the destructor reads the payload (the `Arc::drop` discipline).

The guarded `is_null` branch itself is conditional on the operand's provenance and type, not unconditional: `HirExpr::operand_nullability` (`crates/0-base/axle_hir/src/expr/values/operand_nullability.rs`) is **stamped on the node** by sema and read off the `RefcountInc` / `RefcountDec`'s operand — codegen derives nothing (CONV-001). The predicate behind it is `HirType::is_nonnull_pointer`, the same SSOT behind the `nonnull` parameter attribute and the `!nonnull` load metadata (see [`../runtime/abi-attributes.md`](../runtime/abi-attributes.md)). A `HeapShared(T)` operand (never `Nullable`) is non-null by construction when it is held directly, so the guard is skipped outright; a **bare local or parameter** is asked through `HirExpr::operand_nullability_with`, which peels a `Cast` to find one and reads a `Local`'s own `HirLocal::nullability` stamp (`hir_passes::local_nullability`) — `let x = cells[i]` binds `x` to whatever the slot holds, a null when `new Shared<T>[n]` zeroed a slot the program never wrote, and the increment that co-owns the element (a container read, guarded) and the scope-exit decrement of `x` must skip together, or the decrement writes the strong count of a null header. A bare `Param` is asked through `HirExpr::binding_operand_nullability`, which reads its `HirParameter::nullability`: `NonNull` only when every call site hands a value its own frame proves — a fresh allocation, a proven local, a proven parameter of its own — and the function has no other kind of caller (never taken as a value, not exported to C, not the entry point, not native / machine / template / carried; `hir_passes::nullability::param_nullability`, a greatest fixed point over the call graph). Otherwise it keeps the guard: `keep(c : Shared<Cell>)` called once with an element read out of an array guards the store even though `c`'s type says it cannot be null. A `Nullable<Shared<T>>` operand (the `upgrade` recovery above, or a `Shared<T>?` binding) keeps it too. The elision is scoped to the two HIR-node-driven lowerers (`refcount_inc` / `refcount_dec`, which see the operand's `HirExpr`); every raw-pointer call site with no traced operand decides independently — the closure-capture inc/dec reads `Capture::nullability`, the same provenance-through-`local_nullability` stamp mirrored onto a `Local`-sourced capture (a by-value capture copies the value and cannot write it back, so capturing a local leaves its proof standing; a `Param`-sourced capture keeps the guard, for the reason a bare `Param` operand does), and the `FreeArray` / `ReclaimSlot` per-slot walk stays guarded outright (an unwritten capacity slot is zero-initialised regardless of the element's declared type).

`WeakDec` has **no** `WeakInc` counterpart in the HIR — `axle_shared_downgrade` raises the weak count once when the `Weak<T>` is minted, and `refcount_balance` (which only knows how to raise the *strong* count via `RefcountInc`) cannot mint a matching weak-bump at an alias. So drop-insertion **collapses** the weak binding the way it collapses an owned array buffer, and by the same mechanism rather than by a rule of its own: the `WeakDec` is filed against the weak *slot* in the kernel's `ownership::ReleaseLedger`, and an alias of an already-owned weak (`let w2 = w1`) merges onto that backing, so its own filing is refused — one `WeakDec` per weak slot, decremented exactly once. This mirrors the single-owner collapse on `T[]` and is the **opposite** of `HeapShared` / `Nullable<HeapShared>`, where each alias is a distinct strong slot that `refcount_balance` balances one-for-one and so keeps its own scope-exit dec. A reassignment `w0 = w1` is the same merge — the nested-`Assign` walk collapses `w0` onto `w1`'s backing, even when the assign is buried in a larger expression, and `w0`'s `WeakDec` gives way — and `drop weak` is not a legal teardown: a `Weak<T>` is released only through `WeakDec`, never `HirStmtKind::Free`.

### Drop pipeline

`hir_passes::drop_insertion` walks each function body and registers a `RefcountDec(Local(id))` cleanup for every binding typed `HeapShared` at every exit edge of its scope : block fall-through, `Return`, `Throw`, `Break`, `Continue`, and `defer` body flushed at scope exit. Bindings still read by the exit expression are skipped so the read outlives the dec.

The same walk applies an anti-double-free rule to single-owner cleanups. A binding whose init reads a **container-owned projection** — `let e = obj.enumField` for an owning enum (released by the container's synthesised `DropEnumPayload`), `let b = obj.buf` / `arr[i]` for a `T[]` field, `let w2 = obj.weakField` for a `Weak<U>` field — is recognised as an alias (`init_reads_projection`, since `peel_to_local` returns `None` for a `Field`) and registers **no** second releaser, so the container frees the payload exactly once. It still claims the slot so a downstream `let f = e` re-bind collapses onto it. This is the counterpart to `refcount_balance`'s inc-per-alias policy for strong `Shared` bindings, which is the opposite: each `HeapShared` alias keeps its own dec because its inc was raised one-for-one — **except** for a binding stamped `HirLocal::refcount_pair_is_net_zero`. Such a binding aliases a `Shared<T>` binding declared earlier, is written through no lvalue, and is read exactly once as a projection receiver, so the source holds its count for the alias's whole life and the read hands nothing on: neither half is due, and both are dropped together (the stamp is one answer read by both `refcount_balance` and `drop_insertion`, so the pair cannot come apart).

Two bindings that co-own one object are released in the same exit batch, and only the **last** of those releases can be the one that reaches zero — the other's share is still counted when it runs. The batch is therefore walked once in its emission order, and every release a later one follows is stamped `RefcountDec::last_drop = RuledOut`; codegen emits its decrement alone, with no last-drop test and no free. That is what makes a release chain **terminal**: the one remaining free belongs to the batch's last release, so no step after it touches the block it freed. The answer is taken per batch rather than per function, which is what keeps it sound — a release an enclosing frame still holds is not counted, so a site left `Possible` may still be a last drop and never misses one. The batch ends where the emitter does: at the first `defer` body that itself leaves the function (`return`, `throw`), since nothing after it is emitted. A co-owner's release past that cut is not counted — ruling out the release before it on the strength of a share that is never released would leave it without its last-drop test, and the object leaked.

A net-zero alias takes no share, so it is invisible to that order — and to the exit that reads it. `return alias.child` reads `alias`, which owes nothing, while the release that would free the receiver belongs to the source `alias` stands for, a binding the returned expression never names. The exits therefore read an expression through its net-zero aliases (from a table built off the stamp in `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/bindings/net_zero_alias.rs`): the source counts as read, the value is computed into a temp first, and the source is released after it. The block-tail exit asks the same question.

A `Shared` binding declared inside a **value-position block** — a `match` arm body `=> { let s = share new T(); s.n }` — is reached the same way: both `drop_insertion` and `refcount_balance` ride `HirStmtRewrite`, whose statement walk re-emits expressions verbatim, so `visitor::rewrite_value_blocks` routes each arm body through `rewrite_block`. The arm body is cleaned as its own scope (the dec lands inside the arm, run on exactly the path the binding is allocated on); without it the binding would leak silently.

`hir_passes::refcount_balance` inserts a matching `RefcountInc(new)` at every alias site : a `let q = p` decl (bare-local or pure-projection init), a `q = p` local reassignment (inc of the new referent + dec of the old one at the site, inc-before-dec so a self-assign never frees transiently), and a co-ownership store into a `Field` / `Index` lvalue (`obj.f = p`, `arr[i] = p`) — `Walker::balance_assign` covers both a statement assignment and a store in a block's tail-result position (a single-expression constructor / method body).

An aggregate taking a live reference co-owns it the same way: an `EnumCtor` payload and a **struct literal field** (`Holder { s: p }`, including one nested as a field of another literal) get their inc at the construction, released by `DropEnumPayload` / the struct's destructor.

A `Shared` value passed as a plain **call argument** is a **borrow** and receives no inc (a **launch** argument is the exception — the task outlives the call, so it co-owns the value; see the cross-thread table below): the pass stamps incs only at decl / assign alias sites, so a callee that merely reads a `Shared<T>` parameter (`fn process(cache : Shared<Cache>)`) does not touch the count — the inc lands at the *store* inside the callee (`self.cache = cache`), not at the call.

A **`return`** is the callee's other way of keeping one: the caller binds a call's result as a sole owner (`scope_exit_dec_due` reads a call as `SoleOwner`) and releases it, so a returned parameter or projection (`return s`, `return self.item`, `return cells[i]`) is inc'd at the `return` — explicit or the body's tail. A returned **local** is not: `drop_insertion` skips the scope-exit dec of a local the exit value reads, so its own count is the one that leaves. No compile-time check compares the counts: the ownership walk runs before either pass, and the `ALLOC_BALANCED` samples are what catch a pair that does not match.

### A parameter the callee stores into

A `Shared<T>` parameter the body stores into is read through an entry binding of its own. The parameter is the caller's count, lent: the callee raises none at entry and releases none at exit. A store `s = share new T(..)` puts a count the callee owns into that slot, and every rule that releases a strong count across a store is keyed by a local.

So `rebound_shared_params` (the row of that name, after `ownership` and before `param_rc_convention`) writes the binding an author would, and retargets every read, store and closure capture of the parameter onto it:

```axle
fn readNew(s : Shared<Node>, log : Shared<Log>) : i32 {
    // var s = s;            ← synthesised; refcount_balance raises the caller's object once
    s = share new Node(9, log);  // drop_insertion releases the share this store displaces
    return s.v;                  // and the stored node at the exit
}
```

| Path through the body | What the binding releases |
|---|---|
| no store runs | the share it raised at entry, at the exit |
| one store or more | each displaced count at its store (`shared_reclaim`), the last value at the exit |
| `return s` | nothing: the returned local's count is the caller's |

No drop flag is needed: the binding owns a count from its first statement on, whichever path stores. The cost is one increment and one decrement of the caller's object per call, paid only by a body that stores into a `Shared<T>` parameter.

The binding's copy is a capture, so `param_rc_convention` keeps the parameter `Consumes` (below): a `Borrows` parameter sources no count operation, and codegen refuses one that does. A store the reclaim cannot prove owns its count (an arm aliasing through a call) leaves the displaced share unreleased, as it does for a local — the caller's object leaks, and is never released twice.

A native, machine, carried or unreached body (`HirFunction::is_rewritable_body`) is left alone, and keeps the stored count unreleased.

**Guards:** `crates/2-sema/axle_sema_passes/src/hir_passes/memory/rebound_shared_params/tests.rs` counts the operations per path and holds the `Consumes` convention; `tests/samples/compile_pass/memory/shared_parameter_reassigned_in_the_callee_releases_the_new_value.axle` and `tests/samples/compile_pass/memory/shared_parameter_reassigned_on_one_path_releases_the_new_value.axle` run every path and are held to allocation balance by the corpus.

### Per-parameter `Borrows` / `Consumes` convention

Every strong-refcounted `Shared<T>` parameter carries a `rc_convention` stamp (`HirParameter.rc_convention`, a `ParamRcConvention`) computed by `hir_passes::param_rc_convention` — a checks-phase transform that runs after `ownership` and **before** `refcount_balance`, so the balancer can read it. The default is `Consumes`: the callee is assumed to co-own the argument, so every store-side inc is emitted and the caller passes an owned reference. A parameter is **downgraded** to `Borrows` only when *two* proofs both hold, making the callee's would-be inc-on-retain / dec-on-owning-path net-zero:

1. **Non-retention** — the shared `axle_sema_facts::ownership::param::capture::captured_params` walk over the body — the *same* walk `hir_analyses::param_ref_attrs` reads for its `nocapture` half, not a second copy of it, so the two phases cannot drift — marks the parameter retained the instant its bare reference reaches any position other than a pure read-through: a field / element / deref *store*, a return, a throw, a call argument, a `spawn`, a closure capture, an `own ↔ Shared` transition, an address-of, or a copy into a local (`let q = c`). Any bare parameter reaching the generic descent is retained by the backstop arm — the sound over-approximation, so an unmodelled leak defaults to *retained*.
2. **Caller-dominance** — every observed free-function (`HirCallTarget::Function`) call site passes, for that slot, a place expression rooted at a stable caller binding (`Local` / `Param` / `self`, through field / element projections), which names storage that outlives the synchronous call. A fresh allocation / transition / call result is not dominating, and a slot with no observed call site keeps `Consumes` (an external / method / constructor / trait caller the pass cannot see is conservatively non-dominating). An `own Shared` slot (genuine ownership transfer) is excluded outright.

Each parameter files its verdict in the decision journal: `Borrows` under the rule above, or the first premise that failed (an opaque body, an `own` slot, the channel the body retains the reference through, no visible call site, an argument that is not a place the caller keeps). Each alias binding of `refcount_balance` files whether it dropped its pair or which premise kept it. Neither changes a stamp.

The capture walk's "a `spawn` retains the parameter" is a fact about the *reference count*; it is not the retention `retains_arg` reads, which comes from `ownership::param::store_away`. That table marks a parameter handed to a launch `Retained` in its own right (a `Shared<T>` one excepted, since its launch raises a count) — see [`../ownership/call-retention.md`](../ownership/call-retention.md#a-launch-keeps-its-arguments-too).

Under both proofs `refcount_balance` emits no co-ownership inc rooted at a `Borrows` parameter, and that is the one decision: codegen's `alloc::refcount::{refcount_inc, refcount_dec}` transcribe every count operation they receive and never read the stamp. A wrong `Borrows` is a use-after-free, so the two proofs gate the stamp and the default stays `Consumes`. The non-retention proof counts a copy into a local as a capture, so a `Borrows` parameter never sources a count operation at all.

**Guard:** `crates/2-sema/axle_sema/tests/refcount_borrows_agreement.rs` holds, over the `compile_pass` corpus, that no `RefcountInc` / `RefcountDec` sema hands codegen names a `Borrows` parameter, with a floor on both counts.

Codegen's `alloc::refcount::refcount_dec` captures the runtime's `i32` return, compares against `1`, and emits the 4-block pattern shown above. The destructor lookup uses `TypeIndices::destructors` ; the inner class is resolved through `HirType::peel_class_id`, which covers `HeapShared` / `HeapOwned` / `Borrow` / `ArenaRef` and `Nullable<…>` wrappers.

### Refcounted arrays

`Shared<T>[]` is supported. `hir_passes::drop_insertion` emits the cleanup as `HirStmtKind::FreeArray { element_cleanup: ArrayElementCleanup::RefcountDec(class) }`, which codegen lowers to a per-element walk before `libc::free(arr)`: each non-null slot is decremented, and on the last-strong drop (`axle_refcount_decrement` returns `1`) the walk runs `T`'s destructor — when `T` has one registered — *before* `axle_shared_free(slot)`. `axle_shared_free` releases only the block, never a user dtor, so the dtor call is the compiler's responsibility here, exactly as in the single-object `RefcountDec` path above. See [`element-cleanup-walk.md`](element-cleanup-walk.md). Per-store `RefcountInc(new) / RefcountDec(old)` fires through `assignment/assign.rs::lower_assign` for any `arr[i] = x` where the element carries an ownership header.

## Payload shapes

The `own ↔ Shared<T>` transitions (`emit_share_owned` / `emit_try_unwrap`,
`alloc/transitions.rs`) support **class payloads only** — both lowerings
guard with a typed `unsupported` on any other shape. A shared flat buffer
is never produced by a transition: it is **allocated** in the shared tier
(`share new T[n]`, the `Shared<T[]>` paragraph above), so no
existing array is copied into a refcounted block and sema refuses both
`share` of an array allocated elsewhere and `unshare` of a
`Shared<T[]>` (E0766) before either lowering sees one. Extending the
transitions to flat buffers would mean teaching the memcpy/`refcount_dec`
diamond the `[capacity|length]` header layout; the guard stays the contract.

## Cross-thread sharing

| What crosses `spawn` | Guarantee |
|---|---|
| the `Shared<T>` *handle* | safe: the atomic strong/weak counts guarantee the block is never double-freed or freed-while-referenced, no matter which thread drops last. A launch argument is **co-owned by the task**, not borrowed like a call argument: the launch raises the count for a name the frame keeps, the worker drops it once the target returns (`ArgHandover::CoOwned`, see [`../../codegen/lowering/concurrency.md`](../../codegen/lowering/concurrency.md#the-task-owns-its-arguments-for-its-whole-run)), so the launching frame's own scope-exit dec can run before the task reads |
| the *payload* | none: concurrent mutation of a shared object's fields from two threads is a data race the compiler does not detect or prevent (see [`../philosophy.md`](../philosophy.md#what-the-surface-does-not-guarantee-be-explicit)) |
| an arena value | cannot cross execution contexts at all: a spawned task gets an arena of its own, and the escape pass keeps an allocation that reaches a `spawn` argument off the arena (it does not see the payload race above) |

### Thread-local promotion

The atomic strong-count traffic (`atomicrmw` inc/dec + the last-drop `fence(Acquire)`) is a tax every `Shared<T>` allocation pays regardless of whether it ever actually crosses a thread — most `Shared<T>` usage in practice never does (a node in a long-lived graph, a value handed through a collection, all read and mutated from one thread). `axle_sema_passes::hir_analyses::memory::thread_locality` proves, per **class**, whether any instance's handle can ever reach a second thread, and promotes the ones it can rule out.

**Algorithm** (`crates/2-sema/axle_sema_passes/src/hir_analyses/memory/thread_locality/`): seed an `escaping` set from (1) every launch site — a `spawn`, a `Thread::run` or a `Thread::create`, all one `HirExprKind::Spawn` node — the spawned argument's own class plus every param/return/receiver class of the spawn's resolved target(s) (direct call, every concrete override of a trait dispatch, a `new Class(args)` allocation's constructor, or the resume of a task that runs as a machine, whose frame class carries every value it keeps) — and (2) every `native`-bodied function's signature (the FFI boundary is a thread channel the analysis can't see through). Close `escaping` over the class-field graph (a field that is, or contains, a `Shared<D>`/`Weak<D>` marks `D` escaping too, transitively through inherited fields and enum payloads). Bound the result to the `universe` of classes actually named by a refcount site anywhere in the program. `thread_local = universe \ escaping`.

**A declared type brings what a value may really be.** A value typed by a trait is an instance of some class implementing it, and a value typed by a class may be an instance of a subclass; those classes hold fields the declared type does not show. So every class that escapes — at a seed or along the field graph — brings every concrete class an instance declared as it may be (`seed::DynamicTypes`: a class under each class of its base chain, a type under each trait it lists, a trait under each trait it extends, plus the declarers the dispatch rows name). A pool that takes its work as a trait is the common shape: the launch names only the trait, and a `Shared<T>` the declarer holds is counted by both threads (`concurrency/shared_behind_a_launched_trait_is_counted_atomically.axle`).

Every refusal names its cause in the decision journal (`axle build --emit=decisions`, `axle_why`): the launch whose argument holds the class, the signature of the body a launch runs, the extern signature, or the `Owner.field` edge that closed it over. See [the decision journal](../../sema/analyses/decision-journal.md).

**Stamping, not a lookup**: the per-class fact is baked directly onto every `HirExprKind::RefcountInc` / `RefcountDec` node and every `ArrayElementCleanup::RefcountDec` slot cleanup as a `RefcountAtomicity` field (`Atomic` default, `Plain` when the node's class is in `thread_local`) — the same "sema decides, codegen reads" idiom as `idx_signedness`. Codegen's `alloc::refcount` emitters read the stamped field with no table lookup in the hot path; `HirProgram::thread_local_shared_classes` keeps the raw set only for the handful of **node-less** bare-pointer sites (a closure capture's inc, an env-drop's dec, `unshare`'s dec), which read atomicity from the value's class through `read::memory::refcount_atomicity`. The rule itself is written once, `RefcountAtomicity::of_class` in `axle_hir_core`: the pass stamps each node through it and those sites ask it with the same set, so a class cannot be counted atomically at one site and plainly at another.

The stamping walk must also cover the unwind-cleanup list a raising node carries — cloned cleanup statements `drop_insertion` stamps on the node for the synthesized post-call unwind edge, not operands of the node; a refcount node living only there needs the same stamp as its normal-exit twin, or the two edges would decrement the same class with different (and inconsistent) atomicity.

Conservative by construction: an empty `thread_local` set (an un-run pass, or a program with no promotable class) leaves every site on `Atomic` — the unpromoted lowering, unchanged. The runtime's own **weak**-count traffic (`axle_shared_free`'s "release the implicit weak") is unconditionally atomic regardless of this analysis — only the **strong** count's shape changes.

## Cycles

Strong refcounting doesn't break cycles. Two `Shared<T>` values that point at each other never reach strong-count 0 and leak their backing storage. `Weak<T>` is the tool to break a cycle: make the back edge a `Weak<T>` (`downgrade parent` stored on the child), and the block is reclaimed when the strong owners drop — the weak edge does not keep the payload alive, and `upgrade weak` returns `Nullable<Shared<T>>` (null once the payload is gone). The compiler does not *detect* cycles, so choosing which edge to weaken remains the user's responsibility; there is no automatic cycle detector.

## See also

- [`../ownership/keywords.md`](../ownership/keywords.md) — why `Shared<T>` is a type and `mut`/`own` are prefix qualifiers
- [`../runtime/allocator-routing.md`](../runtime/allocator-routing.md) — RuntimeCall builder
- [`../runtime/destructors.md`](../runtime/destructors.md) — destructors invoked at refcount=0

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Strong-count cycles | Leak. The compiler does not detect cycles, and choosing the weak edge is the user's job. | A cycle analysis in sema that proposes weak edges. |
| Race-freedom of the payload | Not provided. The atomic counts protect the block, not the fields. | Out of the tier. Use `synchronized` around the fields. |
| Automatic promotion of collection elements to `Shared<T>` | Not implemented. The user opts in with `share new T(...)`. | A sema analysis over collection lifetimes. |
| Moving an existing array into the shared tier (own to `Shared<T[]>` for a flat buffer) | Refused. `share` accepts only an allocation written inside the call (`shared_call::share_array_allocation`), and `unshare` on a `Shared<T[]>` is E0766. | Teaching `alloc/transitions.rs` the `[capacity \| length]` header, so the transitions can copy a flat buffer. |
