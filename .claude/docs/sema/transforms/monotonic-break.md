# `monotonic_break` — early-exit rewriting

`hir_passes/monotonic_break/` — rewrites `for { if (!flag) { … flag = true on cond … } }` as `for { if (flag) break; … }`.

## The pattern

Typical code:

```axle
fn mandelbrot(c : Complex, maxIter : i32) : i32 {
    let z : Complex = new Complex(0, 0);
    let converged : bool = false;
    let iter : i32 = 0;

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

Without rewriting, LLVM doesn't see that `converged = true` should shorten the loop — it keeps iterating `maxIter` times, testing `!converged` each turn.

## The rewrite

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

Now LLVM sees the explicit `break` → real early-exit edge → better scheduling, better unroll, better vectorize cost-model.

## Soundness conditions

The rewrite is sound **only if**:
- The body is wholly wrapped in `if (!flag) { … }` (no side-effect outside the guard)
- `flag` is **provably monotonic**: flipped to `true` once, never back to `false`
- `flag` is never `&`-borrowed (no mutable alias that could flip)

If any condition fails, the rewrite is skipped.

## Measured benefit

On the `mandelbrot.axle` sample (16 M pixels × max 50 iters), the
rewrite cuts the `axle -O2` runtime from ~314 ms to ~187 ms (-41%),
bringing it below `clang -O3` (~329 ms).

## Synthetic provenance

The injected `if (flag) break` guard is built with a `Span::Inherited`
stamped `SyntheticReason::MonotonicBreak`, giving the rewrite its own
provenance tag — distinct from `StrengthReduce` / `TailCallElim` /
`AsyncLowering` — so a downstream diagnostic or the LSP span index can
attribute the synthesised `break` to this pass rather than to user source.

## Why LLVM doesn't do this alone

LLVM doesn't have monotonicity info — that's a compile-time invariant we have to prove from the source. At the IR level, `flag` is a normal mutable variable; LLVM must assume it could be rewritten to `false` somewhere.

## See also

- [`overview.md`](overview.md)
- [`../../codegen/lowering/loops.md`](../../codegen/lowering/loops.md) — how codegen lowers the `break` rewrite
