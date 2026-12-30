# Runtime attrs — catalogue for runtime fns

**What.** One table row per runtime symbol, giving the LLVM attributes and memory effect that symbol carries.

**Why.** A runtime function has a fixed, known contract, so its attributes can be written down once. Sema has no analysis of a body it never compiles.

**How.** Each row is projected onto the LLVM kernel plan and stamped when the symbol is declared, whichever door declared it.

`axle_codegen_lowering/src/optimization/attrs/runtime_attrs/` — a keyed table of pre-defined LLVM attributes for each runtime fn declaration, in three files: `catalogue.rs` holds the column struct and the rows, `plan.rs` the projection onto the LLVM kernel plan and the three entry points that apply it (its suite is `plan_tests.rs`), `mod.rs` the wiring.

The table is the one file under `axle_codegen_lowering/src/` the length gate exempts — it has no cohesion boundary to cut at — and keeping the code out of it is what stops that exemption covering anything but rows.

**Three entry points:**

- `apply(types, symbol, fn_val)` — invoked at declaration time by `declare_named`, the half `declare_runtime` and `declare_shaped_fn` share, so a symbol is attributed once per module whichever door declared it; stamps the full catalogue set.

- `apply_if_readonly_query(types, symbol, fn_val)` — stamps onto a native `@link(symbol = …)` FFI declaration **only** when its row has `memory == MemoryEffect::ReadOnly`. A catalogued native whose row is allocator-shaped (`malloc` / `calloc` / `free`, …) is not reached here at all: `functions::declare` (see [`../runtime-interface/runtime-calls.md`](../runtime-interface/runtime-calls.md), section "A native `@link(symbol = …)` import is the same door") declares it through `declare_runtime` before this gate runs, which stamps the row whole — `allocsize` / `alloc_family` / return-`noalias` included, because the symbol is the one external function whichever caller declares it first. This gate then only adds what the full-row declaration does not: the read-purity summary for a query the allocator path never reaches. `functions::declare` itself withholds a different set from that same shared declaration — the per-binding parameter-position plan (`with_params`) built from this one binding's own parameter types, which no other caller of the symbol agreed to.
- `apply_if_native_producer(types, symbol, fn_val)` — the allocating-side counterpart; stamps return-`noalias` / `nofree` / `willreturn` on native `native_producer` rows (e.g. `__stringRepeat` / `__txtFormatDecimal`).

All three look the row up in `plan.rs`, through the one lookup over `CATALOG`. Each projects the row onto the LLVM kernel's `FnAttrPlan` through `RuntimeAttrSet::plan(symbol)` and hands it to `apply_fn_plan`, the single site that reaches LLVM's attribute API. Two things follow.

A row is testable as a **value** — `set.plan(sym) == FnAttrPlan { … }` needs no LLVM context and no printed IR to search, and it says which *position* each attribute lands on, which a substring search cannot.

And the plan is screened whole before the first attribute is attached, so a row whose `allocsize` names an argument the declaration does not have is refused at the stamping site rather than at a module-wide `verify()` a hundred functions later. The three are therefore fallible; their callers propagate.

```text
CATALOG row (catalogue.rs, keyed by axle_common::abi::symbol::*)
   |  RuntimeAttrSet::plan(symbol) -> FnAttrPlan          (plan.rs)
   v
apply / apply_if_readonly_query / apply_if_native_producer
   |  apply_fn_plan screens the plan whole, then attaches it
   v
LLVM declaration attributes      +   writes_nothing(row) -> RuntimeCall arena sync
```

## Why a separate catalogue

Runtime fns (`axle_arena_alloc_slow`, `__axle_runtime_huge_alloc`, `axle_shared_alloc`, `axle_throw`, `axle_mutex_lock`, …) have **fixed, known** semantics. No need to infer via sema analyses — we hardcode the attribute set per symbol.

## Shape

