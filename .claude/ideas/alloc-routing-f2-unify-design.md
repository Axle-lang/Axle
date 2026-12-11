# Phase-3 F2 — Architecture: unify the stack + arena escape passes into one held-by-container fixpoint

> **Status**: @architect design (design-only, no code). Follow-up to the
> optimisations ledger item *"Escape: merge the two walkers … high soundness risk"*.
> **Goal (as posed)**: broaden **stack** promotion to allocations nested inside
> a stack-promotable aggregate, by merging the currently-separate stack and
> arena escape fixpoints into one *held-by-container* fixpoint.
> **Risk class**: a wrong merge is a **use-after-free**, not a missed
> optimisation.
> **Verdict (short)**: **NO-GO** on the literal "one unified fixpoint" — it
> conflates two tiers with different codegen + destructor semantics, inverts the
> stack pass's deliberately-conservative aggregate handling, and reintroduces the
> loop-aliasing / double-free hazards `owned_stack`'s atomic gate exists to
> prevent. A **bounded GO alternative** (generalise `owned_stack`, keep the two
> fixpoints separate) captures most of the gain safely. See §7.

> Last review: 2026-11-29

---

## 1. What exists today — three promotion stages, not two

The escape subsystem (`hir_passes/memory/escape/`) runs **three** stages in
`promote_stack_allocations`, in order:

1. **Stack** — `collector::collect_escaped_block` (read) + `promoter::StackPromoter`
   (rewrite). A coarse *escape set*: a `HeapAlloc` is escaped if it appears in a
   frame-escape position (§2, S1–S11). Everything **not** escaped → `StackAlloc`.
   Reassignment-laundering closed by a small `seal` fixpoint over local slots.
   **No container-edge fixpoint** — an aggregate child (`StructInit` field,
   `EnumCtor` payload, array element) is treated as escaping *unconditionally*
   (S5).

2. **`owned_stack::promote_owned_children_to_stack`** — a **narrow** child
   promoter that runs between stack and arena. Only the **single-write owned-heap
   LEAF children** of an **inlined-ctor** container the stack pass already made
   `StackAlloc` are promoted to `StackAlloc`, with an **atomic all-or-nothing
   gate** (every owned field written exactly once with a `HeapAlloc` of a
   dtor-less leaf class) and a dtor-elision record
   (stamped on the binding as `HirLocal::frame_reclaims_owned_graph`). **No fixpoint** — the container being
   `StackAlloc` is itself the escape proof.

3. **Arena** — `arena::escape::FrameWalker` / `collect_frame_escape` (read) +
   `arena::promote::ArenaPromoter` (rewrite). Over the allocs the stack pass left
   as `HeapAlloc`, a **container-edge fixpoint**
   (`held_by_alloc` + `held_by_local`, propagated by
   `axle_sema_kernel::dataflow::propagate`) classifies frame-escape vs
   scope-only-escape. Scope-only → `ArenaAlloc`. Refuses stdlib handle classes and
   classes whose destructor cannot be named; a class with a destructor is promoted with a finalizer registered at the allocation site; force-heaps `is_heap_owned_object` field stores, `EnumCtor`
   payloads inside a value position, `ShareOwned`, `Spawn`.

The `held-by-container` machinery the goal names **already exists — in the arena
pass only** (stage 3). "Unify" means: give the **stack** pass those container
edges so a child reachable *only through a stack-promoted container* is itself
promoted to `StackAlloc`, generalising stage 2 beyond the single-write-leaf
slice.

---

## 2. Every escape-fact source today (the byte-for-byte preservation checklist)

A unified fixpoint must reproduce **each** of these exactly. Dropping any one is
a UAF. `S* = collector/{mod,walk,reassign}.rs` (stack), `A* = arena/frame_escape/collect.rs` (arena).

### Stack pass (`collector::EscapeCollector`)
- **S1** block tail of the *function body* → `mark_if_heap`
- **S2** `Return(Some)`, `Throw`, `SuperCall` args, `TryResources` init → `mark_if_heap`
- **S3** every branch of a conditional value form (`as_control_flow` /
  `for_each_branch`: ternary / if / match arm / `??`) → `mark_if_heap`
- **S4** `Call` args where `retains_arg_async(target,i)` **or**
  `moves_into_container(target,i)`; any `Function`-typed arg always → `mark_if_heap`
