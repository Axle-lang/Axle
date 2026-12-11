# axle_sema_kernel — L0 semantic construction kernel

The low-level, **language-agnostic** mechanism on which `axle_sema` builds. It
owns the machinery a semantic phase repeats — driving an ordered table of
passes, solving a monotone fixpoint, building a control-flow graph and asking
it about dominance, reasoning in an abstract domain, filing a release exactly
once — while the *policy* (which passes, in which order, what a lattice means,
which HIR shape becomes which key) stays in the consumer. Nothing here names an
Axle type: every engine is parameterised over the caller's own unit, node,
key, lattice and payload types (rule **R-09**).

| | |
|---|---|
| **Layer** | L0 — kernel |
| **Depends on** | `axle_common`, its **mechanism modules** only — the modules that name no language, listed authoritatively as `MECHANISM_MODULES` in [`check_l0_purity.sh`](../../../tools/watchdogs/check_l0_purity.sh) (R-09) |
| **Depended on by** | [`axle_hir`](../../0-base/axle_hir/) (the `Interval` a stamp carries), [`axle_hir_facts`](../axle_hir_facts/), [`axle_sema_base`](../axle_sema_base/), [`axle_sema_lowering`](../axle_sema_lowering/), [`axle_sema_passes`](../axle_sema_passes/), [`axle_sema`](../axle_sema/) (as a dev-dependency only), and the out-of-workspace [`axle_fuzz_kernel`](../../7-dev/axle_fuzz_kernel/README.md) |
| **`unsafe`** | `#![forbid(unsafe_code)]` — none, anywhere |
| **Gates** | `tools/watchdogs/check_l0_purity.sh` (R-09), `tools/watchdogs/check_layers.sh` (the forbidden edges) |
| **Design pages** | [`docs/internal/overview/kernels.md`](../../../docs/internal/overview/kernels.md) and its sub-pages |

The authoritative module map is the `//!` header of [`src/lib.rs`](src/lib.rs);
the design lives under [`docs/internal/overview/kernels/`](../../../docs/internal/overview/kernels/).
This page summarises both and links to them — where it and a design page
disagree, the design page wins.

---

## The membership rule

**Mechanism a static analysis repeats, expressed without naming a language.**
Abstract domains, fixpoint engines, the graphs a flow-sensitive walker runs
over, the scheduler that drives them, the justification an engine reports
beside its answer. What you would reach for to build a linter, a verifier or an
abstract interpreter — never to produce code.

The rule is written here because R-09 alone does not decide membership.
`check_l0_purity.sh` asks "does it name an Axle type", and a great deal that
answers *no* still does not belong: a record-layout solver names none and proves
nothing about a program either — it computes a target's arithmetic, so it lives
with the other target arithmetic in `axle_common::layout`, beside
`strength_reduce` and `target`.

The other half of the pairing is [`axle_hir_facts`](../axle_hir_facts/): this
crate holds mechanism that names no program, that one holds facts derived
*from* a program. Neither holds a pass.

## Layering

```
L2  axle_sema_passes ──┐   policy: the pass tables, the HIR → key mapping,
    axle_hir_facts ────┤           the widening thresholds, the verdicts
L1  axle_hir ──────────┤   data:   re-exports `Interval` / `POS_INF` for its stamps
                       ▼
L0  axle_sema_kernel       mechanism: this crate
                       │
                       ▼
L1  axle_common            mechanism half only — never `limits`, never `abi`
```

`axle_common` is split in two by R-09. Its **mechanism modules** name no
language, so a kernel reads them; its **policy** modules — `limits`, which states
where a field of an *Axle* object lives, and `abi`, which names Axle's runtime
symbols — a kernel reading would be one another language's front end could not
reuse. The authoritative list of the mechanism modules is `MECHANISM_MODULES` in
[`check_l0_purity.sh`](../../../tools/watchdogs/check_l0_purity.sh), the gate
that enforces the split; this page states the rule and does not repeat the list,
so a module added there is readable here at once rather than after a second edit.
So a budget that is Axle policy — the relational analysis's
`axle_common::limits::REL_MAX_HOPS` — is chosen above and handed in; the kernel
only recommends a default (`error::defaults`). The full statement is R-09 in
[`crate-layout.md`](../../../docs/internal/overview/crate-layout.md).

