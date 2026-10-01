# `licm` — loop-invariant code motion

`hir_passes/loops/licm/` (`mod.rs` driver + `invariance.rs` analysis). Hoists a
loop body's **top-level** `let x = <invariant>` bindings — plus a call to
a function proven pure and non-throwing, and an invariant sub-expression
buried inside a larger still-variant term — into the pre-header so the
value is computed once instead of every iteration.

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

- `x` is a **by-value scalar** (no drop / refcount timing to disturb).
- `x` is **never reassigned** in the body.
- `e` is one of three surfaces:
  - **non-trapping pure arithmetic** — `is_hoistable_init` requires it
    has operators (not a bare leaf), is a pure-arith leaf tree, and
    contains **no `Div` / `Mod`** whose divisor could be `0` or `-1`;
  - a **read of memory** (`is_hoistable_load`: `obj.scale`, `arr[k]`,
    `*p`, a cast) — only when the loop body writes no memory at all
    (`body_writes_memory`);
  - a **call to a function proven pure and non-throwing**
    (`is_hoistable_call`): the callee is stamped `MemoryEffect::None` in
    a `run`-local snapshot of `HirProgram::purity` and absent from the
    matching `may_throw` snapshot — gated by the same `body_writes_memory`
    veto as a load, since the call itself cannot write memory but the
    loop body's own writes could still matter to whatever depends on the
    call having run in place.
- Every operand `e` reads is **external** (`operands_all_external`): none
  is reassigned, address-taken, declared inside the body, or the loop's
  induction variable.

A hoistable **sub-expression** buried inside a larger, still-variant
top-level `let` / expression statement is extracted on its own
(`extract_subexprs`): the search stays inside the `Local` / `Param` /
literal / `Unary` / `ArithBinary` / `CmpBinary` / `BitBinary` family
`HirExpr::trivial_leaf_children_mut` already delimits — the same family
`is_hoistable_init` is built on — so it never crosses a `Call` / `Field`
/ `Index` / `Match` boundary into a pattern-bound or nested-loop-scoped
local it could mistake for external. A qualifying node is extracted
whole into a fresh preheader temporary (minted via `LocalMinter`) and
replaced in place with a read of it; its own children are never
separately reconsidered. The statement's own top-level value is never a
candidate for this extraction — that is the whole-`let` hoist's job —
only a genuine descendant.

## Algorithm (data flow)

`invariance::collect(body)` builds a `LoopDeps` of the body's mutated
locals / params + body-declared locals; for a `for-of` it folds the
induction pattern into the mutated set. `drain_hoistable` then partitions a
loop body's top-level statements into hoistable and residual, emitting the
hoistable ones into the pre-header; `extract_subexprs` then walks what's
left, pulling any qualifying buried sub-expression into its own preheader
temporary. The driver visits bottom-up (`walk_stmt_rewrite`), so a
**nested** loop hoists into its own pre-header first and a chain settles
over the nesting.

`run` takes its own snapshot of `HirProgram::purity` /
`HirProgram::may_throw` by calling the canonical `hir_analyses::purity` /
`may_throw` passes directly, before `run_analyses` (the official phase-3
stamp) runs — `run_post_check` (which schedules `licm`) sits strictly
before `run_analyses` in the pipeline. `run_analyses` recomputes both
afterward on the final post-transform HIR, superseding this snapshot for
every downstream (codegen) reader; the snapshot itself never reaches
codegen.

All four loop kinds are covered:

- `while` / `for-of` — `pull_invariants` (the `for-of` folds its induction
  pattern in via `add_induction`).
- `do-while` — reuses the `while` path (`pull_invariants` with no
  pattern). Its body runs at least once, so the hoist is even safer than
  for `while`.
- C-style `for` — `pull_for_loop_invariants`, gated on the `init`
  declaring a fresh local. That local is the induction counter (folded
  into the variant set like a `for-of` pattern); the `update` slot lives
  outside `body.stmts`, so its writes (`add_expr_writes`) and its memory
  stores (`expr_writes_memory`) are folded in by hand before partitioning.
  A `for` with no fresh-local `init` (`for (; cond; )`) is left untouched —
  no counter to exclude means soundness cannot be guaranteed.

## Soundness

- **No trapping div / mod**: hoisting a trapping op ahead of a guard, or
  into a possibly-zero-trip loop, would move the trap. Only two integer
  divisors trap — `0`, and `-1` paired with `INT_MIN` — so a literal
  divisor outside that pair is hoistable and everything else is refused.
  Non-literal and float divisors keep the conservative rejection.
- **Loads (and pure calls) need the whole body silent**: a `let s =
  obj.scale`, or a call proven pure, may leave the loop only when the
  body writes no memory at all (`body_writes_memory` — no store to a
  place, no opaque call, no `&x`, no allocation; a call already proven
  pure is exempted from tripping this veto itself — otherwise no body
  containing the very call under consideration could ever hoist it).
  Axle has no alias analysis, and `record_binding_write` deliberately
  ignores stores *through* a binding, so nothing weaker would be sound.
- **Pure call hoist needs both facts, conservatively**: a callee missing
  from the `purity` snapshot (not yet proven pure) or present in the
  `may_throw` snapshot fails closed — the worst case is a missed hoist,
  never a moved side effect or a swallowed exception raised at the wrong
  point.
- **Invariant operands**: with no reassignment / address-take / induction
  dependence, the value is identical every iteration.
- **Sub-expression extraction mints via `LocalMinter`, never
  `max(locals) + 1`**: a `for` / `for-of` induction is bound to a phi
  with no backing `HirLocal`, so a naive `max`-based seed can alias a
  live induction; `LocalMinter::for_function` seeds past every id the
  function has ever handed out.
- **Scalar only**: `drop_insertion` already finalised cleanup order; a
  non-scalar hoist would move a value whose drop is scheduled.

## Not wired

- Non-scalar types (arrays, heap objects).
- A sub-expression buried inside a ternary, a short-circuit operand, a
  nested `if` / block, or any construct outside the
  `trivial_leaf_children` family (a `Match` arm, a `Call` argument, a
  `Field` / `Index` receiver) — the search never crosses that boundary
  (see Candidacy), so a deeper invariant nested past it is not reached.
- Invariant loads out of a body that writes memory (no alias analysis).
- A `for-in` loop (`HirStmtKind::ForOf` over a non-`Range` iterable).
- A C-style `for` whose `init` declares no fresh local (`for (; cond; )`):
  with no known counter local, the header slots cannot be excluded soundly.
- The loop condition, the `for-of` iterable, and the C-style `for`'s own
  header slots (`init` / `update` are analysed, but nothing is hoisted
  *out of* them).

## Pipeline placement

Runs in `run_post_check` **after `peephole_cleanup`** (so it hoists the
canonicalised shape) and **before `cse` / `dce`** (a hoisted value that
ends up dead is then removed, and a hoisted invariant is itself a `cse`
candidate). `strength_reduce` runs later still, after `auto_vectorize`.
Disabled on the LSP path — moving a `let` out of the loop would lose its
source position in the span index.

## See also

- [`overview.md`](overview.md) — full transforms pipeline
- [`cse.md`](cse.md) — runs right after, over the same scalar surface
