# The interprocedural tier — entry facts and the whole-program fixpoint

A function's **entry facts** are one `Dbc` over its canonical interface keys
(`interface.rs`: κ0, each parameter, its physical `Len`, its logical
`ContainerSize`, at fixed positions so a stored summary outlives the `KeyMap` it
was computed in). `interproc_fault::entry_facts` builds it as the kernel
`intersect` of what each call site proves about the actuals — what *every* caller
guarantees. `fault_lower/guard.rs` then **queries** it: a local guard
`i < Param(n)` composes with any `Param(n) ≤ ContainerSize(Param(r))` the store
carries into the retargetable `i < recv.size()`.

The store is general on purpose: it carries a relation over canonical interface
keys and nothing else. The codegen metadata for reading a length is a separate
type lookup (the `LengthAccessor` the size-effect recognition produces),
deliberately kept off the carrier — weld the emission shape onto the fact and the
tier can express exactly one relation between exactly two container-shaped
parameters, so every new kind of relation costs a new carrier.

Three fail-closed gates: the callee is **sealed** (`SealedCallees`) — the program
is first-order (a `main`, and no `Indirect` / `TraitMethod` call anywhere,
**including in a lambda body** — lambda bodies live outside `functions`, so the
function walk alone would read a program first-order while a dynamic call sits in
a lambda, and such a call reaches a callee through a vtable while escaping the
call-site scan), and every call that can reach the function is one the scan
records: the function is not
reachable as a value, an override, a trait slot or an exported symbol, and no
unrecorded body (a control-flow shape the builder refuses, an async frame, a
carried generic body) or lambda calls it, since an unrecorded body contributes no
call site and "every recorded site proves it" would then be true of a strict
subset of its callers; **every** site must establish a relation, since a site the
harvest never reached contributes ⊤ and empties the meet; and a parameter the
body reassigns or address-takes, or a container it can **shrink**, has its whole
interface key group `forget_keys`-ed — a projection, so the gate constrains every
fact the store carries rather than one relation. The gate errs towards **not
sealing**: a function whose call-site list it cannot conclude complete receives no
entry fact, which costs the elision that fact would have enabled and never removes
a guard.

Outside a closed world nothing is proposed, so the fixpoint is the plain
per-function solve, and a function's states are read by that function's harvest
alone: `whole_program::solve_each_alone` harvests each unit as soon as it is
solved and drops its states, rather than holding every unit's at once — the
container tier is solved the same way. One unit that does not converge still
leaves every unit unconverged, as a failed scouting round does.

## The dijkstra wall

The heap `set`-path index throws in `dijkstra_heap` do not elide. The reason is
exact, and it is *not* a missing merge pin:

1. `main`'s outer loop maintains `hsize ≤ heap.size()`. Its base case holds
   (both are 0 before the loop), but the body pops (`hsize = hsize - 1`) and
   pushes through a call that forgets the container size, so the back edge
   arrives proving nothing and the header meet drops it.
2. Re-establishing it at the back edge needs `heap_push` to prove
   `size < h.size()` **at exit**.
3. `heap_push` proves that only under its **entry precondition**
   `size ≤ h.size()`. The `else` branch is entered under `size ≥ CS` and appends,
   giving `CS' = CS + 1`; so `size < CS'` holds iff `size ≤ CS` — the entry
   precondition itself. Without it `size` may be arbitrarily larger than the size
   and one append does not catch up.
4. That entry precondition holds at the pre-loop call site and, at the in-loop
   one, **only under (1)**.

So the cycle spans two *kinds* of fact — a loop invariant and an entry
precondition — and closing it needs both assumed at once. A per-function
co-inductive pass cannot: it enumerates loop invariants only, proposes the right
candidate at `main`'s header, and correctly fails to verify it, because the
callee summary it depends on is not in its candidate set. Nor does any partial
version help: by (3) a summary tier without entry preconditions proves nothing
here, and an entry-precondition tier without the loop invariant never gets the
in-loop site to discharge.

The engine that closes it is **one greatest fixpoint over a candidate set mixing
both kinds**, where a round re-solves every function with all active candidates
in force and each candidate is checked where it must hold — an entry
precondition at every call site, a loop invariant at the back edge. Under that,
both survive: (1) verifies given `heap_push`'s summary, and (4) verifies given
(1).