The sibling kernel on the back-end side is
[`axle_codegen_llvm_kernel`](../../3-codegen/axle_codegen_llvm_kernel/README.md). The two
do not depend on each other.

## Module map

| Module | Holds | Main public entry points |
|---|---|---|
| [`pass`](src/pass.rs) | the pass driver and the ordering walk it validates against | `Pipeline`, `PipelineEntry`, `ScheduledPass`, `Changed`, `PassTier`, `check_order` |
| [`dataflow`](src/dataflow/mod.rs) | the fixpoint engines and the lattice interface they are generic over | `Lattice`, `MapLattice`, `Lifted`, `grow_fixpoint`, `propagate`, `solve_forward`, `forward_dataflow_widened`, `WidenedSolve`, `loop_cycle::{settle_loop_cycle, TurnBound, CycleVerdict}`, `refine_greatest_fixpoint`, `assume_verify_loop_invariants` |
| [`graph`](src/graph/mod.rs) | control-flow graphs and the dominance oracle | `StructuredBuilder`, `BuiltCfg`, `CfgGraph`, `StructuredCfg`, `DomTree`, `DomFrontier`, `PostDomTree`, `LoopForest`, `walk_chain` |
| [`interval`](src/interval/mod.rs) | the integer interval domain | `Interval`, `NEG_INF`, `POS_INF` |
| [`relational`](src/relational/mod.rs) | the difference-bound (zone) domain and its transfers | `Dbc`, `DiffKey`, `MaxBound`, `query_diff`, `relax_from`, `Graph`, `KeyIntern`, `SENTINEL_KEY` |
| [`bounds`](src/bounds.rs) | the `0 ≤ index < bound` obligation, discharged from both domains at once, and the same judgment on a concrete index window | `Obligation`, `Stores`, `discharge`, `verdict`, `window_standing`, `Intervals`, `FactStore`, `is_nonneg` |
| [`induction`](src/induction/mod.rs) | the value of an index on each iteration of a loop nest | `Poly`, `Recurrence`, `wrap_exact_limit`, `admit` |
| [`ownership`](src/ownership/mod.rs) | exactly-once release | `Backings`, `BackingId`, `ReleaseLedger`, `Claim`, `ResourceState` |
| [`provenance`](src/provenance.rs) | the justification an engine reports beside its answer | `Why`, `Proven`, `SourceTag` |
| [`claim`](src/claim.rs) | one key, one holder: the first claimant is filed and every later claim learns who was first | `ClaimTable`, `ClaimOutcome` |
| [`scope`](src/scope.rs) | the lexically-scoped shadowing key → value stack | `ScopeStack` |
| [`error`](src/error.rs) | the one refusal type, its message table, the recommended defaults | `KernelError`, `error::msg`, `error::defaults` |

`Lattice`, `MapLattice` and `KernelError` are re-exported at the crate root.

---

## Pass scheduler — `pass`

One driver, `Pipeline<U, S, C, Inv>`, runs an ordered table of passes over a
unit `U`, writing into a sink `S`, gated by a context `C`, invalidating facts of
a caller-defined domain `Inv`. A pass is identified by its `&'static str` label —
the label is the id, so there is no parallel enum to keep in sync.

| Item | Role |
|---|---|
| `Pipeline::try_new` | the **sole** constructor; validates the whole table through `check_order` in every build profile, so a live `Pipeline` is well-ordered by construction. It never re-sorts: order is authored, not inferred |
| `PipelineEntry` | one row: `label`, `tier`, `requires`, `provides`, `forbids`, `gate` (over the context **and the sink so far**), `pass`, `on_ran` |
| `Pipeline::run` / `run_observed` | one pass over the table, with per-pass timing through `axle_common::Profiler`; the observed form takes a `Drive` (sink, gating context, profiler, observer) and hands each entry to its `PassObserver` |
| `Pipeline::order_specs` | the order-relevant face of every row, so a caller driving several tables in sequence can validate the *concatenation* |
| `ScheduledPass` | the pass contract — `invalidates` and `run`, both **required** |
| `Changed` | `Yes` / `No`; leans one way on purpose: a `Yes` that changed nothing costs one recomputation, a `No` that changed something is a miscompile |
| `VerifyPass` / `StampPass` / `RewritePass` / `FnPass` | the four adapters; the adapter constrains the body's signature, so "a check cannot rewrite" is a type fact |
| `always` / `no_hook` | the default gate and the default post-run hook |

