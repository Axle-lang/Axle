# Lowering stamps — pre-decided facts codegen reads off the HIR

A family of sema analyses whose only job is to stamp a field on a
HIR node so codegen can read it at lowering time without
re-inspecting the HIR shape. The **decision** lives in sema; codegen
is a strict transcripteur (`match variant → emit IR`).

The stamp pipeline:

```
Sema analysis ──▶ Decision ──▶ Stamp field on HIR node
                               or record in side table
                                     │
                                     ▼
                          HIR → codegen/read/*
                          (1-to-1 reader per fact)
                                     │
                                     ▼
                          Read field → emit IR instruction
                          No re-derivation (CONV-001)
```

The passes are scheduled by `hir_analyses::run_all`
(`crates/2-sema/axle_sema/src/hir_analyses/mod.rs`) over the ordered table in
`hir_analyses/schedule.rs`, run in declared order by
`axle_sema_kernel::pass::Pipeline` (the `requires` column names the
intra-phase data dependencies; `Pipeline::try_new` rejects a violated
order in every build profile). Each row's `on_ran` hook flips its bit
on `HirProgram::analyses_run` so `assert_analyses_ran` (debug build)
catches any pass that didn't execute before codegen consumed the
program.

## Where a stamped fact lives — `axle_hir::verdict`

A fact reaches codegen one of two ways, and the choice is not cosmetic.

**On the node.** `axle_hir::verdict::*` holds the fact types as **total enums**
the HIR node carries — one module per family: `abi`, `arith`, `class`, `ctor`,
`div`, `escape`, `range`. They live in `axle_hir`
because the HIR *is* the contract between the two crates: a classification
written on the codegen side is a fact codegen derived (CONV-001 forbids it),
and one written on the sema side with no carrier has to travel in a side table.

**In a side table keyed by `HirNodeId`.** Which works until something copies a
subtree. `inline_trivial` splices a callee body into a call site and generic
instantiation copies a template body, both renumbering what they copy — so a
keyed entry does not follow the copy. Depending on the fact's polarity, the
copy then reads as "not proven" (safe, an optimisation is lost) or as "proven"
on an unrelated node (not safe). The remaining keyed tables are listed in
[`../../../roadmap/tooling.md`](../../../roadmap/tooling.md) §16.6 with the
hazard spelled out; they are being retired one reader at a time.

The enum shape carries a second guarantee a set of booleans cannot: a new
variant breaks every exhaustive `match` in codegen, so extending a
classification is a compile error until every consumer has decided what to do
with it — rather than a silent fall-through to whichever boolean happened to be
`false`.

A fact may also carry **who proved it**: `axle_hir::Stamped<T>` wraps a value
with the `PassId` that concluded it and the `Reason` it concluded from. That is
what makes a wrong stamp traceable to a pass instead of merely visible in the
emitted IR. It is worn **only when something consumes the provenance**: a reader
of `by` / `why`, or the function-level fingerprint, which hashes the stamp whole
so a change of rule changes the hash. A wrapper whose provenance reaches nobody
leaves the fact with the same single writer, and makes every reader pay a
dereference for an answer it discards.

## Who writes a fact, and how it is read

- **One writer concludes it, and writes it directly.** Naming a door for a fact
  one pass concludes buys a hop and a second name for one assignment.
- **Several writers ⇒ a named door** (CONV-040). The field is written through
  `set_<fact>` and nowhere else, so `git grep set_may_throw` names exactly who
  concludes the fact. The field stays `pub`: Rust has no private-readonly, and
  `..Default::default()` (CONV-026) needs every field visible at the literal's
  site — so the door, not visibility, is what confines the write.
- **Reading is always bare.** `f.may_throw`, never `f.may_throw()`. A read door
  over a `pub` field guards nothing: the field is reachable either way, and the
  accessor is one more name over one more line.
- **A fact is carried once.** A node field and a `HirProgram` table holding the
  same fact, written by the same pass, are two answers to one question: they
  drift at the first pass that updates one of them, and nothing goes red. The
  node the fact describes holds it; a program table holds only what is *about
  the program*.

