# Allocation dispatch — strategy table and construct-in-place

**What.** How each allocation site becomes an allocation call or an inline
sequence, and how a constructor runs on the result.

**Why.** The tier (stack, heap, huge, arena, shared) decides lifetime and cost.
Codegen must emit exactly the sequence that tier names, or the teardown would
free memory the wrong way.

**How.** Sema decides the tier and stamps it. Codegen reads the stamp and
transcribes it. Two dispatch keys carry the decision, one per kind of site:

| Site kind | Dispatch key | Read in |
|---|---|---|
| Array buffers (`T[N](v)`, `new T[n]`, `ArrayRepeat`, `ArrayConcat`, …) | `HirAllocStrategy` on the node | `alloc/tier_resolver.rs` and `aggregates/array/` |
| Object construction (`new T(args)`) | the HIR variant `HeapAlloc` / `StackAlloc` / `ArenaAlloc` / `SharedAlloc` | `alloc/heap.rs` (`AllocKind`) |

An object's `strategy` field is not its tier. Sema sets `LibcMalloc` on every
`HeapAlloc` and `StackAlloc` object, as a neutral default, so the variant is the
only fact that says where an object lives.

## Allocation routing table

```
array site ──► HirAllocStrategy ──┬─ StackAlloca ─────► alloca (entry block)
                                  ├─ LibcMalloc ──────► malloc
                                  ├─ LibcCalloc ──────► calloc
                                  ├─ HugeAlloc/HugeCalloc ─► __axle_runtime_huge_*  (`new T[N]`: Calloc while zeroed)
                                  ├─ ArenaBump ───────► inline bump, axle_arena_alloc_slow
                                  ├─ SharedAlloc ─────► axle_shared_alloc
                                  └─ StdlibFfiHandle ─► the class's native constructor

object site ───► HIR variant ─────┬─ HeapAlloc ───────► malloc (`emit_struct_malloc`)
                                  ├─ StackAlloc ──────► entry-block slot
                                  ├─ ArenaAlloc ──────► inline bump
                                  ├─ SharedAlloc ─────► axle_shared_alloc
                                  └─ stdlib FFI class ► __axle_stdlib_<Class>_new

non-FFI object paths ──► zero-init (requires_zero_init) ──► construct_into ──► call_ctor
```

The symbol names come from `axle_common::abi::symbol` (`MALLOC`, `CALLOC`,
`FREE`, `HUGE_ALLOC`, `HUGE_CALLOC`, `HUGE_FREE`, `SHARED_ALLOC`, `SHARED_FREE`),
not from literals in codegen.

### Strategy table

| Strategy | Codegen emission | Header | Cleanup |
|---|---|---|---|
| `StackAlloca` | `alloca [N x T]` (+ optional memset) | none | frame reclaim |
| `LibcCalloc` | `calloc(1, total)` — one member of the byte total | none | `free` |
| `HugeCalloc` | `__axle_runtime_huge_calloc(1, total)` | none | `__axle_runtime_huge_free` |
| `LibcMalloc` | `malloc(count * sizeof T)` (+ optional fill) | none | `free` |
| `HugeAlloc` | `__axle_runtime_huge_alloc(size)` | none | `__axle_runtime_huge_free` |
| `ArenaBump` | inline bump, `axle_arena_alloc_slow` on chunk exhaustion | none | frame reclaim |
| `SharedAlloc` | `axle_shared_alloc` (16-byte refcount header) | yes | `axle_shared_free` |
| `StdlibFfiHandle` | `__axle_stdlib_<Class>_new(args)` | depends on class | depends on class |

### Typed handles the emitters pass around

| Type | Where | Variants or fields | What it replaces |
|---|---|---|---|
| `TierKind` | `alloc/tier_resolver.rs` | `Libc`, `Huge`, `Shared` | a caller comparing an allocator's symbol spelling to learn its family |
| `TierOps` | `alloc/tier_resolver.rs` | `kind`, `allocator`, `header_size` | a symbol, a header size and a tier flag travelling as separate values |
| `DataInit` | `axle_common` (`lang.rs`) | `Zeroed`, `Unzeroed` | a positional `bool` for "clear the data region"; the AST field (`NewArray.data_init`), the HIR stamp (`HirNewArray.data_init`) and the codegen argument are one type |

Sema writes the strategy. The routing pass is `hir_analyses::memory::alloc_routing`.

## Common tail: zero-init + `invoke_ctor`

Object paths converge in `alloc/heap.rs`:

1. **Zero-init.** Read `HirProgram::requires_zero_init`, a map keyed by the
   allocated `TypeId`. Sema (`hir_analyses::memory::zero_init`) folds in the
   `HirFunction::ctor_inits_all` proof that the constructor writes every field.
   Codegen reads the map and does not recombine the constructor index with
   `ctor_inits_all`.
