# Shared: atomic refcount

**What.** The `Shared<T>` tier: a heap block with an atomic strong count and an atomic weak count in front of the payload. Several owners hold one block; the last strong release frees the payload.

**Why.** Some objects outlive their frame and have several owners (a node in a long-lived graph, a value passed through `spawn`). A refcount shares them safely across threads: the counts protect the block, but **the payload is not synchronised**.

**How to read it.** `share new T(...)` allocates with both counts at one; each alias adds a strong count and each scope exit drops one. The last strong drop runs the destructor, and the block is freed when the weak count reaches zero.

| Question | Section |
|---|---|
| Syntax, element type, `Shared<T[]>`, methods | [Surface syntax](#surface-syntax) |
| Header layout, runtime symbols, orderings | [Layout](#layout), [Public ABI](#public-abi) |
| Which IR does each node emit? | [Codegen integration](#codegen-integration) |
| Who raises and drops the counts? | [Drop pipeline](#drop-pipeline), [aliases](#where-a-count-is-raised) |
| Parameters | [Stored into by the callee](#a-parameter-the-callee-stores-into), [`Borrows` / `Consumes`](#per-parameter-borrows--consumes-convention) |
| Threads and non-atomic counts | [Cross-thread sharing](#cross-thread-sharing), [thread-local promotion](#thread-local-promotion) |
| Cycles, `Weak<T>` | [Cycles](#cycles) |

## In the code

| Step | File (under `crates/`) | Entry point |
|---|---|---|
| Release of each scope | `2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/` | `walk/emit_dec.rs` |
| Alias increments | `2-sema/axle_sema_passes/src/hir_passes/memory/refcount_balance/` | `Walker::balance_assign` |
| Parameter convention | `2-sema/axle_sema_passes/src/hir_passes/memory/param_rc_convention.rs` | `ParamRcConvention` |
| Atomicity verdict | `2-sema/axle_sema_passes/src/hir_analyses/memory/thread_locality/` | `RefcountAtomicity::of_class` |
| Emission | `3-codegen/axle_codegen_lowering/src/alloc/refcount/` | `refcount_inc`, `refcount_dec` |
| Runtime | `4-runtime/axle_runtime/src/mem/shared/refcount.rs` | `axle_refcount_*`, `axle_weak_*` |

## Surface syntax

`Shared<T>` is a **type constructor** (capital S, not a keyword qualifier). Values come from `share new T(...)`:

```axle
let p : Shared<Cell> = share new Cell(42)
let q = share new Cell(7)              // type inferred as Shared<Cell>

class Pool {
    entries : List<Shared<Entry>>
}

fn process(cache : Shared<Cache>) { … }
```

Sema lowers `Shared<T>` to `HirType::HeapShared(T)` via `SHARED_TYPE_NAME` ([`naming.rs`](/crates/0-base/axle_hir_core/src/naming.rs)); `share new T(...)` emits `HirExprKind::SharedAlloc`. `share` is a contextual verb and `shared` an ordinary name ([`keywords.md`](../ownership/keywords.md#shared-is-a-type-not-a-qualifier)).

### Canonical element form

The `T` inside `HeapShared(T)` / `HeapWeak(T)` is the **bare** payload type: for a class, `User(id)`, not `HeapOwned(User(id))`. The wrapper is already the class block's reference.

- `share new C` (`AllocShape::Shared`), `share` and `downgrade` all stamp a bare `User(id)` inner.
- A class name resolves to `HeapOwned(User(id))`, so `types::resolve_ctx::resolve_builtin_generic` peels that owning wrap (`peel_class_owner`) under `Shared` / `Weak`. Otherwise `Shared<Node>` would nest (rendered `Shared<Node*>`).
- Annotation and value therefore unify: a `Weak<Node>` slot accepts a `Weak<Node>` value.
- Non-class inners (struct, primitive, raw `Ptr`) carry no such wrap.

### `Shared<T[]>`

`share new T[n]` types the `NewArray` as the handle, and `alloc_routing` stamps `HirAllocStrategy::SharedAlloc` from that type.

```text
[ strong | weak | size ]   [ capacity | length ]   elements...
 refcount header           ^ handle points here    ^ handle + ARRAY_HEADER_SIZE
 (handle - 16)
```

- The refcount side reads at `handle - 16` as for any block and never knows the payload is an array.
- `HirType::peel_indexable` refuses the handle. Sema inserts a `CastKind::SharedArrayPayload` view at `s[i]`, `s[i] = v` and `s.length` (`hir_builder::expr::mem::shared_array`), never bound, so no array-typed binding owns it.
- Elements must own nothing (the last decrement calls no destructor, `class_id: None`) and ask for no more alignment than `SHARED_ALLOC_ALIGN` (a wider SIMD vector is refused, `shared_array::element_over_aligned`).
- `unshare` is refused (E0766): it copies a class payload.

### The object lent: `p.method()` and `read(*p)`

The handle is the payload's address (header in front, `limits::SHARED_HEADER_SIZE`). `expr/mem/shared_object.rs` wraps it in a `CastKind::SharedPayload` view, which codegen emits as nothing. The handle's node keeps its `Shared<T>` type, so its count is still counted.

```text
 let p = share new Box();

 p ─────────► [ strong 1 | weak 1 | size ][ n ]
                                           ▲
 read(*p) ── the view: the same address ───┘    no count taken, nothing copied
```

| Part of the view | Value |
|---|---|
| Type, for a class or a struct | `Box*`, as any object: it goes to a parent class or a `T \| null` parameter too |
| Type, for a trait | the trait itself |
| Lives | as long as the use: the argument, the receiver or the read |
| Kept by | nothing: `hir_checks/ownership/shared_view.rs` refuses it (E0513) |

What `*` names is decided by the type behind it (`expr/access_grp/pointee.rs`):

| Operand | `*x` | As a target, `*x = v` |
|---|---|---|
| `Shared<Box>`, `Shared<i32[]>` | the object or the array, lent | refused (E0001) |
| `Box`, an object | the object `x` already names | refused (E0001) |
| the address of a number, a struct or an enum | the value, read | written |
| `&xs`, the address of a *name* that holds an array, a trait value or an object | what the name holds, read | written |

The name of an array already holds an address, so `*&xs` has to load it: handing `&xs` on would give the callee the variable for the array.

```text
 let b = *p;       E0513    a name that counts nothing     write `let b = p;`
 h.one = *p;       E0513    a second owner                 declare the field `Shared<Box>`
 spawn read(*p)    accepted: the task is given the handle, and counts it
```

A handle read out of a field is counted for the call, since the callee may store over the field ([`own-arg-temps.md`](../../sema/transforms/own-arg-temps.md)).

| Receiver of a method | Allowed |
|---|---|
| `self` / `mut self` | yes: a borrow while the handle keeps the object alive |
| `own self` | refused (E0504): a `HeapShared → HeapOwned` rule would let a callee `free` the shared block |

An `own` **parameter** of type `Shared<T>` is co-ownership, not a move: the callee's store (or `return`) raises the count and the caller's handle stays live (`Keep::declared` reads it as `Keep::Retained`).

## Layout

```text
[ AtomicU32 strong | AtomicU32 weak | u64 size ] [ user payload, 16-B aligned ]
                                                 ^ pointer handed to user code
```

A 16-byte header, 16-aligned; subtracting `HEADER_SIZE` from the user pointer recovers it.

| Field | Meaning |
|---|---|
| `strong` | strong count; at 0 the destructor runs |
| `weak` | the strong refs collectively hold **one** implicit weak, so it starts at 1; each live `Weak<T>` adds one. The block is freed at 0 |
| `size` | payload size, written once by `axle_shared_alloc`, read back on dealloc to rebuild the `Layout` |

- A field-less class has an empty payload and a header-only block; a `Shared<T>` handle is non-null by type, so its counts are read unguarded.
- The counts are `u32` (4 billion references are unreachable before out of memory), which keeps the header at 16 bytes with `Weak<T>` support.

## Public ABI

```text
axle_shared_alloc(size)         → block cache (size + 16), global alloc on a miss; strong = 1, weak = 1
axle_refcount_increment(ptr)    → strong.fetch_add(1, Relaxed); abort on overflow (prev == u32::MAX)
axle_refcount_decrement(ptr)    → strong.fetch_sub(1, Release); returns 1 when strong hit 0
axle_shared_free(ptr)           → release the implicit weak; dealloc when it reaches 0
axle_shared_downgrade(ptr)      → weak += 1; returns the same pointer as a Weak<T>
axle_weak_decrement(ptr)        → Weak<T> drop; dealloc when 0
axle_weak_upgrade(ptr)          → CAS-bump strong iff non-zero; returns ptr or null
```

`axle_shared_free` takes the pointer only: the size comes from the header, so codegen cannot pass a stale one.

### One layout, kept in lock-step

The header offsets cross the FFI boundary, so they live once in `axle_common::limits` as `SHARED_STRONG_OFFSET` (-16), `SHARED_WEAK_OFFSET` (-12) and `SHARED_SIZE_OFFSET` (-8), relative to the user pointer.

- The runtime `Header` (`shared_obj.rs`) is tied to them by `offset_of!` asserts in `refcount.rs`.
- Codegen addresses header fields only through `axle_codegen_lowering::mem::object_header`, on the kernel's bounds-checked `FnBuilder::header_slot`, never a hand-written offset.
- A divergence on any side fails the build.

Source: `crates/4-runtime/axle_runtime/src/mem/shared/refcount.rs`, `crates/0-base/axle_common/src/limits.rs`.

### Orderings

| Operation | Ordering | Why |
|---|---|---|
| increment | `Relaxed` | the caller already holds a live reference and the increment publishes nothing |
| decrement | `Release` | publishes writes to the eventual destructor |
| last drop | `Acquire` fence | the destructor sees a quiescent, fully published block |

The relaxed increment also avoids a needless barrier on AArch64.

### Allocation failure and the block recycler

- **Out of memory in `axle_shared_alloc` aborts the process** (`handle_alloc_error`), like the other heap tiers. So `share new T()` is non-throwing on the allocation (a throwing constructor is still polled): codegen emits no post-allocation poll, and the function folds in as a native-IR leaf (`shared_obj.rs`), inlined at every allocation.
- Alloc and free go through a **thread-local block recycler**, `shared_cache.rs` (`ALIGN = STEP = 16`, 64 classes, totals in `[16, 1024]`), not the global allocator directly. A churn loop pays the allocator once per class, then recycles.
- A cross-thread free lands in the freeing thread's cache, which is sound since the block is dead.

Mechanism, invariants and the string instance: [`block-cache.md`](../runtime/block-cache.md).

## Codegen integration

| HIR variant | LLVM emission |
|---|---|
| `HirExprKind::SharedAlloc` | `axle_shared_alloc(sizeof T)` + constructor + RTTI stamp |
| `HirExprKind::RefcountInc` | inline increment of `strong` with `u32::MAX` overflow abort: `atomicrmw add monotonic`, or `load`+`add`+`store` when the node's atomicity is `Plain` |
| `HirExprKind::RefcountDec` | inline decrement ([below](#the-decrement)) |
| `HirExprKind::Downgrade` | `axle_shared_downgrade` |
| `HirExprKind::UpgradeWeak` | `axle_weak_upgrade`, typed `Nullable<Shared<T>>` |
| `HirExprKind::WeakDec` | `axle_weak_decrement` |
| `HirStmtKind::Free` | `libc::free` |

The weak, allocation and free calls route through `runtime/call_builder.rs::RuntimeCall` ([`allocator-routing.md`](../runtime/allocator-routing.md)). The **strong** count is emitted inline (`alloc::refcount`); the `axle_refcount_increment` / `_decrement` symbols remain the cold and cross-FFI fallback, with the same orderings.

### The decrement

```text
atomicrmw sub release            (plain load/sub/store when Plain)
      │
      ▼  prev <= 1 ?
   drop_bb:  prev == 0 → abort (underflow)
             fence acquire    (skipped when Plain)
             dtor, if any
             free
   end_bb
```

The `free` is `axle_shared_free` (atomic weak decrement and dealloc), or `axle_shared_dealloc` (bare dealloc) when `HirProgram::program_weak_free`: a whole-program proof that no `Weak<T>` exists, so the weak count is always 1 ([`shared_weak_usage`](../../sema/analyses/lowering-stamps/layout-and-dispatch.md#shared_weak_usage)). The `Acquire` fence is unchanged either way.

### The null guard

"The function has no other kind of caller" means: never taken as a value, not exported to C, not the entry point, not native, machine, template or carried. The guard before an increment or decrement depends on the operand, and `HirExpr::operand_nullability` (`axle_hir/src/expr/values/operand_nullability.rs`) is **stamped by sema**; codegen only reads it. The predicate is `HirType::is_nonnull_pointer`, shared with the `nonnull` attribute and `!nonnull` metadata ([`abi-attributes.md`](../runtime/abi-attributes.md)).

| Operand | Guard | Why |
|---|---|---|
| a `HeapShared(T)` held directly | none | non-null by construction |
| a bare local (peeling a `Cast`, `operand_nullability_with`) | from `HirLocal::nullability` (`local_nullability`) | `let x = cells[i]` may bind a null from a zeroed slot; its increment and scope-exit decrement must skip together |
| a bare parameter (`binding_operand_nullability`) | none only when `HirParameter::nullability` is `NonNull` | every call site proves its value and the function has no other kind of caller (`param_nullability`, a greatest fixed point over the call graph) |
| `Nullable<Shared<T>>` (the `upgrade` result, a `Shared<T>?` binding) | kept | may be null |
| a parameter failing that proof (`keep(c : Shared<Cell>)` called once with an element read out of an array) | kept | the type says non-null but the value may be a zeroed slot |
| a by-value closure capture | from `Capture::nullability` (mirrored for a `Local` source; a `Param` source keeps the guard) | a by-value capture cannot write back |
| a `FreeArray` / `ReclaimSlot` slot | kept | an unwritten slot is zeroed whatever the type |

### `Weak<T>` release

`WeakDec` has **no** `WeakInc` counterpart: `axle_shared_downgrade` raises the weak count once when the `Weak<T>` is minted. So drop insertion **collapses** aliases, like an owned array buffer:

- The `WeakDec` is filed against the weak slot in the kernel's `ownership::ReleaseLedger`, so `let w2 = w1` merges onto that backing and is refused: one decrement per slot.
- A reassignment `w0 = w1`, even buried in a larger expression, is the same merge and `w0`'s `WeakDec` gives way.
- A `Weak<T>` local gets its scope-exit `WeakDec` from `emit_dec.rs`; the `Nullable<Shared<T>>` recovered by `upgrade` gets a null-guarded `RefcountDec`.
- `drop weak` is not a legal teardown: a `Weak<T>` is released only through `WeakDec`.

This is the **opposite** of `HeapShared`, where each alias is a distinct strong slot that `refcount_balance` balances one for one.

## Drop pipeline

`drop_insertion` walks each body and registers a `RefcountDec(Local(id))` for every binding typed `HeapShared` at every exit edge of its scope (fall-through, `Return`, `Throw`, `Break`, `Continue`, `defer` flush). Bindings the exit expression still reads are skipped so the read outlives the decrement.

Whether a binding owes that decrement at all is one rule of the release engine, for a `let` and for a pattern binder: [Giving a count back](../../sema/ownership-engine.md#giving-a-count-back).

### Single-owner projections

A binding whose init reads a **container-owned projection** (`let e = obj.enumField` of an owning enum, `let b = obj.buf` / `arr[i]` of a `T[]` field, `let w2 = obj.weakField`) is an alias (`init_reads_projection`): it registers no second releaser, so the container frees once. It still claims the slot, so `let f = e` collapses onto it.

### Net-zero aliases

A binding stamped `HirLocal::refcount_pair_is_net_zero` (aliases an earlier `Shared<T>` binding, written through no lvalue, read exactly once as a projection receiver) takes neither an increment nor a decrement. `refcount_balance` and `drop_insertion` read the same stamp, so the pair cannot come apart.

Such an alias is invisible to the exit that reads it: `return alias.child` reads the source's object. The exits read through net-zero aliases (table in `drop_insertion/bindings/net_zero_alias.rs`): the source counts as read, the value is hoisted into a temp, and the source is released after it. The block-tail exit does the same.

### Co-owner release order

Two bindings co-owning one object release in the same exit batch, and only the **last** can reach zero. So every release a later one follows is stamped `RefcountDec::last_drop = RuledOut`, and codegen emits a decrement alone.

- The answer is per batch, not per function, so a release an enclosing frame holds is not counted.
- The batch ends at the first `defer` body that itself leaves the function (`return`, `throw`); a release past that cut is not counted, or the object would leak.

### Value-position blocks

A binding declared in a `match` arm body (`=> { let s = share new T(); s.n }`) is cleaned as its own scope: `drop_insertion` and `refcount_balance` ride `HirStmtRewrite`, and `visitor::rewrite_value_blocks` routes each arm through `rewrite_block`.

## Where a count is raised

`refcount_balance` emits a `RefcountInc(new)` at every place a reference is added:

| Site | Increment? |
|---|---|
| `let q = p` (bare local or pure projection) | yes |
| `q = p` (inc new, then dec old, so a self-assign never frees) | yes |
| store into a field or element (`obj.f = p`, `arr[i] = p`), statement or block tail (`Walker::balance_assign`) | yes |
| `EnumCtor` payload, struct literal field (nested ones too) | yes, released by `DropEnumPayload` or the struct destructor |
| plain **call argument** | no: a borrow; the increment lands at the callee's store |
| **launch** argument | yes: the task outlives the call |
| `return s`, `return self.item`, `return cells[i]` (explicit or the body's tail) | yes: the caller binds the result as a sole owner (`classify_init` reads a call as `SoleOwner`) and releases it |
| `return` of a local | no: `drop_insertion` skips its decrement, so its own count leaves |

No compile-time check compares the counts (the ownership walk runs before both passes); the `ALLOC_BALANCED` samples catch a mismatched pair.

## A parameter the callee stores into

A `Shared<T>` parameter the body stores into is read through an entry binding of its own. The parameter is the caller's count, lent, and a store would put a callee-owned count into that slot, while releases across a store are keyed by a local.

`rebound_shared_params` (after `ownership`, before `param_rc_convention`) synthesises the binding an author would write and retargets every read, store and closure capture:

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

- No drop flag is needed: the binding owns a count from its first statement. The cost is one increment and decrement per call, paid only by a body that stores into a `Shared<T>` parameter.
- The binding's copy is a capture, so `param_rc_convention` keeps the parameter `Consumes`.
- A store the reclaim cannot prove owns its count (an arm aliasing through a call) leaves the displaced share unreleased: a leak, never a second release.
- A native, machine, carried or unreached body (`HirFunction::is_rewritable_body`) is left alone and keeps the stored count.

Guards: `memory/rebound_shared_params/tests.rs`; `tests/samples/compile_pass/memory/shared_parameter_reassigned_in_the_callee_releases_the_new_value.axle` and `shared_parameter_reassigned_on_one_path_releases_the_new_value.axle` (held to allocation balance).

## Per-parameter `Borrows` / `Consumes` convention

`hir_passes::param_rc_convention` (after `ownership`, before `refcount_balance`) stamps every strong `Shared<T>` parameter with `HirParameter.rc_convention`. The default is `Consumes`: every store-side increment is emitted and the caller passes an owned reference.

A parameter is downgraded to `Borrows` only when **both** proofs hold:

| Proof | Rule |
|---|---|
| Non-retention | the shared capture walk (`ownership::param::capture::captured_params`, also read for `nocapture`) sees the bare reference only in pure read-throughs: no store, return, throw, call argument, `spawn`, capture, `own ↔ Shared` transition, address-of, or copy into a local; any other position counts as retained |
| Caller dominance | every observed free-function call site passes a place rooted at a stable caller binding (`Local` / `Param` / `self` through fields and elements); a fresh allocation or call result does not dominate; a slot with no observed site keeps `Consumes`; an `own Shared` slot is excluded |

- Each parameter files its verdict (or the first failed premise) in the decision journal; each alias of `refcount_balance` files whether it dropped its pair.
- The walk's "`spawn` retains" is about the reference count. It is not `retains_arg`, which comes from `ownership::param::store_away` ([a launch keeps its arguments too](../ownership/call-retention.md#a-launch-keeps-its-arguments-too)).
- `refcount_balance` emits no co-ownership increment rooted at a `Borrows` parameter. Codegen never reads the stamp: it transcribes what it receives. A wrong `Borrows` is a use after free.

Guard: `crates/2-sema/axle_sema/tests/refcount_borrows_agreement.rs` (no `RefcountInc` / `RefcountDec` names a `Borrows` parameter over the corpus).

`refcount_dec` compares the returned `i32` against 1 and emits the blocks above. The destructor comes from `TypeIndices::destructors`, asked under the type of the handle ([an owner typed by a base](../runtime/synthesised-destructors.md#an-owner-typed-by-a-base)), the class from `HirType::peel_class_id` (through `HeapShared`, `HeapOwned`, `Borrow`, `ArenaRef`, `Nullable`).

## Refcounted arrays

`Shared<T>[]` is supported. `drop_insertion` emits `FreeArray { element_cleanup: ArrayElementCleanup::RefcountDec(class) }`:

1. each non-null slot is decremented;
2. on a last drop (`axle_refcount_decrement` returns 1), the walk runs `T`'s destructor, if registered;
3. then `axle_shared_free(slot)`, which releases only the block, so the destructor call is the compiler's job;
4. then `libc::free(arr)` ([`element-cleanup-walk.md`](element-cleanup-walk.md)).

Every `arr[i] = x` on an ownership-header element fires `RefcountInc(new)` / `RefcountDec(old)` (`assignment/assign.rs::assign`).

## Payload shapes

The `own ↔ Shared<T>` transitions (`emit_share_owned`, `emit_try_unwrap` in `alloc/transitions.rs`) support **class payloads only**; other shapes are a typed `unsupported`. A shared flat buffer is **allocated** in the shared tier, never produced by a transition, so sema refuses `share` of an array allocated elsewhere and `unshare` of a `Shared<T[]>` (E0766).

## Cross-thread sharing

| What crosses `spawn` | Guarantee |
|---|---|
| the `Shared<T>` handle | safe: the atomic counts keep the block from being double-freed or freed while referenced |
| the payload | none: a concurrent mutation of its fields is a race the compiler does not detect ([`philosophy.md`](../philosophy.md#what-the-surface-does-not-guarantee)) |
| an arena value | cannot cross execution contexts: a task has its own arena and the escape pass keeps a `spawn` argument off the arena |

A launch argument is **co-owned by the task**: the launch raises the count for a name the frame keeps and the worker drops it after the target returns (`ArgHandover::CoOwned`, [concurrency](../../codegen/lowering/concurrency.md#the-task-owns-its-arguments-for-its-whole-run)).

## Thread-local promotion

Most `Shared<T>` values never cross a thread, yet every one pays atomic counts. `hir_analyses::memory::thread_locality` proves, per **class**, whether any instance's handle can reach a second thread, and promotes the ones it can rule out.

**Algorithm** (`thread_locality/`):

1. Seed `escaping` from every launch site (`spawn`, `Thread::run`, `Thread::create`, all `HirExprKind::Spawn`): the argument's class plus every parameter, return and receiver class of the resolved targets (direct call, every override of a trait dispatch, the constructor of a `new`, or the frame class of a machine task).
2. Seed every `native` function's signature: the FFI boundary is a channel the analysis cannot see.
3. Close over the class-field graph: a field that is or contains `Shared<D>` / `Weak<D>` marks `D`, through inherited fields and enum payloads.
4. Bound to the `universe` of classes named by a refcount site. `thread_local = universe \ escaping`.

**A declared type brings what a value may really be.** A trait-typed value is some implementing class, a class-typed value may be a subclass, and those hold fields the declared type does not show. So every escaping class brings every concrete class a value declared as it may be (`seed::DynamicTypes`). Guard: `concurrency/shared_behind_a_launched_trait_is_counted_atomically.axle`.

Every refusal names its cause in the decision journal (`axle build --emit=decisions`, `axle_why`): the launch argument, the launched body's signature, the extern signature or the `Owner.field` edge ([decision journal](../../sema/analyses/decision-journal.md)).

### Stamping

The verdict is baked into every `RefcountInc` / `RefcountDec` node and every `ArrayElementCleanup::RefcountDec` as `RefcountAtomicity` (`Atomic` by default, `Plain` for a `thread_local` class).

- Codegen reads the field with no lookup.
- `HirProgram::thread_local_shared_classes` keeps the raw set for node-less bare-pointer sites (closure capture increment, env-drop decrement, `unshare`'s decrement), read through `read::memory::refcount_atomicity`. Both use the single rule `RefcountAtomicity::of_class`.
- The stamping walk also covers the **unwind-cleanup lists** on raising nodes, or the normal and unwind edges would decrement one class with different atomicity.
- Conservative: an empty set leaves every site `Atomic`. The **weak** count (`axle_shared_free`'s implicit weak release) is always atomic.

## Cycles

Two `Shared<T>` values pointing at each other never reach count 0 and leak. Break the cycle with `Weak<T>`: make the back edge weak (`downgrade parent`), and the block is reclaimed when the strong owners drop. `upgrade weak` returns `Nullable<Shared<T>>`, null once the payload is gone. The compiler detects no cycle: the user picks the weak edge.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Strong-count cycles | Leak; no cycle detector | a sema analysis proposing weak edges |
| Race freedom of the payload | Not provided; use `synchronized` | out of the tier |
| Automatic promotion of collection elements to `Shared<T>` | Not implemented; use `share new T(...)` | a sema analysis over collection lifetimes |
| Moving an existing flat array into the shared tier | Refused: `share` accepts only an allocation written inside the call (`shared_call::share_array_allocation`); `unshare` of `Shared<T[]>` is E0766 | teaching `alloc/transitions.rs` the `[capacity \| length]` header |

## See also

- [`keywords.md`](../ownership/keywords.md) — why `Shared<T>` is a type and `mut` / `own` are prefixes
- [`allocator-routing.md`](../runtime/allocator-routing.md) — the runtime call builder
- [`destructors.md`](../runtime/destructors.md) — destructors at count zero
