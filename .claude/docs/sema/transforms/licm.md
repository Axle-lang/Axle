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

- **No trapping div / mod**: hoisting a trapping op ahead of a guard, or
  into a possibly-zero-trip loop, would move the trap. Only two integer
  divisors trap — `0`, and `-1` paired with `INT_MIN` — so a literal
  divisor outside that pair is hoistable and everything else is refused.
  Non-literal and float divisors keep the conservative rejection.
- **Loads need the whole body silent**: a `let s = obj.scale` may leave
  the loop only when the body writes no memory at all (`body_writes_memory`
  — no store to a place, no call, no `&x`, no allocation). Axle has no
  alias analysis, and `record_binding_write` deliberately ignores stores
  *through* a binding, so nothing weaker would be sound.
- **Invariant operands**: with no reassignment / address-take / induction
  dependence, the value is identical every iteration.
- **Scalar only**: `drop_insertion` already finalised cleanup order; a
  non-scalar hoist would move a value whose drop is scheduled.

## Not wired

- Non-scalar types (arrays, heap objects).
- Invariant *subexpressions* buried inside a larger term, a ternary, a
  short-circuit operand, or a nested `if`/block — only a whole top-level
  `let` is moved.
- Invariant loads out of a body that writes memory (no alias analysis).
- Invariant pure calls: `HirProgram::purity` and `HirFunction::may_throw`
  carry the fact, but the pass has no access to the `HirProgram`.
- `do-while` and the C-style `for` (its `init` / update slots sit outside
  `body.stmts`, so `collect` never sees them).
- The loop condition and the `for-of` iterable.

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
