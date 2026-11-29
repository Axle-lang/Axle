# The arena as soon as it is safe

> **Proposal, 15 November 2026.** Execution plan. The work is taken from the ledger (`§668` to `§672`, [`roadmap/perf.md`](../../../roadmap/perf.md)); this file carries the argument and the design.

> Last review: 2026-11-29

## The finding

A real game of 97 files (`ludax/games/blockland`) compiled at `-O1` and at `-O3` emits **no** arena allocation: neither a call to `axle_arena_*`, nor a value or named block `arena.*`, in an IR that keeps its names. Its allocations go to the stack (`alloca`, 106 objects at `-O1`) or to libc (`malloc` 396, `calloc` 874).

Three rules cause this, and none of them is a limit of the machinery:

| Rule | Where | Effect |
|---|---|---|
| Only a class object (`HeapAlloc`) is a candidate; a `new T[n]` never is | `escape/arena/` rewrites only `HeapAlloc` (`promote.rs`); an array takes `ArenaBump` only by its own verdict (`decide_new_array`, codegen `mem/new_array/arena.rs`) | the temporary buffers, which are arrays, all go to libc |
| An object goes there only if it leaves its block without leaving the function | the `frame_escape` fixpoint | an object confined to its block goes to the stack, an object that leaves the function goes to the heap; the intermediate case is rare |
| A loop has its per-iteration arena scope only if no arena value is passed to a call | `loop_arena_scope` (`checker.rs`) | almost every real loop passes its temporaries to a function; the checker now asks the callee whether it lends the value (`call_keeps_an_arena_arg`) |

The machinery itself already knows how to do everything for a block of any size: built-in bump, slow path, large objects outside the chunk (`big_allocs`), marks and rewinds per function and per iteration, LIFO finalizers, arena per task ([`memory/tiers/arena.md`](../../../docs/memory/tiers/arena.md)).

## The targeted rule

**An allocation goes to the arena when it cannot go on the stack and its lifetime is bounded by the function (or by the iteration) that creates it.** The stack remains preferred when it is possible (constant size below `STACK_ALLOC_BYTES_MAX`); the heap remains the answer for what leaves the function.

A lifetime bounded by the frame is proved by three facts, already computed or close to it:

1. **No path to a place that outlives the frame**: `return`, `throw`, `spawn`, a field or slot of an object that survives, a parameter, a global, a captured closure. This is what `frame_escape` proves for the objects, and `FrameConfinement` for the arrays.
2. **A call that receives the value does not keep it**: `OwnershipFacts::retains_arg` is false for that position, and the result of the call cannot name it (`result_may_borrow_arguments`). This is the fact that today's rules lack, since they treat every argument as a leak.
3. **No release targets the block**: no `FreeArray` / `DropArray` / `Free` / growth by `realloc` on an arena value. The release is the rewind.

## The phases

Each phase is delivered on its own, with its tests seen red without it.

### Phase 0 — the base (`§668`)

- **Guard**: a sema test that proves a local bound to an `ArenaAlloc` receives no release, over a function scope and over an iteration scope.
- **The closure hole, to check first**: the `frame_escape` walk marks no captured origin (`visit.rs`, `Closure` / `Lambda` / `EnvCapture` with no effect), and its comment assumes scalar captures. A closure that captures an arena local and outlives the frame would be a use-after-free. Typing probably already closes it (a capture is a scalar or a `Shared<T>`, the rest is `E0731`); the sample `arena_closure_capture_does_not_dangle.axle` guards it.
- **Doc drifts to correct**: `sema/transforms/escape-promote.md` and the `//!` of `escape/arena/mod.rs` say that codegen emits `axle_arena_allocate` / `axle_arena_reset` (it emits only the built-in bump and `axle_arena_reset_to_mark`); `memory/README.md` speaks of a release of the whole pool; the out-of-memory of the slow path emitted by codegen aborts (`emit_refusable_alloc`), only the inherited runtime entry raises: the doc must say which.

