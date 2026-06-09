# `licm` — loop-invariant code motion

`hir_passes/licm/` (`mod.rs` driver + `invariance.rs` analysis). Hoists a
loop body's **top-level** `let x = <invariant>` bindings into the
pre-header so the value is computed once instead of every iteration.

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
- `e` is **non-trapping pure arithmetic** — `is_hoistable_init` requires
  it has operators (not a bare leaf), is a pure-arith leaf tree, and
  contains **no `Div` / `Mod`**.
- Every operand `e` reads is **external** (`operands_all_external`): none
  is reassigned, address-taken, declared inside the body, or the loop's
  induction variable.

## Algorithm (data flow)

`invariance::collect(body)` builds a `LoopDeps` of the body's mutated
locals / params + body-declared locals; for a `for-of` it folds the
induction pattern into the mutated set. `pull_invariants` then partitions
each `while` / `for-of` body's top-level statements into hoistable and
residual, emitting the hoistable ones into the pre-header. The driver
visits bottom-up (`walk_stmt_rewrite`), so a **nested** loop hoists into
its own pre-header first and a chain settles over the nesting.

## Soundness

- **No div / mod**: hoisting a trapping op ahead of a guard, or into a
  possibly-zero-trip loop, would move the trap. Excluded; LLVM handles
  speculative division downstream.
- **Invariant operands**: with no reassignment / address-take / induction
  dependence, the value is identical every iteration.
- **Scalar only**: `drop_insertion` already finalised cleanup order; a
  non-scalar hoist would move a value whose drop is scheduled.

## Not wired

- Non-scalar types (arrays, heap objects).
- Invariant *subexpressions* buried inside a larger term, a ternary, a
  short-circuit operand, or a nested `if`/block — only a whole top-level
  `let` is moved.
- Invariance through pointer writes (no alias analysis).

## Pipeline placement

Runs in `run_post_check` **after `strength_reduce`** (so its rewritten
forms are hoisted) and **before `cse` / `dce`** (a hoisted value that
ends up dead is then removed). Disabled on the LSP path — moving a `let`
out of the loop would lose its source position in the span index.

## See also

- [`overview.md`](overview.md) — full transforms pipeline
- [`cse.md`](cse.md) — runs right after, over the same scalar surface