**The driver invalidates, not the pass.** A pass declares what it destroys and
reports whether it destroyed anything; the driver applies the caller-supplied
`ApplyInvalidation` after every run that answers `Changed::Yes`. A stale fact
therefore cannot survive a rewrite because someone forgot a call.

**Ordering** (`order::check_order` over `OrderSpec`) is one forward walk with
three edge kinds and two tier rules:

| Edge / rule | Meaning |
|---|---|
| `requires` | positive precondition — this label ran earlier |
| `provides` | labels a wrapper entry re-exports from the sub-schedule it drives, so a dependency can cross a phase boundary |
| `forbids` | negative precondition — this label has **not** run yet, because it erases the shape this pass matches on |
| no `Optimise` before a `Verify` | a verifier reports on the unit as authored, never on what the configuration produced |
| no `Verify` / `Lower` `requires` an `Optimise` | this is what makes an optional pass removable (CONV-037) |

`PassTier` is `Verify` (reads, rewrites nothing), `Lower` (mandatory) or
`Optimise` (removable with no change to any diagnostic or behaviour). A
malformed table is an `OrderError`, converted into `KernelError` — never a
panic. Design: [`pass-scheduler.md`](../../../docs/internal/overview/kernels/pass-scheduler.md).

## Fixpoint engines — `dataflow`

### The lattice interface

| Item | Role |
|---|---|
| `Lattice` | bottom, top, join, order, widening — the algebra a monotone analysis rides |
| `MapLattice<K, V>` | a per-key environment `K → V` with the canonical-⊤ discipline **in the type**: an absent key reads as ⊤ and a ⊤ value is never stored, so structural equality is a sound fixpoint test; iteration is in key order |
| `Lifted<L>` | the ⊥-lift that models reachability: `Unreached` or `Facts(L)` |

### The engines

| Engine | Direction | Shape |
|---|---|---|
| `grow_fixpoint(candidates, admits)` | upward | least fixpoint of a whole-set membership predicate over `u32` ids |
| `propagate(seeds, successors)` | upward | worklist reachability over a sparse edge relation; each node enqueued once |
| `worklist::propagate_bounded` / `propagate_joined` / `grow_worklist` | upward | the same three set-growth shapes with the universe, a label lattice, or the dependency edges handed to the engine, so termination and cost do not rest on the caller's discipline |
| `solve_forward` + `ForwardPlan` + `FixpointSpec` | upward | the general forward solve over a `BuiltCfg`: re-evaluates only what a change reached, under a **proved** budget |
| `arriving_at` | — | the in-state a node is entered with, merged through the solve's own `meet` and the graph's `seeds` |
| `iterate_to_fixpoint` → `Fixpoint` | upward | folds an arbitrary state under a caller step and a hard cap; reports whether it converged |
| `loop_cycle::settle_loop_cycle` (`TurnBound`, `CycleVerdict`) | upward | a loop header's state walked to its fixpoint under a cap argued from the lattice height and the loop size; an unsettled walk is a `#[must_use]` value that hands the entry state back, never a truncated ascent |
| `forward_dataflow_widened` (one `WidenedSolve`) | upward | per-node state over predecessor lists, with delayed widening at loop headers, so an infinite-height lattice terminates by construction |
| `refine_greatest_fixpoint` / `refine_greatest_fixpoint_batch` | downward | refines a candidate set to its largest self-consistent subset |
| `conjunctive::Requirements` | downward | the same largest subset when each verdict is "everything it needs holds": one propagation from the refuted nodes |
| `assume_verify_loop_invariants` → `LoopInvariants` | downward | assume at the header, verify at the back edge, drop what does not survive |
| `loop_jumps::LoopJumps` | — | the frames of the loops a flow walk is inside, the state at each `break` / `continue` of the innermost one, a frame that can be suspended for a loop's test and update, and a jump outside every loop refused as `Recorded::OutsideEveryLoop` |

