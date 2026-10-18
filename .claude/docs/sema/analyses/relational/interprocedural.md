# The interprocedural tier — entry facts and the whole-program fixpoint

## What, why, how

The local solver of [dataflow.md](dataflow.md) knows nothing about a function's
callers. A parameter `n` is therefore unconstrained at entry, and a guard
`i < n` cannot be composed with `n <= size`, even when every caller establishes
it. This tier closes that gap in two ways:

1. **Entry facts.** For a function whose call sites are all known, the facts
   every caller guarantees are computed once and assumed at its entry.
2. **The whole-program fixpoint.** When a loop's proof needs a callee's exit
   guarantee and the callee's proof needs the loop's invariant, the two are
   assumed together and verified together.

## Entry facts

A function's **entry facts** are one `Dbc` over its canonical interface keys
(`crates/2-sema/axle_sema/src/hir_analyses/bounds/relational/interproc/interface.rs`): κ0, each parameter, its physical `Len`, its logical
`ContainerSize`, at fixed positions so a stored summary outlives the `KeyMap` it
was computed in. `interproc_fault::entry_facts` builds it as the kernel
`intersect` of what each call site proves about the actuals. The result is what
*every* caller guarantees. `fault_lower/guard.rs` then **queries** it: a local
guard `i < Param(n)` composes with any `Param(n) ≤ ContainerSize(Param(r))` the
store carries into the retargetable `i < recv.size()`. The query lives in
`crates/2-sema/axle_sema/src/hir_analyses/bounds/relational/fault/fault_lower/guard.rs`.

```text
  caller A:  n <= v.size()  ─┐
  caller B:  n <= w.size()  ─┤  intersect  ──▶  entry(f): Param(n) ≤ ContainerSize(Param(r))
  caller C:  n <= x.size()  ─┘                 (only what ALL three prove)

  body of f:  if (i < n) { r.get(i) }    ──▶   i < n  ∘  n ≤ size(r)   ⇒  guard discharged
```

The store is general on purpose. It carries a relation over canonical interface
keys and nothing else. The sema-side length accessor that the size-effect
recognition produces (`LengthAccessor`: the class, the size field and its bit
width) is a separate lookup kept off the carrier. Weld the emission shape onto
the fact, and the tier can express exactly one relation between exactly two
container-shaped parameters. Each new kind of relation would then cost a new
carrier.

### Three fail-closed gates

An entry fact is concluded only when the callee is **sealed**, meaning its call
sites are all known.

1. **Sealed callees.** `SealedCallees` answers whether a function's call sites
   are all recorded. The program must be first-order: no `Indirect` or
   `TraitMethod` call anywhere, **including in a lambda body**. Lambda bodies
   live outside the function table, so a walk over functions alone would call a
   program first-order while a dynamic call sits in a lambda. Such a call
   reaches its callee through a dispatch the call-site scan does not see.
2. **Every call is recorded.** A function reachable as a value, a trait slot, or
   an exported symbol is not sealed. Neither is a function called by an
   unrecorded body (a shape the builder refuses, an async frame, a carried
   generic body) or by a lambda. An unrecorded body contributes no call site, so
   "every recorded site proves it" would be true of a strict subset of the
   callers.
3. **Every site proves something.** A call site the harvest never reached
   contributes ⊤, which empties the meet. A single un-analysed caller therefore
   removes the whole entry fact.

The gate also invalidates what a body changes. A parameter the body reassigns or
takes the address of, or a container the body can shrink, has its whole
interface key group forgotten (`keys_the_body_invalidates`, `param_keys`). The
group is forgotten as a unit, so the gate constrains every fact the store
carries, not one relation.

The gate errs towards **not sealing**. A function whose call-site list it cannot
conclude complete receives no entry fact. That costs the elision the fact would
have enabled, and it never removes a guard.

Outside a closed world nothing is proposed, so the fixpoint is the plain
per-function solve. `whole_program::solve_each_alone` solves each unit once with
nothing assumed, and harvests it before solving the next, so no unit's state is
held alongside another's.

## The dijkstra wall

The heap `set`-path index checks in `dijkstra_heap` do not elide. The cause is
not a missing merge pin:

1. `main`'s outer loop maintains `hsize ≤ heap.size()`. The base case holds
   (both are 0 before the loop). The body pops (`hsize = hsize - 1`) and pushes
   through a call that forgets the container size. The back edge therefore
   arrives proving nothing, and the header meet drops the fact.
2. Re-establishing the invariant at the back edge needs `heap_push` to prove
   `size < h.size()` **at exit**.
3. `heap_push` proves that only under its **entry precondition**
   `size ≤ h.size()`. The `else` branch appends, giving `CS' = CS + 1`. So
   `size < CS'` holds iff `size ≤ CS`, which is the entry precondition itself.
   Without it, `size` may exceed the container size by more than one append
   closes.
4. That entry precondition holds at the call before the loop and, at the call in
   the loop, **only under (1)**.

The cycle spans two *kinds* of fact: a loop invariant and an entry precondition.
Closing it needs both assumed at once.

A per-function co-inductive pass cannot close it. It enumerates loop invariants
only. It proposes the right candidate at `main`'s header and correctly fails to
verify it, because the callee summary the candidate depends on is not in its
candidate set. Nor does a partial version help. A summary tier without entry
preconditions proves nothing here, by (3). An entry-precondition tier without the
loop invariant never gets the in-loop site to discharge.