### Phase 1 — a lent argument does not leak (`§669`)

The fact: **position `i` of a call lends its argument** when `OwnershipFacts::retains_arg(target, i)` is false and the result of the call cannot name the argument. It is written **once**, as a method of `OwnershipFacts` (`lends_arg`), and serves the three readers:

| Reader | Current rule | Targeted rule |
|---|---|---|
| `escape/arena/frame_escape` (objects) | already sensitive to retention (`visit.rs`, `retains_arg_async`, `moves_into_container`) | unchanged; pinned by a test, and rewritten on `lends_arg` so that there is only one question |

The loop checker and `frame_confinement` answer by `lends_arg` (`checker.rs`, `call_keeps_an_arena_arg`; `frame_confinement.rs`, `IndexOnlyLocals::lending`). A `return` or `throw` disqualifies a loop only when the value it carries out is an arena value (`checker.rs`, `visit_stmt`), and a nested loop is walked like any statement. `frame_escape` still answers by retention. The rails **not** to relax: the `own` argument of a constructor, the storage of an owned object in a field of a local container, the class handle of the stdlib — each protects a `libc::free` or a handle of the registry.

Risk: a callee that stores the argument where `retains_arg` does not see it. `retains_arg` already answers `true` for an unknown callee, a trait method one of whose implementations keeps, a native; a FFI native that releases stays refused (position `own`).

### Phase 3 — the elements that are released (`§671`)

An arena array whose elements have a release (objects, strings, `Shared<T>`) registers **one finalizer per array** that walks its slots at the rewind, as an arena object registers its destructor. The walk is that of `FreeArray` without the final `free`.

### Phase 4 — the owned children of an arena object (`§672`)

Today an owned child (`a : Wrap`) of a container is forced onto the heap, because the container's destructor releases it with `free`. An arena container whose destructor is synthesised can place its children in the arena and not release them (the rewind does it); this is the entry `§6.1` of `perf.md`, widened.

### Outside this plan

- **Strings**: they go through the `string_cache` recycler, and an arena string requires a production ABI towards the arena of the caller (concat, `toString`). To be designed separately.
- **A fresh object returned then released by the caller** (`McWorld.update` → `McStreamReport`): this is not arena, it is a placement in the frame of the caller (return by value or `sret`). Entry `§674`.
- **The bug of stack-slot reuse in a loop** (`compile_pass/memory/loop_object_escapes_to_outer_local.axle`): a tier bug, fixed since; phase 1 must not make it worse: the per-iteration arena scope refuses an object that leaves its iteration by an outer local.
- **Prerequisites of phase 3**: `§663` (overwritten slot without `drop()`) and `§664` (`dyn Trait[]` without destruction); the finalizer copies their walk, which must first be right.

## Before writing: why blockland has no arena

The frame walk of objects is already sensitive to retention; zero arena objects in a whole game means that the objects of the game leave their function (returned, stored in a field) or stay in their block (stack). Before phase 1, `axle_why` on three representative blockland sites names the rail that refuses, and the measure is redone after each phase: number of `arena.*` sites, and `malloc` + `calloc` in the IR at `-O1`.

## How each phase is proved

| Proof | Where |
|---|---|
| One sema test per relaxed rule, and its control that stays refused (a position that keeps, a `return`, a `spawn`) | `escape/arena/tests`, `loop_arena_scope/tests.rs`, `escape/frame_confinement` |
| An IR test: a hot loop that allocates an array of run-time size calls neither `malloc` nor `calloc` nor `free`, and carries `arena.*` values | `crates/6-tools/axle_cli/tests/integration/` |
| `compile_pass` samples run and balanced (`--alloc-stats`): per iteration, per function, with a call that lends, with a call that keeps (control), with an exception | `tests/samples/compile_pass/memory/arena_*.axle` |
| The equivalence sweep between levels (`opt_floor_equivalence`) and the whole corpus | `-- --ignored` |