```rust
// optimization/attrs/runtime_attrs/catalogue.rs
struct RuntimeAttrSet {
    nounwind: bool,
    returns_noalias: bool,          // `noalias` on the return slot
    nofree: bool,
    nosync: bool,
    willreturn: bool,
    cold: bool,                     // throw / panic / abort paths
    speculatable: bool,             // safe to execute unconditionally, so LICM may
                                    // hoist the call past the guard it sits behind
    noinline: bool,                 // the body carries its own loop; inlined, that
                                    // loop sinks into the caller's and stops hoisting
    allocsize: Option<AllocSizePlan>,
                                    // `AllocSizePlan::bytes(i)`        = `allocsize(i)`
                                    // `AllocSizePlan::elements(i, j)`  = `allocsize(i, j)`
                                    // named, because the two indices swap between the shapes
    allockind: Option<AllocFnKind>, // FRESH_UNINITIALIZED / FRESH_ZEROED
    alloc_family: Option<&'static str>,
                                    // "malloc" / "axle_huge" / "axle_arena" / "axle_frame"
    memory: MemoryEffect,           // typed memory(...) summary — a REQUIRED verdict
    native_producer: bool,          // gates `apply_if_native_producer` (allocating-side rows)
}
// `noreturn` is deliberately not a column: which helpers end the process is
// `abi::never_returns`', shared with the runtime's own declarations, and a
// column here would be a second answer to a question already settled.

const CATALOG: &[(&str, RuntimeAttrSet)] = &[ /* one row per symbol */ ];

pub(crate) fn apply<'ctx>(
    types: Types<'ctx>,
    symbol: &str,
    fn_val: Function<'ctx>,
) -> Result<(), CodegenError>;
```

Symbol literals come from `axle_common::abi::symbol::*` — never hand-typed at the call site.

## The `memory` verdict is required

`memory` is not an `Option`, and that is the point. An absent summary and a
deliberate refusal to bound a callee emit **the same IR**, so a row nobody
classified reads exactly like one somebody thought about. An unclassified row
makes LLVM treat the call as a read-write clobber of every location: every
hoisted load dead at the call, no vectorisation across it, no CSE.

For `malloc` / `calloc` / `free` `TargetLibraryInfo` supplies the summary at
`-O ≥ 2`. For a name LLVM has never heard of — every `axle_*` symbol here —
this table is the only description there is, and at `-O0` no inference pass runs
for anyone.

`MemoryEffect::Unknown` is therefore the **written** refusal: it emits nothing, as an absent summary would, but it must be typed out, justified above its row, **and named in `every_row_states_a_memory_verdict_and_every_refusal_is_named`**. A row that keeps `Unknown` without joining that list fails the build.

The same discipline as `Transform::tier`, whose exhaustive match forbids adding a transform without classifying it.

Which way each verdict runs must be stated, because the two directions are not
symmetric: **an under-claim is a silent miscompile** — LLVM forwards a load
across a call that wrote it — while an over-claim only loses a fold.

The three refusal families, and the argument for each:

| family | why it cannot be bounded |
|---|---|
| `REFCOUNT_INCREMENT` / `_DECREMENT`, `MUTEX_LOCK` / `_UNLOCK`, `TASK_SPAWN` | synchronisation edges. Bounding the locations would let LLVM sink a plain store to a global *past* a release the program relies on publishing — the store would then not be visible to the acquiring thread, and nothing on the failing path would name the row. The launch hands its task to a peer carrier that may run it before the call returns |
| `AWAIT`, `CORO_AWAIT`, `CORO_WAIT_UNTIL`, `CORO_CANCEL`, `JOIN_*`, `ARENA_RUN_FINALIZERS_TO` | they drive user code — a resumed coroutine, a task run by the carrier step, a registered destructor — which reaches whatever the program can name |
| `THROW`, `NATIVE_THROW`, `RAISE_TIMEOUT`, `PANIC_*`, `UNHANDLED_EXCEPTION`, `EXIT` | cold: ends the program or leaves the frame, with no hot code around it for a summary to buy anything |

Everything else is bounded, and the bounded half partitions into four shapes:
`ReadOnly` (pure readers of caller-nameable memory), `InaccessibleMemRead`
(takes no pointer, reports on runtime-private state only this thread's own calls
change), `InaccessibleMem` (a malloc-shaped callee — LLVM's own summary for one:
the storage it hands out is memory no caller could name before the call — or
runtime-private state written as well as read: the clock, the task-table
peeks), and `ArgAndInaccessibleMem` (its pointer arguments plus private
bookkeeping, and no caller global — releases, the arena's out-parameter writers,
the registrar, the string producers).

### A read summary is a loop-invariance claim