That engine is **`whole_program.rs`**, and it ships. A round seeds each
function's entry with its active preconditions and its headers with its active
loop invariants, solves, derives each function's exit summary over the canonical
interface keys, solves again with those summaries instantiated at the call sites,
and checks every candidate where it must hold. The kernel
[`assume_verify_loop_invariants`] drives the descent.

Three details are load-bearing, each paid for:

- **A loop invariant is assumed on its back edges only** (`flow::meet_at`, which
  the kernel's forward solver enables by handing the meet each incoming state
  paired with the predecessor it came from). The entry path stays an independent
  reading, so the base case cannot restate itself — and a *nested* loop's base
  case can still use the enclosing loop's invariant, which it must.
- **Proposal is demand-driven**: the `(index, bound)` pairs a body actually
  consults, scoped to the loop containing the access. Asking instead what some
  caller already nearly proves cannot work — in a genuine cycle *nothing* proves
  the relation until the callee's summary lets the caller's invariant close, so
  the candidate would never be offered.
- **Proposal is a cost filter, never a soundness one.** It runs off a single
  plain solve, and a proposal past
  [`REL_MAX_WP_CANDIDATES`](../../../../../crates/0-base/axle_common/src/limits.rs) is
  dropped wholesale (traced, never silent), so a program that gains nothing pays
  almost nothing.

Guarded by `crates/2-sema/axle_sema/src/tests/relational_whole_program.rs`: a single-loop cycle and a
nested-loop cycle each verify both kinds of fact together, and two tripwires —
a counter advancing twice per append, and a helper that never grows — verify
**nothing**. Both tripwires redden if the inductive step is skipped.

## What the engine proved

`dijkstra_heap` closes on exactly the intended chain: `size <= h.size()` at the
entry of `heap_push` **and** `heap_pop`, `hsize <= heap.size()` at both of
`main`'s loop headers, `size <= CS` carried through the sift loop, and the sift
index bounds — 12 facts verified in 5 rounds, from 76 candidates. Its
`__axle_throw` count falls from 12 to 7 while `axle_panic_oob` stays at **14**:
moving the latter would mean eliding a check the engine has no proof for, so the
pair of numbers is the guard, not the first alone.

Two things had to hold for that, and each was a real defect:

- **A widened state must keep its assumption.** `MapLattice::widen` drops keys
  absent from the previous round, which silently discarded the injected
  co-inductive assumption — the whole tier verified nothing on `dijkstra_heap`
  until the header's assumed edges were re-asserted after widening.
- **The candidate set must be small enough to be affordable.** A loop invariant
  is proposed only when the loop *invalidates* its bound (an invariant exists to
  survive an invalidation; a bound the loop never touches is already carried),
  and the interface-derived invariants are derived from the entry candidates
  actually proposed rather than from every expressible interface pair.

The cost is proportional to the gain and confined to programs where the tier
fires: the relational phase pays for the candidates actually proposed, on top of
the passes every program runs, while a program proposing no candidate is
unaffected.

### What remains

What remains on `dijkstra_heap` is the 14 `axle_panic_oob`, and not all of it is
reachable. The six inside `ArrayList` itself are elidable in principle but must
be elided **when the stdlib is built** — the containers are pre-monomorphised
into `stdlib.bc`. `adj[slot]` / `wgt[slot]` need the CSR invariant
`off[u] + cursor[u] < off[u+1]`, which is outside a difference-bound domain. And
`dist[node]` where `node = packed % 1048576` indexes `dist : i64[500000]` is
**not soundly elidable at all**: the mask is wider than the array, so proving
`node < 500000` would mean tracking that every `packed` was built as
`nd * 2^20 + v` with `v < N`, through a round trip in the heap. Eliding there
would be an out-of-bounds access, not an optimisation.

## See also

- [invariants.md](invariants.md) — class invariants and positivity tier
- [dataflow.md](dataflow.md) — the per-function CFG and transfer
- [limits.md](limits.md) — measured limits and what this tier cannot prove
- [../relational.md](../relational.md) — routing index
