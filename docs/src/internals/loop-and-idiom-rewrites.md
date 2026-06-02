# Loop and idiom rewrites

The compiler runs a set of source-level rewrites before any
machine code is emitted. Most of them are tiny — a peephole that
turns one expression into a cheaper one — but a few rewrite whole
loops into single library calls. None of them changes the
program's observable behaviour ; they exist so the optimiser
sees the simplest equivalent shape.

## `memset` / `memcpy` recognition

Two `for-of-range` patterns collapse into a single library call :

```axle
// Constant fill — lowers to one `memset`.
for (i of 0..n) { arr[i] = 0; }

// Element copy between distinct buffers — lowers to one `memcpy`.
for (i of 0..n) { dst[i] = src[i]; }
```

The fill byte and byte count are pre-extracted at compile time
and emitted as the matching LLVM intrinsic — `@llvm.memset.*` for
the constant fill, `@llvm.memcpy.*` for the buffer-to-buffer
copy. Small constant byte counts (≤ 64 bytes, fixed threshold)
route through `@llvm.memcpy.inline.*` / `@llvm.memset.inline.*`
so LLVM expands them inline as a fixed load+store sequence
instead of calling libc `memcpy`.

The recognised body shape is tight: exactly one assignment to
`arr[i]` per iteration, the index is the loop induction variable
(no offset arithmetic), the source/destination buffers are
distinct pure expressions. Anything more general — strided
writes, multiple stores per iteration, computed indices — stays
as a scalar loop and the auto-vectoriser decides.

A `for (i of 0..N) { arr[i] = 0; }` that follows a fresh
`T[N]` declaration is dropped entirely — the underlying `calloc`
already zeroed the buffer, so the fill loop has no observable
effect.

## Monotonic-break collapse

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
    if (found) { break; }                   // compiler-inserted
    if (predicate(items[i])) { found = true; }
}
```

Same semantics, the compiler proves the body is a no-op after
`found = true`.

## `abs` idiom — absolute-value after modulo

```axle
let v = e % c;        // c > 0 literal ; srem may yield a negative result
if (v < 0) { v = -v; }
```

The "modulo then absolute-value" shape — common in LCG-style PRNGs
fed into a positive array index — collapses to a single
`abs(e % c)` builtin call, which lowers to `@llvm.abs.iN` (one
instruction, no branch). The assign-form
`v = e % c; if (v < 0) { v = -v; }` (binding declared earlier)
is recognised too. The negation form `0 - v` is accepted in
addition to the unary `-v`; an `else` arm on the `if` disqualifies
the pattern (a different value could be written on the negative
path).

Soundness gates : the dividend must be a signed integer
(`i8` / `i16` / `i32` / `i64`) and the divisor must be a positive
integer literal — signed `srem` is undefined on zero, and the
`srem(x, c) ∈ [-(|c|-1), |c|-1]` range proof only holds for
`c > 0`. The transform does **not** fire on a bare
`if (v < 0) { v = -v; }` whose `v` came from somewhere other than
`srem` against a positive literal.

## Arithmetic peepholes

Constant folding + peephole rewrites run together to fixed-point
(repeated until no rule fires) before the safety walkers run, so
subsequent passes work on the simplest equivalent shape :

| Pattern | Rewritten to | Notes |
|---|---|---|
| `x + 0` / `0 + x` | `x` | drops the no-op add |
| `x - 0` | `x` | RHS-only — `0 - x` is unary negation, kept as-is |
| `x * 0` / `0 * x` | `0` | the surviving side must be a pure leaf so dropping it is safe |
| `x * 1` / `1 * x` | `x` | drops the no-op multiply |
| `x ^ 0` / `0 ^ x` | `x` | xor-identity |
| `x \| 0` / `0 \| x` | `x` | or-identity |
| `x ^ x` / `x - x` | `0` | both operands must be the same pure leaf |
| `x & x` / `x \| x` | `x` | idempotents — both operands pure leaves |
| `x == x` / `x != x` | `true` / `false` | self-compare, pure leaves |
| `!!b` / `!(!b)` | `b` | boolean double-negation |
| `x * 2^n` | `x << n` | strength reduction, signed widths |
| `x / 2^n`, `x % 2^n` | `x >> n` / `x & (2^n - 1)` | strength reduction, unsigned-safe cases |
| `<literal> <op> <literal>` | the folded value | with overflow checked against the promoted target type |

The "pure leaf" constraint matters: rewrites that drop one
operand can only fire when that operand has no observable side
effect (a `Call` could still be load-bearing, even if its return
value would have been multiplied by zero).

## Dead-code elimination

A fixed-point pass drops bindings whose initialiser is pure and
whose reads were eliminated by earlier rewrites. Function calls
are preserved (their side effects might be load-bearing) ; the
walker only removes locals that the analysis proves contribute
nothing observable.

## Trivial inlining

Functions with a one-statement `return <leaf>` body get inlined
at every call site even at `-O0`. "Leaf" here means: a literal,
a local, a parameter, a field access, or a pure arithmetic
expression over the above — anything where the cost of duplicating
the body at the call site is no worse than the call overhead.

The inliner runs **after** the ownership and exception walkers so
substituted bodies cannot bypass safety checks: the walkers see
the user's original indirection, then later passes
(strength-reduction, dead-code elimination, slot classification)
get to work on the post-inline shape. Multi-hop trivial chains
(`fn a(x) = b(x); fn b(x) = x + 1`) collapse in one walk —
substitution is iterative over the precomputed trivial-bodies map.

The LSP path disables trivial inlining (`with_inline_trivial(false)`)
so hover / goto-definition still resolve to the original call
shape — substituted bodies would erase the call site the user is
asking about.

## SSA-vs-stack-slot classifier

Locals and parameters that are never reassigned and never have
their address taken are kept as direct SSA values — they never
materialise as a stack slot. The remaining (mutable or
address-taken) bindings get one. The classifier runs **last**,
after every other rewrite, so it sees the final post-inline
shape — a binding that looked mutable before inlining may be
proven single-write after the substituted body lands.

Result : the entry block's slot count stays minimal, and LLVM's
`mem2reg` at `-O1+` has almost nothing left to do. On the
generated IR side, a tight loop that operates on local scalars
shows up as pure SSA register traffic with no `alloca` in sight.

## See also

- [Escape analysis and promotion](../memory/escape-and-promotion.md) — the
  other rewrite that moves allocations off the heap.
- [Inlining and tail calls](./inlining-and-tail-calls.md) — when
  the compiler stamps `alwaysinline` / `inlinehint` / `tail`.
- [Compiler internals overview](./README.md) — index of all
  internals pages.
- [Concept index](../language/concept-index.md) — every optimisation
  cross-linked.
