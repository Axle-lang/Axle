# State carriers — `ProgramCodegen` / `ModuleCg` / `EmitState`

**What.** The three structs that hold everything a lowering can touch: the
whole-compile state, the LLVM module resources, and the per-function state.

**Why.** Splitting them into nested carriers lets per-function work mutate its
own state without fighting the borrow checker over module-level data, and it
makes the lifetime of each kind of state explicit: the first lives for one
compile, the second for one module, the third for one function body.

**How.** `ProgramCodegen` owns a `ModuleCg` and an `EmitState`. Lowerers receive
`&mut ProgramCodegen` and reach LLVM only through `cg.ir()`.

| Carrier | Lifetime | Reset | Reached through |
|---|---|---|---|
| `ProgramCodegen` | one `compile` | never | the `&mut` every lowerer receives |
| `ModuleCg` (`cg.mcg`) | one LLVM module | never | `cg.mcg.<field>`; the function table only through `function(id)` |
| `EmitState` (`cg.state`) | one function body | `reset_per_function_state`, and `emit_under_fresh_state` around a synthesised function | `cg.state.bindings`, `.scopes`, `.caches` |

## `ProgramCodegen<'ctx, 'hir>`

The outermost carrier. Lives for the whole `compile`. Holds:

| Field | Role |
|---|---|
| `context: &'ctx Context` | the kernel's LLVM context; `cg.types()` is the type family read off it |
| `mcg: ModuleCg<'ctx>` | LLVM-resource bundle (see below) |
| `hir: &'hir HirProgram` | borrowed input HIR |
| `indices: axle_hir::TypeIndices<'hir>` | pre-computed type/ctor/base-chain indices, populated by `compile` after both declaration passes and before the freeze |
| `stdlib_meta: StdlibMetadata` | metadata used by `AbiResolver` to resolve internal roles to LLVM symbol names |
| `opts: CodegenOptions` | the per-compile codegen options the carrier was built with |
| `state: EmitState<'ctx>` | per-function ephemeral state (see below); reset by `reset_per_function_state` when each body's `EmitFnCtx` is dropped |
| `builtins: BuiltinRouter<'ctx, 'hir>` | the builtin dispatcher (id → arity and lowering fn), built once per compile by `builtins::build_builtin_dispatcher` |

`AbiResolver::new(&cg.stdlib_meta)` resolves an overridable `InternalRole`
to its LLVM symbol. The `is_stdlib_handle`, `callee_may_throw`, and
`declare_runtime` / `declare_shaped_fn` helpers are the read paths exposed to
sub-emitters.

## `ModuleCg<'ctx>`

LLVM resources mutated during emission, in `hir_codegen/ctx/module_cg.rs`. Reached as `cg.mcg.<field>`.

| Field | Role |
|---|---|
| `module` | the LLVM `Module<'ctx>` |
| `builder` | the LLVM IR builder. Lowerers never drive it raw: block / branch / φ / slot plumbing goes through `cg.ir()`, a guarded `axle_codegen_kernel::ir::FnBuilder` over this builder (every instruction written at the end of a block is open-block-checked, the guard riding the three emission doors `emit` / `emit_named` / `emit_at` — the terminators and the `gep`s name themselves in the refusal, the rest answer for a family; `PhiSeal` type-state for φ incomings; `slot_in_entry` as the entry-block alloca door). An excursion elsewhere in the function (`slot_in_entry`, `with_position_before` / `with_position_after`) leaves this builder's insertion point untouched. Gated by `axle_internal_lint`'s `raw-builder-in-codegen`. |
| `type_mapper: HirTypeMapper<'ctx>` | HirType → LLVM type cache |
| `functions: Vec<Function<'ctx>>` (private) | LLVM user-function table indexed by `FunctionId.0`. Write-once by mechanism, not convention: the field is private to `module_cg`, `declare_function` is its only writer, `function(id)` its only reader, and `freeze()` locks it at the pass 2/3 boundary. Runtime externs and spawn thunks deliberately bypass this Vec — they're addressed by symbol name, not by `FunctionId`. |
| `frozen: bool` (private) | mirrors `IdTable::frozen` on the sema side; flipped by `freeze()`, asserted by `declare_function` |
| `string_globals: Vec<Option<Global<'ctx>>>` | lazily-allocated string-literal globals, indexed by `StringId.0` |
| `arena_globals: Option<ArenaGlobals<'ctx>>` | lazily-allocated thread-local globals backing the inlined arena fast-path. Each of the five is an `Addr` — the address *and* the type it holds — so a read at the wrong width, which opaque pointers make silent, stops compiling instead |
| `thunk_counter: u32` | monotonic counter for `__axle_spawn_thunk_<n>` |
| `spawn_thunks: SpawnThunks<'ctx>` | the spawn thunks built so far; two launches of one shape share one body |
| `const_array_counter: u32` | monotonic counter for the read-only globals backing all-constant array literals |
| `cstring_cache: HashMap<String, CStringPtr<'ctx>>` | module-scoped C-string interning |
| `tbaa: TbaaTree<'ctx>` | TBAA metadata cache (root / leaf / access-tag node identities) |
| `handed_releases: HandedReleases<'ctx>` | the functions releasing what a launch handed to its worker, one per argument shape, shared by the worker thunk and the reclaim |
| `launch_reclaims: LaunchReclaims<'ctx>` | the functions giving a refused launch's arguments back, one per argument shape |
| `array_drop_thunks: ArrayDropThunks<'ctx>` | the functions releasing an owned `T[]` coroutine-frame slot, one per distinct release |