The downward engines exist for facts that are **mutually inductive with no base
case**: a least fixpoint from "nothing proven" can never bootstrap them. A
survivor is sound because it was verified under the very set returned; a
`survives` predicate that credits more than it can justify is the caller's
soundness burden, not the driver's.

**`Solved` has three outcomes, because they mean three things.** `Converged`
is a fixpoint. `Capped` is a truncated ascent — not an over-approximation of
anything. `NonMonotone` means a transfer moved a state *down* the lattice, a
broken caller invariant. `Solved::trusted` hands the state back for `Converged`
and nothing else, so reading a truncated state as a proof is not expressible.

**`Fixpoint` refuses the same read.** `iterate_to_fixpoint`'s state is private;
`Fixpoint::trusted` hands it back only for a converged run, and `Fixpoint::widened`
returns the cap-widened state under a name that says so — so a truncated ascent
cannot be read as a fixpoint the way a public field behind an ignorable
`converged` flag invites.

### Graph queries beside the engines

| Item | Answers |
|---|---|
| `nodes_on_cycle` | which nodes lie on a directed cycle (about nodes, not edges) |
| `walk_ordered` + `Order` | reachability whose **visit order is the answer** (`Depth` / `Breadth`), for a caller that resolves a conflict by "first one wins" |
| `transitive::accumulate_transitive` | a node's weight including its successors', memoised; cycles and bad ids contribute nothing |
| `meet_all` / `in_state` / `back_edge_targets` / `EdgeKind` | the building blocks the forward solvers share |

Design: [`dataflow.md`](../../../docs/internal/overview/kernels/dataflow.md).

## Graphs — `graph`

| Item | Role |
|---|---|
| `build::StructuredBuilder` | the descent driver: the caller describes a construct's **shape** (`Shape`, `LoopPlan`, `BranchArms`) and never a node number |
| `build::BuiltCfg` | the finished graph; every predecessor is in range because the builder minted every id, a node exists only if control reaches it, and every cycle passes a header (`widen_at`); `seeds` records where control enters |
| `build::Frontier` | the nodes control can be at after a construct; `entry` (reached, empty) and `dead` (unreached) are two facts, not one |
| `cfg::CfgGraph` | the predecessor accumulator; rejects an id no `push` minted (`CfgError`) |
| `structured::StructuredCfg` | loop frames, `break` / `continue` targets, exits; `jump` reports a missing enclosing loop (`JumpError`) rather than dropping the edge |
| `dominators::DomTree` | immediate dominators (Cooper–Harvey–Kennedy), `dominates`, `reachable` |
| `dominance::DomFrontier` | where a fact proven at `b` stops being guaranteed |
| `dominance::PostDomTree` | "does `a` always run after `b`?", rooted at one virtual exit that never surfaces |
| `dominance::LoopForest` / `NaturalLoop` | the *body* of each natural loop; a retreating edge whose target does not dominate its source goes to `irreducible_edges` and into **no** loop |
| `chain::walk_chain` → `Chain` / `ChainEnd` | a bounded single-successor walk that ends at a `Root`, a reported `Cycle`, or the caller's `DepthLimit` |

Design: [`graph.md`](../../../docs/internal/overview/kernels/graph.md).

## Abstract domains — `interval`, `relational`, `bounds`

### `interval`

`Interval` is `Empty` (⊥) or `Range { lo, hi }` over `i128`, wide enough to hold
both `u64::MAX` and `i64::MIN`; `NEG_INF` / `POS_INF` (`i128::MIN` / `i128::MAX`)
are the ∓∞ sentinels. All arithmetic **saturates** to the sentinels rather than
wrapping: an abstract bound that overflows is "unbounded on that side", which is
sound.

