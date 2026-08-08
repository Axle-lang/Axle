# Memory lowering — `HirAllocStrategy` dispatch + GEPs + lifetime intrinsics

`hir_codegen/alloc/` + `hir_codegen/mem/` — all memory goes through here.

## Allocation dispatch

Codegen reads the sema-stamped `HirAllocStrategy` variant and emits the
matching IR sequence — no size/threshold inspection at lowering time.
Conceptual view in [`../../memory/runtime/allocator-routing.md`](../../memory/runtime/allocator-routing.md).

```rust
match strategy {
    HirAllocStrategy::StackAlloca       => alloca [N x T] (+ optional memset)
    HirAllocStrategy::LibcCalloc        => calloc(count, sizeof T)
    HirAllocStrategy::HugeCalloc        => __axle_runtime_huge_calloc(count, sizeof T)
    HirAllocStrategy::LibcMalloc        => malloc(count * sizeof T) (+ optional fill)
    HirAllocStrategy::HugeAlloc         => __axle_runtime_huge_alloc(size)
    HirAllocStrategy::ArenaBump         => inline bump (alloc/arena_alloc.rs)
                                         → axle_arena_alloc_slow on chunk-exhaustion
    HirAllocStrategy::SharedAlloc       => axle_shared_alloc (16-byte refcount header)
    HirAllocStrategy::StdlibFfiHandle   => __axle_stdlib_<Class>_new(args)
}
```

`hir_analyses::alloc_routing` is the sole writer. Common tail: zero-init
+ `invoke_ctor`. The class-alloc zero-init decision is made by
`hir_analyses::zero_init` and read off `HirProgram::requires_zero_init`
keyed by the allocated `TypeId` (the map folds in the
`HirFunction::ctor_inits_all` proof that the ctor writes every field);
codegen reads the map rather than re-combining its `constructors`
index with `ctor_inits_all`. The array-repeat path skips zero-init when
sema stamped `uninit_ok`. When the ctor may
throw, `invoke_ctor` threads the **alloc expression's node id** into
`exceptions::emit_post_call_unwind_check`, so the owned locals live at
`new C(…)` are released on the post-ctor unwind edge (see
[`exceptions.md`](exceptions.md) §"Unwind-edge cleanups").

## Field GEP — `mem/field.rs`

For `obj.field`:
```llvm
%gep = getelementptr inbounds %ClassType, ptr %obj, i32 0, i32 <field_idx>
%val = load <type>, ptr %gep, align <N>
```

`field_idx` comes from the offset in `HirTypeDef::Class.fields`. `align` computed via LLVM datalayout.

### Safe field `obj?.field`

Uses an **entry-block alloca slot** (zero-initialised so the null branch
is a no-op), not a phi — the null and load branches both write the slot,
and the merge reloads it as the `Nullable` result (`mem/field.rs::safe_field`):

```llvm
%slot = alloca <Nullable T>          ; in the entry block
store <null>, ptr %slot              ; null branch is a no-op
%is_null = icmp eq ptr %obj, null
br i1 %is_null, label %safe.null, label %safe.load

safe.null:
  br label %safe.merge               ; slot keeps its null init

safe.load:
  %val = load <inner> ...            ; GEP the field, store it into the slot
  store <inner> %val, ptr %slot
  br label %safe.merge

safe.merge:
  %result = load <Nullable T>, ptr %slot
```

The `is_null` branch carries a flipped `NullCheck` weight (null = cold).

## Index GEP — `mem/index/`

For `arr[i]`:
```llvm
%gep = getelementptr inbounds %ElemType, ptr %arr, i64 %i
%val = load <type>, ptr %gep, align <N>
```

The i32→i64 widening picks `zext` when `HirIndexExpr.idx_signedness`
is `KnownNonNeg`, `sext` otherwise. Sema stamps the field once via
`hir_analyses::index_signedness` (literals ≥ 0, for-of induction over
non-negative range, …). Codegen emits the matching cast with no
shape inspection.

### The GEP base — which receivers need a load first

`mem/index/receiver.rs` resolves the pointer the GEP is built on, and
the whole question is whether the binding's storage slot **is** the
buffer or merely **holds its address**. `HirType::slot_holds_buffer_pointer`
is the single answer both this site and `stmt/var_decl.rs`'s load-cache
seeding read:

