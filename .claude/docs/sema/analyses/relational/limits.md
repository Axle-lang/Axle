# Limits of the local engine and the remaining gap

The relational pass reasons inside one function at a time, plus the
interprocedural summaries of [interprocedural.md](interprocedural.md). Some
accesses stay `Checked`, and some plausible next steps would not help. This
page records why. None of these is open work: each is a missing kind of fact,
not a bug in the engine that could be patched.

## The remaining gap is the upper half, not the composition

An access is safe when `0 ≤ idx < bound` holds. The obligation is stated once,
in [`axle_sema_kernel::bounds`](../../../../../crates/2-sema/axle_sema_kernel/src/bounds.rs),
and discharged from the interval and difference stores **together**, so a half
proven by either store closes. Splitting the verdict by half sorts every
unproven access into one of four cells:

| Upper (`idx < bound`) | Lower (`0 ≤ idx`) | Reading |
|---|---|---|
| ✓ | ✓ | elided |
| ✗ | ✓ | the index has a floor, but nothing relates it to the length |
| ✓ | ✗ | the index is below the length, but has no floor |
| ✗ | ✗ | the state relates the index to nothing |

The two ✗ cells that matter most need different facts:

- The **length-relation** cell needs the engine to derive `idx < len(arr)` from
  a length the domain does not link to the index. Exporting `range`'s
  per-value intervals cannot reach it, because intervals hold constants, not
  relations to a runtime length.
- The **untracked** cell is accesses whose index the domain never models. That
  is a coverage gap in what the CFG records, not a composition failure.

Neither cell is a failure of the kernel's composition, which is what the
kernel module was built to get right.

## Not locally recoverable

Each of these needs a fact the local engine lacks:

- **Masks wider than the array.** `dist[node]` where `node = packed % 2^20`:
  the modulus bounds `node` by `2^20`, which can exceed the array's length, so
  no bound on the mask yields the array's length.
  The access is real: `dijkstra_heap.axle` reads `dist[node]` with
  `node = packed % SHIFT` and `SHIFT = 1048576`, against `dist : i64[500000]`
  (see [interprocedural.md](interprocedural.md)).
- **Prefix-sum monotonicity.** The CSR `adj[slot]` needs
  `off[u] + cursor[u] < off[u+1]`, a fact about the contents of `off` and
  `cursor`, not about their lengths.
  The CSR sites are in `dijkstra_heap.axle`: `adj[slot]` and `wgt[slot]` with
  `slot = off[u] + cursor[u]`, the invariant `off[u] + cursor[u] < off[u+1]`
  that the interprocedural tier does not state (see
  [interprocedural.md](interprocedural.md)).
- **Intrusive list slots.** The slot ids of an intrusive recency list (the
  `lru_cache` benchmark) are indices stored inside the structure.
  **Unverified:** the exact access sites in that benchmark were not
  enumerated.

Each needs a whole-program **data**-invariant facility: a fact about an
array's *contents*, not its length. The local engine does not carry one.

## `loop_bounds_hoist` is gated by the call, not by the receiver type

`loop_bounds_hoist` replaces a counted loop's per-iteration guard with one
preheader precheck. Its scan refuses a loop that contains a call to user code:
`runs_user_code` in
[`loops/loop_bounds_hoist/scan.rs`](../../../../../crates/2-sema/axle_sema/src/hir_analyses/loops/loop_bounds_hoist/scan.rs)
returns `true` for a `Function` target. A call is exempt when the function it
names — a free function, a method resolved to its body (class dispatch is
static), or every implementer of a trait slot — is a **stable callee**: its write
summary (`HirFunction::writes_when_called`) is not `Anything`, so it frees
nothing, re-points no array, stores through no pointer and stores only scalars,
and it either always returns and raises nothing, or carries a write-free,
`no_free` purity stamp (a pinned native, which has no termination entry)
([`../effects.md`](../effects.md), *Stable callees of a hoisted loop*).

In the dijkstra relax loop, that call is `heap_push`. `heap_push` may
reallocate its `Vec` argument, so every array reachable through an alias is a
candidate for reallocation. The hoisted length would then be stale, and the
callee is not stable.

Two facts follow:

- **Widening the receiver gate does not help.** `HirType::is_array` is
  not what blocks the hoist. The lowering-time length stamp is derived from
  the same receiver type (`len_source_of`), so it cannot recover a length the
  type has lost. `HirLenSource` is the codegen-facing stamp, and it is read
  by both the per-access guard and the hoisted precheck. It does not reach the
  call gate.
- **The call gate is not the only blocker.** Every checked access left in the
  loop is indexed by a non-induction variable. The hoist cannot cover those
  whatever the call gate says.

Lifting the gate needs an alias oracle: a proof that `heap_push` does not
reallocate the array the loop reads.

## An alias oracle does not pay for its risk here

Three coarse vetoes refuse the hoist and LICM when a call might affect the
caller's state. Loosening each one moves little, for different reasons.