| Group | Members |
|---|---|
| construction | `top`, `empty`, `constant`, `range` (normalises a crossed range to ⊥), `nonneg_upto`, `of_kind` / `fit_in` (width and signedness through `IntKind`) |
| lattice | `le`, `join`, `meet`, `widen`, `widen_thresholds`, `narrow` |
| branch refinement | `narrow_lt`, `narrow_le`, `narrow_gt`, `narrow_ge`, `narrow_eq`, `narrow_ne` |
| arithmetic | `add`, `sub`, `neg`, `mul`, `div`, `rem_const`, `rem_by` |
| bitwise | `bitand`, `and_mask`, `bitor`, `bitor_mask`, `bitxor`, `shl_by`, `shl_const`, `shr_by`, `shr`, `ushr_by` |
| queries | `is_nonneg`, `is_positive`, `excludes_zero`, `excludes_neg_one`, `fits_index` |

The bitwise transfers take intervals for the mask and the shift count too; the
constant forms are projections of those, so a bound has one definition whatever
the operand's spelling.

### `relational`

`Dbc = MapLattice<DiffKey, MaxBound>` — a sparse set of constraints `hi − lo ≤ c`
over opaque `u32` keys, the edge `lo →(c) hi`. A weaker bound is higher, so a
merge keeps only what both paths prove. The transitive closure is **never**
maintained; it is computed lazily by a hop-capped Bellman–Ford, each round
reading the previous round's distances so the answer does not depend on how the
caller numbered its keys.

| Group | Members |
|---|---|
| queries | `query_diff` (one pair), `query_diff_bound` → `DiffBound` (`Proven` / `Unproven` / `Infeasible`), `relax_from` + `row_bound` (a whole row), `Graph` + `Row` (the store laid out once for several rows, mirrored by `Graph::tighten`), `StoreRows` (many pairs of one store, each row walked once), `*_traced` forms reporting `BudgetUse` |
| narrow | `tighten`, `tighten_all` |
| forget | `forget_keys`, `eliminate_key` (the exact projection: paths through the key become direct edges first) |
| re-assert | `shifted_edges` (`x := x + c`, unbounded), `shifted_wrapping_edges` (the same for an `IntKind`), `lower_edges` |
| precision | `pin_pairs`, `meet_pinned`, `widen_pinned` — stored copies of transitive bounds, so they survive the sparse domain's syntactic merge |
| scaling | `scale_bound` → `ScaleOutcome`, the one transfer that can refuse |
| interprocedural | `summarize`, `rename`, `tighten_into`, `instantiate_into`, `close_over`, `KeyClosure` (the closure of one solve, skipping a store it left unchanged), `intersect` |
| keys | `KeyIntern` — term → key with `SENTINEL_KEY` (κ0, the constant zero) reserved at 0, a hard cap refused as `None`, first-sight order |

The hop budget is the caller's argument; `error::defaults::DIFF_MAX_HOPS` is the
kernel's recommendation, and lowering it can only prove less.

### `bounds`

An indexed access poses one question — **is `0 ≤ index < bound`?** — stated
once as `Obligation` (over `Index` and `Bound`) and answered by `discharge` (or
`verdict`, which keeps the two halves apart in a `Verdict`) from the interval
**and** relational stores together (`Stores`), over one shared key space. Each
half is the minimum of what the two stores say about `hi − lo`, so a term
bounded above by one and below by the other is bounded here, which neither
domain concludes alone. Because κ0 has the interval `[0, 0]`, a constant bound
needs no separate machinery and a plain non-negativity proof is the ordinary
interval `[0, +∞)`.

- `false` means **unproven**, never violated — the caller keeps its check.
- ⊥ proves nothing, in either store: an empty interval or an infeasible
  difference store is read as unproven, because a ⊥ reached by accident would
  otherwise unguard every access on the term.
- `FactStore` fills the interval half: sources deposit (`meet_in`), the store
  intersects, and `is_nonneg` / `lower_of` / `upper_of` / `nonneg_proof` read
  the answer off the same arithmetic the obligation's lower half runs.

Design: [`domains.md`](../../../docs/internal/overview/kernels/domains.md).

## Induction algebra — `induction`

