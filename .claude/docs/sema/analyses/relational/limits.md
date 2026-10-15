# Measured limits and the remaining gap

A sweep of the 110-module `-O0` corpus settles each of these. They are recorded
here rather than in the open-work ledger because none of them is work: they are
the reasons three plausible next steps are not.

## The remaining gap is the upper half, not the composition

The obligation `0 ≤ idx < bound` is stated once, in
[`axle_sema_kernel::bounds`](../../../../../crates/2-sema/axle_sema_kernel/src/bounds.rs),
and discharged from the interval and difference stores **together**, so a half
proven by either closes. With that in place the failures could be counted by
half. Of the 861 obligations the pass poses across the corpus:

| upper | lower | count | reading |
|---|---|---|---|
| ✓ | ✓ | 224 | elided |
| ✗ | ✓ | 56 | index has a floor, no relation to the length |
| ✓ | ✗ | **3** | index below the length, no floor |
| ✗ | ✗ | 578 | the state relates the index to nothing |

Three. Feeding the solver richer *per-value* facts — exporting `range`'s
intervals into its interval store, say — can only ever address that column. The
56 want a **length relation** the local engine cannot derive, and the 578 are
accesses whose index the domain does not track at all. Neither is a composition
failure, which is what the kernel module was built to rule out.

## Not locally recoverable

- `dist[node]` / `off[node]` where `node = packed % 2^20`: the mask is *wider*
  than the array `N`, so no mask bound helps.
- The CSR `adj[k]`: needs prefix-sum monotonicity `off[i] ≤ M`.
- The lru intrusive-list slot ids.

Each needs a whole-program **data**-invariant facility — a fact about an array's
*contents* — which the local engine deliberately lacks.

## `loop_bounds_hoist` is gated by the call, not by the receiver type

Widening `ty::classify::is_array` does not help. The theory it would
rest on — that the receiver has lost its `Array` marker by the time the pass
runs, so real arrays are never recorded as candidates — is false in both
directions. Measured over 706 accesses reaching `note_index`: **not one** access exists
where a lowering-time stamp knows a length the type has lost, and 94 exist where
the stamp is the *stricter* of the two. The type still says `Array` at that
point in the pipeline.

What blocks dijkstra's CSR relax loop is `is_field_barrier` — `heap_push` in the body
means any array could be reallocated through an alias — and every `Checked`
access left in that loop is indexed by a *non-induction* variable, which the
hoist is structurally unable to cover whatever the receiver gate says. Lifting
it needs an alias oracle, not a wider gate.

[`HirLenSource`](../lowering-stamps.md) exists for a different reason: codegen must
not derive a length source from `receiver.ty` (CONV-001). It cannot widen this
gate, and was measured before being wired for anything else.

## An alias oracle does not pay for its risk here

The three coarse call vetoes were instrumented and swept:

| Site | Refusals blamed on the call gate | Actual ceiling |
|---|---|---|
| `invariance::body_writes_memory` | 583 loops | **0 statements** |
| `loop_bounds_hoist::scan::runs_user_code` | 8 loops | 8 |
| `call_effects::preserves_caller_locals` | 2264 calls (65%) | **−8 IR lines / 110 modules** |

The two large numbers are traps. LICM's load/pure-call arm admits **one**
statement across the whole corpus and all six `tests/programs`, veto or no veto —
what constrains it is the candidate surface (`is_hoistable_load` excludes
`Index` and `Deref` as trapping), not the veto. And answering
`preserves_caller_locals` as a perfect oracle would moves 13 of 110 modules by
−0.02% of IR at `-O0`, where that fact is worth the most.

An oracle may still be needed for optimisations not yet built (`!invariant.load`
on immutable fields, `noalias` on disjoint `borrow<T>` params). That is a
different bet: the optimisation and the oracle would both have to be built
before either could be measured.

## Allocation relationships the HIR does not carry

`HirAllocStrategy` decides how *one* allocation is made; one relationship
between allocations is stamped (`HirMallocArray::supersedes` — the malloc / copy
/ free idiom folding to `realloc`). The others are not, and each has a reason
it stays that way:

- **A buffer superseding another across a scope**, rather than within the single
  statement sequence `realloc_idiom` recognises. An enabler with no consumer: no
  pass takes the reuse / arena decision the stamp would feed.
- **A loop that allocates the same shape each iteration.** Swept over the corpus
  and all six `tests/programs`, exactly **one** in-loop allocation has a
  loop-invariant size — and it is a `StackAlloc`, already an entry-block alloca
  that costs nothing. The other three are `SharedAlloc`s whose size varies. The
  affordable half is also already covered elsewhere — `escape::arena::promote` turns a non-escaping
  in-loop allocation into an `ArenaAlloc` and `loop_arena_scope` stamps
  `arena_per_iteration`, so codegen brackets the body with `axle_arena_mark` /
  `reset_to_mark`: a bump and a pointer reset, not a malloc. Hoisting the
  residue is also not a LICM change, because `drop_insertion` runs in
  `run_blocking_checks()` — **before** the post-check transforms — so the
  per-iteration free is already in the body. Moving the allocation without
  sinking its free frees the buffer on iteration 1 and reuses it on iteration 2.
  It would have to be a paired rewrite, `realloc_idiom`-shaped.

## Limits

The remaining work (56 length-relation failures + 578 index-tracking gaps) is not
a composition failure of the kernel — it is the range of problems the local
dataflow engine structurally cannot answer. Whole-program data-invariant reasoning
would be required to prove any of the `dist[node]` accesses, and an alias oracle
would only move the needle on dijkstra's CSR loop (which is out-of-bounds by
design, not by analysis limitation).

## See also

- [dataflow.md](dataflow.md) — the local per-function solver
- [interprocedural.md](interprocedural.md) — the whole-program fixpoint
- [domain.md](domain.md) — the kernel that enforces composition
- [../relational.md](../relational.md) — routing index
