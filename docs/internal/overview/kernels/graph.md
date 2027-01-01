# Control-flow graphs and the dominance oracle

**What it is.** The directed-graph mechanism a flow-sensitive analysis runs
over, in `axle_sema_kernel::graph`.

**Why it matters.** A reachability or dominance answer is only as sound as the
edges behind it, so the edges are built once, in one place, and never written
by hand.

**How to use it.** Describe a construct's shape to `StructuredBuilder` and read the finished `BuiltCfg`. The oracles (`DomTree`, `PostDomTree`, `LoopForest`) are asked of that graph.

This is a pure graph algorithm over caller-minted node ids. No Axle type appears, so it stays L0 (R-09, `check_l0_purity.sh`).

```
caller describes a shape                 graph::build::StructuredBuilder
  Shape · LoopPlan · BranchArms ──────▶  mints every node id, threads a Frontier
                                          (Frontier::entry · dead · at · union)
                                                   │
                                                   ▼
                                          BuiltCfg: preds · succ · seeds · widen_at · entry
                                                   │
          ┌────────────────────────────┬───────────┴───────────────┬─────────────────────┐
          ▼                            ▼                           ▼                     ▼
  dataflow solvers             DomTree (idom, dominates)   PostDomTree (always-runs)  LoopForest · DomFrontier
  (solve_forward …)            bounds_redundancy           loop_bounds_hoist          no sema reader
```