| Item | Role |
|---|---|
| `Poly` / `Monomial` | sparse integer polynomials over opaque keys — the canonical value of a loop-invariant expression, so two spellings of one value compare equal; capped by `COEFF_BOUND`, `MAX_TERMS`, `MAX_DEGREE` |
| `Recurrence` / `LevelId` | `invariant + Σ stride_l · j_l` with literal strides — an induction, a cursor, or any index built from them by `+`, `−`, a literal factor or shift |
| `wrap_exact_limit` / `admit` / `SpanLevel` / `SpanRefusal` | when one precheck before the nest is exact in wrapping machine arithmetic, and the door a group is admitted through |
| `span_width` | the narrowest width (`SpanWidth`) the span arithmetic stays exact in |

Every operation is checked: an overflow, a degree past the cap or a non-literal
stride answers `None`, read as "no canonical form — keep the guards". Design:
[`induction.md`](../../../docs/internal/overview/kernels/induction.md).

## Exactly-once release — `ownership`

| Item | Role |
|---|---|
| `Backings` / `BackingId` | **identity**: a union–find collapsing every name that reaches one storage (`intern`, `union`, `repoint`, `rebind`, `resolve`, `members`) |
| `ReleaseLedger` | **arity**: at most one release per backing, filed with the plan its allocation determined (`declare`, `originate`, `alias`, `claim`, `withhold`, `withdraw`, `repoint`, `rebind`) |
| `Origin` | `Acquired` or `Held` — how this body came to hold the storage; a release is granted only against an acquisition |
| `Claim` | `Granted` / `Held` / `Withheld` / `Unproven` — four answers, because they mean four things |
| `Displaced` / `Repointed` / `Merge` / `Moved` | what an operation did to the filings already in place |
| `Resource` / `ResourceState` | a handle addressed to the storage, and the three states of a backing (`Claimed`, `Withheld`, `Unaccounted`) |
| `unaccounted` / `unaccounted_acquired` / `unproven` / `withhold_unaccounted` | the floor: storage nobody decided about |
| `Reach` | **pointing into**: which names a value read through a name may reach (`record`, `withdraw`, `sources_of`), and the closure of a set under that relation (`close`, `closure_of`) — one worklist, terminating on cycles |
| `ExitFrames` / `FrameSerial` / `Raise` / `ExitFault` | **where**: the frames a walk is inside and the loops and handlers it is under (`open`, `close`, `register`, `register_in`, `retract`, `enter_loop`, `enter_handler`), and the entries each way out runs (`leaving_body`, `leaving_loop`, `raising`) — in run order, from the one slice that exit leaves; a question the stack cannot answer is refused and changes nothing |
| `close` / `Closed` | the walk's closing answer: consumes the ledger and hands back the two readings of the floor, each backing **named** — `#[must_use]`, because the floor is a property of the walk and a walk that ends without asking reads like one that found nothing |
| `SharingLedger` / `Sharing` / `Arity` / `Source` | **multiplicity**: per family of objects, whether some instance may have several holders (`store`, `require_count`, `forbid`, `unite`, `close`) and so must be counted — `Sole`, `Counted` or `Unrepresentable`; monotone, order-independent, deterministic |

A second filing is **refused** rather than created, and storage released outside
the ledger is withheld from filing whichever order the two facts are discovered
in — so a double free stops being a defect a producer must remember to avoid and
becomes a state the structure cannot hold. `Claim`, `Displaced` and `Repointed`
are `#[must_use]`: a verdict nobody reads is the mechanism switched off. The
consumer keeps *ordering* (LIFO within a scope, before a `return`, at a
`break`); the ledger answers whether and what, never when. Design:
[`ownership.md`](../../../docs/internal/overview/kernels/ownership.md).

## Supporting modules — `provenance`, `claim`, `scope`, `error`

**`provenance`** — `Why` and `Proven<T>`, the reason an answer is what it is:
`Interval` (with its `SourceTag`), `Relational`, `Composed`, or one of three
refusals a bare `false` collapses into one — `Unbounded` (no budget helps),
`HopBudgetExhausted` (a larger budget might), `RefusedVacuous` (the store
contradicts itself). The traced entry points pay for it; the boolean and numeric
paths do not.

**`claim`** — `ClaimTable<K, C>`, the first claimant of each key in first-claim
order. `claim` answers `Granted` to the first claimant, `Reaffirmed` to the
holder asking again and `Contested { holder }` to anyone else, and never
displaces the holder. Keys need only `PartialEq`, because the callers' keys
include types that cannot hash; the scan is linear, which suits the small
per-declaration tables a checker builds.