## Master table of stamps

| Stamp | Concern | Stamped by | Read by | Un-run default |
|---|---|---|---|---|
| `alloc_routing` | [allocation](lowering-stamps/allocation.md) | `hir_analyses::alloc_routing` | codegen `mem::allocation_strategy` | omit tier decision (error) |
| `realloc_idiom` | [allocation](lowering-stamps/allocation.md) | `hir_passes::idioms::realloc_idiom` | codegen `mem::malloc_array` | no fold (lost optimization) |
| `zero_init` | [allocation](lowering-stamps/allocation.md) | `hir_analyses::zero_init` | codegen `read::class::policy` | `true` (conservative) |
| `len_source` | [bounds-and-length](lowering-stamps/bounds-and-length.md) | `hir_analyses::len_source` | codegen `mem::index::gep`, `array_len` | `Unknown` (no guard) |
| `field_len` | [bounds-and-length](lowering-stamps/bounds-and-length.md) | `hir_analyses::field_len` | sema `bounds_dom`; codegen `mem::index::gep` | `Header` (a load, not a fold) |
| `buf_count` | [bounds-and-length](lowering-stamps/bounds-and-length.md) | `hir_analyses::buf_count` (repair) | sema `range`, `bounds_dom`; codegen `mem::index::gep` | stale (miscompile if written) |
| `trip_count` | [bounds-and-length](lowering-stamps/bounds-and-length.md) | `hir_analyses::trip_count` | codegen `optimization::metadata::branch_weights` | `Unknown` (default weight) |
| `index_signedness` | [signedness](lowering-stamps/signedness.md) | `hir_analyses::index_signedness` | codegen `mem::index::gep` | `Signed` (conservative) |
| `scalar_signedness` | [signedness](lowering-stamps/signedness.md) | `hir_analyses::scalar_signedness` | codegen `ops::arith`, `ops::compare`, `ops::bit` (scalar and vector `>>`) | `Signed` (conservative) |
| `nonneg_params` | [signedness](lowering-stamps/signedness.md) | `hir_analyses::nonneg_params` | codegen `ops::arith` | signed (conservative) |
| `param_abi_attrs` | [abi](lowering-stamps/abi.md) | `hir_analyses::param_abi_attrs` | codegen `functions::declare`, `expr::calls` | no attributes (conservative) |
| `param_ref_attrs` | [abi](lowering-stamps/abi.md) | `hir_analyses::param_ref_attrs` | codegen `functions::declare`, `expr::calls` | no attributes (conservative) |
| `load_abi_attrs` | [abi](lowering-stamps/abi.md) | `hir_analyses::load_abi_attrs` | codegen `optimization::metadata::nonnull_md` | no attributes (conservative) |
| `access_bytes` | [abi](lowering-stamps/abi.md) | `hir_analyses::access_bytes` | codegen `optimization::tbaa::AliasTag`, `mem::field`, `mem::index::read`, `assignment`, `vector_builtins::memory` | `Reinterpreted` (no tag, byte alignment) |
| `call_effects` | [abi](lowering-stamps/abi.md) | `hir_analyses::call_effects` | codegen `expr::calls` | not-tail, clears caches (conservative) |
| `loop_unroll` | [loops-and-calls](lowering-stamps/loops-and-calls.md) | `hir_analyses::loop_unroll` | codegen `optimization::metadata` | `Unspecified` (no directive) |
| `loop_arena_scope` | [loops-and-calls](lowering-stamps/loops-and-calls.md) | `hir_analyses::loop_arena_scope` | codegen `loops` | `false` (function-level scope only) |
| `tail_expr` | [loops-and-calls](lowering-stamps/loops-and-calls.md) | `hir_analyses::tail_expr` | codegen `functions::emit_body::lower_body` | `false` (fall-through) |
| `subclass_closure` | [layout-and-dispatch](lowering-stamps/layout-and-dispatch.md) | `hir_analyses::subclass_closure` | codegen `exceptions::dispatch::emit_dispatch_chain` (exceptions), `expr::rtti` (classes) | exceptions: query fallback `[expected]`; classes: empty `descendants`, meaning the target alone |
| `rtti_layout` | [layout-and-dispatch](lowering-stamps/layout-and-dispatch.md) | `hir_analyses::rtti_layout` | codegen `aggregates::array::alloc`, `exceptions::dispatch` | all classes keep header (conservative) |
| `field_inline` | [layout-and-dispatch](lowering-stamps/layout-and-dispatch.md) | `hir_analyses::field_inline` | codegen `mem::field`, `aggregates::*` | inline nothing (declaration order) |
| `field_layout` | [layout-and-dispatch](lowering-stamps/layout-and-dispatch.md) | `hir_analyses::field_layout` | codegen `ProgramCodegen::phys_field_index` | declaration order (unoptimised) |
| `thread_locality` | [layout-and-dispatch](lowering-stamps/layout-and-dispatch.md) | `hir_analyses::thread_locality` | codegen `alloc::refcount` | atomic (safe, slower) |
| `shared_weak_usage` | [layout-and-dispatch](lowering-stamps/layout-and-dispatch.md) | `hir_analyses::shared_weak_usage` | codegen `alloc::refcount::emit_refcount_dec_with_drop` | `false` (weak-aware free) |
| `address_taken` | [layout-and-dispatch](lowering-stamps/layout-and-dispatch.md) | `hir_analyses::address_taken` | codegen `functions::declare`, `expr::calls` | all functions use `ccc` (conservative) |
| `intrinsic_lowering` | [layout-and-dispatch](lowering-stamps/layout-and-dispatch.md) | `hir_analyses::intrinsic_lowering` | codegen `expr::calls` | `None` (call libm) |
| `upsert_role` | [layout-and-dispatch](lowering-stamps/layout-and-dispatch.md) | `hir_builder::function::upsert_role` (from `@upsert` annotation) | sema `hir_passes::upsert_idiom` | `None` (no idiom fusion) |
| `ffi_string_ownership` | [layout-and-dispatch](lowering-stamps/layout-and-dispatch.md) | `hir_analyses::ffi_string_ownership` | codegen `functions::emit_body::lower_body` | `false` (no scope-exit free) |