- **S5** `StructInit` fields, `EnumCtor` payload, `ArrayInit` / `TupleInit` /
  `HeapArrayInit` elements, `ArrayConcat` segments, `ArrayRepeat` value →
  `mark_if_heap` **unconditionally** (no container edge — the stack pass is
  strictly more conservative than the arena pass here)
- **S6** `Assign` / `Compound` to a **non-`Local`/`Param`** target
  (`Field`/`Index`/`Deref`) → `mark_if_heap`
- **S7** `Assign` / `Compound` to a `Local` → `record_local_reassign` →
  `seal` fixpoint (with alias chains)
- **S8** `ShareOwned` inner; `Spawn` inner **and** each direct-call arg → `mark_if_heap`
- **S9** `peel_escape_receiver`: a non-scalar field/index **read** peels to the
  container and escapes it (the `job.dayState` UAF guard)
- **S10** `local_origins` (`VariableDecl` init origin) + `escaped_locals` +
  `seal` reassign fixpoint
- **S11** `Closure` node escape (heap env) + per-capture `refcount_on_capture`
- **S12** `mark_retained_ctor_args` on every `HeapAlloc` / `StackAlloc` /
  `SharedAlloc` / `ArenaAlloc` node: an argument the constructor retains
  (`ctor_retains_arg(class, i)` — an `own` ctor param) or a `Function`-typed
  argument → `mark_if_heap`. A `borrow` read-through ctor arg is left unmarked,
  so it stays stack-promotable. This is the stack twin of **A6** — the two
  agree on the `own` half and diverge on the `borrow` half, where the arena
  pass records a container edge instead of leaving the arg alone
- **S13** `record_local_reassign` → `EscapeCollector::outlives_iteration`: a
  write **inside a loop** to a `Param`, or to a `Local` declared outside the
  innermost enclosing loop, → `mark_if_heap` on the RHS. One entry-block
  alloca is reused by every iteration, so a value published to the next
  iteration cannot be stack-resident. Scoped to `Local` / `Param` targets
  (`HirLValue::Field` / `Index` / `Deref` return `false` — those are already
  escaped wholesale by S6)