**`scope`** — `ScopeStack<K, V>`, a non-empty stack of frames with a permanent
root: `push` / `pop` a nested scope, `get` searches inner frames first so an
inner binding shadows an outer one, `remove_all` clears a key across every
frame on invalidation. The consumer wraps it in its own vocabulary (a type
narrowing, a null-ness proof).

**`error`** — `KernelError`, the one refusal every engine returns, so a caller
composing several engines propagates with `?`:

| Variants | Refuses |
|---|---|
| `NodeOutOfRange`, `JumpOutsideLoop`, `LoopFrameMismatch` | a malformed graph: an id nobody minted, a `break` / `continue` with no enclosing loop, unbalanced loop frames |
| `ScheduleMissingRequire`, `ScheduleDuplicateLabel`, `ScheduleForbiddenPredecessor`, `ScheduleOptimiseBeforeVerify`, `ScheduleRequiresOptionalPass` | a malformed pass table (`Pipeline::try_new` / `check_order`) |
| `OutOfDomain`, `ContradictoryState` | a parameter outside the domain a relation holds on, and a constraint state no valuation satisfies |
| `NotConverged`, `NonMonotone` | a fixpoint that exhausted its budget, and a transfer that descended the lattice |

A `KernelError` borrows and allocates nothing, so it crosses a phase boundary
unchanged. Its text lives in `error::msg` (CONV-008). `error::defaults` carries
the recommended numbers — `DIFF_MAX_HOPS`, `WIDEN_DELAY`, `NO_IDOM` — each with
the direction its conservativity runs written beside it.

---

## Contracts

| Contract | What it means |
|---|---|
| **Soundness split** | The kernel owns *termination* (bounded working sets, hard caps, proved budgets) and the *algebra*. The consumer owns *soundness*: monotone transfers, the widening thresholds, the mapping of HIR onto keys and payloads. A non-monotone consumer still terminates; it converges to an order-dependent result — or, under `solve_forward`, is told `NonMonotone` |
| **Refusal is a value** | Every engine that cannot answer returns `KernelError` (CONV-020); nothing panics on a malformed graph, table or store |
| **Unproven is not violated** | A `false`, a `POS_INF` or a `None` from a query means "keep the check". Every conservative default errs towards keeping a guard, never towards removing one |
| **Canonical ⊤** | `MapLattice` never stores ⊤, so `==` is a sound convergence test; `Dbc` inherits it |
| **Determinism** | Key-ordered iteration, first-sight key interning, round-by-round relaxation, rounds in `forward_dataflow_widened`, and an explicit `Order` wherever the visit order is the answer: the same input yields the same answer, and a relaxation or a base forward solve does not depend on how the caller numbered its nodes or keys |
| **Budgets are arguments** | Hop budgets, iteration caps and widening delays are handed in; `error::defaults` recommends, the consumer decides. Exhausting a budget is reported (`HopBudgetExhausted`, `Capped`, `NotConverged`), never read as a fact |
| **Ids come from the kernel** | `StructuredBuilder` mints every node id, `KeyIntern` every key, `Backings::intern` every backing — a caller never supplies the number it could get wrong |
| **Invalidation is structural** | A pass declares what it destroys; the driver applies it. A pass has no hand to forget with |

## Consumers

| Consumer | Rides |
|---|---|
| `axle_sema_passes`'s analysis / check / transform tables | `pass::Pipeline` |
| `returns_owned_string`, `relational::dataflow::nonneg` | `dataflow::grow_fixpoint` |
| `may_throw` | `dataflow::propagate_joined` — taint along inverse call edges |
| `nonneg_params` | `dataflow::iterate_to_fixpoint` |
| the ownership flow, alias and closeable loop walks | `dataflow::loop_cycle::settle_loop_cycle` (a `TurnBound` argued from the lattice height and the loop size; a `#[must_use] CycleVerdict` that refuses as a value) |
| `hir_analyses::range` | `interval` over the `dataflow` solvers |
| `hir_analyses::relational` | `graph` + `relational` + `bounds`; its per-function CFG solve and whole-program greatest fixpoint are policy over exactly these parts |
| `loop_bounds_hoist`, with `axle_hir_facts::loops::canon` building the recurrences | `induction`, and `dominance::PostDomTree` |
| `drop_insertion` | `ownership::ReleaseLedger` |
| the null-ness and bounds scopes of `axle_sema_lowering`'s `hir_builder` | `scope::ScopeStack` |
| the duplicate-target and duplicate-method refusals of `TraitImplLowering` | `claim::ClaimTable` |