`memory(read)` and `memory(inaccessiblemem: read)` tell LLVM that a loop which calls nothing that writes cannot change the call's answer — so LICM lifts the call into the preheader. That is sound for state only this thread moves (the exception slot, the arena's counts) and a miscompile for state another thread moves.

`axle_task_is_alive` / `axle_coro_is_done(_by)` report on a task a peer carrier settles, so they carry `inaccessiblemem: readwrite`: with `read`, `while (t.isAlive()) { n = n + 1; }` was compiled to one peek and an infinite loop at `-O2`.

The `rw` over-claim costs a fold and keeps every frame-field load live, since it still names no caller memory.

Guarded by `runtime_attrs::hoist_tests`, which runs `default<O2>` over a spin loop per peek and asks whether the call still sits in a block the loop branches back to — beside the contrast that `axle_has_exception` *is* lifted from the same loop.

### What the runtime-call door reads from a row

`RuntimeCall::build` flushes the arena cursor before a runtime call and reloads the chunk slots after it, because a callee may run user code that marks the arena, or swap its chunk.

`plan.rs`'s `writes_nothing` — the row's `memory` verdict read through `MemoryEffect::writes_nothing` — lifts both for a callee that can do neither: the exception poll, the string header reads, the pure `memory(none)` helpers. An uncatalogued symbol answers `false` and keeps the sync.

The local load cache is still dropped around every runtime call.

## Fact table

Every row is a fact codegen states about a symbol it did not compile. The
catalogue is the stamping source, so "stamped by" is the table itself.

| Entry point | Attached to | Licensing fact | Read by |
|---|---|---|---|
| `apply` | every runtime symbol declared through `declare_named` (`declare_runtime`, `declare_shaped_fn`) | the symbol's `CATALOG` row, whose `memory` verdict is typed | `plan.rs` projection, then `apply_fn_plan` |
| `apply_if_readonly_query` | a native `@link(symbol)` declaration whose row is `ReadOnly` | the row's `memory` verdict | `functions/declare.rs::apply_native_readonly_query` |
| `apply_if_native_producer` | a native string producer whose row sets `native_producer` | the producer flag | the same declaration path |
| `writes_nothing` | every runtime call | the row's `memory` verdict, through `MemoryEffect::writes_nothing` | `runtime/call_builder.rs`, which skips the arena sync |

## What lands per symbol

