# `licm` — loop-invariant code motion

**What.** **Loop-invariant code motion**: the top-level `let` bindings of a loop
body whose value cannot change between iterations move into the **pre-header**,
the block that runs once just before the loop.

**Why.** The value is computed once instead of on every iteration.

**How to read it.** The example, then candidacy. The row is in the post-check
schedule, after `div_guard`.

Module: `crates/2-sema/axle_sema_passes/src/hir_passes/loops/licm/` (`mod.rs` wiring,
`pass.rs` entry and call-fact snapshot, `rewrite.rs` the per-loop rewrite,
`invariance.rs` analysis, `load_hoist.rs` trap-safety predicates,
`first_iteration.rs` the guaranteed-execution check, `trap.rs` the set of
functions that may abort, `tests.rs` the unit tests). The row runs in the post-check schedule and is `PassTier::Optimise`.

The pass also hoists a call to a function proven pure and non-throwing, and an
invariant sub-expression buried inside a larger term that still varies.

## Example

```axle
for (i of 0..n) {
    let area = w * h;        // w, h never change in the loop
    pixels[i] = area + i;
}
```

becomes:

```axle
let area = w * h;
for (i of 0..n) {
    pixels[i] = area + i;
}
```

## Candidacy (all required)

A top-level `let x = e` in a loop body is hoistable iff:

- `x` is a **by-value scalar**. A non-scalar's drop is already scheduled, and a
  hoist would move it.
- `x` is **never reassigned** in the body.
- `e` is one of three surfaces:
  - **non-trapping pure arithmetic** (`is_hoistable_init`). It must:
    1. have an operator at its root;
    2. read no memory;
    3. contain no integer `Div` / `Mod` whose divisor could trap;
    4. contain no exact `+ - *` left unproven.

    The one case where that last trap is carried out is in the first soundness
    point: `is_hoistable_trapping_init`.
  - **a read-only load** (`is_hoistable_load`): a field read such as `obj.scale`,
    or a cast or arithmetic over one, with no refused trap. This is allowed only
    when the loop body writes no memory at all (`body_writes_memory`). `arr[k]`
    and `*p` never qualify: a bounds check or a
    raw dereference can trap, and the hoist would run it before a loop that may
    run zero times.
  - **a call to a function proven pure and non-throwing** (`is_hoistable_call`).
    The callee must be stamped `MemoryEffect::None` in a snapshot of
    `HirProgram::purity` and be absent from the `may_throw` snapshot. The same
    `body_writes_memory` veto applies as to a load. A callee whose body may abort
    (see the soundness point on calls that may trap) leaves only where an
    arithmetic trap would.
- Every operand `e` reads is **external** (`operands_all_external`). None is
  reassigned, address-taken, declared inside the body, or the loop's induction
  variable.

A hoistable **sub-expression** buried inside a larger, still-variant statement is
extracted on its own (`SubexprExtractor`). In the example below, `w * h` is
computed once and `i` is still added each iteration:

```text
  before                                  after
  while (...) {                           let _licm = w * h;      (preheader)
      let y = w * h + i;                  while (...) {
      i = i + 1;                              let y = _licm + i;
  }                                           i = i + 1;
                                          }
```

The search stays inside the trivial-leaf family: locals, parameters, literals,
unary, arithmetic and comparison operators. It never crosses a `Call`, `Field`,
`Index` or `Match` boundary, so a pattern-bound local is never mistaken for an
outside operand. A qualifying node is extracted whole into a fresh preheader
temporary and replaced in place. The statement's own top-level value is never a
candidate for this step; that is the whole-`let` hoist's job.

## Algorithm (data flow)

```text
for each loop, innermost first:
  collect(body) + header writes ──► LoopDeps (what varies)
        │  body or header writes memory ──► address-taken bindings vary too
        ▼
  drain_hoistable ──► whole `let`s to the pre-header, in order
        ▼
  SubexprExtractor ──► `_licm` temporaries out of the statements left behind
```

`invariance::collect(body)` builds a `LoopDeps`: the body's mutated locals and
parameters, plus the locals it declares. For a `for-of`, the induction pattern is
folded into the mutated set. `drain_hoistable` partitions the top-level statements
of the body into hoistable and residual, and emits the hoistable ones into the
pre-header. `SubexprExtractor` then pulls any qualifying buried sub-expression out
of what is left. The driver visits bottom-up (`walk_stmt_rewrite`), so a nested
loop hoists into its own pre-header first, and a chain of invariants settles over
the nesting.

