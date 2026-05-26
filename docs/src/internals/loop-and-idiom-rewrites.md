# Loop and idiom rewrites

Sema runs a set of HIR-level rewrites before any LLVM IR is
emitted. Most of them are tiny — a peephole that turns one
expression into a cheaper one — but a few rewrite whole loops
into vector intrinsics. None of them changes the program's
observable behaviour ; they exist so the LLVM cost model sees
the simplest equivalent shape.

## `array_idioms` — memset / memcpy recognition

Two `for-of-range` patterns collapse into a single LLVM
intrinsic :

```axle
// Constant fill — lowers to `@llvm.memset`.
for (i of 0..n) { arr[i] = 0; }

// Element copy between distinct buffers — lowers to `@llvm.memcpy`.
for (i of 0..n) { dst[i] = src[i]; }
```

Sema pre-extracts the memset byte and the byte count at synthesis
time, stamps them on the HIR statement (`HirArrayFillStmt.fill_byte`,
`HirArrayCopyStmt.lower_mode`), and codegen reads the values to
emit the intrinsic.

Small constant byte counts (≤ 64 by default) route through
`@llvm.memcpy.inline` so LLVM expands them inline as a fixed
load+store sequence instead of calling libc `memcpy`.

A `for (i of 0..N) { arr[i] = 0; }` that follows a fresh
`T[N]` declaration is dropped entirely — the underlying `calloc`
already zeroed the buffer.

## `monotonic_break` — early-exit collapse

```axle
let found = false;
for (i of 0..n) {
    if (!found) {
        if (predicate(items[i])) {
            found = true;
        }
    }
}
```

Loops whose body guard is a monotonic-flip boolean (one that goes
`false → true` and never back) are rewritten so the post-flip
iterations exit at the top instead of running the body's phi
shuffles :

```axle
let found = false;
for (i of 0..n) {
    if (found) { break; }                   // sema-inserted
    if (predicate(items[i])) { found = true; }
}
```

Same semantics, the compiler proves the body is a no-op after
`found = true`.

## `abs_idiom` — absolute-value after modulo

```axle
let v = e % c;        // c > 0 literal ; srem may yield a negative result
if (v < 0) { v = -v; }
```

The "modulo then absolute-value" shape — common in LCG-style PRNGs
fed into a positive array index — collapses to a single
`Call(Builtin(abs), [e % c])`, which codegen lowers to
`@llvm.abs.iN` (one instruction, no branch). The assign-form
`v = e % c; if (v < 0) { v = -v; }` (binding declared earlier)
is recognised too.

Soundness gates : the dividend must be a signed integer
(`i8 / i16 / i32 / i64`) and the divisor must be a positive integer
literal — `srem` is UB on zero, and the
`srem(x, c) ∈ [-(|c|-1), |c|-1]` range proof only holds for
`c > 0`. The transform does **not** fire on a bare
`if (v < 0) { v = -v; }` whose `v` came from somewhere other than
`srem` against a positive literal.

## Arithmetic peepholes

`const_fold` + `peephole` run together to fixed-point :

| Pattern | Rewritten to |
|---|---|
| `x + 0` / `0 + x` | `x` |
| `x * 0` / `0 * x` | `0` |
| `x * 1` / `1 * x` | `x` |
| `x ^ x` / `x ^ 0` | `0` / `x` |
| `x & x` / `x \| x` | `x` |
| `!!b` / `!(!b)` | `b` |
| `x * 2^n` | `x << n` (strength-reduce) |
| `<literal> <op> <literal>` | the folded value |

## `dce` — dead code elimination

A fixed-point pass drops bindings whose initialiser is pure and
whose reads were eliminated by earlier rewrites. Function calls
are preserved (their side effects might be load-bearing) ; the
walker only removes locals that the analysis proves contribute
nothing observable.

## `inline_trivial`

Functions with a one-statement `return <leaf>` body get inlined
at every call site even at `-O0`, before sema's ownership and
exception walkers see the simplified shape. The result : ownership
analysis sees the post-inline lifetime, not the pre-inline
indirection.

## `slot_class`

Locals and parameters that are never reassigned and never have
their address taken are kept as direct SSA values — they never
materialise as an `alloca`. The remaining (mutable or
address-taken) bindings get a stack slot. Result : the entry
block's `alloca` count stays minimal, and `mem2reg` at `-O1+` has
almost nothing left to do.

## See also

- [Escape analysis and promotion](./escape-and-promotion.md) — the
  other rewrite that moves allocations off the heap.
- [Inlining and tail calls](./inlining-and-tail-calls.md) — when
  the compiler stamps `alwaysinline` / `inlinehint` / `tail`.