| Receiver type | Slot contains | GEP base |
|---|---|---|
| inline `T[N]` (local) | the buffer itself | the alloca |
| `T[]`, `HeapOwned<T>`, `HeapShared<T>`, `Borrow<T>`, `ArenaRef<T>` | the buffer address | `load ptr` out of the alloca |
| `ptr<T>` (typed raw pointer) | the buffer address | `load ptr` out of the alloca |
| `T[N]` **parameter** | the caller's buffer address (ABI) | `load ptr` out of the alloca |

Getting this wrong does not fail loudly. An access that GEPs the slot
of a pointer-holding binding reads *and* writes the stack-resident
pointer, so a program that writes cells and reads them straight back
still agrees with itself and returns the expected answer — it has
simply corrupted the pointer. The guard for it therefore has to cross
access paths (write by index, read by deref), which is what
`compile_pass/unsafe/ptr_index_read.axle` does; the IR-side form is
"no `alloca` survives `mem2reg`", pinned by
`crates/6-tools/axle_cli/tests/integration/ptr_index_ir.rs`.

Note `slot_holds_buffer_pointer` is deliberately wider than
`is_pointer_like`, which answers an *ownership* question (a raw
`ptr<T>` owns nothing and is not pointer-like). Storage layout and
ownership are separate facts and one predicate cannot carry both.

A `ptr<T>` receiver reaches the flat-GEP shape without a branch of its
own: `len_source_of` stamps it `HirLenSource::Unknown`, which is the
"no guard" case, and `peel_indexable` supplies `T` as the stride — so
`buf[i]` is one `getelementptr` rather than the `ptrtoint` / `add` /
`inttoptr` round trip the offset spelling needs (and which destroys
provenance for alias analysis).

### Bounds guard

For an index into a statically-sized inline array `T[N]`, codegen reads
the sema-stamped `HirIndexExpr.check: BoundsCheckPolicy` and, when it is
`Checked`, emits a runtime guard before the GEP:

```llvm
%bad = icmp uge i64 %i, N
br i1 %bad, label %idx.bounds.panic, label %idx.bounds.ok  ; RuntimeErrorGuard weights
idx.bounds.panic:
  call void @axle_panic_oob(i64 %i, i64 N)
  unreachable
idx.bounds.ok:
  ; assume(!bad); GEP + load
```

The single unsigned `uge` covers both bounds — a negative index sext'd
to i64 becomes a huge unsigned value ≥ N, and a too-large positive index
is caught directly. `bounds::check_index_access` stamps `Elided` when it
proves `0 ≤ idx < N` against the live range scope; codegen then emits the
bare GEP with no guard.

**Where the guard reads its length is stamped, not derived** (CONV-001).
`HirLenSource` rides the access beside `check`: `Const(n)` is a compile-time
count, `Header` the runtime `length` at `ptr - 8`, `Unknown` a receiver whose
length codegen cannot obtain, which is emitted unguarded.
Lowering writes it from the receiver type through the one classifier
`hir_builder::bounds::len_source_of`, and `hir_analyses::len_source` completes
it with the declaring local's `HirLocal::static_buf_count`, which **wins** over
`Header`: the two describe the same buffer and a compile-time length is what
lets SCEV drop the guard where a loaded one cannot. Codegen matches the enum
rather than deriving the bound from `receiver.ty`; the receiver type remains
the input to the *addressing-shape* decision below, which is a separate
question from how long the buffer is. A `Header` load carries
`!invariant.load` so LLVM may hoist it out of an indexing loop. The trap is
built by `mem/index/gep.rs::emit_bounds_trap` (shared by every length source)
over the `emit_oob_guard` helper.

The same field rides `HirArrayLen` (`arr.length`) and `HirBoundsPrecheck` (the
hoisted once-per-loop check), so a program cannot guard an access against one
length while reading another for the same buffer. On the precheck an unstamped
source is a typed internal error rather than a fallback — `loop_bounds_hoist`
hoists only accesses whose length it could read, and the tempting fallback of
loading a header anyway would let a precheck read a header off a buffer that
carries none.