## See also

- **By concern:**
  - [`lowering-stamps/allocation.md`](lowering-stamps/allocation.md) — allocation tiers and fill-byte decisions
  - [`lowering-stamps/bounds-and-length.md`](lowering-stamps/bounds-and-length.md) — bounds checking and loop iteration counts
  - [`lowering-stamps/signedness.md`](lowering-stamps/signedness.md) — signed/unsigned instruction selection
  - [`lowering-stamps/abi.md`](lowering-stamps/abi.md) — calling-convention attributes and call-site behavior
  - [`lowering-stamps/loops-and-calls.md`](lowering-stamps/loops-and-calls.md) — loop optimization and tail-expression routing
  - [`lowering-stamps/layout-and-dispatch.md`](lowering-stamps/layout-and-dispatch.md) — type layout, dispatch tables, and refcounting

- **Related analyses:**
  - [`value-range.md`](value-range.md) — `div_guard` + `range` bounds-check elision, the counterpart to `index_signedness`
  - [`effects.md`](effects.md) — `may_throw` + `purity` + `termination`
  - [`shape.md`](shape.md) — `arena_usage` + `ctor_init` + `loop_shape` + `main_signature`
  - [`tail-call-inline.md`](tail-call-inline.md) — `tail_call` + `inline_decision`
  - [`object-layout.md`](object-layout.md) — `field_inline` + `field_layout` in detail

- **Codegen consumers:**
  - [`../../codegen/lowering/memory.md`](../../codegen/lowering/memory.md) — memory lowering (allocation, bounds, layout)
  - [`../../memory/runtime/allocator-routing.md`](../../memory/runtime/allocator-routing.md) — `HirAllocStrategy` lowering matrix
  - [`../../memory/tiers/shared-refcount.md`](../../memory/tiers/shared-refcount.md) — `Shared<T>` / `Weak<T>` lifecycle
