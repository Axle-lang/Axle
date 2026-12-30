# The interprocedural tier — entry facts and the whole-program fixpoint

**What.** How the relational pass uses facts across a call: the **entry facts**
every caller guarantees, and the **whole-program fixpoint** that verifies a loop
invariant and an entry precondition together.

**Why.** A local solve knows nothing about its callers, and some proofs are
mutually inductive across a call.

**How to read it.** Entry facts and their gates, why a heap sift needs more,
the fixpoint, then what `dijkstra_heap` keeps.

| Question | Section |
|---|---|
| Why does a callee not learn my guard? | [three fail-closed gates](#three-fail-closed-gates) |
| What does a site hand over? | [what a call site binds](#what-a-call-site-binds) |
| Why is a heap access still checked? | [why the local solve cannot close a heap sift](#why-the-local-solve-cannot-close-a-heap-sift), [what remains](#what-remains) |

Paths are under `crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/relational/`
unless they start with `crates/` or `tests/`. Everything runs inside the
`relational` row of the analyses table.

## What, why, how

The local solver of [dataflow.md](dataflow.md) knows nothing about a function's
callers. A parameter `n` is therefore unconstrained at entry, and a guard
`i < n` cannot be composed with `n <= size`, even when every caller establishes
it. This tier closes that gap in two ways:

| Mechanism | Closes | Engine |
|---|---|---|
| **Entry facts** | a fact every caller of a *sealed* function guarantees, assumed at its entry | `fault/interproc_fault/entry.rs` (`entry_facts`), the kernel `intersect` |
| **Whole-program fixpoint** | a loop's proof that needs a callee's exit guarantee, where the callee's proof needs the loop's invariant: both assumed together, verified together | `interproc/whole_program/`, the kernel `assume_verify_loop_invariants` |

## Entry facts

A function's **entry facts** are one `Dbc` over its canonical interface keys
(`interproc/interface.rs`): κ0, each parameter, its physical `Len`, its logical
`ContainerSize`, and the receiver's own fields (`Field` / `FieldLen`), at fixed
positions so a stored summary outlives the `KeyMap` it was computed in.

`interproc_fault::entry_facts` builds the store as the kernel `intersect` of what
each call site proves about the actuals: what *every* caller guarantees.
`fault_lower/guard.rs` then **queries** it: a local guard `i < Param(n)` composes
with any `Param(n) ≤ ContainerSize(Param(r))` the store carries into the
retargetable `i < recv.size()`.

```text
  caller A:  n <= v.size()  ─┐
  caller B:  n <= w.size()  ─┤  intersect  ──▶  entry(f): Param(n) ≤ ContainerSize(Param(r))
  caller C:  n <= x.size()  ─┘                 (only what ALL three prove)

  body of f:  if (i < n) { r.get(i) }    ──▶   i < n  ∘  n ≤ size(r)   ⇒  guard discharged
```

### What a call site binds

**A site binds each canonical key to a caller key, or to a literal** (`whole_program/keys.rs`
`CallSiteRec::caller_key` and `CallSiteRec::literal_for`, read through `SiteRef::operand` in
`whole_program/sites.rs`):

| Canonical key | Bound to | Note |
|---|---|---|
| κ0 | κ0 | shared |
| `Param(i)` | the actual's own key (`ArgKeys::own`), or its value when the actual is an integer literal (`ArgKeys::literal`) | a literal relates to a key as that key relates to κ0: `v − l` is `v + (κ0 − l)` |
| `ContainerSize(Param(i))` | the actual's size key | |
| `Len(Param(i))` | the actual's `Len` key (`ArgKeys::len`) | only a length the caller already tracks (`let a = new T[n]` seeds it); a call site interns no key |
| `Field(f)` / `FieldLen(f)` | the receiver's field keys | |

**A length is an entry fact, never an exit one.** `Unit::entry_basis` adds each array
parameter's `Len` to `Unit::interface_basis` for the granted entry facts only. At entry the
formal names the actual's buffer; at exit it may name another (`a = b` in the body), so a summary
over its length would be instantiated on the caller's actual. The exit summary and the proposals
keep `Unit::interface_basis`.

Guard: `crates/2-sema/axle_sema/tests/pipeline/relational_array_param_len.rs` — a callee reading
`a[7]` elides when every site passes a buffer of at least 8, keeps its guard when one site passes
a shorter or an unknown one or when the callee rebinds `a`, and a literal count equal to the length
bounds `for (i of 0..n) a[i]`.

The store is general on purpose. It carries a relation over canonical interface
keys and nothing else. The sema-side length accessor that the size-effect
recognition produces (`LengthAccessor`: the class, the size field and its bit
width, in `fault/interproc_fault/receiver.rs`) is a separate lookup kept off the
carrier. Weld the emission shape onto the fact, and the tier can express exactly
one relation between exactly two container-shaped parameters. Each new kind of
relation would then cost a new carrier.

### Three fail-closed gates

An entry fact is concluded only when the callee is **sealed**, meaning its call
sites are all known.

1. **Sealed callees.** `SealedCallees` (`interproc/sealed_callees.rs`) answers
   whether a function's call sites are all recorded. The program must be
   first-order: it has a `main`, and no `Indirect` or `TraitMethod` call anywhere,
   a lambda's own function included. Such a call reaches its callee through a
   dispatch the call-site scan does not see.
2. **Every call is recorded.** The program entry and a template body are never
   sealed. Neither is a function reachable as a value, an override, a trait slot
   or an exported C symbol, nor one called by an unrecorded body (a shape the CFG builder refuses, a machine frame,
   a carried generic body). An unrecorded body contributes no call
   site, so "every recorded site proves it" would be true of a strict subset of
   the callers.
3. **Every site proves something.** A call site the harvest never reached
   contributes the empty store, and meeting with it empties the result. A single
   un-analysed caller therefore removes the whole entry fact.

The entry builder also invalidates what a body changes. A parameter the body
reassigns or takes the address of, or a container the body can shrink, has its
whole interface key group forgotten (`keys_the_body_invalidates`, `param_keys`).
The group is forgotten as a unit, so the gate constrains every fact the store
carries, not one relation.

The gate errs towards **not sealing**. A function whose call-site list it cannot
conclude complete receives no entry fact. That costs the elision the fact would
have enabled, and it never removes a guard. Each verdict is filed in the decision
journal under the relational pass name, with the premise that unsealed the
function.

Outside a closed world nothing is proposed, so the fixpoint is the plain
per-function solve. `SolveContext::solve_each_alone` solves each unit once with
nothing assumed, and harvests it before solving the next, so no unit's state is
held alongside another's.

## Why the local solve cannot close a heap sift

The heap `set`-path index checks in `tests/bench/graphs/dijkstra_heap/dijkstra_heap.axle`
are the canonical instance. The cause is not a missing merge pin, but a cycle
across a call:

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

## The whole-program fixpoint

The engine that closes it is **one greatest fixpoint over a candidate set mixing
both kinds**. Each round re-solves every function with all active candidates in
force. Each candidate is checked where it must hold: an entry precondition at
every call site, a loop invariant at the back edge. Under that check, (1)
verifies given `heap_push`'s summary, and (4) verifies given (1).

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

The engine is `interproc/whole_program.rs` (wiring) over seven files:

| File | Responsibility |
|---|---|
| `whole_program/unit.rs` | one function's prepared inputs, its seal state, one solve of it (`Unit::solve`) and the states read off it (`UnitSolution`: `state_entering`, `state_over_back_edges`, `state_over_entry_path`) |
| `whole_program/assumed.rs` | what one round assumes of each unit, built from the active candidates (`Guess::assumptions`) |
| `whole_program/candidate.rs` | a guessed fact and whether a round re-establishes it (`Candidate::holds`) |
| `whole_program/fixpoint.rs` | the greatest-fixpoint driver (`SolveContext::refine`), the single-solve path for units outside it (`SolveContext::solve_each_alone`), and the `Round` a solve produces |
| `whole_program/keys.rs` | the canonical interface key layout a stored summary is written in: `CallSiteRec::caller_key` / `literal_for`, `Unit::interface_basis` / `entry_basis` |
| `whole_program/propose.rs` | the cost filter that proposes the candidates worth trying (`Round::propose`) |
| `whole_program/sites.rs` | the recorded call sites (`CallSites::of`, empty for an unsealed callee), whether every one proves a relation (`CallSites::all_prove`), and the facts every one of them proves (`Round::granted_entry_facts`) |

**A call site is read through one operand type.** `SiteRef::operand` answers a
canonical key with a `SiteOperand`: a caller key, whose relations live in the
caller's solved state, or an integer literal, which wins over a key because it is
the exact value. `SiteOperand::bound_over` then asks the caller's state for the
bound on one operand minus another. Two literals relate by their values alone and
never answer an entry fact.

The kernel `assume_verify_loop_invariants` drives the descent: at most `n + 1`
solves for `n` candidates, since the active set strictly shrinks each round.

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
  past `axle_common::limits::REL_MAX_WP_CANDIDATES` is dropped wholesale, and the
  drop is traced, never silent.

Two invariants keep this sound:

- **A widened state keeps its assumption.** A key-wise widen compares against the
  previous round and drops whatever is absent from it. An injected assumption is
  by construction absent from the previous round, so the widen would discard it.
  `widen_pinned` re-asserts the pinned edges after widening.
- **The candidate set stays affordable.** A loop invariant is proposed only when
  the loop invalidates its bound. An invariant exists to survive an
  invalidation. The cost is confined to programs where the tier fires: a program
  that proposes no candidate is unaffected.

### Tests

`crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/relational/whole_program_tests.rs` pairs fixtures of
one shape: the covered one must close, the uncovered one must **not**. The
uncovered half is the anti-OOB tripwire, since an engine that proved the
invariant there would elide a genuinely out-of-range access.

| Test | Asserts |
|---|---|
| `test_a_single_loop_cycle_verifies_both_kinds_of_fact_together` | at least two verified facts: the loop invariant and the entry precondition |
| `test_a_nested_loop_cycle_still_closes` | the invariant survives being carried across two headers |
| `test_a_counter_that_outruns_the_container_verifies_nothing` | a counter advancing twice per append verifies nothing |
| `test_a_helper_that_never_grows_gives_the_loop_no_support` | without the callee summary the whole cycle collapses |
| `test_a_caller_the_cfg_refuses_leaves_the_entry_precondition_unverified` | an unrecorded caller blocks the entry precondition |
| `test_an_open_world_verifies_nothing` | no candidate is verified outside a closed world |

## What the engine proves on `dijkstra_heap`

- `size <= h.size()` at the entry of `heap_push` **and** `heap_pop`;
- `hsize <= heap.size()` at both of `main`'s loop headers;
- `size <= CS` carried through the sift loop;
- the sift-index bounds.

### What remains

The checks that remain on `dijkstra_heap` fall into three groups.

- **The checks inside `ArrayList`.** They are elidable in principle, but the
  containers are pre-monomorphised into the stdlib bitcode, so they must be
  elided when the stdlib is built. **Unverified:** this was not confirmed against
  the build.
- **`adj[slot]` and `wgt[slot]`.** They need the CSR invariant
  `off[u] + cursor[u] < off[u+1]`, which is outside a difference-bound domain.
- **`dist[node]`.** `node = packed % SHIFT` (`SHIFT = 1048576`) indexes `dist`,
  an `i64[500000]` array. The modulus is wider than the vector, so proving
  `node < 500000` would mean tracking that every `packed` was built as
  `nd * SHIFT + v` with `v < 500000`, through a round trip in the heap. Eliding
  it would be an out-of-bounds access, not an optimisation. It is not soundly
  elidable with this tier.

A change that makes one of these checks disappear without a proof shows up in
the program's trap count. The remaining checks are the guard for the proven ones.

## See also

- [invariants.md](invariants.md) — class invariants and positivity tier
- [dataflow.md](dataflow.md) — the per-function CFG and transfer
- [limits.md](limits.md) — what this tier cannot prove
- [../relational.md](../relational.md) — routing index
- [../conditional-fault-elision.md](../conditional-fault-elision.md) — the consumer of the entry facts

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Whole-program data-invariant facts (the CSR `off` / `cursor` relation) | not built | a new analysis feeding the relational domain, see [limits.md](limits.md) |
| Stdlib container checks elided at stdlib build time | **Unverified** | the stdlib build path, through the same entry facts |
| `dist[node]` where the modulus is wider than the array | Not soundly elidable with this tier: proving it needs the packing invariant through the heap | see the mask bullet in [limits.md](limits.md) |