2. **Constructor.** `call_ctor` invokes the constructor the site names
   (`HirAllocation::ctor_fid`), read through `read::class::site_constructor`.
   Sema stamps it on every site of an analysed program: where the source wrote
   `new C(args)` the overload is resolved from the arguments, and a site the
   compiler built is answered by `hir_analyses::dispatch::site_constructor`
   (the class's only constructor, else the nearest ancestor's). A launch
   (`concurrency/spawn.rs`) reads the same door, so the two lowerers cannot
   answer differently for one site.

The array-repeat path skips zero-init when sema stamped `uninit_ok`. A `new T[n]`
clears its data region only when `data_init` is `Zeroed` **and** the stamped tier
does not hand over zeros itself (`HirAllocStrategy::zeroes_on_allocation`): a
`HugeCalloc` buffer is allocated through `__axle_runtime_huge_calloc(1, total)`
and left alone. A zeroed buffer on the libc tier is one `calloc(1, total)` for the same
reason: one call to emit and to count, and the byte total stays the **last** operand,
where it sits on a plain `malloc`, so a reader of the size operand sees the total and
not the member count. The allocation's SSA value is named `%new.array`
(`labels::LL_NEW_ARRAY`) whichever call made it, because it is the `new T[n]`, not the
libc function, that the name reports.

When the constructor may throw, `call_ctor` runs
`exceptions::emit_polled_unwind_check`
(`hir_codegen/exceptions/post_call_check.rs`) with the allocation expression's
own unwind edge. The owned locals live at `new C(…)` are then released if the
constructor throws, and a heap or shared site also releases the block it obtained
before the call (`emit_polled_unwind_check_abandoning`). `lower_alloc` reads which
release from the edge, `UnwindReplay::abandoned`, which `hir_analyses::abandoned_release`
stamps from the tier and the constructor's `HirFunction::unwind_owner`, and hands
down an `AbandonedBlock` only when it names one (`AbandonedBlock::owed`); a constructor
that parked `self` gets `Withheld` and leaks instead of dangling.

Fields the constructor wrote before raising are released by the constructor's
own raising paths, not by this edge. A constructor cannot carry the failure in
its return value, so the check reads the runtime slot instead. See
[`../exceptions.md`](../exceptions.md), section "Unwind-edge cleanups".

## Construct-in-place (stack-promoted objects)

Escape analysis can turn a `HeapAlloc` into a `StackAlloc` when the object does
not escape (`hir_passes::memory::escape::promote_stack_allocations`,
`escape/promoter.rs`). The promoter has one exclusion: a stdlib handle class
(`is_stdlib_handle`, whose instance is a native registry index) is never
promoted and stays on the `StdlibFfiHandle` path. Every other class, user-defined
or pure-Axle stdlib (`HashMap`, `ArrayList`, …), is promoted when it does not
escape.

A promoted object goes through the same `construct_into` as a heap object:

1. the stack slot is allocated (`stack_alloc` → `entry_slot`);
2. zero-init runs when `requires_zero_init` says so;
3. the RTTI tag is stamped;
4. the constructor is called.

No `free` is emitted. The frame reclaims the slot.

Sema schedules a `HirStmtKind::StackDtor` at the frame's exit for a class with a
stack-compatible destructor. `stmt/cleanup.rs::lower_stack_dtor` lowers it to a
direct `__dtor` call on the slot.

## See also

- [`../memory.md`](../memory.md) — memory lowering overview
- [`addressing.md`](addressing.md) — GEP emission
- [`lifecycle.md`](lifecycle.md) — free and transition paths
- [`../../../memory/runtime/allocator-routing.md`](../../../memory/runtime/allocator-routing.md) — runtime dispatcher
- [`../../../memory/tiers/heap.md`](../../../memory/tiers/heap.md) — tier semantics
- [`../../../sema/analyses/lowering-stamps/allocation.md`](../../../sema/analyses/lowering-stamps/allocation.md) — the stamp that decides `HirAllocStrategy` and the tier, which this page's dispatch table transcribes

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| The common tail runs zero-init, then the constructor; construct-in-place runs slot, zero-init, tag, constructor | `evaluate_ctor_args` lowers the constructor arguments first, before the block is obtained (so an argument that raises abandons nothing) and so before zero-init or the tag touch the storage, because an argument may read the bytes zero-init clears. A nested `new A(new B())` therefore takes `B`'s block before `A`'s | missing | `crates/3-codegen/axle_codegen/src/hir_codegen/alloc/heap.rs` (`lower_alloc`, `evaluate_ctor_args`) |
