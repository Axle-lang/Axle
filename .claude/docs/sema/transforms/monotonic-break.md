# `monotonic_break` — early-exit rewriting

A **monotonic flag** is a boolean that is set to `true` once and never goes back
to `false`. A loop that tests such a flag on every turn, to decide whether to do
any work, is still a loop that runs to its bound. `monotonic_break` rewrites the
flag test into an explicit `break`, so the loop exits as soon as the flag is set.

Module: `crates/2-sema/axle_sema/src/hir_passes/loops/monotonic_break/`. The row
is `PassTier::Optimise`. It runs after `inline_trivial` and `dce`, and before
`auto_vectorize`, so the predicate it reads has not been folded away and the
loop shape the vectoriser sees is the rewritten one.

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

## Loop kinds

A `for-of` always owns its induction, so an early `break` leaves nothing
observable behind. A C-style `for` qualifies only when its header owns the
induction (`header_owns_its_induction`):

- `init` must **declare** the induction, so no enclosing binding survives holding
  a different final count.
- `update` must write that local and nothing else, with a read-only right-hand
  side.
- `condition`, if present, must be read-only. A condition with a side effect
  would run fewer times under the rewrite.

A header that reuses an enclosing `i`, or whose update calls a function, is
refused. A `while` or `do-while` never qualifies. Its induction update sits in the
body, outside the `if (!flag)` guard, so the body is never wholly the guard.

## The pattern

The rewrite fires on a loop body that is exactly one `if` statement, with no
result and no `else` arm. The condition must be `!flag`, and the then-block must
set `flag = true`:

```axle
fn mandelbrot(c : Complex, maxIter : i32) : i32 {
    let mut z : Complex = new Complex(0, 0);
    let mut converged : bool = false;
    let mut iter : i32 = 0;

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

## Soundness conditions

The rewrite is sound **only if** all of the following hold:

- **The body is wholly the guard.** The loop body is exactly one `if (!flag)`
  statement, so no side effect sits outside it.
- **`flag` is provably monotonic.** Every write to `flag` is the literal
  `flag = true`. A write of `false`, a dynamic boolean, or a compound assignment
  disqualifies it, because any of those can drop the flag back to `false`.
- **`flag` is never borrowed.** An `&flag` anywhere in the function disqualifies
  it, since a pointer could then write it.
- **No closure captures `flag`.** A closure's out-of-line body could reset the
  flag where the walker cannot see it. A capture of an unrelated local does not
  disqualify this flag. An opaque lambda with no capture set disqualifies every
  local in the function.
- **The then-block sets the flag.** A guard whose then-block never sets `flag`
  would never break, so the rewrite is refused.

These are the premises checked by `pattern::ForbiddenLocals` and
`detect_monotonic_flag_pattern`. If any of them fails, the loop is left as
written.

## What it buys

The rewrite replaces a per-iteration predicate with an explicit early exit, so
LLVM can shorten the loop once the flag is set. Before the rewrite, LLVM must
assume the flag can fall back to `false` at any point. The pass supplies the
monotonicity that LLVM cannot prove from the IR.

## Synthetic provenance

The injected `if (flag) break` guard is built with a `Span::Inherited` stamped
`SyntheticReason::MonotonicBreak`. That tag is distinct from `StrengthReduce`,
`TailCallElim` and `AsyncLowering`. A diagnostic can therefore attribute the
synthesised `break` to this pass and not to user source.

## Why LLVM doesn't do this alone

LLVM has no monotonicity information. Monotonicity is an invariant of the source
program, and it has to be proven there. At the IR level `flag` is an ordinary
mutable variable, so LLVM must assume it can be rewritten to `false` somewhere.

## Guards

- `crates/2-sema/axle_sema/src/hir_passes/loops/monotonic_break/mod.rs` holds the
  unit tests. They cover the canonical detection, the rejections for a flag that
  is never set true, for a flag reassigned `false`, and for a flag assigned a
  dynamic value, the closure-capture scoping, and the exact shape the rewrite
  produces.
- `crates/2-sema/axle_sema/src/hir_passes/transforms_schedule/mod.rs` pins the
  post-check order, which places this row after `dce` and before `auto_vectorize`.

## See also

- [`overview.md`](overview.md)
- [`../../codegen/lowering/loops.md`](../../codegen/lowering/loops.md): how codegen lowers the `break` rewrite