### The whole-program fixpoint

The engine that closes it is **one greatest fixpoint over a candidate set mixing
both kinds**. Each round re-solves every function with all active candidates in
force. Each candidate is checked where it must hold: an entry precondition at
every call site, a loop invariant at the back edge. Under that check, (1) verifies
given `heap_push`'s summary, and (4) verifies given (1).

```text
  round:  candidates C = { entry(heap_push): size ≤ h.size(),
                           header(main):      hsize ≤ heap.size() }

     seed every entry with its preconditions, every header with its invariants
                                  │
     solve each function ─────────┤
                                  ▼
     derive exit summaries over the canonical interface keys
                                  │
     solve again, instantiating those summaries at the call sites
                                  │
     drop every candidate that fails at the place it must hold  ──▶  repeat
                                  │                                  until stable
                                  ▼
                 surviving candidates are verified together
```

The engine is `crates/2-sema/axle_sema/src/hir_analyses/bounds/relational/interproc/whole_program.rs`. A round seeds each function's entry
with its active preconditions and its headers with its active loop invariants,
solves, derives each function's exit summary over the canonical interface keys,
solves again with those summaries instantiated at the call sites, and checks
every candidate where it must hold. The kernel `assume_verify_loop_invariants`
drives the descent.

Three details are load-bearing:

- **A loop invariant is assumed on its back edges only.** `flow::meet_at` hands
  the meet each incoming state paired with the predecessor it came from. The
  entry path stays an independent reading, so the base case cannot restate
  itself. A *nested* loop's base case can still use the enclosing loop's
  invariant, which it must.
- **Proposal is demand-driven.** The `(index, bound)` pairs a body consults are
  proposed, scoped to the loop containing the access. Asking instead what some
  caller already nearly proves cannot work. In a genuine cycle, nothing proves
  the relation until the callee's summary lets the caller's invariant close, so
  the candidate would never be offered.
- **Proposal is a cost filter, never a soundness one.** Every proposal is
  verified in full by the fixpoint. A bound the loop never invalidates is not
  proposed, because the ordinary solve already carries it. The interface-derived
  candidates come from the entry candidates actually proposed. A proposal set
  past `REL_MAX_WP_CANDIDATES` is dropped wholesale, and the drop is traced, never
  silent.

### Tests

`crates/2-sema/axle_sema/src/tests/relational_whole_program.rs` covers the
cycle. A single-loop cycle and a nested-loop cycle each verify both kinds of
fact together. Two tripwires verify **nothing**:

- a counter that advances twice per append, which outruns the container;
- a helper that never grows, which gives the loop no support.

Both tripwires are meant to go red if the inductive step is skipped.

> **Unverified:** the red-on-skip property was not run; the test names and
> their intent are what was checked.

## What the engine proves

`dijkstra_heap` closes on the intended chain:

- `size <= h.size()` at the entry of `heap_push` **and** `heap_pop`;
- `hsize <= heap.size()` at both of `main`'s loop headers;
- `size <= CS` carried through the sift loop;
- the sift-index bounds.

Two invariants keep this sound:

- **A widened state keeps its assumption.** A key-wise widen compares against the
  previous round and drops whatever is absent from it. An injected assumption is
  by construction absent from the previous round, so the widen would discard it.
  `widen_pinned` re-asserts the pinned edges after widening.
- **The candidate set stays affordable.** A loop invariant is proposed only when
  the loop invalidates its bound. An invariant exists to survive an
  invalidation. The interface-derived invariants come from the entry candidates
  proposed, not from every expressible interface pair.

The cost is proportional to the gain and confined to programs where the tier
fires. A program that proposes no candidate is unaffected.

### What remains

The checks that remain on `dijkstra_heap` fall into three groups.

- **The checks inside `ArrayList`.** They are elidable in principle, but the
  containers are pre-monomorphised into the stdlib bitcode, so they must be
  elided when the stdlib is built. **Unverified:** this was not confirmed against
  the build.
- **`adj[slot]` and `wgt[slot]`.** They need the CSR invariant
  `off[u] + cursor[u] < off[u+1]`, which is outside a difference-bound domain.
- **`dist[node]`.** `node = packed % SHIFT` (`SHIFT = 1048576`) indexes `dist`,
  an `i64[500000]` array (`N = 500000`) in
  `tests/bench/graphs/dijkstra_heap/dijkstra_heap.axle`. The modulus is wider
  than the vector, so proving `node < N` would mean tracking that every `packed` was built as
  `nd * 2^20 + v` with `v < N`, through a round trip in the heap. Eliding it
  would be an out-of-bounds access, not an optimisation. It is not soundly
  elidable with this tier.

A change that makes a check disappear without a proof is visible in the panic
count for the program. The remaining checks are the guard for the proven ones.

## See also

- [invariants.md](invariants.md) — class invariants and positivity tier
- [dataflow.md](dataflow.md) — the per-function CFG and transfer
- [limits.md](limits.md) — what this tier cannot prove
- [../relational.md](../relational.md) — routing index

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Whole-program data-invariant facts (the CSR `off` / `cursor` relation) | not built | a new analysis feeding the relational domain, see [limits.md](limits.md) |
| Stdlib container checks elided at stdlib build time | **Unverified** | the stdlib build path, through the same entry facts |
| `dist[node]` where the modulus is wider than the array | Not soundly elidable with this tier: proving it needs the packing invariant through the heap | see the mask bullet in [limits.md](limits.md) |

