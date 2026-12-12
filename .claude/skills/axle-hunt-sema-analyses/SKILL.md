---
name: axle-hunt-sema-analyses
description: "Bug-hunt map of the sema analyses (`hir_analyses`: abi, arithmetic, bounds with value-range / relational / dominance, dispatch, effects with purity / nofree / termination / may_throw, layout, length, loops, memory with alloc_routing and thread_locality, shared) and `axle_sema_facts`. Analyses stamp facts that codegen and LLVM then trust: the failure is an over-claim — a guard elided, an attribute asserted, a refcount made non-atomic — on something only usually true. Use when auditing or changing an analysis, or when a miscompile traces to a stamped fact."
---

# Hunting in the sema analyses

Part of `axle-guide-bug-hunt`. An analysis does not change the program; it **promises**
something about it, and a later consumer acts on the promise. The bug is always the promise:
unsound, or sound under an assumption another pass broke. Decide first **which way the
default runs** — what the conservative answer protects against and what it opens.

## The region

`hir_analyses/{abi, arithmetic, bounds, dispatch, effects, layout, length, loops, memory, shared}` and
`axle_sema_facts/src/{ownership, call, cfg, int, loops, place}`. The heaviest is
`bounds/` (`range` for value-range, `bounds_dom` for dominance, and `relational/` with `dataflow`, `interproc`,
`invariant`, `container`, `graph`, `fault`).

## Read first

- @docs/internal/sema/analyses/lowering-stamps.md (who writes each fact, how it is read), @docs/internal/sema/analyses/value-range.md, @docs/internal/sema/analyses/relational.md, @docs/internal/sema/analyses/effects.md, @docs/internal/sema/analyses/conditional-fault-elision.md, @docs/internal/sema/analyses/decision-journal.md
- @docs/internal/overview/kernels/dataflow.md and `domains.md` — the engines these ride on (`axle-hunt-kernels`).
- @docs/internal/memory/runtime/allocator-routing.md for `alloc_routing`.

## Relations worth knowing (discovered, not assumed)

- **The relational bounds analysis is the kernel's heaviest client**: it drives `forward_dataflow_widened`, `back_edge_targets`, `meet_all`, the kernel `relational` zone domain (`Dbc`, `DiffKey`, `tighten`, `query_diff`, `summarize`) and `interval`, and judges obligations through the kernel `bounds` oracle. Soundness of the **transfer functions and widening thresholds** is the analysis's job; the kernel only guarantees it stops. Read a widened (cap-exhausted) state only through `Fixpoint::trusted()` — never as a proof.
- **Shared deposits**: `shared/nonneg_facts` collects non-negativity from several sources (tagged `SourceTag`); a fact deposited by one analysis is read by another. A source that deposits *before* it has converged, or a stale deposit surviving a re-run, is a miscompile.
- **Thread locality**: classes that cross a `spawn` (or reach FFI) are seeded as escaping, closed over the field graph, and **every other class** has its `RefcountInc/Dec` stamped `Plain`. Anything unresolved (`None` class) **must** fall to `Atomic`; a re-run must recompute from scratch. Codegen has a program-wide fallback (`ProgramCodegen::refcount_atomicity`) for the node-less refcount sites (closure capture, env drop, `try_unwrap`) — keep that fallback consistent with the election.
- **Effects compose over the call graph**: `purity` classifies bodies, `nofree` closes over the call graph with the kernel dataflow and **raises** `no_free` into the same purity table in a second write window. The pass works on node *positions*, not `FunctionId.0` (dense today). Two writers on one table is the CONV-040 pressure point.
- **A stamp has one reader contract in codegen** (`lowering-stamps.md`): `idx_signedness`, `HirLenSource`, `BoundsCheckPolicy`, `abi_attrs`, `AccessBytes`, `RefcountAtomicity`, `returns_fresh_alloc`. Where codegen *also* re-derives one, the two will diverge.

## How a bug is born here (landmines, verified)

- **Wrapping arithmetic.** Axle integer add/sub/mul **wrap**. A range proof that treats `d = d + 2` as monotone increasing is wrong once `d` wraps to `-1`: eliding the signed div/rem guard on "positive and only incremented" is a miscompile (`INT_MIN % -1`).
- **`Borrowed` is not read-only.** `OwnershipKind::Borrowed` is documented as read-only but is not enforced (self and class params are written through); deriving `readonly`/`nocapture` from it is a miscompile.
- **A conditional append reported as guaranteed** drops a bounds guard against a container that did not grow: the size-effect walk's definite path must cap every nested summary conservatively and be **exhaustive** on statement kinds.
- **`None => true` / `None => false`**: for each defaulting rule write which direction it protects (`retains_arg`'s `None => true` is safe for double free, anti-conservative for leaks).
- **FP reassociation**: `FpMode::Contract` freezes reassociation; an analysis that licenses a reduction rewrite must check the mode.
- **Id-keyed memos**: `HirNodeId(0)` (`HirNodeId::SYNTHETIC`) is carried by all synthesized and hand-built nodes and is never a key (`names_one_node()` refuses it at the recorder); a cache keyed by it would merge unrelated nodes.
- **Order and idempotence**: an analysis that is not recomputed from scratch on a second run keeps stale facts (the thread-locality rerun test exists for this).

## Census

- `Grep` `Elided|BoundsCheckPolicy::` writers — every site that can set `Elided` and its justification.
- `Grep` `\.wrapping_|\.saturating_|checked_` vs raw `+ - *` in range/interval code.
- `Grep` `readonly|nocapture|noalias|nonnull` writers in `abi/`.
- `Grep` `unwrap_or\(true\)|unwrap_or\(false\)|None => (true|false)` — each a conservativeness decision.
- `Grep` `FunctionId.*\.0|\.0 as usize` — dense-id assumptions.

## Tests and tools

Per-analysis unit tests (hand-built HIR) **paired with** a front-end sample so agreement with your model of sema is not the only proof; the cross-pass invariants (`axle_sema/tests/invariants.rs`); `axle_why` for what a pass refused and `axle_matrix` with `without` at `stage=hir` to attribute an effect (`axle-guide-mcp`); `bench_ir_floor` for bounds traps and instruction counts; a test that fails when the unsound variant of a proof is written.

## Reports

`.claude/audit/sema/HIR_ANALYSES_<subfolder>_<subject>_<date>.md` (`bounds`, `effects`, `memory`, `arithmetic`, …), `…/HIR_FACTS_<subfolder>_…`.