`run` takes its own snapshot of `HirProgram::purity` and of the functions whose mask
lets something out (`HirFunction::may_throw()`). It calls the canonical
`hir_analyses::purity` and `may_throw` passes directly.

It does this before `run_analyses`, the official phase-3 stamp, runs. `run_analyses`
recomputes both on the final HIR, and codegen reads those. The snapshot never reaches
codegen.

All four loop kinds are covered:

- `while` and `for-of` go through `pull_invariants`. The `for-of` folds its
  induction pattern in via `add_induction`.
- `do-while` reuses the `while` path with no pattern.
- A C-style `for` goes through `pull_for_loop_invariants`. It is gated on the
  `init` declaring a fresh local, which is the induction counter. A
  `for (; cond; )` with no fresh-local `init` has no counter to exclude, so it
  is left untouched.

**The header counts as the body.** The test of a `while`, a `do-while` or a
C-style `for`, and the `update` of a `for`, run on every trip and live outside
`body.stmts`, so `invariance::collect` never sees them. Their writes
(`add_expr_writes`) and their memory stores (`expr_writes_memory`) are folded
into the variant set before the body is partitioned.

```text
while (i++ < n) {
    let k = i * 2;      stays: the test writes `i` on every trip
}
```

Guard: `tests/samples/compile_pass/optimize/licm_condition_write_keeps_the_let.axle`.

## Soundness

- **An overflow trap moves only where it ran first.** Where `ArithOverflow::PLAIN_OPERATOR`
  makes the plain operator trap, an exact `+ - *` that no analysis proved to fit
  aborts on overflow. So it is not hoistable from a loop that may run zero times, nor
  from behind an effect.

  It is hoisted when two facts hold (`first_iteration.rs`):

  1. The loop is entered at least once (`LoopEntry::AlwaysRuns`: a `do-while`, or a
     `for-of` over a range of two literals that holds a value, by `const_trip_count`).
  2. Every statement left behind ahead of it in the body is an effect-free `let`
     (`FirstIterationPrefix`). A hoisted statement keeps its order. Anything else that
     is not `HirExpr::can_be_discarded` ends the window.

  The trap then fires at the same point of the run as before, once.

  A wrapping, saturating, reporting or proven operation has no trap, and hoists
  anywhere. A `while` and a C-style `for` are `MaybeSkipped`. A `Div` / `Mod` or a
  negation that can trap stays refused in every loop. A buried sub-expression is never
  carried with its trap.
- **No trapping div or mod.** Hoisting a trapping operation ahead of a guard, or
  into a loop that may run zero times, would move the trap. Only two integer
  divisors trap: `0`, and `-1` paired with `INT_MIN`. A literal integer divisor
  outside that pair is hoistable, so is a divisor whose stamped `DivGuard` has
  dropped both guards (proven `>= 1`), and any other integer divisor is refused. A
  float division or remainder follows IEEE-754 and cannot trap, so it is
  hoistable whatever its divisor: a float literal (zero included), an integer
  literal converted to the float type (`f / 0`), or a run-time value. The test is
  the operation's unified type, not the divisor's spelling.
- **A pure call that may abort is a trap like any other.** A callee proven pure
  and non-throwing can still divide by a parameter, so `fn quotient(a, b) { return
  a / b; }` lifted out of a loop that may run zero times, or from behind a
  leading `break`, would raise an abort the program never reached. No per-function
  trap fact is stamped, so `trap::functions_that_may_trap` derives one from the
  callee bodies with the questions the arithmetic hoist already asks: a
  `Div` / `Mod` that `division_cannot_trap` does not clear, an exact `+ - *` or an
  integer negation under the plain-operator policy, or a call to a callee it
  cannot name, closed under "calls a function in the set". Such a callee leaves
  the loop only under `OverflowTraps::Carried`, the first-iteration rule above; a
  native callee has no body to scan and is taken at its declared purity.