| Module | Answers |
|---|---|
| `graph::cfg::CfgGraph` | the predecessor accumulator a builder fills; over a call graph, `reaching` (every node that can reach a seed) and `reaching_through` (the same walk, entering only the nodes a predicate admits) and `roads_to` (that walk again, with each node's next step towards a seed) |
| `graph::structured::StructuredCfg` | loop frames, jump targets, exits — the bookkeeping `if` / `while` / `break` / `continue` / `return` always needs |
| `graph::build::StructuredBuilder` | drives both: a caller describes the *shape* of a construct and never a node number |
| `graph::build::BuiltCfg` | the finished graph handed to the solvers |
| `graph::dominators::DomTree` | who dominates whom |
| `graph::dominance::DomFrontier` | where a fact proven at `b` stops being guaranteed |
| `graph::dominance::PostDomTree` | does `a` always run after `b`? |
| `graph::dominance::LoopForest` | which blocks are *inside* a loop, plus `irreducible_edges` |

## Oracles and walks: what each guarantees

| Engine | Kernel guarantees | Caller must guarantee | Consumers |
|---|---|---|---|
| `BuiltCfg` | every predecessor id in range; a node exists only if control reaches it; every cycle passes a header (`widen_at`); `seeds` records where control enters | nothing: the builder is the only writer | `solve_forward`, `forward_dataflow_widened`; built by `axle_sema_facts::cfg::descent`, the relational bounds graph, `bounds_redundancy`; read by `drop_insertion/reclaim`, `drop_insertion/bindings/parked_locals` (`reaching`) and `final_exit` |
| `CfgGraph::reaching` | every node with a path to a seed, seeds included; an id no node carries reaches nothing; `#[must_use]` | the seed ids are the graph's own node numbers | `suspending/derive.rs` (who parks, who cannot be named), `effects/nofree.rs` (who may free), `machine_lowering/launch/backing.rs` (who may wait inside a segment) |
| `CfgGraph::reaching_through` | as `reaching`, but a node the predicate refuses is left out, and so is whatever reaches a seed only through it; a seed is taken as given; `#[must_use]` | the predicate is a pure function of the node id | `suspending/derive.rs` (the callers that run on their own frame) |
| `CfgGraph::roads_to` | as `reaching_through`, and each node says how it got in: `Entry::Seed`, or `Entry::From(next)`, whose chain ends at a seed; the same answer on every run for seeds given in a fixed order; `#[must_use]` | as `reaching_through`; ordered seeds | `suspending/stack_needs.rs` (who needs a stack, and the callee that costs it one) |
| `DomTree` | Cooper–Harvey–Kennedy idoms; the entry has no idom; an unreachable block is dominated only by itself | predecessor lists built from one graph (`BuiltCfg::dominators`) | `bounds_redundancy::run` |
| `PostDomTree` | dominance on the reversed graph, one virtual exit behind all real ones | the exit list is the function's real exits | `loop_bounds_hoist::unconditional` |
| `DomFrontier` | Cytron-style frontiers, `O(edges + |DF|)` | the tree and the predecessor lists come from the same graph | none in sema or codegen |
| `LoopForest` | natural loop bodies; a retreating edge whose target does not dominate its source is reported, never made a loop | the same as `DomFrontier` | none in sema or codegen |
| `Components` (`axle_sema_kernel::components`, beside `graph`) | for any key, every key linked to it through any chain; a key never linked is a component of its own | every link of the relation is recorded before the answer is read | machine lowering: `departure_hoist`, `flag_classes`, `release_nulling` |

## `CfgGraph::reaching` — who can reach a seed

`CfgGraph` stores predecessors. Read backwards from a seed set, it answers
"whoever can end up calling a seed". The call graph uses it that way.

```text
  calls     k ──► h ──► g ──► f        seed: f, which waits

  reaching({f})  =  { f, g, h, k }      (every caller, transitively)

  reaching_through({f}, admits)  with  admits(g) = false
  =  { f }             h and k reach f only through g: left out too

  roads_to({f}, all)
  =  { f: Seed,  g: From(f),  h: From(g),  k: From(h) }
```

- `reaching` admits every node. The seeds are taken as given.
- `reaching_through` is the same walk with a gate on the callers. It answers
  "which callers, through plain callers only, reach a seed": the gate is what
  stops a caller that is already a machine from being counted as a
  plain waiter.
- `roads_to` keeps the reason: a diagnostic about `k` can name `h`, the call
  that brings the wait to it.

## `BuiltCfg` — three properties, all from one writer

The builder is the only writer and mints every id it stores, so a caller never
hands it a node number and there is no number to be wrong. Two further
properties come from the same source, and both are load-bearing:

- **A node exists only if control reaches it.** Nothing is minted from a dead
  frontier, so "an empty predecessor list is the function entry" is a fact
  rather than a convention.
- **Every cycle passes through a loop header**, so `widen_at()` covering the
  headers covers every cycle — the condition a widening fixpoint's termination
  rests on.

`seeds()` is the third, and it is the one a consumer gets wrong by inference. **Which nodes control enters the graph at** is recorded, not derived from the adjacency.

A body whose first construct is a loop puts the header at the entry, and the latch then gives that header a predecessor. So reading "no predecessors" as "this is the entry" would drop the entry facts exactly at the node a loop invariant is proven at.

`dataflow::arriving_at` is where `seeds()` is applied; see [`dataflow.md`](dataflow.md).

The entry arrival survives a union: a join of `Frontier::entry()` and a node is
seeded too, since control reaches it from outside as well as from that node.

The builder refuses a frontier naming a node it never minted — at
`close_loop_with` (before the loop frame is popped, so a refusal leaves the
frame in place) and at `record_exits` (so `exits()` stays in range), which answers
with a `#[must_use]` `ExitRecording`: a caller whose only answer is to abandon
the graph reads `is_refused` and bails.

Guard: `crates/2-sema/axle_sema_kernel/src/graph/build/tests.rs`, and the walk tests in `crates/2-sema/axle_sema_kernel/src/graph/cfg.rs`.

## Irreducibility is reported, never absorbed

A retreating edge whose target does not dominate its source belongs to no
natural loop: the region it closes has two entries, and treating it as a loop
would let an analysis assume a header every path through the region passes.

`LoopForest::irreducible_edges` hands those edges back, so a caller that needs
soundness can abandon the function instead of reasoning about a loop that is not
one. Axle's own surface has no `goto`, so no irreducible edge can arise from a
lowered body — the escape hatch exists for the graph, not for the language.

## An oracle without a reader stays unwired

`PostDomTree` has one: `loop_bounds_hoist::unconditional` asks whether an
access runs on **every** iteration, and without that answer an `arr[i]` under an
`if` justified a precheck that abandoned a faultless program. `DomTree` has one
too: `bounds_redundancy` orders two accesses by dominance.

`DomFrontier` and `LoopForest` have none, and the reason is a missing *question*
rather than a missing wire:

- **`DomFrontier`** places φ nodes, and Axle leaves SSA construction to LLVM's
  `mem2reg`. Its other reading — "where does a fact proven at `b` stop holding"
  — is `bounds_dom`'s, which holds it syntactically over a *region* of
  expressions, a finer grain than the block. Translating that to a dominance
  frontier would lose precision rather than gain it.
- **`LoopForest`** gives a loop's body and an irreducibility escape hatch. Axle
  is structured: the body is the HIR sub-tree, exact and free.

  The four plausible readers want none of it — `licm` hoists only a top-level
  `let` and settles speculation by non-trappability
  (`load_hoist::contains_trapping_load`) rather than by body membership;
  `loop_invariant_divisor` is a *performance* gate, where a wrong verdict cannot
  make the program wrong; `bounds_redundancy` rejects an affine index variable
  the loop body writes; and `loop_bounds_hoist` asks `PostDomTree`.

Wiring them would be decoration, and a decoration inside a safety engine is
worse than a gap: it offers a guarantee nobody exercises. Both stay in place,
tested, until a reader arrives with their question.

## See also

- [`../kernels.md`](../kernels.md) — the kernels overview
- [`dataflow.md`](dataflow.md) — the fixpoint engines that consume a `BuiltCfg`
- [`domains.md`](domains.md) — the abstract domains a consumer runs on the same graph
- [`pass-scheduler.md`](pass-scheduler.md) — the driver a pass body that builds a graph runs under
- [`../../sema/analyses/value-range/bounds-dom.md`](../../sema/analyses/value-range/bounds-dom.md) — the region-grained dominance `DomFrontier` would coarsen
- `crates/2-sema/axle_sema_kernel/src/graph/` — `build/` (the builder, `BuiltCfg`, `Frontier`), `cfg.rs`, `structured.rs`, `dominators.rs`, `dominance/` (`DomFrontier`, `PostDomTree`, `LoopForest`)

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `DomFrontier` (φ placement, fact-stops-holding frontier) | Built and tested in `crates/2-sema/axle_sema_kernel/src/graph/dominance/frontier.rs`; no reader in `axle_sema` or `axle_codegen`. | A consumer whose question is block-grained; the region-grained reading stays in `bounds_dom`. |
| `LoopForest` (loop bodies, `irreducible_edges`) | Built and tested in `crates/2-sema/axle_sema_kernel/src/graph/dominance/loops.rs`; no reader in `axle_sema` or `axle_codegen`. | An analysis that needs a loop body as a block set rather than as the HIR sub-tree. |