The freeze invariant only protects the **index stability** of
`FunctionId.0`, not the absence of module-level declarations during pass 3
— runtime externs and spawn thunks are added on demand and don't
shift any caller's `FunctionId`.

## `EmitState<'ctx>`

Per-function ephemeral state, reset by
`ProgramCodegen::reset_per_function_state`. Split into three thematic
sub-structs — call sites read `cg.state.bindings.locals`,
`cg.state.scopes.loop_stack`, `cg.state.caches.local_load_cache`, etc.

### `bindings: BindingState<'ctx>`

Per-function bindings. The anchor is `current_fn_id`: every other
per-function fact (FP mode, arena flags, entry-point flag) is read off
the `HirFunction` it names through `ProgramCodegen::current_fn()` /
`current_fp_mode()`, never copied here (CONV-004).

- `current_self: Option<u32>` — `ParamId.0` of the implicit `self`.
- `current_fn_id: Option<FunctionId>` — set at `emit_body` entry so
  `current_local(id)` can resolve a `HirLocal` through `cg.hir.functions`
  without re-threading the id at every call site. Cleared on function
  exit by `reset_per_function_state`.
- `locals: DenseMap<LocalSlot<'ctx>>` — `LocalId.0` → storage slot.
  Vec-backed map (drop-in `HashMap<u32, _>` API surface) — sema mints
  monotone `LocalId`s, so direct indexing beats hashing. The id space has
  gaps: a `for-of` induction is bound to a phi, not a slot, so sema hands
  it a `LocalId` without pushing a `HirLocal` — `f.locals` (and this map)
  carry holes. The highest id ever handed out rides
  `HirFunction.next_local_id` (a transported counter, not
  `max(f.locals)+1`, which would land on an induction), so a pass minting
  a temporary never collides with a live induction. A Vec-backed map
  absorbs the gaps as unused slots.
- `params: DenseMap<ParamSlot<'ctx>>` — `ParamId.0` → storage slot.
  Same dense-monotone rationale as `locals`.
- `local_index: Vec<u32>` — dense positional index `LocalId.0 →
  position in f.locals`, rebuilt at `emit_body` entry. Not a CONV-004
  fact mirror: it stores no stamped `HirLocal` field, only the offset
  into the HIR's own locals table, so `current_local(id)` is an O(1)
  index instead of a per-expression linear scan. The build is the one
  place that sees two `HirLocal`s carrying one `LocalId` — the shape a
  minter seeded from `locals.len()` produces over a table with holes —
  and refuses it with a typed `CodegenError` in every build profile
  rather than keeping whichever came second: last-writer-wins would hand
  `current_local` the wrong `slot_class` with nothing red.
- `current_fn_arena_mark: Option<Int<'ctx>>` — the `axle_arena_mark`
  snapshot taken in this function's entry block, rewound to on every exit
  edge (`emit_arena_rewind_if_used`). Distinct from `LoopContext::arena_mark`,
  which is the per-loop-iteration mark and leaves through the same
  `emit_arena_scope_exit`.
- `current_fn_arena_finalizer_mark: Option<Int<'ctx>>` — the finalizer-registration
  count this frame inherited, run and rewound beside the bump position.
