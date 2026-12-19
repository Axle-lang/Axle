# Perf HIR — Allocation tier promotion

> Last review: 2026-11-29

**Lens:** perf
**Scope:** `hir_passes/memory/escape/` (`collector/`, `arena/`, `seal.rs`, `owned_stack`, `origin.rs`), `hir_analyses/memory/alloc_routing/`, `axle_hir_facts/src/ownership/retention.rs`

> A false promotion = use-after-free / use-after-reset. Each finding
> cites the soundness guard that must **not** be removed.

---

## Structure

Callee ownership resolution lives in `axle_hir_facts/src/ownership/retention.rs` (`OwnershipFacts`): read `OwnershipFacts::resolve` (`retention.rs:219`) / `retains_arg` / `retains_arg_async` (`retention/kept.rs:185`, `:192`).

---

## Status per finding

| # | Finding | State |
|---|---|---|
| F2 | Asymmetry between the stack collector and the arena walker | **OPEN, L** — literal form refused, bounded alternative framed |
| F4 | Conditional branches always escaping | **CONSERVATIVE BY DESIGN** |
| F5 | `NewArray` never arena-promoted | **REFUSED** — no array-arena tier in codegen |
| F6 | `ArrayRepeat` fill not byte-replicable | **BLOCKED** — codegen dependency |
| F7 | Builtins retain everything | **DEFERRED** — out of scope (`OwnershipFacts`) |
| F8 | The arena pass skips lambdas | **BLOCKED** — capture analysis absent |
| F9 | `SharedAlloc` → owned | **REFUSED** — UAF risk |

---

## F2 — the big structural piece

A fixpoint **is** now shared, but it is not the one the finding names. `escape/seal.rs` is "the one escape-propagation fixpoint, shared by both promotion stages" (`:1`, `seal` at `:75`, engine `propagate_bounded` in `axle_sema_kernel/src/dataflow/worklist/sets.rs:43`, called at `:105`): it closes the **reassignment** edges (`q = p` whitens a value into a slot that the `OriginMap`, which records the origin only at the `let`, does not see), and the stack collector explicitly delegates that closure to it (`collector/mod.rs:10-11`).

What remains asymmetric is the tracking of the **container's lifetime**. The **stack collector** (`EscapeCollector`) marks as escaping every value entering an aggregate, with no tracking of the container. The **arena walker** (`FrameWalker`, `hir_passes/memory/escape/arena/frame_escape/walker.rs:18`) is much finer: it builds a graph of edges `held_by_alloc` (`walker.rs:25`) / `held_by_local` via `place_child` (`walker.rs:226`) and `add_alloc_dep` (`walker.rs:252`), and these two tables exist **only** in the arena walker.

As the stack pass runs **before** the arena pass (`escape/mod.rs:195` `promote_stack_allocations`, then `arena/mod.rs:63` `promote_arena_allocations`), an allocation whose container is itself stack-promotable never descends to the stack: at best it lands in the arena. Structural.

The fix was framed and the literal form **refused**: [`../../../ideas/alloc-routing-f2-unify-design.md`](../../../ideas/alloc-routing-f2-unify-design.md) concludes **NO-GO** on "one unified held-by-container fixpoint" — a single escape verdict cannot choose the tier; it discards exactly the information the stack/arena separation needs (§7.1, argument at lines 242-245). The retained alternative is **bounded** (§7.2): generalise `owned_stack` and **keep the two fixpoints separate**, reading `held_by_alloc` read-only without changing its verdict. Nothing is implemented; the pass currently has three stages (stack / `owned_stack` / arena).

Guards to preserve word for word: `is_heap_owned_object` forces the heap (`axle_hir/src/ty/peel.rs:99`); a container of unknown origin ⇒ escaping; `EnumCtor` / `ShareOwned` / `Spawn` always escaping.

## F4 — conservative by design, not a gap

The single classifier `for_each_branch` (`axle_hir/src/expr/project.rs:261` — it visits each branch of `Ternary`, each arm body of `Match` / `MatchType`, and both sides of a `NullCoalesce`) marks **unconditionally** escaping every branch of a value-conditional. It is **not** to be relaxed: the `OriginMap` cannot represent a binding with two origins, so a "half-arena" result would expose a use-after-return. The over-approximation is mandatory — if *one* of the branches or the result escapes, **all** stay on the heap. The present unconditional marking **is** the anti-use-after-return guard; it stays in place on purpose.

---

## Refused

**F5 — do NOT stamp `ArenaBump` on a `NewArray`.** Codegen has **no** array-arena tier: `aggregates/array/repeat.rs:155` hard-errors on `HirAllocStrategy::ArenaBump` (together with `SharedAlloc`), locked by a test. Routing a `NewArray` to the arena on the sema side would produce a miscompile and would violate "sema decides, codegen transcribes". `decide_new_array` (`hir_analyses/memory/alloc_routing/strategy.rs:190`) therefore routes `LibcUnzeroed` / `HugeUnzeroed` — never arena. Closed as long as no array-arena tier exists on the codegen side.

**F9 — do NOT implement.** Escape is explicitly function-local. Downgrading a `shared` on a local view would break the refcount as soon as an alias outside the view exists (double-free / UAF). Classed not recommended.

## Blocked / deferred

**F6.** The stack path only emits an `@llvm.memset`; sema can stamp `StackAlloca` on a non-byte-replicable fill only if the array lowering can fill otherwise. The guard `byte_replicable_fill_byte` (`strategy.rs:65`) is precisely there so that sema and codegen agree. **Hard codegen dependency.**

**F7 — deferred, out of scope.** Builtin retention lives in `axle_hir_facts::ownership::retention::OwnershipFacts`, outside the alloc-routing scope. Weakening a retention fact is a UAF risk; the gain is marginal. Left as it is.

**F8.** The lambda capture is opaque; any value that may be captured must stay on the heap. Requires a real capture analysis.

---

## Guards — present

`is_heap_owned_object` (`axle_hir/src/ty/peel.rs:99`); the `promoter.rs` skip of stdlib handles (via `stdlib_handle_classes`); the `arena/promote.rs` skip of classes with a destructor — now through `ClassFacts::dtor` / the `teardown` table (rationale of the replacement of the former `has_dtor` bit in the same file); skip of `is_async` / `is_native` / `carried_body` (`arena/mod.rs`); `ShareOwned` / `EnumCtor` / `spawn` escaping in the arena escape visitor (`arena/frame_escape/`); the sole fixpoint `seal` (`escape/seal.rs:75`); `byte_replicable_fill_byte` (`hir_analyses/memory/alloc_routing/strategy.rs:65`); the test `arg_to_async_borrowed_param_stays_heap` (`arena/mod.rs:348`). The `ConstructorArgument::retains()` verdict feeds `place_ctor_arg` (`walker.rs:243`): `mark_frame` (`walker.rs:147`) applies only if the constructor parameter is `own`, otherwise the argument is attached to its container.

---

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| F2 bounded alternative: `owned_stack` generalised, two fixpoints kept, `held_by_alloc` read-only | Not started | `hir_passes/memory/escape/owned_stack.rs`, reading `held_by_alloc` (`arena/frame_escape/walker.rs`) | §935 |
| F6 stack path for a non-byte-replicable fill | Not started (codegen dependency) | `hir_analyses/memory/alloc_routing/strategy.rs` (`byte_replicable_fill_byte`) and the array lowering in codegen | §936 |
| F8 arena promotion across lambda bodies | Not started (capture analysis absent) | the arena walker of `hir_passes/memory/escape/arena/` | §937 |