The completion writes the two index surfaces only: `static_buf_count` is **not**
folded into `arr.length`. A guard wants the largest index the allocation admits;
a `.length` read wants the value the program observes. Keeping them apart means
a `.length` that is not already `Const` loads the header — the live value — so
no divergence between the two can silently truncate a loop over the array.

A count is a length only while the binding is single-assignment. `sema`'s
`buf_count` pass drops `static_buf_count` on any local its function re-binds,
and `len_source` downgrades such an access to `Header` rather than `Unknown`,
because a re-binding may *shrink* the buffer and the stale count is then
**larger** than the real length — the one direction that un-guards an overrun.
See [`../../sema/analyses/lowering-stamps.md`](../../sema/analyses/lowering-stamps.md).

For dynamic arrays (`T[]`), a header carries size + len. The static
element count for `T[N]` / `T[N](v)` / `malloc<T>(N)` locals is read
from `HirLocal::static_buf_count` (sema stamps it at lowering) so
codegen can emit the typed `[N x T] [0, i]` GEP rather than the flat
`T [i]` shape — keeps SCEV / IndVarSimplify on the i64 induction
path. The layout helpers live under `hir_codegen/aggregates/array/`
(not a separate `mem/array_storage.rs`).

## Address-of a place — `assignment::addr_of`

`&x` has two cases, and which one applies is a question about **storage**,
not about the operand's spelling:

| Operand | Result |
|---|---|
| `Local` / `Param` | the binding's alloca (`as_alloca`, which fails loudly on a `Direct` slot) |
| `Index` / `Field` | the projection's own GEP, through `lvalue::index_place_ptr` / `field_place_ptr` — the same resolvers the write path uses |
| `Deref(p)` | `p` itself: the operand already *is* the address |
| anything else (`&42`, `&(a + b)`, a call result) | a fresh entry-block alloca initialised with the value |

The projections route through the write path's resolvers on purpose, so
`&p` and a store to `p` name one location by construction rather than by
two implementations agreeing. Every fact the index GEP needs — widening
signedness, bounds policy, length source — is read off the node sema
stamped (CONV-001); the `match &operand.kind` sits in `assignment/mod.rs`,
which `check_no_kind_match_outside_dispatcher.sh` declares an addressing
unpacker (CONV-002).

Before that, only `Local` and `Param` were handled and every projection
fell into the last row — so `&arr[i]` handed back the address of a
*temporary holding a copy of the element*. Nothing diagnosed it: the only
use for such a pointer is to give it to something that writes through it,
so the write landed in dead memory and the array kept its old contents.
`putStr` in `core/bytes.axle` built empty buffers this way and took 17 red
run samples to explain. The guards are
`compile_pass/unsafe/addr_of_index_is_the_element.axle` and
`addr_of_field_is_the_field.axle`, which cover both receiver kinds and
both remaining place forms.

`&GLOBAL` is in the last row and belongs there. A global is a
**compile-time constant** (`HirGlobal { init: HirConstValue }`) that
`expr/leaves/globals.rs::load_global` materialises inline at each use —
there is no module-level storage, so there is no address of a global to
hand out. The temporary is the only thing `&GLOBAL` can mean, exactly as
for `&42`.

## Bulk memory operations — `loops/idiom.rs`

`HirStmtKind::ArrayFill` and `HirStmtKind::ArrayCopy` are synthesised
by sema's `hir_passes::array_idioms` from `for i of lo..hi { arr[i] = … }`
patterns and their normalised C-style `for (i = lo; i < hi; i++)` twins.
Both carry sema-stamped fields codegen reads :

- `HirArrayFillStmt.fill_byte: FillByte` — the settled memset byte.
  `Const(b)` is a byte-replicable constant (`extract_fill_byte`);
  `Runtime(expr)` is a loop-invariant runtime byte over a single-byte
  element, lowered once and normalised to the `i8` memset operand.
- `HirArrayCopyStmt.lower_mode: ArrayBulkMode` —
  `Inline { bytes }` routes through `@llvm.memcpy.inline` ;
  `RuntimeIntrinsic` falls back to `@llvm.memcpy`. Sema decides by
  folding `(hi - lo) * sizeof(elem)` against
  `axle_common::limits::MEMCPY_INLINE_MAX_BYTES`.