- `arena_cursor_slot: Option<Addr<'ctx>>` and `arena_chunk_slots` — entry-block
  allocas that hold the arena cursor and the active chunk's base and end, so
  `mem2reg` can promote them across a loop. Both are `None` until the first
  arena mark creates them, and every later mark of the function, a loop's
  included, reads and rewinds the same cursor slot.
- `entry_block: Option<Block<'ctx>>` — dominance reference for
  the function-wide heap-pointer cache.
- `prof_depth_slot: Option<Addr<'ctx>>` — the shadow-stack depth the profiler's
  exit hook unwinds to; `None` outside a profiling build.
- `failure_record_slot: Option<Addr<'ctx>>` — the failure record a frame that was
  given none owns, receiving each fallible callee's failure; `None` until a site
  needs one.

### Functions the compiler invents get a state of their own

A `SynthFn` is opened in the middle of some frame's body — the spawn thunk, the
join-resume machine, a closure adapter, the four arena-handoff operations — and
the `EmitState` installed at that moment is that frame's: its arena cursor
slot, load caches, entry block and lifetime slots all name values of another
function. A runtime call emitted against them (the call door flushes the cursor
slot before a call) loads from an `alloca` the synthesised function does not
own, and `module.verify()` refuses the module.

`ProgramCodegen::emit_under_fresh_state` is the one door: it swaps in an empty
`EmitState`, runs the closure that opens and fills the `SynthFn`, and puts the
surrounding frame's state back **before** the closure's error propagates, so a
failed synthesis leaves the caller as it found it. Every site that opens a
`SynthFn` goes through it.

### No per-function fact mirrors (CONV-004)

`EmitState` carries no HashMap mirroring a fact already stamped on
`HirLocal`, and no field duplicating one stamped on `HirFunction` —
`fp_mode`, `uses_arena`, `uses_arena_finalizers`, `is_program_entry`
are read off [`ProgramCodegen::current_fn`] instead. Each per-local
fact is read straight off the sema-stamped HIR:

- index non-negativity → the per-node `idx_signedness` on
  `HirIndexExpr` / `HirLValue::Index` (stamped by
  `hir_analyses::arithmetic::index_signedness`); read off the index node, never
  mirrored onto the local or into `EmitState`.
- static buffer count → never read by codegen. `HirLocal::static_buf_count`
  is the declaring initialiser's count and stays so after a re-binding; it
  reaches codegen only as the `Const(n)` of the length source below, which sema
  completes through the one door that refuses a re-bound count
  (`axle_hir_facts::place::counts::BufferCounts`).