- **Loads and pure calls need the whole body silent.** A field read, or a call
  proven pure, may leave the loop only when the body writes no memory at all.
  `body_writes_memory` is the veto. It refuses:

  - a store to a place;
  - an opaque call;
  - an `&x`;
  - an allocation;
  - the writes no expression shows: a bulk `ArrayFill` / `ArrayCopy` / `ArrayMove`,
    every compiler-inserted release, a `super(..)` call, a `synchronized` block;
  - the nodes that hand control to code the walk cannot see (`await`, `spawn`,
    coroutine and join creation).

  A reference-count increment is quiet. A decrement is not.

  A false *writes* costs a missed hoist. A false *no write* reads a stale value. So
  every case that cannot be proven quiet answers *writes*.

  Both classifiers name every `HirStmtKind` and `HirExprKind` variant, so a variant
  added to the HIR is classified before anything compiles. `cse` asks the same
  classifier (`crates/2-sema/axle_sema_passes/src/hir_passes/write_effects.rs`).

  A call already proven pure is not counted as a write when the body is scanned.
  Otherwise no body containing that call could ever hoist it. The call itself still
  waits on the veto.

  Axle has no alias analysis, and `record_binding_write` deliberately ignores stores
  through a binding, so nothing weaker is sound.
- **Escaped addresses are variant.** When the loop writes memory, every
  address-taken binding in the function is folded into the variant set. A store
  through an escaped pointer may have changed it with no reassignment the
  dependency scan can see.
- **Pure calls need both facts.** A callee missing from the `purity` snapshot, or
  present in the `may_throw` snapshot, fails closed. The worst case is a missed
  hoist, never a moved side effect or a swallowed exception raised at the wrong
  point.
- **Invariant operands.** With no reassignment, no address-taking and no induction
  dependence, the value is identical on every iteration.
- **Temporaries are minted from `LocalMinter::for_function`.** A `for-of`
  induction carries a `LocalId` with no `HirLocal` behind it. A seed of
  `max(locals) + 1` could therefore alias a live induction. `LocalMinter` seeds
  past every id the function has handed out.
- **Scalars only.** `drop_insertion` has already finalised cleanup order for
  non-scalars, so moving one would move a value whose drop is scheduled.

Guard: the unit tests of `loops/licm/tests.rs`.

## Pipeline placement

The row runs in `run_post_check`:

1. **After `peephole_cleanup`**, so it hoists the canonicalised shape.
2. **After `div_guard`**, which it `requires`. A division is liftable ahead of a loop
   that may run zero times only when `HirArithBinary::division_cannot_trap` holds, and
   that reads the stamp. The stamp is a literal divisor or a bounded slot with a window
   floor `>= 1`. A divisor that is `>= 1` only under the loop's own test is a flow
   fact, stamped later, and stays put.
3. **Before `cse` and `dce`.** A hoisted invariant is itself a `cse` candidate. A hoisted
   value that ends up dead is removed by `dce`.

`strength_reduce` runs later still, after `auto_vectorize`.

The pass is disabled on the LSP path. Moving a `let` out of the loop would lose
its source position in the span index.

## See also

- [`overview.md`](overview.md): the full transforms pipeline
- [`cse.md`](cse.md): runs right after, over the same scalar surface

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Non-scalar types (arrays, heap objects) | Not hoisted, by design: a non-scalar's drop is scheduled by `drop_insertion` | `is_hoistable_init` and `operands_all_external` in `hir_passes/loops/licm/invariance.rs` |
| Sub-expression buried inside a ternary, a short-circuit operand, a nested `if` or block, a `Match` arm, a `Call` argument, or a `Field` / `Index` receiver | Not reached: the search never crosses the trivial-leaf boundary | `SubexprExtractor` (`hir_passes/loops/licm/invariance.rs`) and `HirExpr::trivial_leaf_children_mut` (`crates/0-base/axle_hir/src/expr/values/trivial_leaf.rs`) |
| Invariant loads out of a body that writes memory | Not hoisted: Axle has no alias analysis, so `body_writes_memory` vetoes every load | A points-to or alias fact feeding `body_writes_memory` |
| A C-style `for` whose `init` declares no fresh local (`for (; cond; )`) | Left untouched: no counter local, so the header slots cannot be excluded soundly | `pull_for_loop_invariants` in `hir_passes/loops/licm/rewrite.rs` |
| The loop condition, the `for-of` iterable, and the C-style `for` header slots | The test, `init` and `update` are analysed for what they write, but nothing is hoisted out of them | `hoist` and `pull_for_loop_invariants` in `hir_passes/loops/licm/rewrite.rs` |