The table below covers the core and concurrency rows, and
[the next one](#the-other-rows) the rest. `memory` reads `—` for none of them:
every row states a verdict, and `unbounded` is the written refusal.

`noreturn` is in the matrix because it is stamped, but it is **not** a catalogue column: `plan.rs` reads it from `abi::never_returns`, the same answer the runtime's own declarations are written against.

`speculatable` and `noinline` carry no column here because one row sets either — `axle_sdiv_magic` (both) — and it says why above itself in `catalogue.rs`.

A helper that caches into a static of its own is out of that set however private the static is: the first call stores, and `speculatable` is permission to run a call the program would not have run.

| Symbol | nounwind | noreturn | returns_noalias | nofree | nosync | willreturn | cold | allocsize | allockind | alloc-family | memory |
|---|:-:|:-:|:-:|:-:|:-:|:-:|:-:|:-:|:-:|:-:|:-:|
| `axle_has_exception` / `axle_current_exception_class_id` | ✓ | — | — | ✓ | ✓ | ✓ | — | — | — | — | `read` |
| `axle_take_exception` | ✓ | — | — | ✓ | — | ✓ | — | — | — | — | `inaccessiblemem: rw` |
| `axle_string_byte_len` | ✓ | — | — | ✓ | — | ✓ | — | — | — | — | `read` |
| `axle_string_byte_at` | ✓ | — | — | ✓ | — | ✓ | — | — | — | — | `read` |
| `axle_string_char_count_prefix` | ✓ | — | — | ✓ | — | ✓ | — | — | — | — | `read` |
| `axle_unhandled_exception` | ✓ | ✓ | — | — | — | — | ✓ | — | — | — | **unbounded** |
| `__axle_throw` | ✓ | — | — | — | — | — | ✓ | — | — | — | **unbounded** |
| `axle_native_throw` | ✓ | — | — | — | — | — | ✓ | — | — | — | **unbounded** |
| `axle_panic_msg` | ✓ | ✓ | — | — | — | — | ✓ | — | — | — | **unbounded** |
| `axle_panic_oob` | ✓ | ✓ | — | — | — | — | ✓ | — | — | — | **unbounded** |
| `malloc` | ✓ | — | ✓ | ✓ | — | ✓ | — | `(0)` | `alloc,uninitialized` | `malloc` | `inaccessiblemem: rw` |
| `calloc` | ✓ | — | ✓ | ✓ | — | ✓ | — | `(1, 0)` | `alloc,zeroed` | `malloc` | `inaccessiblemem: rw` |
| `free` | ✓ | — | — | — | — | ✓ | — | — | — | — | `argmem+inaccessiblemem: rw` |
| `__axle_runtime_huge_alloc` | ✓ | — | ✓ | ✓ | — | ✓ | — | `(0)` | `alloc,uninitialized` | `axle_huge` | `inaccessiblemem: rw` |
| `__axle_runtime_huge_calloc` | ✓ | — | ✓ | ✓ | — | ✓ | — | `(1, 0)` | `alloc,zeroed` | `axle_huge` | `inaccessiblemem: rw` |
| `axle_shared_alloc` | ✓ | — | ✓ | ✓ | — | ✓ | — | — | — | — | `inaccessiblemem: rw` |
| `axle_arena_alloc_slow` | ✓ | — | ✓ | ✓ | — | ✓ | — | `(0)` | `alloc,uninitialized` | `axle_arena` | `argmem+inaccessiblemem: rw` |
| `axle_refcount_increment` | ✓ | — | — | ✓ | — | ✓ | — | — | — | — | **unbounded** |
| `axle_refcount_decrement` | ✓ | — | — | — | — | ✓ | — | — | — | — | **unbounded** |
| `axle_arena_allocate` | ✓ | — | — | ✓ | — | ✓ | — | — | — | — | `inaccessiblemem: rw` |
| `axle_arena_reset` | ✓ | — | — | — | — | ✓ | — | — | — | — | `argmem+inaccessiblemem: rw` |
| `axle_arena_mark` | ✓ | — | — | ✓ | — | ✓ | — | — | — | — | `inaccessiblemem: read` |
| `axle_arena_reset_to_mark` | ✓ | — | — | — | — | ✓ | — | — | — | — | `argmem+inaccessiblemem: rw` |
| `axle_mutex_lock` | ✓ | — | — | — | — | — | — | — | — | — | **unbounded** |
| `axle_mutex_unlock` | ✓ | — | — | ✓ | — | ✓ | — | — | — | — | **unbounded** |
| `__axle_now` | ✓ | — | — | ✓ | — | ✓ | — | — | — | — | `inaccessiblemem: rw` |
| `__axle_exit` | ✓ | ✓ | — | — | — | — | — | — | — | — | **unbounded** |
| `axle_panic_narrow` | ✓ | ✓ | — | — | — | — | ✓ | — | — | — | **unbounded** |
| `axle_spawn_args_alloc` | ✓ | — | ✓ | ✓ | — | ✓ | — | `(0)` | `alloc,uninitialized` | `axle_frame` | `inaccessiblemem: rw` |
| `axle_spawn_args_free` | ✓ | — | — | — | — | ✓ | — | — | — | — | `argmem+inaccessiblemem: rw` |
| `axle_coro_create` | ✓ | — | — | — | — | ✓ | — | — | — | — | `argmem+inaccessiblemem: rw` |
| `axle_coro_is_done` / `axle_coro_is_done_by` | ✓ | — | — | — | — | — | — | — | — | — | `inaccessiblemem: rw` |
| `axle_task_is_alive` | ✓ | — | — | ✓ | — | ✓ | — | — | — | — | `inaccessiblemem: rw` |
| `axle_task_spawn` / `axle_task_spawn_releasing` | ✓ | — | — | — | — | — | — | — | — | — | **unbounded** |
| `axle_raise_timeout` | ✓ | — | — | — | — | — | ✓ | — | — | — | **unbounded** |
| `axle_await` / `axle_coro_start` / `axle_coro_await` / `axle_coro_wait_until` | ✓ | — | — | — | — | — | — | — | — | — | **unbounded** |
| `axle_coro_cancel` | ✓ | — | — | — | — | ✓ | — | — | — | — | **unbounded** |
| `axle_join_begin` / `_step` / `_count` / `_results` | ✓ | — | — | — | — | — | — | — | — | — | **unbounded** |
| `axle_join_finish` | ✓ | — | — | — | — | — | — | — | — | — | **unbounded** |

### The other rows

| Symbol | Beyond `nounwind` | memory |
|---|---|---|
| `__axle_runtime_huge_free` | `willreturn` | `argmem+inaccessiblemem: rw` |
| `axle_shared_cache_alloc` | `returns_noalias`, `nofree`, `willreturn` | `inaccessiblemem: rw` |
| `axle_shared_cache_free`, `axle_string_pool_free` | `willreturn` | `argmem+inaccessiblemem: rw` |
| `axle_string_clone`, `axle_string_concat_n` | `returns_noalias`, `nofree`, `willreturn` | `argmem+inaccessiblemem: rw` |
| `axle_arena_push_finalizer` | `nofree`, `willreturn` | `inaccessiblemem: rw` |
| `axle_arena_finalizers_len` | `nofree`, `willreturn` | `inaccessiblemem: read` |
| `axle_arena_run_finalizers_to`, `axle_coro_launch` | none | **unbounded** |
| `axle_register_exception_class` | `cold` | `argmem+inaccessiblemem: rw` |
| `axle_exception_free` | `willreturn`, `cold` | `argmem+inaccessiblemem: rw` |

`axle_register_exception_classes`, `__axle_llc_bytes`, `axle_sdiv_magic` and the mangled stdlib text natives have rows too; the golden matrix states them.

The two OS-thread launch doors, `axle_thread_spawn` (`THREAD_SPAWN`) and
`axle_thread_create` (`THREAD_CREATE`), have no row in `CATALOG`. They are
declared without a summary or `nounwind`, which reads as the full clobber they
are. The stackful launch `axle_task_spawn` has a row with `nounwind` and an
unbounded memory verdict, for the synchronisation reason given above.

The row set here is a reading aid, not the authority: that is
`catalog_matches_golden_attribute_matrix_exactly`, which mirrors every row
once and fails when the two disagree.

**Conservative rows — rationale:**

- **`nofree` OFF** on `axle_refcount_decrement` (last drop → dtor + free), `axle_arena_reset` / `axle_arena_reset_to_mark` (recycle chunks) — LLVM keeps them on the alias/free graph. ON for non-freeing helpers like `axle_arena_mark`.
- **`nosync` OFF everywhere** — refcount inc/dec and mutex ops ARE synchronisation; they can't claim `nosync` even for caller-unobservable state.
- **`willreturn` OFF** on `axle_mutex_lock` (can block forever) and `__axle_exit` (never returns, also `noreturn`).
- **`willreturn` OFF wherever a body runs code the compiler did not write**, because `willreturn` is the promise that no such call diverges: `axle_arena_run_finalizers_to` calls the destructors the arena registered, and `axle_join_finish` releases collected values through their element destructor on the threw path. The rows that drive user code (`axle_await`, `axle_coro_await`, `axle_join_step`) withhold it for that reason, since a destructor that loops is a path on which such a call does not come back.
- **`__axle_llc_bytes` is `memory(inaccessiblemem: rw)`**, not `memory(none)`: its body reads a module-private atomic on every call and writes it on the first. The location axis is what keeps the row useful — the memory is not the caller's, so a caller's own loads stay live across the call — while the access axis says the call touches something. Nothing rests on it for placement either: codegen emits the call in the entry block, above every loop whose size test it feeds (`mem/prefetch.rs`), and `-O1` runs only the canonicalisation pipeline, which has no LICM to lift a per-site call. It is also **not `speculatable`** for the same reason the helper is not `memory(none)` — the first call stores.
- **`axle_arena_allocate`** mirrors `axle_arena_alloc_slow` on nounwind/nofree/willreturn but omits allocsize/allockind/alloc_family: it is not the allocator the inlined fast path models.
- **`axle_arena_mark` is `memory(inaccessiblemem: read)`** — receives no caller pointer, only reads thread-local allocator state. Cannot touch the `@axle_arena_cursor` global (internal, only inlined fast path names it). Plain `read` would permit caller-visible memory reads, forcing cursor reloads; inaccessiblemem bounds it correctly. The mutating helpers (`reset`, `reset_to_mark`, `alloc_slow`) write through passed pointers, so they cannot inherit this narrower summary.
- **`axle_coro_create` is `memory(argmem: readwrite, inaccessiblemem: readwrite)`** — reads the passed frame, writes the private task table, runs no user code (test-locked: `coro_create_bounds_memory_await_does_not`). **`axle_coro_start` carries the `Unknown` verdict**: it runs the callee's first segment. **`axle_coro_await` carries the `Unknown` verdict** — drives the event loop with access to any caller memory, so bounding it would let LLVM forward a stale load across a suspension (miscompile).
- **Native string producers** (`__stringRepeat` / `__txtFormatDecimal`) are bodyless `extern "C"` fns, so only `nounwind` is stamped upstream. Their catalogue rows carry `native_producer: true`; `apply_if_native_producer` stamps noalias/nofree/willreturn for DSE of dead temporaries. This gate itself fires only on producer rows — an allocator row reaches a foreign binding through `functions::declare`'s `declare_runtime` routing instead, not through either of these two narrower gates.

The refcount **increment** runtime body uses a `Relaxed` atomic; the
catalogue stamps only the LLVM function attributes, the ordering lives in
`axle_runtime` (see
[`../../memory/tiers/shared-refcount.md`](../../memory/tiers/shared-refcount.md)).
The invariants above are test-locked in `runtime_attrs::plan::tests`.

Memory effects are emitted as the typed `memory(...)` attribute.

The catalogue's `memory` column is mapped by `memory_effect::memory_effect_spec` onto the LLVM kernel's `MemoryEffectSpec` and rides the same `FnAttrPlan` as everything else, so it lands through `annotate::apply_fn_plan` rather than through a stamping call of its own.

`MemoryEffect::ReadOnly` packs to LLVM `memory(read)`; `MemoryEffect::InaccessibleMemRead` to `memory(inaccessiblemem: read)`. The legacy single-bit `readonly` fn-enum and the `argmemonly` / `inaccessiblememonly` enums are rejected by the LLVM verifier from version 16 onwards, so none of them is emitted.

## Benefit

- `returns_noalias` lets LLVM prove two freshly-allocated buffers don't alias — critical for vectorisation and inter-allocation CSE.
- `allocsize` lets LLVM know the returned buffer's size at the call site without re-deriving from the allocator body (CSE / DCE / hoist of allocator calls).
- `alloc-family` partitions the allocator graph so LLVM knows e.g. a `__axle_runtime_huge_alloc` block is not `free`d and an `axle_spawn_args_alloc` block is released only by its own family. `axle_shared_alloc` carries no family and no allocator model at all: it returns a payload pointer offset past its block's base, which `allocsize` / `allockind` would misdescribe (`allocator_model_is_carried_by_exactly_the_base_pointer_allocators`).
- `cold` on throw / panic / abort paths lets the block-layout pass keep their bodies off the hot icache line and discourages inlining.

## Extensibility

To add a new runtime fn:

1. Add a row to `CATALOG` keyed by the `axle_common::abi::symbol::*` constant.
2. Attributes are applied at declaration time by `declare_named`, the half `declare_runtime` and `declare_shaped_fn` share — whichever door declares the symbol, including a native `@link(symbol = …)` FFI binding whose linked name the row also describes (see [`../runtime-interface/runtime-calls.md`](../runtime-interface/runtime-calls.md)).
3. Lock the invariant with a regression test in `runtime_attrs::plan::tests` (one test per family: allocator allocsize, alloc-family, exception-path cold, exception-poller readonly, arena-mark `inaccessiblemem: read` vs mutators, `free` is NOT `nofree`). A row polled in a loop whose answer another thread moves also gets a case in `runtime_attrs::hoist_tests`.

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| OS-thread launch doors (`axle_thread_spawn`, `axle_thread_create`) | no catalogue row; both get the full clobber | a `CATALOG` row in `catalogue.rs` whose verdict is justified above it, added to the list in `every_row_states_a_memory_verdict_and_every_refusal_is_named` |

## See also

- [`overview.md`](overview.md)
- [`attrs-fn.md`](attrs-fn.md)
- [`../runtime-interface/runtime-calls.md`](../runtime-interface/runtime-calls.md)
- [`../../sema/analyses/effects.md`](../../sema/analyses/effects.md) — the `nofree` / purity verdicts the `memory` bundle above is derived from