- bounds-guard length source → the per-node `len_source` on
  `HirIndexExpr` / `HirLValue::Index` / `HirArrayLen` / `HirBoundsPrecheck`
  (written at lowering, completed by `hir_analyses::length::len_source` from the
  declaring local's count). Codegen matches the enum for the
  guard's bound and never re-inspects `receiver.ty` to pick a length; the
  receiver type is still read, separately, to choose the GEP's addressing
  shape — a different question.
- storage class → `HirLocal::slot_class`
  (stamped by sema's `hir_passes::memory::slot_class`).
- FFI-string ownership → `HirLocal::owns_ffi_string`
  (stamped by `hir_analyses::memory::ffi_string_ownership`).

Codegen accesses each through `cg.current_local(id)` so the
`current_fn_id` lookup is the only indirection. The
`axle_internal_lint`'s `emit-state-mirror` rule refuses any
re-introduction of these names.

### `scopes: ScopeStacks<'ctx>`

Per-function scope stacks. Empty on entry and exit of every function;
`assert_clean` catches leaks at the function boundary with a live `assert!`,
not a `debug_assert!` — a leaked frame is the *next* body routing a `break` or
an unwind against a block of the previous function, a miscompile with no
diagnostic, so the check cannot be a debug-only convenience (the same
discipline CONV-027 gives the id tables). `assert_clean` deliberately
skips `owned_ffi_strings` — multi-`return` bodies emit each exit from a
non-draining walk — and `lifetime_slots`, whose `@llvm.lifetime.end` is
best-effort on throw paths; both are cleared by the between-functions
reset.

The opposite imbalance is the one `assert_clean` cannot see, because it
surfaces on the pop itself: a pop with no matching push, a scope removed one
time too many. Every stack is therefore popped through a typed door on
`ScopeStacks` (`pop_loop`, `close_try`, `pop_finally`, `pop_cleanup`,
`pop_caught_exception_owner`), each returning `Result<Frame, CodegenError>`
(`close_try` returns `Result<Vec<ExitRelease>, _>`, the releases its sites
registered) and raising an `Internal` error naming the stack and the lowering
that closed it when the stack is empty. A bare `Vec::pop` would return `None` in silence, and the
imbalance would read downstream as a fact that was never established rather than
as a fault.

- `loop_stack: Vec<LoopContext<'ctx>>` — break/continue targets. Each
  frame snapshots the `cleanup_stack` / `owned_ffi_strings` /
  `finally_stack` depths at loop entry (`cleanup_depth`,
  `ffi_string_depth`, `finally_depth`), so `break` / `continue` emit the
  cleanups, owned-`AxleString` frees and `finally` bodies registered
  *inside* the body before branching out; `arena_mark` carries the
  per-iteration arena rewind point when sema stamped
  `arena_per_iteration`. Both edges run that sequence through the single
  `unwind_to_loop_edge(cg, LoopEdge)` helper in `stmt/break_continue.rs` —
  the order is observable (finallies → owned-string frees →
  `synchronized` unlock → caught-exception frees → arena rewind, then the
  branch), so it is stated once rather than written out per edge. A source `defer` sits
  ahead of all of it, already in the HIR:
  `tests/samples/compile_pass/l1d_loop_break_synchronized_defer.axle`
  pins the whole order from a running program — a deferred body that
  fired after the unlock, or not at all, changes the exit code, and a
  leaked unlock deadlocks on the post-loop `synchronized`.
  `LoopContext` also snapshots `caught_exception_depth`, so a `break` out of a
  catch handler releases the handler's object.
- `try_catch_stack: Vec<TryScope<'ctx>>` — active try-scopes: value slot,
  class slot, `exit_release_slot`, dispatch BB, and the three depth floors
  (`cleanup_depth`, `finally_depth`, `caught_exception_depth`).
- `exit_releases: Vec<Vec<ExitRelease>>` and `last_exit_release` — the releases
  the raising sites routed into each open `try` registered, and the last
  `ExitReleaseId` handed out. `exit_releases` always has the same depth as
  `try_catch_stack`: `open_try`, `close_try` and `adopt_exit_releases` are the
  only doors, and an out-of-step stack is an `Internal` error.
- `cleanup_stack: Vec<Vec<Cleanup<'ctx>>>` — LLVM-side cleanups run
  on `return` / `throw` (e.g. mutex unlock).
- Four of these stacks (`cleanup_stack`, `finally_stack`,
  `caught_exception_owners`, `owned_ffi_strings`) are each swept above a depth
  floor by the kernel's `unwinding::Pending`; the codegen side supplies only
  the stack and the per-entry emission.
- `finally_stack: Vec<HirBlock>` — active `finally` blocks, re-lowered
  on every exit path that leaves their construct (return, unwind,
  break/continue past the try). `LoopContext` and `TryScope` snapshot
  its depth so each exit runs exactly the finallies above its own
  frame.
- `caught_exception_owners: Vec<CaughtExceptionOwner<'ctx>>` — the exception object each active `catch` handler holds. The clean exits (`return`, tail expression) and the `break` / `continue` edges sweep the entries above their floor, and a throw that leaves the handler does too; `exceptions::dispatch::emit_catch_handlers` pushes and pops them.
- `owned_ffi_strings: Vec<Addr<'ctx>>` — entry-block slots of locals sema
  flagged `owns_ffi_string`; every function-exit path loads each with
  `load_ptr_at`, emits `axle_string_free` against it and nulls the slot. Kept outside `cleanup_stack` so the
  try-scope depth math (`emit_cleanups_above_depth`) isn't perturbed —
  these are function-scoped, not block-scoped.
- `lifetime_slots: Vec<LifetimeSlot<'ctx>>` — stack allocas
  registered for `@llvm.lifetime.{start,end}` emission.

### `caches: BlockCaches<'ctx>`

Per-block + per-function caches that mirror what mem2reg / GVN do at -O2+. The
shape lives in `ctx/cache/block_cache_state.rs`, and **no invalidation point
enumerates it**. Each field states its own scope in its type — `BlockScoped<_>`
or `FnScoped<_>` — `BlockCaches::scoped` registers the whole set once beside
those declarations, and `ctx/cache/block_caches.rs`'s two entry points ask that
set:
`rotate_for_new_block` empties the block-scoped half, `clear_for_alias_leaking_call`
both halves.

The failure a hand-kept list of caches invites is silent: a field added to the
struct and forgotten in the list is a stale entry served into a
dominator-disjoint block — a miscompile with no diagnostic. The single
registration is **countable** instead: `ScopedCacheSet::live_entries` says how
many entries are held, so a cache left out of it is still full after an
invalidation and the test fails on a number. `ScopedCacheSet::registered` pins the other half — that
the seeding in the tests fills exactly what the registration carries.

- `local_load_cache: BlockScoped<HashMap<u32, Value<'ctx>>>` — `Local` reads.
- `heap_ptr_cache: BlockScoped<HashMap<HeapPtrSlot, Pointer<'ctx>>>` — the
  buffer pointer behind a slot, a declaration's included. Never function-wide:
  a pointer whose def dominates a later block is not that block's value of the
  slot when a store on a loop path re-binds it, and the block's reads are
  emitted before that store is. A `let mut buf = new i8[64]` grown by
  `buf = bigger` inside its loop read the first buffer's header, freed by the
  growth, from every later iteration. Inside a block the entry goes on a store
  to the binding, on `&x`, and on a call sema stamped `CallerBuffers::MayMove`.
- `load_cache_block: Option<Block<'ctx>>` — current-BB marker for
  invalidation. Not a cache, which is why it carries no scope wrapper.
- `llc_bytes: FnScoped<Option<Int<'ctx>>>` — the host cache-size query,
  asked once per function.
- `gep_cache: BlockScoped<HashMap<GepCacheKey, Pointer<'ctx>>>` — GEP CSE.
  The key is `{ base, index: GepIndex, elem_ty: LlvmTypeId, shape: GepShape, bounds: GepBounds }`:
  `GepIndex` separates a struct field ordinal from an SSA index, `GepShape`
  the flat `[i]` from the inline `[0, i]` form, and `GepBounds::Hint` keeps a
  no-`inbounds` address from being served where the claim was made.
- `gep_value_cache: BlockScoped<HashMap<SsaId, Value<'ctx>>>` — GEP
  store-forwarding, and the two recorders differ by what they invalidate. A
  **store** may numerically alias every other SSA GEP, so `record_gep_value`
  clears the map before inserting: after it, the cache holds exactly the one
  entry that store wrote. A **load** invalidates nothing, so
  `seed_gep_value_from_load` inserts beside whatever is already there.
- `field_load_cache: BlockScoped<HashMap<SsaId, Value<'ctx>>>` —
  `obj.field` read-forwarding (`cg.cached_field_load` / `seed_field_load`
  in `ctx/cache/cache_api_addresses.rs`, called from `mem/field.rs`). Distinct
  from `gep_value_cache`: it stores the HIR-typed loaded value, not the
  storage-typed one.
- `arith_cache: BlockScoped<HashMap<ArithCacheKey, Value<'ctx>>>` —
  arithmetic CSE, keyed on the operator's discriminant and the two operand
  SSA identities. The key holds no signedness, wrap flag or guard plan, so
  `ops::arith` consults it only for a node whose instruction those cannot
  change: a wrapping `+` `-` and `*`. A `/` `%` (`sdiv` against `udiv` over the
  same bits) and a flagged `+` `-` never read or write it.
- `cast_cache: BlockScoped<HashMap<CastCacheKey, Value<'ctx>>>` — CSE for
  single-operand casts, keyed `{ op: CastOp, src: SsaId, dst_width }`.
  `CastOp` names the widening (`SignExtend` / `ZeroExtend`) rather than a tag
  a call site could spell two ways; truncations are not cached.
- `pending_local_stores: BlockScoped<HashMap<u32, Instruction<'ctx>>>` —
  recent store-to-local instruction, eraseable when no real load /
  alias-leaking call / block transition intervened.
- `unwind_arms: HashMap<CleanupSetId, SharedArm<'ctx>>` — a per-function memo of
  the unwind arm emitted for a cleanup set. It is not block-scoped: no call moves
  the block an arm lives in, so it sits outside `scoped()`, and the function
  boundary clears it with the rest of `EmitState`.

No cache is keyed on a `HirNodeId`. A node id is not an identity: synthesised
nodes share the zero placeholder, and a transform may clone a pure subtree
without renumbering it. A memo keyed on it serves one node's value for another
that happens to carry the same id, and skips an evaluation the program wrote.
Every key above is an SSA identity (`SsaId`), a slot, or a local's own id.
`expr::args::array_arg_pointer` therefore spills each computed static-array
argument for itself, with no memo.

## Block-scoped cache invalidation

The block-scoped caches must be cleared whenever the builder moves to a new block.
Otherwise cached reads would survive across a BB boundary that makes them
invalid. `load_cache_block` tracks the current BB, and
`ctx::cache::block_caches::BlockCacheRegistry::rotate_for_new_block()` is the one
entry point — it asks `BlockCaches::scoped()`, so the membership is the
wrappers' and not a list this function keeps.

`ProgramCodegen::clear_local_load_cache` — the alias-leaking-call invalidation
(`cg.clear_local_load_cache()` after a call that could `realloc` or write
through an aliased pointer) — reaches `clear_for_alias_leaking_call()`, which
asks the same set for **both** scopes: a callee may have moved a buffer behind
any pointer the block still holds, and `llc_bytes` goes with the rest.

### The two doors a cache is reached through

Every accessor goes through `cache_api`'s `cached_in` / `record_in`, which
rotate before the lookup or the insert. Omitting that rotation is not a compile
error and not a failing test — it is a hit from a block that does not dominate
this one, which is a value reused where it was never defined. One door is what
keeps that from being a thing each accessor remembers.

The accessors are split by what they hold, along the line
`invalidate_loads_through_buffer` already draws: a write through a known buffer
changes what memory holds, so the value caches go and the address ones stay.

| module | holds |
|---|---|
| `ctx/cache/cache_api.rs` | the mechanism, plus the value caches — a local load, an arith result, a cast, a pending store |
| `ctx/cache/cache_api_addresses.rs` | the address caches — a GEP, the value stored through one, a field load, the heap-buffer pointer behind a slot |

Three accessors in the address half carry a body of their own and say why:
`record_gep_value` invalidates every other entry (a store through one SSA GEP
may alias another), `invalidate_all_gep_values` drops the whole forwarding pair
on a `Field` / `Deref` write, and `invalidate_heap_ptr` drops one slot's
pointer after `local = otherArr` without a rotation.

An element store into an inline `T[N]` (one `HirLValue::inline_index_root`
names) reaches two more doors, because the bytes it writes sit inside a slot or
aggregate a cache may name:

| door | drops |
|---|---|
| `invalidate_local_load` | the root local's whole-slot load |
| `invalidate_field_loads` | every `obj.field` forward — no alias analysis separates the element from an aggregate that contains it |

A `Local` write whose slot is an LLVM array or struct also calls
`invalidate_all_gep_values`.

## Function return-type promotion — no whole-function clone

`functions::return_policy::signature_return_type` reads sema's
pre-stamped `HirFunction::effective_return_type` (`Cow::Borrowed`). The
only fallback — a test fixture that bypassed `main_signature::run` and
left the field at its `Unit` default — calls the canonical promoter
`HirFunction::promoted_effective_return_type()` (`Cow::Owned`), which
recomputes the promoted type from the signature fields alone. There is
no whole-`HirFunction` clone on this path; the promotion rule lives in
exactly one place on `HirFunction` and codegen only reads it.

## See also

- [`overview.md`](overview.md) — when each carrier is used
- [`ir-kernel.md`](ir-kernel.md) — the `FnBuilder` that `cg.ir()` hands out over the `ModuleCg` builder
- [`dispatch.md`](dispatch.md) — dispatchers mutating EmitState

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Cast CSE for truncations | Not cached: `CastOp` names only the widenings | `ctx/cache/cache_keys.rs` (`CastOp`) and the cast lowering in `expr/casts.rs` |

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| `break` / `continue` order: finallies, owned-string frees, synchronized unlock, caught-exception frees, arena rewind, then the branch | Finallies, then the cleanup stack (synchronized unlock), then owned-FFI-string frees, then caught-exception frees, then the arena scope exit, then the branch; the unlock comes before the string frees, matching `cleanup::steps` | wrong | `crates/3-codegen/axle_codegen/src/hir_codegen/stmt/break_continue.rs` (`unwind_to_loop_edge`) |