## Dynamic-array layout

```
[ i64 capacity | i64 length ] [ T x capacity ]
                              ^ ptr returned to user
```

Codegen GEPs with negative offset to access the header (`arr.length`).

## Array free — `alloc/array_free.rs` + `alloc/tier_resolver.rs`

Every dynamic-array backing buffer is released through the single
tier-correct emitter `tier_resolver::emit_buffer_free(cg, base,
free_size)` — the free-side mirror of `resolve_tier`'s deallocator
column. `base` is the real allocation base (header already adjusted by
the caller); `free_size: Option<u64>` is the sema-stamped tier
discriminator, so codegen never re-derives the tier from a recomputed
size (CONV-001):

- `Some(n)` — the mmap'd huge tier: `__axle_runtime_huge_free(base, n)`
  unmaps the exact original byte size.
- `None` — the libc tier: `libc::free(base)`.

Three HIR shapes reach it :

- `HirStmtKind::Free(ptr)` — POD element type. `emit_buffer_free(base, None)`.
- `HirStmtKind::DropArray { ptr, has_header, free_size }` — tier-correct
  scope-exit release. `base` is `ptr - ARRAY_HEADER_SIZE` when
  `has_header`, else `ptr` (`T[N](v)` carries no header); then
  `emit_buffer_free(base, free_size)`.
- `HirStmtKind::FreeArray { ptr, element_cleanup: Some(block) }` — refcounted or destructor-bearing element type. Lowered as a per-slot loop : load the slot, null-check, run `element_cleanup` (a `RefcountDec` for `Shared<U>` elements — carrying a `RefcountAtomicity` that selects the atomic-vs-plain strong-count decrement and the conditional last-drop `Acquire` fence, exactly like the single-object path, see [`../../memory/tiers/shared-refcount.md`](../../memory/tiers/shared-refcount.md) ; a `<class>::__dtor + libc::free` pair for user classes with a `drop()`), then a tier-dispatching buffer free once the walk completes: it reads the `[capacity|length]` header, recomputes the exact allocation byte size, and routes through `__axle_runtime_huge_free(base, n)` (munmap when `n ≥ HUGE_PAGE_MIN_BYTES`, `libc::free` otherwise) — so a field/local `T[]` holding either a libc or an mmap'd huge buffer is released through the correct allocator.

`resolve_tier` refuses the storage-only strategies (`StackAlloca` /
`ArenaBump` / `StdlibFfiHandle`) with a typed `internal_err` — they own
no runtime buffer symbol and must never reach a heap-buffer free site.

## Element byte size — single SSOT

`aggregates/array/layout.rs` answers one question — *how many bytes does
one element of this array occupy?* — and every byte extent is a view of
that answer: the alloc request, the memset/memcpy length, the
constant-folded GEP offset, the `align` attribute.

`elem_size_bytes(cg, elem)` reads sema's own
`HirType::storage_size_bytes` — the byte count `alloc_routing` sized the
allocation tier with, so a folded request can never disagree with the
tier chosen for it (CONV-001). Codegen holds **no** parallel size table:
there is no classification of the LLVM type. The pointer-shaped element
types (`string`, `own<T>`, `Shared<T>`, a class element) are the one
case sema leaves unsized — it routes every one of them to the plain libc
tier, so no size-driven decision was taken there — and their width is
read off the module's own pinned data layout (`AbiLayout::abi_size`) so
the extent still folds to a literal instead of a symbolic
`ptrtoint sizeof` constexpr that survives below `-O1`. A composite
element (record / fixed array / vector) stays unsized and takes the
dynamic `size_of` emission path.

`align_for_size` is the **derived view** (byte size filtered to a
power-of-two, else `1`) and `elem_align_bytes` composes the two, so the
memset/memcpy size and alignment can never drift. `array/fill.rs`
carries the guard that the alignment view agrees with
`storage_size_bytes` on every primitive **and** that
`array_elem_storage_type` maps each primitive to the LLVM type of that
width; `tests/samples/compile_pass/l1d_float_array_element_width.axle`
catches the same drift end to end (`f32` sized as `f64` half-zeroes the
buffer, and the tail slot reads back non-zero). An `[a, b, c]` literal
(`array/init.rs`) likewise carries a `debug_assert_eq!` that the stamped
`[N x T]` length equals `elements.len()` — defence in depth for the
`[0, i]` GEP addressing.

