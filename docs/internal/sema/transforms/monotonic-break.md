# `monotonic_break` — early-exit rewriting

**What.** `monotonic_break` rewrites the test of a set-once flag into an explicit
`break`.

**Why.** A loop testing such a flag otherwise runs to its bound.

**How to read it.** The body shape recognised, the premises that make it sound,
then the schedule position.

A **monotonic flag** is a boolean that is set to `true` once and never goes back
to `false`. A loop that tests such a flag on every turn, to decide whether to do
any work, is still a loop that runs to its bound. `monotonic_break` rewrites the
flag test into an explicit `break`, so the loop exits as soon as the flag is set.

| | |
|---|---|
| Module | `crates/2-sema/axle_sema_passes/src/hir_passes/loops/monotonic_break/` (`mod.rs` walk, `pattern.rs` detection, `rewrite.rs` rewrite) |
| Tier | `PassTier::Optimise`, gated by the `monotonic_break` toggle |
| Row | `crates/2-sema/axle_sema_passes/src/hir_passes/transforms_schedule/post_check.rs`, `requires = ["inline_trivial", "dce"]` |
| Neighbours | after `unzeroed_alloc`, before `auto_vectorize` (which requires it) |

The row follows `dce`, so a constant-folded predicate is not yet visible as
`Unary(LogicalNot, …)`, and precedes `auto_vectorize`, so the loop shape the
vectoriser sees is the rewritten one.

```text
  before                                        after
  for (i of 0..n) {                             for (i of 0..n) {
      if (!converged) {                             if (converged) break;
          z = z * z + c;                            z = z * z + c;
          if (...) { converged = true; }            if (...) { converged = true; }
          iter = i;                                 iter = i;
      }                                         }
  }
```

## How the pass runs

`run` visits every user function.

1. `process_function` scans the whole function once with `ForbiddenLocals::scan`
   to learn which locals are not monotonic.
2. A `Rewriter` visits statements post-order, so the loops of a nest
   (`y` / `x` / `iter`) are rewritten inside-out, including loops inside `try`
   and `synchronized` bodies.
3. At each loop it checks the loop kind, runs `detect_monotonic_flag_pattern` on
   the body, and on a match calls `rewrite_body_with_break`.

## Loop kinds

A `for-of` always owns its induction, so an early `break` leaves nothing
observable behind. A C-style `for` qualifies only when its header owns the
induction (`header_owns_its_induction`):

- `init` must **declare** the induction, so no enclosing binding survives holding
  a different final count.
- `update`, if present, must write that local and nothing else, with a read-only
  right-hand side.
- `condition`, if present, must be read-only. A condition with a side effect
  would run fewer times under the rewrite.

A header that reuses an enclosing `i`, or whose update calls a function, is
refused. A `while` or `do-while` never qualifies. Its induction update sits in the
body, outside the `if (!flag)` guard, so the body is never wholly the guard.

## The pattern

The rewrite fires on a loop body that is exactly one `if` statement with no body
`result` and no `else` arm. The condition must be `!flag` over a `bool` local,
and the then-block, which has no `result` of its own, must set `flag = true`
somewhere in its reachable statements:

```axle
fn mandelbrot(c : Complex, maxIter : i32) : i32 {
    var z : Complex = new Complex(0, 0);
    var converged : bool = false;
    var iter : i32 = 0;

    for (i of 0..maxIter) {
        if (!converged) {
            z = z * z + c;
            if (z.magnitudeSquared() > 4.0) {
                converged = true;
            }
            iter = i;
        }
    }
    return iter;
}
```

Without the rewrite, LLVM cannot see that `converged = true` should end the loop.
It keeps iterating to `maxIter` and tests `!converged` on every turn.

## The rewrite

The `if (!flag) { ... }` wrapper is replaced by a leading `if (flag) break;`. The
then-block statements are hoisted out of the wrapper, unchanged:

```axle
for (i of 0..maxIter) {
    if (converged) break;
    z = z * z + c;
    if (z.magnitudeSquared() > 4.0) {
        converged = true;
    }
    iter = i;
}
```

The explicit `break` is a real early-exit edge in the control-flow graph. LLVM
can use that edge in its scheduling, unrolling and cost model. Without it, the
exit condition is a value it must re-test on every iteration.

The injected `if (flag) break` is built with a `Span::Inherited` stamped
`SyntheticReason::MonotonicBreak`. That tag is distinct from `StrengthReduce`,
`TailCallElim` and `MachineLowering`, so a diagnostic can attribute the
synthesised `break` to this pass and not to user source.

## Soundness conditions

The rewrite is sound **only if** all of the following hold. If any fails, the
loop is left as written.

| Premise | Checked by | Why |
|---|---|---|
| The body is wholly the guard: one `if (!flag)` statement, no `else`, no `result` | `detect_monotonic_flag_pattern` | no side effect sits outside the guard |
| The guard operand is a `bool` local | `detect_monotonic_flag_pattern` | `!x` over an integer is not a flag test |
| Every write to `flag` is the literal `flag = true` | `ForbiddenLocals` | a `false`, a dynamic boolean or a compound assignment can drop the flag back to `false` |
| `flag` is never borrowed (`&flag` anywhere in the function) | `ForbiddenLocals` | a pointer could write it |
| No closure captures `flag`; an opaque lambda with no capture set disqualifies every local | `ForbiddenLocals` | a closure's out-of-line body could reset the flag where the walker cannot see it; a capture of an unrelated local does not disqualify this flag |
| The then-block sets the flag | `detect_monotonic_flag_pattern` | a guard that never sets it would never break |

## What it buys

The rewrite replaces a per-iteration predicate with an explicit early exit, so
LLVM can shorten the loop once the flag is set. Monotonicity is an invariant of
the source program, and it has to be proven there: at the IR level `flag` is an
ordinary mutable variable that LLVM must assume can be rewritten to `false`
anywhere. The pass supplies the fact LLVM cannot prove from the IR.

## Guards

- `crates/2-sema/axle_sema_passes/src/hir_passes/loops/monotonic_break/mod.rs` holds the
  unit tests. They cover the canonical detection, the rejections for a flag that
  is never set true, for a flag reassigned `false`, and for a flag assigned a
  dynamic value, the closure-capture scoping, and the exact shape the rewrite
  produces.
- `crates/2-sema/axle_sema_passes/src/hir_passes/transforms_schedule/mod.rs` pins the
  post-check order, which places this row after `dce` and before `auto_vectorize`.

## See also

- [`overview.md`](overview.md)
- [`../../codegen/lowering/loops.md`](../../codegen/lowering/loops.md): how codegen lowers the `break` rewrite
