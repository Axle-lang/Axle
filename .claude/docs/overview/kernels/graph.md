# Control-flow graphs and the dominance oracle

**What it is.** The directed-graph mechanism a flow-sensitive analysis runs
over, in `axle_sema_kernel::graph`.

**Why it matters.** A reachability or dominance answer is only as sound as the
edges behind it, so the edges are built once, in one place, and never written
by hand.

**How to use it.** Describe a construct's shape to `StructuredBuilder` and read
the finished `BuiltCfg`; the oracles (`DomTree`, `PostDomTree`, `LoopForest`)
are asked of that graph. Pure graph algorithm over caller-minted node ids: no Axle
type appears, so it stays L0 (R-09, `check_l0_purity.sh`).

| Module | Answers |
|---|---|
| `graph::cfg::CfgGraph` | the predecessor accumulator a builder fills |
| `graph::structured::StructuredCfg` | loop frames, jump targets, exits — the bookkeeping `if` / `while` / `break` / `continue` / `return` always needs |
| `graph::build::StructuredBuilder` | drives both: a caller describes the *shape* of a construct and never a node number |
| `graph::build::BuiltCfg` | the finished graph handed to the solvers |
| `graph::dominators::DomTree` | who dominates whom |
| `graph::dominance::DomFrontier` | where a fact proven at `b` stops being guaranteed |
| `graph::dominance::PostDomTree` | does `a` always run after `b`? |
| `graph::dominance::LoopForest` | which blocks are *inside* a loop, plus `irreducible_edges` |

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

`seeds()` is the third, and it is the one a consumer gets wrong by inference:
**which nodes control enters the graph at** is recorded, not derived from the
adjacency. A body whose first construct is a loop puts the header at the entry,
and the latch then gives that header a predecessor — so reading "no
predecessors" as "this is the entry" would drop the entry facts exactly at the
node a loop invariant is proven at. `dataflow::arriving_at` is where `seeds()`
is applied; see [`dataflow.md`](dataflow.md).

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
`if` justified a precheck that abandoned a faultless program.

`DomFrontier` and `LoopForest` have none, and the reason is a missing *question*
rather than a missing wire:

- **`DomFrontier`** places φ nodes, and Axle leaves SSA construction to LLVM's
  `mem2reg`. Its other reading — "where does a fact proven at `b` stop holding"
  — is `bounds_dom`'s, which holds it syntactically over a *region* of
  expressions, a finer grain than the block. Translating that to a dominance
  frontier would lose precision rather than gain it.
- **`LoopForest`** gives a loop's body and an irreducibility escape hatch. Axle
  is structured: the body is the HIR sub-tree, exact and free. The four
  plausible readers want none of it — `licm` hoists only a top-level `let` and
  settles speculation by non-trappability (`load_hoist::contains_trapping_load`)
  rather than by body membership; `loop_invariant_divisor` is a *performance*
  gate, where a wrong verdict cannot make the program wrong; `bounds_redundancy`
  rejects an affine index variable the loop body writes; and `loop_bounds_hoist`
  asks `PostDomTree`.

Wiring them would be decoration, and a decoration inside a safety engine is
worse than a gap: it offers a guarantee nobody exercises. Both stay in place,
tested, until a reader arrives with their question.

## See also

- [`dataflow.md`](dataflow.md) — the fixpoint engines that consume a `BuiltCfg`
- [`../../sema/analyses/value-range/bounds-dom.md`](../../sema/analyses/value-range/bounds-dom.md) — the region-grained dominance `DomFrontier` would coarsen

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `DomFrontier` (φ placement, fact-stops-holding frontier) | Built and tested in `crates/2-sema/axle_sema_kernel/src/graph/dominance/frontier.rs`; no reader in `axle_sema` or `axle_codegen`. | A consumer whose question is block-grained; the region-grained reading stays in `bounds_dom`. |
| `LoopForest` (loop bodies, `irreducible_edges`) | Built and tested in `crates/2-sema/axle_sema_kernel/src/graph/dominance/loops.rs`; no reader in `axle_sema` or `axle_codegen`. | An analysis that needs a loop body as a block set rather than as the HIR sub-tree. |