## Slot reclaim — `mem/reclaim_slot.rs`

`HirStmtKind::ReclaimSlot { place, cleanup }` releases the displaced
element of one owned collection slot **before** a mutator overwrites it.
Sema's reclaim rewrite stamps the node ahead of a
`self.<arr>[slot] = elem` store ; `place` is the `receiver[idx]` read of
the slot being overwritten (it carries the store's `idx_signedness` /
bounds policy). Codegen loads the current value, skips a null slot (the
same null-skip the `FreeArray` walk applies over sparse capacity), and
dispatches on the sema-stamped `ArrayElementCleanup` disposition —
reusing the per-slot cleanup emitters verbatim (`emit_free_string_slot`,
`emit_refcount_dec_with_drop`, `emit_dtor_then_free`) : exactly one iteration
of the `array_free` element walk without the loop. The current block
continues at `reclaim.cont` (`LL_RECLAIM_*` labels), so the following
store lowers into a live block.

## Transitions — `alloc/transitions.rs`

`HirExprKind::ShareOwned(inner)` and `HirExprKind::TryUnwrapShared(inner)` lower the `own ↔ Shared<T>` boundary :

- `emit_share_owned` : `axle_shared_alloc(sizeof T)` + a post-allocation `axle_has_exception()` poll (the runtime turns OOM into a catchable exception returning null, so the poll routes it before the memcpy dereferences the slot) + memcpy of the whole struct (the `__type_id` RTTI slot — leading for a normal class, trailing for a throwable one — is copied, so no separate `stamp_type_id` is needed) + `libc::free(src)`. The source operand is `Consumed` at sema and excluded from drop-insertion, so the `free` here is the sole release. The copy size is `sizeof(T_static)`; sema guarantees the operand's static type equals its dynamic type at a `wrap` site, so no derived payload is truncated.
- `emit_try_unwrap` : the speculative strong-count decrement IS the drop of this handle's reference → branch on `== 1`. The decrement resolves its `RefcountAtomicity` from the payload class via `cg.refcount_atomicity(Some(elem_id))` (this is a node-less site), so a thread-local class takes the plain `load`/`sub`/`store` and **skips** the last-drop `Acquire` fence, while an escaping class keeps the atomic shape — the same promotion the stamped nodes get. Unique branch : `libc::malloc` + memcpy + `axle_shared_free` → `Nullable::Some(own_ptr)`. Contended branch : **no** restore-increment — the reference is genuinely released (surviving holders free at their own scope exit, so it's leak-free) → `Nullable::None`. `Nullable<own T>` is an opaque pointer, so the merge is a single `phi` of `own_ptr` against `null`.

`HirStmtKind::StackDtor { class, ptr }` is the frame-pop destructor for stack-promoted user classes : a direct `<class>::__dtor(ptr)` call without `free` (the alloca is reclaimed by the LLVM frame). A field-bearing stdlib collection (`HashMap`) is stack-promoted and torn down through exactly this path — its synthesised `__dtor` `FreeArray`s the internal buffers.

`HirStmtKind::DropOwnedObject { class_id, ptr, nullable }` frees a single owned heap object — the `Shared::try_unwrap` recovery and any `HeapOwned<class>` binding/field : an optional null-guard (when `nullable`), then the registered `<class>::__dtor(ptr)` (if any), then `libc::free(ptr)` at the raw base (no header offset, unlike `DropArray`).