| Veto | What it refuses | Why loosening it does not move much |
|---|---|---|
| `invariance::body_writes_memory` in [`licm/invariance.rs`](../../../../../crates/2-sema/axle_sema/src/hir_passes/loops/licm/invariance.rs) | loops whose body may write memory | LICM's load arm is constrained by `is_hoistable_load`, which excludes `Index` and `Deref` because they can trap. The veto is not the binding constraint. |
| `loop_bounds_hoist::scan::runs_user_code` | loops containing a call to user code that is not a stable callee | the non-induction indices remain, as above |
| `call_effects::caches::preserves_caller_locals` in [`effects/call_effects/caches.rs`](../../../../../crates/2-sema/axle_sema/src/hir_analyses/effects/call_effects/caches.rs) | calls after which caller-held caches are dropped | a perfect oracle would change the `-O0` output of a small fraction of modules |

An oracle may still pay for optimisations that do not exist yet, such as
`noalias` on borrowed parameters. That is a different bet: the optimisation
and the oracle would both have to be built before either could be evaluated.

## Allocation relationships the HIR does not carry

`HirAllocStrategy` decides how **one** allocation is made. One relationship
between allocations is stamped: `HirNewArray::supersedes`, which records
the `malloc` / copy / `free` idiom that `realloc_idiom` folds into a single
`realloc`. The stamp is skipped by serialisation and by the stdlib build,
because it names node ids from the body it was recognised in.

Two other relationships are not stamped:

- **A buffer superseding another across a scope.** `realloc_idiom` recognises
  only the single statement sequence. A wider stamp would be an enabler with
  no consumer: no pass takes the reuse or arena decision it would feed.
- **A loop that allocates the same shape each iteration.** Few in-loop
  allocations have a loop-invariant size. The one that does is a `StackAlloc`,
  already an entry-block slot that costs nothing. For the rest, the affordable
  half is already handled:
  - `escape::arena::promote` turns a non-escaping in-loop allocation into an
    `ArenaAlloc`;
  - `loop_arena_scope` stamps `arena_per_iteration`, so codegen brackets the
    body with an inline mark and rewind (the rewind calls `axle_arena_reset_to_mark`
    only off the common path). That is a bump and a
    pointer reset, not a `malloc`.

Hoisting the residue is not a LICM change. `drop_insertion` runs in
`run_blocking_checks()`, before the post-check transforms, so the
per-iteration `free` is already inside the body. Moving the allocation without
sinking its `free` frees the buffer on iteration 1 and reuses it on iteration 2.
The hoist would have to be a paired rewrite, shaped like `realloc_idiom`.

## Limits

The remaining accesses fall into the two ✗ cells of the table above. Closing
them is not a composition problem in the kernel. It is a matter of which
facts the local engine carries:

- a whole-program **data**-invariant facility, for the `dist[node]` and CSR
  accesses;
- an **alias oracle**, for the call gate on the dijkstra relax loop.

## See also

- [dataflow.md](dataflow.md) — the local per-function solver
- [interprocedural.md](interprocedural.md) — the whole-program fixpoint
- [domain.md](domain.md) — the kernel that enforces composition
- [../relational.md](../relational.md) — routing index

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Whole-program data-invariant facts (contents of arrays) | not built | a new sema analysis feeding the `relational` domain, read by the `relational` row |
| Alias oracle for calls that may reallocate an alias | not built | behind the three vetoes in `crates/2-sema/axle_sema/src/hir_passes/loops/licm/invariance.rs`, `crates/2-sema/axle_sema/src/hir_analyses/loops/loop_bounds_hoist/scan.rs` and `crates/2-sema/axle_sema/src/hir_analyses/effects/call_effects.rs` |
| `!invariant.load` on user-declared immutable fields | not built; only the RTTI class id carries it today | `crates/3-codegen/axle_codegen/src/hir_codegen/optimization/metadata/invariant_md.rs`, fed by a sema stamp |
| `noalias` on borrowed parameters | not built | the parameter attributes in `.claude/docs/codegen/optimization/attrs-param.md` |
| Buffer supersession across a scope | not built; no consumer | `crates/2-sema/axle_sema/src/hir_passes/idioms/realloc_idiom` |
| Paired rewrite that hoists an in-loop allocation with its `free` | not built | a `realloc_idiom`-shaped rewrite beside `crates/2-sema/axle_sema/src/hir_passes/idioms/realloc_idiom` |

## Uncabled / Unwired

| Page says | Code does | Kind | Evidence |
|---|---|---|---|
| The stable-callee rule is cited as *Stable callees of a hoisted loop* in `../effects.md` | `effects.md` has no such section, only an index row; the section is in `effects/stable-callees.md` (`typing/bounds-analysis.md` repeats the stale citation) | stale | `.claude/docs/sema/analyses/effects/stable-callees.md`, heading "Stable callees of a hoisted loop" |