The per-engine consumer lists, and why each consumer is shaped the way it is,
are kept on the design pages rather than here.

## Testing

Every module carries its own unit tests in `src` (inline `#[cfg(test)]`
modules, or a sibling `tests.rs`), over toy lattices, toy graphs and toy keys —
so a bug in a convergence loop cannot hide behind a bug in the sema policy that
rides it.

- **Brute-force oracles.** The properties that decide whether a guard may be
  removed are confronted with enumeration rather than examples:
  [`src/interval/soundness_tests.rs`](src/interval/soundness_tests.rs) checks
  every transfer's result contains every concrete result over an endpoint
  ladder including both sentinels, plus the lattice laws, monotonicity and
  widening / narrowing termination; the relational query and the
  interprocedural trio are property-tested against a brute-force shortest-path
  oracle ([`src/relational/tests.rs`](src/relational/tests.rs)); the dominance
  oracle, the natural loops, the frontier and post-dominance are checked against
  path-enumeration definitions; the induction wrap argument is tested
  exhaustively at a small width.
- **Every ordering.** The ownership ledger's guarantees are exercised over every
  permutation of an operation soup
  ([`src/ownership/ledger/tests.rs`](src/ownership/ledger/tests.rs)), because
  the failure it prevents is two producers meeting in an order nobody drew. Each
  such property also asserts it exercised the case it guards, so a green result
  cannot mean "compared nothing".
- **Fuzzing.** [`axle_fuzz_kernel`](../../7-dev/axle_fuzz_kernel/README.md) (nightly,
  outside the workspace) fuzzes `interval` and `relational` for concretisation
  soundness and the lattice laws — precision is deliberately not asserted.

```bash
cargo test -p axle_sema_kernel
```

## Where to read more

| Page | Covers |
|---|---|
| [`overview/kernels.md`](../../../docs/internal/overview/kernels.md) | the L0 kernels, why they exist, the purity boundary |
| [`kernels/pass-scheduler.md`](../../../docs/internal/overview/kernels/pass-scheduler.md) | `Pipeline`, the tiers, the four adapters, the refusals, the observer |
| [`kernels/dataflow.md`](../../../docs/internal/overview/kernels/dataflow.md) | every fixpoint engine, its termination argument and its consumers |
| [`kernels/graph.md`](../../../docs/internal/overview/kernels/graph.md) | `BuiltCfg`'s invariants, irreducibility, which oracles have a reader |
| [`kernels/domains.md`](../../../docs/internal/overview/kernels/domains.md) | `interval`, `relational`, `bounds`, `provenance` |
| [`kernels/induction.md`](../../../docs/internal/overview/kernels/induction.md) | the wrap argument and the span arithmetic |
| [`kernels/ownership.md`](../../../docs/internal/overview/kernels/ownership.md) | the ledger's operations, answers, asymmetries and invariants |
| [`overview/crate-layout.md`](../../../docs/internal/overview/crate-layout.md) | the L0–L4 layers and R-09 |
| [`ARCHITECTURE.md`](../../../ARCHITECTURE.md) | the workspace and where L0 sits in it |
| [`sema/analyses/value-range.md`](../../../docs/internal/sema/analyses/value-range.md) | the range analysis riding `interval` |
| [`sema/analyses/relational.md`](../../../docs/internal/sema/analyses/relational.md) | the relational analysis riding `graph` + `relational` + `bounds` |
| [`memory/ownership/flow-lattice.md`](../../../docs/internal/memory/ownership/flow-lattice.md) | the ownership flow analysis, its loop walks settling through `settle_loop_cycle` |
| [`sema/pipeline/overview.md`](../../../docs/internal/sema/pipeline/overview.md) | the Axle tables that ride `Pipeline` |