`HirStmtKind::DropEnumPayload { local, enum_ty }` (`stmt/drop_enum.rs`) tears down a payload-bearing enum **local** at scope exit. The enum is an inline value-type union (`{ tag, storage }`), so there is no allocation to free — only the owned resources a variant's payload holds. Codegen loads the tag, `switch`es on the discriminant, and in each variant block that owns a field GEPs the variant struct off `storage`, loads the pointer-shaped payload, and routes it to its teardown (`field_drop`): a `string` via `axle_string_free`; an owning object `HeapOwned<User>` via the class dtor-then-free; a `Shared<T>` via `emit_refcount_dec_with_drop` (a node-less site, so the atomicity is resolved through `refcount_atomicity` and the last-drop dtor through `indices.destructors`); a `Weak<T>` via the null-safe `emit_weak_dec_slot`; and a dynamic `T[]` via `alloc::array_free::lower_free_array_ptr` — the raw-pointer entry point of the `FreeArray` walk, so the exact per-element cleanup + tier-correct buffer free runs straight from the union pointer with no HIR expression to lower. Variants with no owning field fall through the switch default. Drop-insertion registers the local as a single value-owner (`collectors::collect_owning_enums`), and a local moved into a payload is marked `moved_out` (`MovedOutCollector`'s `EnumCtor` arm) — **except** a strong-refcounted `Shared` payload, which is co-owned: `refcount_balance` raises the matching `RefcountInc` at the `EnumCtor` and the source keeps its own dec, so a `let b = a` alias / by-value pass / move-from-local frees each resource exactly once. The owning set is one predicate, `HirType::enum_payload_owns_resource` (read by the declaration gate `hir_builder::type_def::enum_::is_supported_payload`, the drop-insertion collector, and the codegen variant collector, so they cannot drift): `String`, `HeapOwned<User>`, `HeapShared`, `HeapWeak`, and a **dynamic** `Array`.

The three `Weak<T>` operations lower the strong ↔ weak boundary :

- `HirExprKind::Downgrade(inner)` : `axle_shared_downgrade(ptr)` — bumps the weak count and returns the same pointer typed `Weak<T>`.
- `HirExprKind::UpgradeWeak(inner)` : `axle_weak_upgrade(ptr)` — a CAS-loop that bumps the strong count iff it is non-zero, returning the pointer (`Nullable::Some`) or null (`Nullable::None`) once the payload has been dropped.
- `HirExprKind::WeakDec(inner)` : `axle_weak_decrement(ptr)` — the `Weak<T>` drop; decrements the weak count and deallocates the block when both counts reach zero. Emitted as a scope-exit cleanup by `drop_insertion` for every `Weak<T>` binding.

## Lifetime intrinsics

For `StackAlloc`s, emits `@llvm.lifetime.start` at the function's
entry block (after the alloca) and `@llvm.lifetime.end` immediately
before every function-exit terminator. Granularity is
**function-scope**: the intrinsics span the whole body rather than the
lexical scope of each binding, so LLVM does not stack-color disjoint
bindings into the same slot.

See [`../optimization/lifetime-fn.md`](../optimization/lifetime-fn.md).

## Null-pointer treatment

Axle treats the null address as **invalid**. Every dereference path
either goes through a sema-emitted null check or has been proven
non-null upstream by `nullable-narrowing` and the
`HirType::is_nonnull_pointer` predicate (single source of truth, shared
between the param-side `nonnull` attribute and the load-side
`!nonnull` metadata). For field loads the verdict is pre-stamped on
`HirFieldExpr.load_attrs.nonnull` by `hir_analyses::load_abi_attrs` so
codegen never re-inspects `HirType` at emit time. Codegen inherits
LLVM's default policy: address `0` is undefined behaviour and the
optimiser is free to assume `nonnull` pointers stay non-null.

Consequence: we never set the function attribute
`"null-pointer-is-valid"="true"`. A null deref miscompiles by
design — the compiler relies on sema's null discipline to rule out
the case before it reaches codegen.

## See also

- [`../../memory/runtime/allocator-routing.md`](../../memory/runtime/allocator-routing.md)
- [`../../memory/tiers/heap.md`](../../memory/tiers/heap.md)
- [`../../memory/tiers/dynamic-arrays.md`](../../memory/tiers/dynamic-arrays.md) — element-cleanup walk
- [`../../memory/ownership/transitions.md`](../../memory/ownership/transitions.md) — `Shared::wrap` / `Shared::try_unwrap` HIR forms
- [`exceptions.md`](exceptions.md) — cleanup on exception
