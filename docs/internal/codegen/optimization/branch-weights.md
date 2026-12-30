# Branch weights and the unpredictable hint

**What.** The `!prof` branch weights and the `!unpredictable` hint codegen puts on `br` and `switch` instructions.

**Why.** A weight tells LLVM which arm is cold and how often a loop repeats, and the hint tells it that a branch is data-dependent.

**How.** Each profile is attached at its own branch site, and the sema stamps it reads are the trip count, the cold arms and the unpredictable branches.

`optimization/metadata/branch_weights.rs` — on `br` / `switch` instructions for
cold and hot patterns. The `BranchProfile` enum catalogues seven sites:

| Profile | Emitted by | Sema input | Description |
|---|---|---|---|
| `ExceptionUnwind` | codegen | none | throw path after `axle_has_exception` poll |
| `RuntimeErrorGuard` | codegen | none | divide-by-zero / OOM / bounds-check / arena trim guards, and the refcount underflow abort: `(1, 2^31)`, see below |
| `LastStrongRelease` | codegen | none | the refcount release arm (dtor + free): `(1 / 1)`, no direction claimed. A uniquely owned object releases every time |
| `LoopContinuation(HirTripCount)` | codegen | `HirLoopMeta::trip_count` | back-edge weight *computed* from the sema trip-count bound, not tabulated. `n` visits give `(n, 1)`; unknown gives 1024; saturates at 1024 |
| `NullCheck` | codegen | none | `??` / `?.` null-check branches (true = cold); weight swapped via `attach_flipped` |
| `UserColdArm` | codegen | `HirProgram::cold_if_arms` | user `if` / `else` arm sema proved always-cold (by exit via throw or cold call, or by position as a fault guard) |
| `ArenaChunkExhausted` | codegen | none | bump pointer overran the chunk, calls the slow path; weight swapped via `attach_flipped` |

**An abort edge is weighed apart from an edge that rejoins.** LLVM's block
frequencies conserve flow, so an edge that leaves the program takes its
probability away from every block after it, once per execution of the guard.

```
 loop body ──► guard ──► abort edge        never rejoins: the flow it takes is gone
                 │
                 └─────► next iteration ─► … ─► code after the loop
```

| Abort weight against a loop weighed `1024:1` | Effect |
|---|---|
| `1:1000` | the loop leaves through its abort more often than not; the code after it is weighed as cold |
| strictly larger than the back-edge weight compounded over three levels of nesting (`2^31` against `1024^3`) | the abort stays negligible however deep the guard sits |

A call after the loop in the first case is a cold call site: the inliner holds
it to the cold threshold, and a small `inlinehint` callee stays out of line.
Which calls fall under it then depends on how many guarded loops precede them,
which a split into codegen units changes.

The arms that rejoin (`UserColdArm`, `ArenaChunkExhausted`) lose nothing
downstream and keep `1:1000`. The guard is
`axle_cli/tests/guarded_loop_call_site_opt.rs`, which reads the optimised IR.

## `!unpredictable` — a branch no predictor can learn

`optimization/metadata/unpredictable_md.rs` — on the conditional `br` of an `if` that sema stamped as a data-dependent choice (`HirProgram::unpredictable_branches`, read through `read::program::branch_predictability` as a `BranchPredictability`; the stamp is [`hir_analyses::loops::unpredictable_branch`](../../sema/analyses/lowering-stamps/loops-and-calls.md#unpredictable_branch)).

The node is `!{}`: its presence is the claim. It is stamped through `MdBuilder::stamp` with no operands, which is the whole of the LLVM kernel door.

LLVM reads it in two places, and both matter. `SimplifyCFG` folds a diamond of cheap arms into a `select` and spends a larger speculation budget on a branch carrying it, copying the node from the `br` onto the `select` it builds.

The x86 conditional-move converter then keeps that `select` a `cmov` instead of turning it back into a branch, which it prefers when the value sits on a loop-carried chain.

Neither step ever sees the claim unless the lowerer made it on the `br`, because the `if` reaches LLVM as `br` plus a store into the local's slot and only becomes a `select` after `mem2reg`.

A hint, never an obligation: on a branch that is in fact predictable it costs a
conditional move where a predicted branch was cheaper, and nothing else. It is
never attached to a branch that also carries a cold-arm weight, since an arm
that leaves the function is not a cheap assignment.

**Sema-stamped profiles**: `UserColdArm` (read by `stmt::if_stmt`) and
`LoopContinuation` (threaded via `HirLoopBuilder::with_trip_count` /
`RangeLoopPlan::trip_count`). All others are codegen-owned.

**LoopContinuation details.** Sema proves two shapes through `hir_analyses::trip_count`: a literal-bounded `for-of` (exact), a `while` whose counter steps by a literal against a literal limit (an upper bound, since a `break` shortens it), and a capacity-doubling `while` behind a positivity floor (a loose approximation).

An unproven bound falls back to `UNKNOWN_LOOP_BACKEDGE_WEIGHT` (1024). That value is a heuristic default, not a claim.

A proven bound saturates at the same 1024, so a
proven loop is never weighted worse than an unproven one. The constant is
codegen-local by design: sema stamps the *count*, never the weight. That is why
it does not live in `axle_common::limits` with the thresholds the two crates
share. The `do-while`, C-style `for`, and any `while` with unproven growth stay
`Unknown`.

**UserColdArm details.** Sema recognises two grounds. **Exit**: every path
through the arm is a `throw` or an unconditional cold call. **Position**: a
fault guard (`if (P) { fault }` at block open, via `leading_fault_guard`). Only
leading clauses count: a mid-body `if (x == null) { return }` is ordinary
propagation. The stamp is advisory. A wrong or missing value pessimises but
never miscompiles.

## See also

- [`metadata.md`](metadata.md) — the fact table of the `!node` metadata
- [`../../sema/analyses/lowering-stamps/loops-and-calls.md`](../../sema/analyses/lowering-stamps/loops-and-calls.md) — the sema stamps the weights read, including the unpredictable branch