### Arena pass (`FrameWalker`) — the parts with container edges
- **A1–A2** mirror S1–S2 via `mark_frame`, but S1 refined by `is_fn_body_tail`
  (only the *function-body* tail auto-escapes; a nested block tail is peeled
  through `collect_alloc_ids`'s `Block` arm)
- **A3** conditional branches → `mark_frame` (parity with S3 — **always**, no edge)
- **A4** `Call` args where `retains_arg_async` **or** `moves_into_container` →
  `mark_frame` (`arena/frame_escape/collect.rs` reads the same pair S4 does — full parity,
  nothing to reconcile here)
- **A5** aggregate children (`StructInit` / `EnumCtor` / `ArrayInit` /
  `TupleInit` / `HeapArrayInit` / `ArrayRepeat`) → `place_child`: **tie to
  `alloc_stack.last()` container (an EDGE)** if one is being built, else
  `mark_frame`. **This is THE divergence from S5.**
- **A6** `place_ctor_arg`: `ctor_retains_arg(class,i)` (an `own` ctor param) →
  `mark_frame`; a `borrow`/inline arg → edge to the container
- **A7** `handle_assign` field/index store: local-receiver-with-known-origin **and
  not** `is_heap_owned_object(value.ty)` → `add_local_dep` (EDGE);
  `is_heap_owned_object` → `mark_frame` (force heap); unknown-origin receiver →
  `mark_frame`
- **A8** `ShareOwned`, `Spawn`, `RefcountInc`/`Dec` → `mark_frame` (always)
- **A9** the `propagate` fixpoint over `held_by_alloc` + `held_by_local` (via a
  reverse `origin → locals` index)

**The single structural difference** between the two passes is **S5 / S6 / S12
vs A5 / A6 / A7**: the arena pass has container edges for aggregate children,
field/index stores through a known-origin local receiver, and constructor
`borrow` args; the stack pass escapes the first two wholesale and leaves the
third untracked. Everything else is parity — same `for_each_branch`, same
`retains_arg_async` **and** `moves_into_container` pair, same
`ctor_retains_arg` on the `own` half, same `peel_escape_receiver`, same
reassign seal. So "unify" = "port A5/A6/A7's edges into the stack pass".

---

## 3. The three named must-preserve behaviours — and where a naive merge breaks each

### 3.1 `is_heap_owned_object` (A7 force-heap)
A `HeapOwned<class>` value stored into a container field is **force-escaped**
(`mark_frame`), never tied to the container: the container's synthesised
destructor reclaims that field with `libc::free`, and neither a stack alloca nor
an arena bump can be individually freed. Today the *sound* subset (single-write
owned leaf of an inlined stack container, no child dtor) is captured **upstream**
by `owned_stack`, which also **elides the container dtor** so the leaf is never
double-freed. The arena pass's `is_heap_owned_object → mark_frame` is the
fallback for **everything else**.

**Break**: a unified stack fixpoint that tied a `HeapOwned<class>` field-child to
its stack container via the general A7 edge — *without* `owned_stack`'s atomic
gate + dtor-elision — would leave the container dtor in place. Result:
`libc::free` on a stack pointer (frame corruption) **or** a double-free (stack
child freed at frame pop *and* by the dtor). The merge must keep
`is_heap_owned_object → force-escape` for every child **not** covered by the
`owned_stack` atomic gate.

### 3.2 Unknown-origin container args (A7 `_ => mark_frame`)
A field/index store whose receiver is **not** a local with a known alloc origin
(a `Param` alias, an untracked rebind, a `Deref`) → `mark_frame`. The pass cannot
prove the receiver is frame-local, so the child must stay heap.

**Break**: a unified fixpoint that tied such a child to an *unprovable* container
would promote an allocation still reachable through the caller — a
use-after-return. The merge must keep the conservative `mark_frame` on every
non-`Local`-with-origin receiver.

### 3.3 `EnumCtor` / `ShareOwned` / `Spawn` always-escape
- `EnumCtor` payload: stored by pointer, freed by the enum's `DropEnumPayload`
  teardown (`libc::free`), never by a frame/arena reset. The **stack** pass
  (S5) escapes it **unconditionally** — the correct choice for the stack tier.
- `ShareOwned`: `Shared::wrap(own x)` frees the operand buffer in
  `alloc::transitions::emit_share_owned`; a stack/arena operand there is a
  frame-corrupting `free`.
- `Spawn`: crosses the thread boundary; the thunk reads the value after the
  spawning frame returns.

**Break**: any of these tied to a container edge (as the *arena* pass does for
`EnumCtor` via `place_child`) would let a stack promotion put a pointer where
`DropEnumPayload` / the worker thread / the `wrap` free later touches freed
storage. The merge — being *toward the stack tier* — must keep S5/S8's
**unconditional** `mark_frame` for these three, i.e. adopt the **stack** pass's
stricter rule, never the arena pass's `place_child` edge.

### 3.4 The fourth hazard the goal does not name: **loop-iteration aliasing**
This is the reason the merge is fundamentally harder than "add edges". A
`StackAlloc` is an `alloca` hoisted to the function entry block and **reused
every loop iteration**; an `ArenaAlloc` gets a **fresh bump per iteration**. So a
child tied to a stack container inside a loop, promoted to stack, makes **every
iteration's container point at one reused slot** — the exact aliasing the escape
collector already guards against for `moves_into_container` (S4) and
`owned_stack` guards with its single-write gate.

Loop-freshness reasoning is **not** absent from the tree:
`EscapeCollector::outlives_iteration` (S13) is exactly that rule, and it keeps a
`new T()` heap-resident when a loop writes it into a slot declared outside the
loop. What it does **not** cover is this hazard's shape: it answers only for `Local` /
`Param` targets and returns `false` for `Field` / `Index` / `Deref`, because a
store through those is escaped wholesale by S6 and never needs a loop question
today. The moment the merge gives such a store a container edge instead of S6's
blanket escape, that `false` becomes a promotion — so a held-by-container
*stack* fixpoint must **extend `outlives_iteration` to the container-edge
case**, not invent the reasoning from nothing. Without that extension the merge
miscompiles any `for … { c.field = new T() }`.

---

## 4. Cross-check against the DO-NOT-TOUCH refusals (F4 / F5 / F9)

The unified fixpoint must not accidentally re-propose a refused shape
(`optimisations.md` §8 "Explicitement refusés", which carries F5 and F9; F4 is
**not** filed there — see the F4 row's note below).

| Refusal | Why it must not recur | Guard in this design |
|---|---|---|
| **F4** branch-partial arena = use-after-return | The `as_control_flow`/`for_each_branch` rule marks **all** branches all-or-nothing (test `conditional_branches_both_stay_heap_all_or_nothing`). | The merge keeps S3/A3 unchanged (always `mark_frame` every branch); it adds edges **only** for the unconditional-aggregate arms (A5/A6/A7), never for conditional branches. T4 below catches a regression. |
| **F5** `NewArray` arena tier outside the confined scalar case (ledger §8) | Only a confined, scalar, never-grown `new T[n]` declared outside any loop and sized outside the stack-slot range goes to the arena (`HirNewArray::lives_in_arena`); the rest keeps libc. Codegen lowers that case and still hard-errors on a grow over an arena block (`NEW_ARRAY_ARENA_CANNOT_GROW`) and on `ArrayRepeat` with `ArenaBump`. | `NewArray` is **not** an alloc origin in `collect_alloc_ids` (`arena/frame_escape/walker.rs`) / `OriginMap::resolve` — it stays in the enumerated no-decision arm. The merge must **not** add it as a promotable node. |
| **F9** `SharedAlloc` → owned = UAF | An out-of-view alias breaks the refcount. | `StackPromoter` rewrites **only `HeapAlloc`**; `SharedAlloc` is force-escaped by A8/S8 and never rewritten. The merge keeps "promote `HeapAlloc` only" — a `SharedAlloc` never becomes `StackAlloc`. |

None of F4/F5/F9 is re-opened by the *bounded* alternative (§7) either, because
it touches only the `owned_stack` child slice (dtor-less leaf DAGs), never
conditionals, dynamic arrays, or shared allocations.

**F4 is filed two ways and they disagree.** This design treats branch-partial
arena promotion as refused-by-design (a use-after-return), locked by
`conditional_branches_both_stay_heap_all_or_nothing`. The ledger's `perf.md`
§6.1 instead lists, among its three open cases, *"Conditional branches. Each `if` / `match` branch frame-escapes"* as **open work**. One of the two is
wrong. Settle which before any work touches the conditional arms: if the ledger
row is right, the all-or-nothing rule is an over-approximation with a sound
refinement to find; if this table is right, the ledger row must go. The bounded
alternative (§7.2) needs neither answer — it never touches a conditional.

---

## 5. Why the literal "one fixpoint" is architecturally wrong (not just risky)

1. **Two tiers, two codegens, two destructor models.** `StackAlloc` →
   `alloca` + `StackDtor` (direct `__dtor(ptr)`, no free) + SROA-able;
   `ArenaAlloc` → an inlined bump of `@axle_arena_cursor`
   (`alloc/arena_alloc.rs`, dropping to `axle_arena_alloc_slow` only on a full
   chunk) bracketed by the inlined mark / `ARENA_RESET_TO_MARK` scope rewind
   (`alloc/arena_inline.rs`). A class with a destructor registers it at the allocation site (`axle_arena_push_finalizer`); one whose destructor cannot be named stays heap. Both tiers lower
   to plain IR rather than an opaque FFI call, but the arena bump writes into
   thread-local chunk storage LLVM cannot see through, so it is
   un-SROA-able — which is the whole reason a child prefers the stack tier.
   A single "held-by-container" verdict cannot pick the tier —
   the tier depends on *whether the child has a destructor*, *whether the
   container's dtor was elided*, and *whether it sits in a loop*. Merging the
   escape verdict discards exactly the information the tier split needs.

2. **The stack pass is conservative *by design* on aggregates (S5).** The arena
   pass's edges (A5) are sound for the arena tier because an arena bump is
   per-iteration-fresh and freed en masse. Porting those edges to the stack tier
   is **not** a refactor — it changes the answer for the harder tier and
   reintroduces §3.4.

3. **`owned_stack` already is the sound intersection.** It captures precisely the
   provably-safe slice of "nested alloc inside a stack aggregate → stack":
   single-write, owned, leaf (no dtor), inlined container, with dtor-elision
   bookkeeping. A general fixpoint would have to re-derive that gate and then
   *extend* it with liveness/loop reasoning — a much larger, higher-risk pass for
   a structural-elegance gain the ledger already rates *"risque de soundness
   élevé"*.

4. **Loss of the exhaustive-match tripwires.** Each pass carries an enumerated
   (non-`_`) `HirExprKind` match so a new variant breaks the build and forces a
   safe/unsafe decision (the documented guard against "recurrence of the
   use-after-return blind spot"). One merged walker means one place to get the
   fusion wrong for *both* tiers at once, and the two enumerations can no longer
   cross-check each other.

---

## 6. Adversarial test matrix (what a wrong merge must fail)

Every row is a sample that **passes today** and must keep passing byte-for-byte;
a wrong merge flips exactly the named alloc kind and is caught by the IR/runtime
check.

| # | Shape | Today | A wrong merge does | Guard |
|---|---|---|---|---|
| **T1** nested owned graph | `let g = new Graph(new Node(new Leaf()))`, all `borrow` ctor args, **no dtors anywhere**, `g` non-escaping | `Graph`/`Node`/`Leaf` → the arena/stack tier per the current stages; `owned_stack` promotes single-write owned leaves | promotes the whole DAG to stack — **acceptable only if** every child is dtor-less + single-write | IR: alloc kinds of all three; a sibling where `Leaf` has a `drop()` must stay heap (dtor class never stack-via-edge). Runtime exit 0, no double-free |
| **T2** container-move | `let l = new ArrayList<string>(); for … { l.add(new Box()) }` | `new Box()` arg → `HeapAlloc` (`moves_into_container` → `mark_frame`, S4) | ties the element to the list → every element **aliases one slot** (loop) / double-free | IR: the `add`-arg alloc stays `HeapAlloc`. Runtime: elements are distinct, no double-free |
| **T3** spawn-escape | `spawn(worker(new Job(new State())))` | `Job` **and** nested `State` → `HeapAlloc` (Spawn `mark_frame` + fixpoint edge) | stack-promotes `State` → worker reads freed stack after spawning frame returns → UAF | IR: both stay `HeapAlloc` |
| **T4** branch-partial | `let x = cond ? new A(new Inner()) : new B()`, `x` non-escaping | both branches → heap all-or-nothing (F4 rule) | promotes one branch child but not the other, or promotes into a conditionally-dead branch → use-after-return | IR: both branch allocs same kind, never split (mirrors `conditional_branches_both_stay_heap_all_or_nothing`) |
| **T5** is_heap_owned_object store | `obj.field = new Owned()` where `obj` is a stack container whose dtor frees `field` | `new Owned()` → force-escaped `HeapAlloc` (A7), unless the `owned_stack` gate + dtor-elision covers it | ties to container without eliding the dtor → double-free (stack child + dtor free) | IR: the child stays `HeapAlloc` unless the container's binding carries `frame_reclaims_owned_graph`. Runtime no double-free |
| **T6** unknown-origin receiver | `param.field = new T()` / `arr[i] = new T()` (receiver origin unknown) | `new T()` → `mark_frame` (A7 `_`) | promotes a caller-reachable alloc → UAF | IR: stays `HeapAlloc` |

These six correspond one-to-one to the existing arena unit tests
(`arena/mod.rs`: `returned_alloc_stays_heap`, `own_ctor_arg_child_stays_heap`,
`spawned_alloc_stays_heap`, `conditional_branches_both_stay_heap_all_or_nothing`,
`arg_to_async_borrowed_param_stays_heap`) plus the `owned_stack` gate tests
(`test_multi_write_owned_field_blocks_promotion`,
`test_non_leaf_child_blocks_promotion`,
`test_heap_container_children_stay_heap`). A merge PR that reddens any of these,
or the compile-and-run corpus (double-free shows as exit `None`/SIGSEGV), is a
regression — the full corpus + `cargo test -p axle_cli --test integration` are
the acceptance gate.

---

## 7. Recommendation

### 7.1 NO-GO — the literal "one unified held-by-container fixpoint"
The stack and arena passes answer different tier questions, and the stack pass's
conservative aggregate handling (S5) is correct *for its tier*. Merging inverts
that, discards the tier-selection information, reopens the loop-aliasing +
double-free hazards, and loses the paired exhaustive-match tripwires — all for a
structural-elegance gain the ledger already flags as high soundness risk. Do
**not** port A5/A6/A7's edges into the stack escape set as a blanket merge.

### 7.2 Bounded GO — generalise `owned_stack`, keep the two fixpoints separate
If any broadening is wanted, take the *safe slice* incrementally, reusing (not
merging) the arena machinery:

- Keep the stack (stage 1) and arena (stage 3) fixpoints **exactly as they are**.
- Extend `owned_stack` (stage 2) from "single-write owned **LEAF** children" to
  "single-write owned children forming a **DAG of dtor-less leaves** (depth > 1)"
  of an inlined `StackAlloc` container. Enumerate the child closure by *reading*
  the arena `FrameWalker`'s `held_by_alloc` graph **read-only** — do not merge
  its escape verdict.
- Keep the **atomic all-or-nothing gate** (every owned field on every level
  written exactly once with a `HeapAlloc` of a dtor-less class) and the
  **dtor-elision** record, extended to the whole promoted sub-graph.
- Add the **loop-freshness guard** the general case needs: refuse promotion when
  any store in the child closure sits inside a loop (`while`/`for*`), so no
  reused alloca aliases across iterations. (`owned_stack`'s current single-write
  gate already implies this for the leaf case; make it explicit for the DAG.)
  The rule to mirror is `EscapeCollector::outlives_iteration` (S13) — the same
  loop-depth bookkeeping (`decl_loop_depth`, "declared outside the innermost
  enclosing loop"), applied to the child closure's stores rather than to
  `Local` / `Param` targets.
- Preserve §3.1–3.3 verbatim: `is_heap_owned_object` outside the gate →
  force-escape; unknown-origin receiver → force-escape; `EnumCtor` / `ShareOwned`
  / `Spawn` → unconditional escape (the stack rule).

This captures the bulk of the "arena → stack generalised" gain (nested owned
graphs become SROA-able stack values instead of opaque arena bumps) with a
change bounded to one file, one gate, and one new loop guard — each independently
testable against T1/T5, and provably unable to touch F4/F5/F9.

### Delta d'arborescence (bounded GO only)
```
~ crates/2-sema/axle_sema/src/hir_passes/memory/escape/owned_stack.rs  (DAG child closure + loop guard + gate)
~ crates/2-sema/axle_sema/src/hir_passes/memory/escape/owned_graph.rs  (the atomic gate the stack and arena twins share: the DAG clause belongs here)
~ crates/2-sema/axle_sema/src/hir_passes/memory/escape/owned_util.rs   (dtor-less-leaf DAG helper, if split)
  crates/2-sema/axle_sema/src/hir_passes/memory/escape/arena/frame_escape/collect.rs (READ-ONLY reuse of held_by_alloc; no verdict change)
  crates/3-codegen/axle_codegen/…/alloc/*                       (UNCHANGED — dispatches on kind)
+ tests/samples/compile_pass/memory/nested_owned_graph_stack.axle   (T1)
+ tests/samples/compile_pass/memory/nested_owned_graph_dtor_heap.axle (T1 sibling — dtor child stays heap)
~ crates/2-sema/axle_sema/src/hir_passes/memory/escape/{owned_stack,arena/mod}.rs (unit tests for the DAG gate)
~ docs/internal/memory/ownership/escape-analysis.md              (document the widened owned_stack slice, CONV-035)
```

## 8. See also
- `docs/internal/memory/ownership/escape-analysis.md` — the three-stage pipeline (§2b is the `owned_stack` step)
- `crates/2-sema/axle_sema/src/hir_passes/memory/escape/owned_stack.rs` — the sound intersection today
- `crates/2-sema/axle_sema/src/hir_passes/memory/escape/arena/frame_escape/collect.rs` — the container-edge fixpoint (`held_by_alloc`/`held_by_local`/`propagate`)
- `crates/2-sema/axle_sema_facts/src/ownership/retention/kept.rs` — `retains_arg_async` / `moves_into_container` / `ctor_retains_arg`
- `.claude/roadmap/optimisations.md` §7 "Blocked on a missing prerequisite", row *"Escape: merge the two walkers"* — the refusal this design answers
- `.claude/roadmap/perf.md` §6.1 "Arena tier: widen the owned-graph promotion (Phase 3)" — the live ledger entry for the broadening
- `.claude/audit/perf/sema-hir/PERF_HIR_ALLOC_ROUTING_2026-07-10.md` — the dated snapshot that cites this NO-GO
