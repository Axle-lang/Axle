# Lowering stamps — pre-decided facts codegen reads off the HIR

**What.** A *stamp* is a field (or a side-table entry) that one sema pass writes
and one or more codegen readers consume. The **decision** lives in sema; codegen
is a strict transcriber (`match variant → emit IR`).

**Why.** If codegen re-derived the same fact from the HIR shape, two derivations
could diverge silently (CONV-001).

**How to read it.** The [master table](#master-table-of-stamps) names, for every
stamp, its writer, its readers, and the value a reader assumes when the pass did
not run. **Read the last column first when a stamp is missing**: it says whether
the omission costs a missed optimisation, a leak, or a miscompile.

## Start from the question

| Question | Go to |
|---|---|
| Which pass writes field X, who reads it? | [Master table](#master-table-of-stamps) |
| Two passes write one field: who wins? | [Who may overwrite whom](#who-may-overwrite-whom) |
| How do I write or read a fact? | [Who writes a fact, and how it is read](#who-writes-a-fact-and-how-it-is-read) |
| Where does a new fact type live? | [Where a stamped fact lives](#where-a-stamped-fact-lives--axle_hir_coreverdict) |
| Heap, stack, arena, `memset`, ctor | [allocation](lowering-stamps/allocation.md) |
| Bounds guard, length source, trip count | [bounds-and-length](lowering-stamps/bounds-and-length.md) |
| Signed or unsigned instruction | [signedness](lowering-stamps/signedness.md) |
| LLVM parameter, load, call attributes | [abi](lowering-stamps/abi.md) |
| Unroll, vectorise, tail expression | [loops-and-calls](lowering-stamps/loops-and-calls.md) |
| Field order, dispatch tables, refcount atomicity | [layout-and-dispatch](lowering-stamps/layout-and-dispatch.md) |
| Frames, joins, spawn, match binders | [the concurrency stamps](#the-concurrency-stamps-in-detail) |

| Step | File |
|---|---|
| The pass list and its order | `crates/2-sema/axle_sema_passes/src/hir_analyses/schedule.rs` |
| Its driver | `crates/2-sema/axle_sema_passes/src/hir_analyses/mod.rs` (`run_all`) |
| Fact types | `crates/0-base/axle_hir_core/src/verdict/` |
| Codegen readers | `crates/3-codegen/axle_codegen_lowering/src/read/` |

The stamp pipeline:

```text
 sema analysis ──► verdict ──► field on a HIR node, or a side table
                                        │
                                        ▼
                         codegen read/* (one reader per fact)
                                        │
                                        ▼
                         read the field ──► emit IR   (no re-derivation, CONV-001)
```

## How the stamping passes are scheduled

- `hir_analyses::run_all` drives the ordered table in `hir_analyses/schedule.rs`,
  run in declared order by `axle_sema_kernel::pass::Pipeline`.
- The `requires` column names the intra-phase data dependencies, and
  `Pipeline::try_new` rejects a violated order in every build profile.
- Each row's `on_ran` hook flips its bit on `HirProgram::analyses_run`, so
  `assert_analyses_ran` (debug build) catches a pass that did not run before
  codegen consumed the program.

## Where a stamped fact lives — `axle_hir_core::verdict`

A fact reaches codegen one of two ways, and the choice is not cosmetic.

**On the node.** `axle_hir_core::verdict::*` holds the fact types as **total enums**
the HIR node carries — one folder per family, one module per fact: `abi`, `access`,
`arithmetic`, `class`, `control`, `effects`, `function`, `memory`.

They live in `axle_hir_core`, under the nodes that carry them, because the HIR *is*
the contract between the two crates. A classification written on the codegen side
is a fact codegen derived (CONV-001 forbids it). One written on the sema side with
no carrier has to travel in a side table.

**In a side table keyed by `HirNodeId`.** This works until something copies a
subtree: `inline_trivial` splices a callee body into a call site and generic
instantiation copies a template body, both renumbering what they copy. A keyed
entry does not follow the copy.

Depending on the fact's polarity, the copy reads as "not proven" (safe, an
optimisation is lost) or as "proven" on an unrelated node (not safe). Every keyed
table carries that hazard; moving its fact onto the node removes it.

The enum shape carries a second guarantee a set of booleans cannot: a new
variant breaks every exhaustive `match` in codegen, so extending a
classification is a compile error until every consumer has decided what to do
with it — rather than a silent fall-through to whichever boolean happened to be
`false`.

A fact may also carry **who proved it**. `axle_hir_core::stamp::Stamped<T>` wraps a
value with the `PassId` that concluded it and the `Reason` it concluded from. That
is what makes a wrong stamp traceable to a pass instead of merely visible in the
emitted IR.

It is worn **only when something consumes the provenance**: a reader of `by` /
`why`, or the function-level fingerprint, which hashes the stamp whole so a change
of rule changes the hash.

A wrapper whose provenance reaches nobody leaves the fact with the same single
writer, and makes every reader pay a dereference for an answer it discards.

## Who writes a fact, and how it is read

- **A stamped fact is written through a named door** (CONV-040): `set_<fact>`
  (or `clear_<fact>` when the pass only withdraws it), so `git grep set_uses_arena`
  names exactly who concludes the fact. One writer or several, the door is what
  lets the lint confine the write. The field stays `pub`: Rust has no
  private-readonly, and `..Default::default()` (CONV-026) needs every field
  visible at the literal's site.
- **A door carries the protocol between writers.** When two passes conclude one
  fact, each has its own door and the rule that keeps them apart lives in the door,
  not at the call sites: `HirCastExpr::settle_value_fit` (range) declines when the
  relational pass owns the stamp, `refine_width_fit` (relational) only raises it.
  A fact states *which writer may overwrite which* once, in its door, and the
  table below lists them; the two facts whose rule is "the candidate wins unless
  the held stamp is stronger" share `Stamped::merged_with`.
- **Where the doors sit.**

| Doors of | File |
|---|---|
| analysis stamps on `HirFunction`, `HirLocal`, loop metas, accesses and allocations | `program/model/functions/analysis_doors.rs` |
| `HirLocal` and `HirParameter` | `program/model/bindings/binding_doors.rs` |
| `HirProgram` facts | `program/fact_doors.rs` |
| id tables | `program/doors.rs` |

- **Program facts.** A program fact several sites write (`uses_exceptions`,
  `stdlib_classes`, `trait_default_impls`, `impl_methods`) has a `record_*` /
  `add_*` door. A program fact one pass concludes (`cold_if_arms`,
  `requires_zero_init`, `address_taken`, `thread_local_shared_classes`,
  `program_weak_free`) has a `set_*` door. A few program facts have no door
  (`subclass_closure`, `trait_dispatch_rows`).

- **Mechanically enforced.** Only these have their doors enforced by the lint:
  the node structs `HirFunction`, `HirLocal`, `HirParameter`; the payloads
  `HirIndexExpr` (reached through `HirExprKind::Index(i)`) and the `Index` variant
  of `HirLValue` (reached through its struct pattern); and the fact group
  `DivFacts` (reached through `HirArithBinary::div_mut`, its doors read from
  `axle_hir_core`). The program doors are held by review.
- **A fact two passes complete has one door and a documented split.**
  `HirParameter::abi_attrs` is written whole by `set_abi_attrs`: `param_abi_attrs`
  derives `nonnull` / `noundef` / `noalias`, then `param_ref_attrs` hands the value
  back with `readonly` / `writeonly` / `nocapture` changed, and the source
  `@noalias` enters through `HirParameter::with_noalias`. A call node's
  `CallEffect` stamps (`tail_position`, `preserves_caller_locals`,
  `caller_buffers`, `buffer_bytes`) and an index lvalue's `idx_signedness` / `len_source`
  (`HirLValue::set_index_idx_signedness`, `set_index_len_source`) have the same
  doors the expression forms have, so one fact is not written through two shapes.
- **Reading is always bare.** `f.uses_arena`, never `f.uses_arena()`. A read
  door over a `pub` field guards nothing: the field is reachable either way, and
  the accessor is one more name over one more line. A method that **projects
  another field** is not a read door but a query, and it is how the projection
  is read: `f.may_throw()` is `!f.escapes.is_empty()`, and
  `CallEffect::never_returns` compares `returns`.
- **A fact is carried once.** A node field and a `HirProgram` table holding the
  same fact, written by the same pass, are two answers to one question: they
  drift at the first pass that updates one of them, and nothing goes red. The
  node the fact describes holds it; a program table holds only what is *about
  the program*.

## Who may overwrite whom

A fact with more than one writer states its rule once. Two rules, the bounds
policy and the arithmetic fit, are `Stamped::merged_with` over a `supersedes`
function that lives beside the value type
(`crates/0-base/axle_hir_core/src/stamp/mod.rs`); the rest are plain doors, where
the last write wins because the schedule orders the writers.

| Fact | Writers, in schedule order | Rule | Door |
|---|---|---|---|
| `HirIndexExpr::check`, `HirLValue::Index::check` | lowering, then every elision system | the **first prover** keeps the credit: a candidate replaces the stamp only when it moves the policy (`Checked` to `Elided`); a waiver is never reclassified | `set_check`, `set_index_check` (`crates/0-base/axle_hir_core/src/verdict/access/bounds_check.rs`) |
| `OverflowSafety::fit` | lowering, the range pass, `loop_bounds_hoist`, the passes that build arithmetic in range | the **stronger claim** wins; an equal claim keeps the first attribution and a refusal never writes | `OverflowSafety::set_fit` (`crates/0-base/axle_hir_core/src/verdict/arithmetic/arith.rs`) |
| `HirCastExpr::narrowing_fit` | lowering, the range pass, the relational width stamp | the range pass rewrites a stamp lowering or it wrote, positive and negative; the relational pass always lands, with its own provenance | `settle_value_fit`, `refine_width_fit` (`crates/0-base/axle_hir/src/expr/payloads/type_ops.rs`) |
| `DivFacts::guard` | `div_guard`, `loop_invariant_divisor`, the passes that rebuild a division | an equal plan keeps the first provenance; a different plan takes the new one | `DivFacts::set_guard` (`crates/0-base/axle_hir_core/src/verdict/arithmetic/div.rs`) |
| `DivFacts::{lhs,rhs}_range` | the range pass | written whole every round, the default included | `set_lhs_range`, `set_rhs_range` |
| `len_source` of an index access | lowering from the type, `len_source`, then `field_len` | `len_source` restates what the declaring local proves, **a constant or a header, and may withdraw a type-derived constant** for a re-bound local; `field_len` only turns a `Header` into the whole-program constant and keeps every other source | `set_len_source`, then `fold_whole_program_len` (`crates/0-base/axle_hir/src/program/model/functions/analysis_doors.rs`) |
| `HirFunction::returns_fresh_alloc` | `drop_insertion` (bodies), the stdlib synthesis (bodiless declarations), `machine_lowering` | the first two write whole and never meet on one function; `machine_lowering` runs after and **withdraws** the proof, because the declared return it was about is replaced by a resume code | `set_returns_fresh_alloc`, `withdraw_returns_fresh_alloc` (`crates/0-base/axle_hir/src/program/model/functions/function_doors.rs`) |
| `signedness` of arithmetic, comparison, bit and cast nodes | a transform that rebuilds the node, then `scalar_signedness` | **last write wins**, and the analysis runs after every transform and restates the answer, so no provisional value reaches codegen | `set_signedness` (`crates/0-base/axle_hir/src/expr/payloads/operators.rs`) |
| `bytes` of an access | `access_bytes` | written whole, every run | `set_bytes`, `set_field_bytes`, `set_index_bytes` |
| `HirLocal::static_buf_count` | `hir_builder::stmt::var_decl`, once, at the declaration | **never rewritten**: it names the first buffer the local held, and a re-binding is the reader's refusal | `set_static_buf_count` |

The export of `returns_fresh_alloc` keeps one bit (`HirFunctionExport`), and the
consumer rebuilds the stamp from it. The rebuild is exact only while `true` has
the single origin `drop_insertion`; a second writer of `true` would make the
consumer's dump credit the wrong pass.

## Master table of stamps

One sub-table per concern.

### Allocation

| Stamp | Concern | Stamped by | Read by | Un-run default |
|---|---|---|---|---|
| `alloc_routing` | [allocation](lowering-stamps/allocation.md) | `hir_analyses::alloc_routing` | codegen `alloc::tier_resolver::resolve_tier` (`HirAllocation`), `mem::new_array` (`HirNewArray`) | `LibcUnzeroed`, the placeholder lowering writes |
| `realloc_idiom` | [allocation](lowering-stamps/allocation.md) | `hir_passes::idioms::realloc_idiom` | codegen `mem::new_array` | no fold (lost optimization) |
| `zero_init` | [allocation](lowering-stamps/allocation.md) | `hir_analyses::zero_init` | codegen `read::class::policy` | `true` (conservative) |
| `abandoned_release` | [allocation](lowering-stamps/allocation.md#abandoned_release) | `hir_analyses::abandoned_release`, through `UnwindEdge::set_abandoned_block_release` | codegen `alloc::heap::lower_alloc` and the `spawn new` thunk, as `UnwindReplay::abandoned` | `Withheld` (the block leaks on the raised edge, never freed under a holder) |
| `HirAllocation::ctor_fid` / `HirArenaAllocation::ctor_fid` | [allocation](lowering-stamps/allocation.md) | the one resolution (`hir_builder::expr::mem::ctor_check`), at the `new` site; `hir_analyses::dispatch::site_constructor` for a site the compiler built (a trait box, the instance a method called on a class name is given); carried over by the escape promotion | codegen `read::class::site_constructor`, the one door `alloc::heap` and `concurrency::spawn` share | `None` (no class of the chain declares a constructor; a hand-built site with a constructor is answered by the same rule, from that same door) |

### Bounds and length

| Stamp | Concern | Stamped by | Read by | Un-run default |
|---|---|---|---|---|
| `len_source` | [bounds-and-length](lowering-stamps/bounds-and-length.md) | `hir_analyses::len_source` | codegen `mem::index::gep`, `array_len` | `Unknown` (no guard) |
| `field_len` | [bounds-and-length](lowering-stamps/bounds-and-length.md) | `hir_analyses::field_len` | sema `bounds_dom`; codegen `mem::index::gep` | `Header` (a load, not a fold) |
| `trip_count` | [bounds-and-length](lowering-stamps/bounds-and-length.md) | `hir_analyses::trip_count`, tightened by `range` and `short_trip` | codegen `optimization::metadata::branch_weights`; sema `loop_unroll` | `Unknown` (default weight) |
| `entry_buffer_counts` | [bounds-and-length](lowering-stamps/bounds-and-length.md#a-parameters-count) | `hir_analyses::entry_counts` | sema, through `BufferCounts`: `len_source`, `auto_vectorize` | empty (the parameter keeps its header read) |

### Signedness

| Stamp | Concern | Stamped by | Read by | Un-run default |
|---|---|---|---|---|
| `index_signedness` | [signedness](lowering-stamps/signedness.md) | `hir_analyses::index_signedness` | codegen `mem::index::gep` | `Signed` (conservative) |
| `scalar_signedness` | [signedness](lowering-stamps/signedness.md) | `hir_analyses::scalar_signedness` | codegen `ops::arith`, `ops::cmp`, `ops::bit_vector` (scalar and vector `>>`) | `Signed` (conservative) |
| `nonneg_params` | [signedness](lowering-stamps/signedness.md) | `hir_analyses::nonneg_params` | codegen `ops::div_guard::plan`, from the `DivFacts` operand ranges | signed (conservative) |

### ABI and call attributes

| Stamp | Concern | Stamped by | Read by | Un-run default |
|---|---|---|---|---|
| `param_abi_attrs` | [abi](lowering-stamps/abi.md) | `hir_analyses::param_abi_attrs` | codegen `functions::declare`, `expr::calls` | no attributes (conservative) |
| `param_ref_attrs` | [abi](lowering-stamps/abi.md) | `hir_analyses::param_ref_attrs` | codegen `functions::declare`, `expr::calls` | no attributes (conservative) |
| `load_abi_attrs` | [abi](lowering-stamps/abi.md) | `hir_analyses::load_abi_attrs` | codegen `optimization::metadata::nonnull_md` | no attributes (conservative) |
| `access_bytes` | [abi](lowering-stamps/abi.md) | `hir_analyses::access_bytes` | codegen `optimization::metadata::tbaa::AliasTag`, `mem::field`, `mem::index::read`, `assignment`, `vector_builtins::memory` | `Reinterpreted` (no tag, byte alignment) |
| `field_receiver` | [abi](lowering-stamps/abi.md#field_receiver) | `hir_analyses::field_receiver` | codegen `mem::field` | `Value` (the receiver is loaded whole) |
| `call_effects` | [abi](lowering-stamps/abi.md) | `hir_analyses::call_effects` | codegen `expr::calls` | not-tail, clears every cache (conservative) |

### Loops and expression position

| Stamp | Concern | Stamped by | Read by | Un-run default |
|---|---|---|---|---|
| `loop_unroll` | [loops-and-calls](lowering-stamps/loops-and-calls.md) | `hir_analyses::loops::loop_unroll` | codegen `loops::lowerers::vectorize_hint_from_directive` | `Inherit` (no directive) |
| `unpredictable_branch` | [loops-and-calls](lowering-stamps/loops-and-calls.md#unpredictable_branch) | `hir_analyses::loops::unpredictable_branch`, through `HirProgram::set_unpredictable_branches` | codegen `stmt::if_stmt` (via `read::program::branch_predictability`) | `Unknown` (no `!unpredictable`) |
| `short_trip` | [loops-and-calls](lowering-stamps/loops-and-calls.md) | `hir_analyses::loops::short_trip` (refines `unroll_directive` after `loop_unroll`, through `HirLoopMeta::refine_inherited_to_no_vectorize`) | codegen `loops::lowerers::vectorize_hint_from_directive` | the directive `loop_unroll` chose (`Inherit`) |
| `loop_arena_scope` | [loops-and-calls](lowering-stamps/loops-and-calls.md) | `hir_analyses::loop_arena_scope` | codegen `loops` | `false` (function-level scope only) |
| `tail_expr` | [loops-and-calls](lowering-stamps/loops-and-calls.md) | `hir_analyses::tail_expr` | codegen `functions::emit_body::lower_body` | `false` (fall-through) |

### Layout, dispatch, exceptions, refcounts

| Stamp | Concern | Stamped by | Read by | Un-run default |
|---|---|---|---|---|
| `subclass_closure` | [layout-and-dispatch](lowering-stamps/layout-and-dispatch.md) | `hir_analyses::subclass_closure` | codegen `exceptions::dispatch::emit_catch_dispatch` (exceptions), `expr::rtti` (classes) | exceptions: query fallback `[expected]`; classes: empty `descendants`, meaning the target alone |
| `rtti_layout` | [layout-and-dispatch](lowering-stamps/layout-and-dispatch.md) | `hir_analyses::rtti_layout` | codegen `read::class::keeps_rtti_header`, behind `ProgramCodegen::class_has_rtti_header` (`types::decl_types`, `types::rtti_tag`) | all classes keep header (conservative) |
| `field_inline` | [layout-and-dispatch](lowering-stamps/layout-and-dispatch.md) | `hir_analyses::field_inline` | codegen `read::class::layout`, the one reader of `inline_fields` | inline nothing (declaration order) |
| `field_layout` | [layout-and-dispatch](lowering-stamps/layout-and-dispatch.md) | `hir_analyses::field_layout` | codegen `ProgramCodegen::phys_field_index` | declaration order (unoptimised) |
| `thread_locality` | [layout-and-dispatch](lowering-stamps/layout-and-dispatch.md) | `hir_analyses::thread_locality` | codegen `alloc::refcount` | atomic (safe, slower) |
| `shared_weak_usage` | [layout-and-dispatch](lowering-stamps/layout-and-dispatch.md) | `hir_analyses::shared_weak_usage` | codegen `alloc::refcount::dec::free_role` | `false` (weak-aware free) |
| `failure_record` | [layout-and-dispatch](lowering-stamps/layout-and-dispatch.md) | `hir_analyses::effects::failure_record` | codegen `read::function::takes_failure_slot`, read by both the declaration and every call | `Barred` (plain signature) |
| `address_taken` | [layout-and-dispatch](lowering-stamps/layout-and-dispatch.md) | `hir_analyses::memory::address_taken` | sema `call_convention`, `failure_record` and `window_claims` | every function reached only directly (the three verdicts read it) |
| `call_convention` | [layout-and-dispatch](lowering-stamps/layout-and-dispatch.md#call_convention) | `hir_analyses::abi::call_convention` | codegen `optimization::attrs::call_conv::is_fastcc_eligible`, read by both the declaration and every direct call | `C` (every function uses `ccc`, conservative) |
| `intrinsic_lowering` | [layout-and-dispatch](lowering-stamps/layout-and-dispatch.md) | `hir_analyses::intrinsic_lowering` | codegen `expr::calls` (via `read::function::intrinsic`) | `None` (call libm) |
| `CallSiteFacts::int_extremum` | [layout-and-dispatch](lowering-stamps/layout-and-dispatch.md#callsitefactsint_extremum) | `hir_builder` primitive method dispatch (`try_numeric_method`) | sema only: `hir_analyses::range` and the relational graph | `None` (the call reads as an opaque function call) |
| `CallSiteFacts::vector_math` | [layout-and-dispatch](lowering-stamps/layout-and-dispatch.md#callsitefactsvector_math) | `hir_builder` primitive method dispatch (`try_numeric_method`) | codegen `ops::vector_math` (via `CallEffect::vector_math`) | `None` (no kernel offered; a widened call is one scalar call per lane) |
| `atomic_lowering` | [layout-and-dispatch](lowering-stamps/layout-and-dispatch.md) | `hir_analyses::atomic_lowering` | codegen `read::function::atomic`, and `expr::calls` | `None` (call the native shim) |

### Effects, ownership and concurrency

| Stamp | Concern | Stamped by | Read by | Un-run default |
|---|---|---|---|---|
| `HirTryCatchStmt::rethrow` | [effects](effects.md) | `hir_analyses::call_effects` | codegen `exceptions::dispatch::emit_catch_dispatch`, `emit_rethrow_tail` | `Possible` (keep the rethrow tail) |
| `HirSynchronizedStmt::exclusion` | [concurrency lowering](../../codegen/runtime-interface/synchronized.md) | `hir_analyses::monitor_exclusion` | codegen `stmt::synchronized` | `Observable` (take the monitor) |
| `HirLocal::refcount_pair_is_net_zero` | [shared-refcount](../../memory/tiers/shared-refcount.md) | `hir_passes::refcount_balance` (via `axle_sema_facts::ownership::rc::alias_pair_verdicts`) | `hir_passes::refcount_balance` (skips the inc), `drop_insertion::walk::decl` (skips the dec) | `false` (both halves emitted) |
| `HirFunction::reach` | [reach](../transforms/reach.md) | `hir_passes::reach` (through `HirFunction::set_reach`, which drops the body with it) | `HirFunction::is_source_body` / `is_rewritable_body` (every pass that selects bodies through them), codegen's `units::emits_a_body` | `Reached` (analysed and emitted) |
| `HirLocal::binder_owns_payload` | [ownership flow](../checks/ownership.md) | `hir_passes::payload_binder_move` — see [below](#a-match-payload-binder-that-owns-the-payload) | `hir_checks::ownership::flow::binders` (a stamped binder is not a second release), `drop_insertion::walk` (`reach_arm_body` files the arm's release), codegen `expr::match_enum::clear_moved_payload_slots` | `false` (the scrutinee still releases the payload) |
| `HirLocal::payload_moved_out` | [ownership flow](../checks/ownership.md) | `hir_passes::payload_binder_move` — see [below](#a-match-payload-binder-that-owns-the-payload) | `hir_checks::ownership::flow` (`note_scrutinee_payload_move` refuses every later read as E0501) | `false` (the enum is whole after the match) |
| `RefcountDec::last_drop` | [shared-refcount](../../memory/tiers/shared-refcount.md) | `hir_passes::drop_insertion` (from the exit batch's release order) | codegen `alloc::refcount::dec` (emits the decrement alone) | `Possible` (the last-drop test and its diamond) |
| `upsert_role` | [layout-and-dispatch](lowering-stamps/layout-and-dispatch.md) | `hir_builder::function::upsert_role` (from `@upsert` annotation) | sema `hir_passes::idioms::upsert_idiom` | `None` (no idiom fusion) |
| `ffi_string_ownership` | [layout-and-dispatch](lowering-stamps/layout-and-dispatch.md) | `hir_analyses::ffi_string_ownership` | codegen `read::local::owns_ffi_string` | `false` (no scope-exit free) |
| `frame_drops` / `machine_result_drop` | [coroutines](../transforms/machine-exceptions.md) | `hir_passes::machine_lowering` — see [below](#coroutine-frame-and-result-drops) | codegen `concurrency::coro_create` | empty / `None` (a leak on cancel, never a double free) |
| `returned_array_cleanup` | [launch results](../../memory/runtime/task-and-thread-results.md#an-array-nobody-awaits) | `drop_insertion` (`ProgramTables::stamp_returned_arrays`), through `HirFunction::set_returned_array_cleanup`; `machine_lowering` takes it back from a resume function | `HirFunction::returned_array_release`, for `machine_lowering` and `hir_analyses::thread_result_release` | `None` (an abandoned array leaks, never a second release) |
| `HirJoinCreate::elem_drop` | [join-all](../../concurrency/join-all.md) | `hir_analyses::join_release` — see [below](#join-element-release) | codegen `concurrency::join_create` → runtime collector | `None` (a leak on a discarded value, never a double free) |
| `HirJoinCreate::collected` | [join-all](../../concurrency/join-all.md) | `drop_insertion::program::join_ownership` — see [below](#join-element-release) | `hir_analyses::join_release` | `Borrowed` (a leak on a discarded value, never a release of an alias) |
| `CallSiteFacts::lent_arguments`, `HirCoroCreate::lent_arguments` | [machine lowering](../transforms/machine-frame-arguments.md#who-releases-a-moved-in-argument) | `hir_passes::concurrency::lent_arguments`, through `CallEffect::set_lent_arguments`, right after the machine clones are cut; `machine_lowering` copies it onto the `CoroCreate` | `escape::collector`, `drop_insertion::bindings::call_moves`; codegen `concurrency::coro_create` | `FrameTakesOver` (right for a future that outlives its caller; a second release for an argument its caller goes on using) |
| `HirSpawn::runtime` | [concurrency lowering](../../codegen/lowering/concurrency.md) | written at construction — `HirSpawn::task` for `spawn`, `HirSpawn::launch` for `Thread::run` / `Thread::create` (`hir_builder::expr::dispatch::calls::thread_call`) | codegen `concurrency::spawn` (`spawn_door`) | — (no node exists without it) |
| `HirSpawn::result` | [concurrency lowering](../../codegen/lowering/concurrency.md) | two halves, two writers — see [below](#spawn-result-fate-and-release) | codegen `concurrency::spawn` → `thunk` / `discard`; sema `launch_check` (E0729) | `Discarded(None)` for a thread (a leak, never a release of storage another owner still holds) |
| `HirSpawn::unwind` | [exceptions](../../codegen/lowering/exceptions.md) | `hir_passes::memory::drop_insertion` (a spawn is a raising site in `axle_sema_facts::cfg::unwind`) | codegen `concurrency::spawn` (the post-call unwind poll) | no cleanups (the owned locals leak on a refused launch) |
| `HirFunction::wait` | [frame form](../../concurrency/spawn-backing.md#step-1-the-frame-form) | the declaration's `@wait(parks)` at synthesis; for a stdlib import, `HirFunction::set_wait` from the export's derived fact (`stdlib_class::free_function`) | `axle_sema_facts::call::suspending` | `Returns` |
| `HirFunction::writes_when_called` | [callee writes](effects/callee-writes.md) | `hir_analyses::effects::callee_writes` (rows `callee_writes`, then `callee_writes_final`), through `HirFunction::set_writes_when_called`, from `axle_sema_facts::call::writes::summarise` | sema only: the relational field barrier (through a `writes_nothing` snapshot) | `Anything` (every reader keeps its cache, relation or guard) |
| `HirFunction::trait_release_body` | [lifecycle](../../codegen/lowering/memory/lifecycle.md) | `hir_passes::dispatch::shared_trait_destroy`, through `HirFunction::set_trait_release_body`, on the function it synthesises | codegen `alloc::free::lower_drop_trait_object` (`read::function::is_trait_release_dispatcher`) | `Ordinary` (the release is a call, or the inline switch when the trait has no shared function) |
| `HirFunction::return_pointer_claim` | [attrs](../../codegen/optimization/attrs-param.md) | `hir_analyses::abi::return_pointer_claim` (a mandatory row requiring `main_signature`, `trait_box_synth` and `may_throw`), through `HirFunction::set_return_pointer_claim` | codegen `return_attrs::plan` (`read::function::return_claims_nonnull`) | `Unclaimed` (no `nonnull` / `noundef` / `dereferenceable` on the return) |
| `ParamAbiAttrs::window`, `HirFunction::result_window` | [attrs](../../codegen/optimization/attrs-param.md#range-on-a-bounded-integer-sema-owned-stamp-one-linkage-gate-here) | `hir_analyses::abi::window_claims` (an optional row requiring `param_ref_attrs`, `address_taken` and `may_throw`), through `HirParameter::set_entry_window` / `HirFunction::set_result_window`, gated by `HirFunction::windows_are_kept` and, for a result, `!may_throw()`. Neither is serialised | codegen `attrs/value_window.rs` (`entry_range`, `result_range`; `read::parameter::entry_window`, `read::function::result_window`) | `None` (no `range` on the parameter or the return) |
| `HirFunction::uses_arena` | [shape](shape.md) | `hir_analyses::effects::arena_usage::compute`, one value per function (`HirProgram::set_uses_arena` is the program-level door) | codegen `read::function::uses_arena` | `false` |

### Program-wide facts

| Stamp | Concern | Stamped by | Read by | Un-run default |
|---|---|---|---|---|
| `HirProgram::reraises_captured_exception` | [effects](effects.md) | `hir_builder::stdlib_class::native_fn`, where the `Thread.join` native is synthesised | `hir_analyses::may_throw` (seeds the throw fact the declaration cannot carry) | empty (the joined body's exception dies with the worker) |
| `HirProgram::class_teardown_fns` | [an owner typed by a base](../../memory/runtime/synthesised-destructors.md#an-owner-typed-by-a-base) | `hir_passes::memory::synth_destructors`, through `HirProgram::set_class_teardown_fns`, with the functions it appends | `DtorIndex::of_object`: the call graph, `termination`, codegen `read::class::object_teardown`; `address_taken` and `reach` keep the functions | empty (a release runs the destructor of the owner's type, which loses what a subclass adds) |
| `HirProgram::planned_simd` | — | `ProgramRun::run` (`crates/2-sema/axle_sema_passes/src/pipeline/program_run.rs`), through `HirProgram::set_planned_simd`, from `AnalyzeOptions::simd_capabilities`, **before** the first pass so every pass and reader sees one value | `Compiler::compile_module`, which refuses a plan the target's `SimdCapabilities::covers` does not hold | empty (a hand-built program asks nothing of its target) |
| `HirProgram::link_libs` | — | `with_link_libs` (`crates/2-sema/axle_sema/src/api.rs`), through `HirProgram::set_link_libs`, the entry point that owns the target selection, **after** the pass schedule — the list is a fact of the filtered AST, written once, so no pass sees a half-written one | the CLI's link line (de-duplicated by `spend_program_link_libs`) | empty |

### Further stamps, by writer

Facts with a setter on the HIR that the tables above do not carry.

| Fact (setter is `set_<name>`) | Written by | Read by |
|---|---|---|
| `array_form_strategy`, `array_repeat_fill_byte` | `hir_analyses::alloc_routing` | codegen array lowering (`expr::dispatcher`, `aggregates::array::repeat`) |
| `declared_array_unwritten` | `array_idioms::calloc_elision`, `unzeroed_alloc` | codegen, through the `FillElision` / `DataInit` it sets on the initialiser |
| `finalizer` | `escape::arena`; `hir_analyses::field_inline` clears it | `arena_usage`, `reach`, codegen `alloc::site` and `alloc::heap` |
| `env_tier`, `refcount_on_capture` | the escape pass promotion | drop insertion's closure environment, codegen `closures::create` |
| `slot_class` | `hir_passes::slot_class` | `monitor_exclusion`, the transforms schedule, codegen `read::local` |
| `rc_convention` | `param_rc_convention` | `refcount_balance`, codegen `read::place` |
| `container_move` | stdlib class instantiation (`element_reclaim`) | `axle_sema_facts::ownership::retention` |
| `body_keep` | `memory::param_keeps`; the stdlib synthesis, for a body compiled elsewhere | `axle_sema_facts::ownership` |
| `caller_elements` | drop insertion's program prelude | drop insertion's per-function walk |
| `frame_reclaims_owned_graph` | `escape::owned_stack` | drop insertion |
| `launch_joins` | `escape::handover::joined_tasks` | `machine_lowering`, drop insertion |
| `unwind_withheld` | drop insertion (`unwind::unwind_stamp`) | the unwind replay; `machine_lowering` walks it |
| `field_payloads` | `synth_destructors` | drop insertion's field plan |
| `enum_teardowns` | `hir_analyses::enum_teardown` | `termination`, codegen `stmt::drop_enum` |
| `uses_arena_finalizers` | `hir_analyses::arena_usage` | codegen `read::function` |
| `uses_hash_key` | `hir_analyses::hash_key_usage` | codegen `read::program` |
| `uses_simd` | the lowering of a vector builtin | codegen `read::program` |
| `cold_functions` | `hir_analyses::cold_fn` | codegen `read::function` |
| `inline_hint` | `hir_analyses::inline_decision` | `inline_trivial`, codegen `functions::declare` |
| `is_template_body` | `hir_analyses::template_body` | the passes that skip templates, codegen `units` |
| `has_outer_continue` | `hir_analyses::loop_shape` | codegen `loops::lowerers` |
| `return_nullability` | `local_nullability` | `return_pointer_claim` |
| `call_interface_facts`, `class_invariants`, `discharged_faults` | `hir_analyses::relational` | the relational analysis itself |
| `src_len`, `dst_len` (bulk copies) | `hir_analyses::len_source` | codegen `loops::bulk`, `loops::bulk_bounds` |
| `type_module` | stdlib class synthesis and `LowerCtx` | generic instantiation |
| `node_id_watermark`, `reserved_inheritance` | the lowering session, `inline_trivial`, `pre_passes::inheritance_clause` | the node-id allocator; `inline_trivial` when it splices |

## The concurrency stamps in detail

### Coroutine frame and result drops

`frame_drops` / `machine_result_drop` are written by
`hir_passes::machine_lowering`, through `HirFunction::set_frame_drops` /
`set_machine_result_drop`:

- an entry is an `FrameFieldDrop { field, kind, claim }` for a string, an owned object
  or a `Shared<T>`; an owned `T[]` is an `FrameArrayDrop { field, release }`
  on its own list, `frame_array_drops` (`set_frame_array_drops`). `release` is
  the body's `FreeArray` (with the array's type) or `DropArray` (header and
  tier), carried whole because a type does not hold the evidence its element
  cleanup was chosen under;
- the frame's entries come from `release_nulling`, plus one `Owned` entry per
  owned object parameter whose callee result cannot name it
  (`result_may_borrow_arguments` is false). `claim` says when that entry is owed:
  `Always` for an `own` parameter, `LentArgument` for a borrowed one, which counts
  only where the creation says `FrameTakesOver`. An argument the result may alias
  stays with the caller, and the frame files nothing for it;
- the result's release is `launch_result::release_of_result` over the logical return type,
  kept only when the function hands its awaiter ownership of the value — a
  `Shared<T>`, a `string` `returns_owned_string` proved fresh, an object
  `returns_fresh_alloc` proved fresh, an array `returned_array_cleanup` proved the
  caller's (both read before machine lowering erases those stamps). A machine returning an alias (`return h.n;`) gets `None`: a cancel
  leaks the value rather than freeing what its real owner frees. The same rule
  `hir_analyses::memory::launch_result` holds a launch's consumer to.

They are not stale: every generic instantiation and type-id rewrite finishes
during lowering, before this pass reads `return_type`.

### Join element release

`HirJoinCreate::elem_drop` is written by `hir_analyses::join_release`, through
`HirJoinCreate::set_elem_drop` (a `ValueRelease` over `elem_result`, an array's
slots unproven),
kept only when `HirJoinCreate::collected` is `Owned` — a child whose target may
return an alias fills the collector with an object its holder still owns.

`HirJoinCreate::collected` is written by `drop_insertion`
(`drop_insertion::program::join_ownership`, through `HirJoinCreate::set_collected`) on
the natural body: `Owned` when every child is a launch the function can see and
whose target is proven to hand its value over
(`hir_analyses::memory::launch_result`, `AwaitedValues::hands_over`),
`Borrowed` otherwise and on every body the pass does not walk. It is asked
there because machine lowering later turns each machine child into a
coroutine creation and erases the proof with its signature. `#[serde(skip)]`.

- **A pass of its own, not `machine_lowering`**, because a join sits in functions
  that pass never visits (a program with no machine, the LSP preset).
- **In the analyses phase**, after every instantiation, type-id rewrite and
  node-cloning transform.
- **It overwrites unconditionally**, so a value carried in from a serialised
  program cannot survive.

### Spawn result: fate and release

`HirSpawn::result` is one value, so a result released twice cannot be written:

| Part | Writer | Value |
|---|---|---|
| the **fate** | the constructor, from the runtime; never changes | `Handed` for a task, `Discarded` for an OS thread |
| `Handed { unclaimed }`, for a value no `await` takes | `hir_analyses::thread_result_release` | for a call, the `ValueRelease` of `T` when the callee is proven to hand its caller ownership of the value (`ResultProofs::launched_result_owner`); for a machine, the `machine_result_drop` its lowering stamped, since the resume function no longer has the signature that proof reads |
| `Discarded(Some(Slot(kind)))` | `hir_analyses::thread_result_release` | the same kind, under the same proof (a thread never runs a machine) |
| `Discarded(Some(Walked(release)))` | the escape pass's handover stamp; the analysis keeps it | the shapes no `SlotDropKind` names, below |

An unproven entry leaves `None` in either fate. Every write goes through
`HirSpawn::set_result`.

Ownership is proven by `ResultProofs` (`hir_analyses::memory::launch_result`), the proof
every release of a launch's value reads:

- `returns_fresh_alloc`, for an owned object;
- the owned-string producers (`returns_owned_string`, a native shim), for a
  `string`;
- the strong count every `Shared`-returning call hands over.

`None` covers an alias return such as `return p;` and a trait-slot or
function-value entry. An entry that runs as a machine has no proof left on its
signature; its own `HirFunction::machine_result_drop`, stamped by machine lowering
from the same facts, is read instead. An owned object handed back from an `own` parameter is
`None` here too — `returns_fresh_alloc` does not record it, since it licenses
`noalias` — and is released through `Walked` below instead.

A `T[]`, a struct with a destructor, and a stdlib handle each have no
`SlotDropKind`: their teardown is an element walk, a call by address, or the
class's native `__release`, not a runtime primitive. For an OS-thread launch the
escape pass's handover stamp writes `DiscardedRelease::Walked`
(a `HandedRelease`) under the same ownership proof:

| Shape | Stamp | Release emitted | Writer |
|---|---|---|---|
| `T[]` result | classified by `release_of` | element walk | escape pass handover stamp |
| struct result | classified by `release_of` | destructor | escape pass handover stamp |
| handle result | `HandedRelease::Handle`, carrying the class's `__release` `FunctionId` resolved off `HirProgram::stdlib_handle_teardowns` | call to `__release` | escape pass handover stamp |
| owned object result, entry proven sole owner but not of a fresh allocation (at least one path hands back an `own` parameter) | `HandedRelease::Object`, from `ReturnedStorage::SoleOwner`; a fresh object (`FreshAlloc`) is left to its `SlotDropKind` | destructor then free | escape pass handover stamp |
| `Trait` result, under the same sole-owner-not-fresh proof as the object row | `HandedRelease::Trait`, carrying the trait's `TypeId` | the trait's tag dispatch (destructor, then free) | escape pass handover stamp |

`release_of` is the one function an argument handed to a worker also reads.

**Why a handle is not a `release_of` shape.**

- `release_of` classifies **arguments**, and a handle argument must stay
  `ArgHandover::Abandoned` (a slot the frame may still name), or `Lent` when
  the frame awaits its tasks, rather than transfer.
- A `Thread` entry's result is the different case: the worker built the index
  and is its last holder.
- The stamp is written there rather than by `thread_result_release` because
  the sole-owner verdict for an array, struct, handle or own-parameter object
  return is the escape pass's own table: the `returns_fresh_alloc` stamp the
  analyses phase reads is set for a freshly allocated owned-object return only.

Both writers run on every body of every compilation, so a release carried in from
a serialised body never reaches codegen. The analysis runs in the analyses phase,
after instantiation and after `drop_insertion` stamped `returns_fresh_alloc`.

`launch_check` reads it too: E0729 gates a result that crosses a slot — a
`Handed` one, or a discarded one whose entry is a coroutine — read before the
release is stamped.

### Spawn arguments

One more `HirSpawn` stamp, on every function body at every level:

| Field | Writer, setter | Value | Readers |
|---|---|---|---|
| `handover` | the escape pass (`hir_passes::escape::handover`, pre-check `escape_analyse` row), `HirSpawn::set_handover` | one `ArgHandover` per launch argument — `Lent`, `CoOwned { class, count }`, `Transferred(HandedRelease)`, `RootTransferred { root, release }` (a field-read argument whose root object the task releases, the root named by the stamp; read through `HirSpawn::handed_roots`), `Abandoned` | `drop_insertion`'s `moved_out` withholds the frame's release of a `Transferred` / `Abandoned` local, and the parameter capture walk withholds an `own` parameter handed to any launch (`Transferred` when the launch is its only appearance outside a loop, `Lent` otherwise: a leak); `ffi_string_ownership` withholds the scope-exit free of every `string` named as a launch argument; `launch_check` (E0769) refuses a `Lent` local under a handle that leaves the frame or dies with it unread; codegen raises and releases |

A second stamp rides the same row and the same launches: the allocation verdict
`AllocEscape::EscapesToJoinedTasks`, written through `HirAllocation::set_escape`
by `escape/handover/joined_tasks` after the handovers, on an allocation whose
every escape is a launch the frame awaits on every normal path. `drop_insertion`
files its release as a `CleanupEntry::ReleaseAfterTasks`, run at normal exits
only. See [concurrency lowering](../../codegen/lowering/coroutine-await.md#the-frame-releases-after-it-awaits).

Both are `#[serde(skip)]`: their writers rewrite them on every compilation,
carried bodies included, before either reader runs. No accepted body is left
unstamped: a lambda is hoisted into a function by the lowering,
so the escape row meets it like any other body. `HirSpawn::arg_handover` still reads `Lent` past
the end of the vector, the safe answer for a node nothing stamped. The rule
behind each handover is
[`../../codegen/lowering/concurrency.md`](../../codegen/lowering/concurrency.md#the-task-owns-its-arguments-for-its-whole-run).

### No stamp for the runtime an `await` reaches

There is deliberately **no** stamp for which runtime an `await` reaches. Both
execution backings share the one `Future<T>` handle type, so sema cannot tell which
one minted an entry: an `Await` node lowers to one handle-consuming call, and the
runtime door dispatches on the entry's own kind (`TaskEntry`).

The launch side does carry a stamp, `SpawnRuntime`:

- it distinguishes `spawn f(args)` from `Thread::run(f, args…)`, and a `spawn`
  that needs a stack from one that does not;
- it is seeded at construction, turned from `Task` to `Coroutine` by the end of
  `machine_lowering` (`HirSpawn::set_runtime`), and read by codegen's
  `concurrency::spawn_expr`;
- nothing on the consume side re-reads it, and every sema reader asks
  `SpawnRuntime::is_pooled`, which both `spawn` backings answer alike.

`launch_check` holds the portability half: the vocabulary of values that may
cross a suspension point is checked against the resolved types, through
`HirType::is_handle_portable` — the one predicate sema's gate and codegen's
widen / narrow projection both read
(`crates/2-sema/axle_sema_passes/src/hir_checks/concurrency/launch_check/handle_transport.rs`).

### A `match` payload binder that owns the payload

A payload binder projects a field of the scrutinee's inline union. When the arm
hands that binder to a new owner — an `own` parameter, `free`, `return`,
`throw`, `spawn`, a `Shared` transition, a store into an outliving place, or a
second enum payload — the scrutinee would release the same field at scope exit:
two owners, one allocation.

`hir_passes::payload_binder_move` therefore states the **partial move** on the
binder local: `HirLocal::binder_owns_payload` says the union slot was cleared for
this arm and the binder is the payload's releaser.

The pass covers only a top-level `EnumVariant` binder whose scrutinee this body
releases:

- a local it initialises with an `EnumCtor` (the local the `DropEnumPayload` is
  filed against); or
- a `borrowed` parameter its callers surrender, read once, as the scrutinee of
  that match.

Any other binder shape keeps the ownership check's E0502 refusal.

The stamp is read three times: `hir_checks::ownership::flow::binders` drops the
binder from its "second releaser" set; `drop_insertion`'s arm walk
(`drop_insertion::walk`) files the binder as the arm's scope-exit release
(withheld again when the arm itself moved it into a callee); and codegen's
`expr::match_enum::clear_moved_payload_slots` stores null into the union slot
when the arm body starts, after the guard.

The scrutinee local carries a second half, `HirLocal::payload_moved_out`: the
fact that its payload has left, so the value is only partially alive.
`hir_checks::ownership::flow` uses it flow-sensitively — the moving match reads
the scrutinee before the move, and only an arm handing a stamped binder on
performs it — and refuses every later read of the local (a second `match`, a
pass by value, an argument) as **E0501**, because the slot behind the tag holds
null and the binder's owner already released it.

The **arm-value** shape (`match s { Slot::Full(x) => x }`) is deliberately not
a binder transfer: over a local, the enum still releases the payload and the
yielded value is an alias; over a parameter, `store_away` records the parameter
at the `Sole` rung and `returns_fresh` proves the yielded value the caller's,
so the caller surrenders the enum and releases the result. When that yielded
binder is also in a leaving position (`return match s { … => x, … }`) it is
stamped, and the stamp is what makes `drop_insertion` take the surrendered enum
over and release the payloads the match did not yield
([`../transforms/drop-insertion/match-and-value-blocks.md`](../transforms/drop-insertion/match-and-value-blocks.md#a-parameter-the-callers-surrender)).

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

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Thread channels other than `spawn` and `extern "C" fn` | not modelled by `thread_locality`; a `Shared<T>` handle passed through another channel would leave a `Plain` class unsound | a new seed in `hir_analyses/memory/thread_locality/seed.rs` |
