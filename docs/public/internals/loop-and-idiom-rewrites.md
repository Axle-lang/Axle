---
title: "Loop and idiom rewrites"
description: "The source-level rewrites Axle runs before codegen: peepholes, memset/memcpy loop recognition and other idiom transforms that cut work."
tags: ["internals", "optimization", "loops", "rewrites"]
---

# Loop and idiom rewrites

The compiler runs a set of source-level rewrites before any
machine code is emitted. Most of them are tiny — a **peephole**,
which swaps a small fixed pattern for a cheaper equivalent one
(`x * 1` → `x`).

A few are **idiom recognition** : the
compiler spots that a whole loop you wrote by hand *is* a
well-known operation (filling an array with a constant, copying one
buffer to another) and replaces it with the single, hand-tuned
machine routine for that operation.

None of these rewrites changes
the program's observable behaviour ; they exist so the optimiser
sees the simplest equivalent shape.

A quick vocabulary for the sections below:

- **peephole** — a local pattern → cheaper-pattern swap on a small
  window of code (`x + 0` → `x`).
- **idiom recognition** — spotting that a larger construct (a loop)
  matches a known operation and emitting the specialised form.
- **hoisting** — moving a computation *out* of a loop when its
  result is the same on every iteration, so it runs once.
- **strength reduction** — replacing an expensive op with a cheaper
  one that gives the same answer (`x * 8` → `x << 3`).

Axle integer arithmetic **wraps** modulo 2^bits, and `saturatingAdd`, `checkedAdd` and
their kin say otherwise. The compiler adds LLVM's `nsw` / `nuw`
to a `+` or `-` only where sema has proved that operation cannot overflow
and stamped that fact on it (the range engine's proof) — the flag turns an overflow into `poison`, and a
branch on poison is undefined, so the default is to claim nothing. The
proof is about the *operation*, not the value: a sum that lands back in
range can still have wrapped, so the flag needs the operands' signs, not
just the result's range.

## `memset` / `memcpy` recognition

A `for-of` loop whose body is a single element assignment can collapse
into one library call. The clearest case is a buffer-to-buffer copy:

```axle
use std::sys::process::argc;

fn main() : i32 {
    let n : i32 = argc() + 1;
    let a : i32[] = new i32[n + 1];
    var b : i32[] = new i32[n + 1];
    for (i of 0..n) { b[i] = a[i]; }
    return b[0];
}
```

The recogniser is a sema pass, not an LLVM heuristic : it rewrites the
loop into a single range copy (`b[0..n] = a[0..n]` in the HIR), which
codegen lowers to `@llvm.memcpy`. A constant fill
(`arr[i] = <byte-replicable literal>`) is rewritten the same way and
lowers to `@llvm.memset`.

Whether the bulk call reaches the module depends on the optimisation
level. At `-O0` no rewrite runs, and the loops are emitted as written —
the increment / compare / branch / store sequence is still there, one
turn per element. From `-O1` a recognised copy is a `@llvm.memcpy` in the
emitted module, and a fill that clears the gates below is a
`@llvm.memset`. If you are reading `--emit=llvm` output and expecting a
bulk call, check the optimisation level first : it is the usual reason
the intrinsic is absent.

Why it pays off is the shape of the emitted code. The hand-written
loop runs the whole increment / compare / branch / store machinery
*n* times ; the rewrite hands the same work to one call the C library
already implements with word-at-a-time stores and SIMD:

```text
   for (i of 0..n) { arr[i] = 0; }          →   memset(arr, 0, n * 4)

   BEFORE  (n turns of the loop)                AFTER  (one bulk call)
   ┌──────────────────────────┐                ┌──────────────────────────┐
   │ i = 0                     │                │ memset(arr, 0, n*4)      │
   │ loop:                     │                │  → word/SIMD stores,     │
   │   cmp  i, n  ; branch     │  n iterations  │    zero branches in user │
   │   store 0 → arr[i]        │  ───────────>  │    code                  │
   │   i = i + 1 ; jump loop   │                └──────────────────────────┘
   └──────────────────────────┘
   per-element: compare+branch+index+store       one call, hardware-tuned
```

The observable result is identical — the buffer ends up filled with
the same bytes — but the induction-variable bookkeeping that dominated
the scalar loop is gone.

The recognised body shape is tight : exactly one assignment per
iteration, the index is the loop induction variable (an affine shift
`a[i + d] = a[i + s]` with `d < s` is recognised as a `@llvm.memmove`),
and for a copy the two buffers must be provably distinct. Anything more
general — strided writes, multiple stores per iteration, computed
indices — stays as a scalar loop and the auto-vectoriser decides.

## Limitations

The bulk rewrite is gated, and the gates decide whether the call appears
at all:

- **A copy needs the two buffers provably distinct.** `@llvm.memcpy` is
  undefined on overlapping operands, and an array value is a pointer, so
  `let b = a; for i { b[i] = a[i]; }` would copy a buffer onto itself.
  The recogniser requires each side to be a bare local rooted at its own
  fresh allocation and never re-bound. A loop over a buffer taken as a
  **parameter** does not qualify — it stays an element loop.
- **A fill needs the whole written range provably inside the
  destination.** Collapsing the loop replaces a per-iteration
  bounds-checked store with one bulk write that carries no guard, so the
  rewrite fires only over a buffer whose extent the compiler knows
  statically. A fill over a buffer of runtime length keeps its scalar
  form and its per-element check.

When a gate declines, the loop is emitted as written. The auto-vectoriser
may still take it (see [auto-vectorised loops](#auto-vectorised-loops)),
and LLVM can fold a vectorised fill into `@llvm.memset` at `-O2` on its
own. The rewrite is an optimisation, never a correctness requirement : an
unrecognised loop runs element by element, which is always correct.

The check a declined rewrite keeps is not decoration : an out-of-range
index traps through `axle_panic_oob` rather than scribbling past the
allocation. A recognised copy keeps the trap as well — its bulk bounds
are checked against both buffers' lengths before the copy, in place of
the two per-iteration guards it replaced.

## Monotonic-break collapse

```axle
fn anyMatch(items : i32[], n : i32) : bool {
    var found = false;
    for i of 0..n {
        if (!found) {
            if (items[i] > 0) {
                found = true;
            }
        }
    }
    return found;
}
```

Loops whose body guard is a monotonic-flip bool (one that goes
`false → true` and never back) are rewritten so the post-flip
iterations exit at the top instead of running the body's phi
shuffles:

```axle
fn anyMatch(items : i32[], n : i32) : bool {
    var found = false;
    for i of 0..n {
        if (found) { break; }               // compiler-inserted
        if (items[i] > 0) { found = true; }
    }
    return found;
}
```

Same semantics, the compiler proves the body is a no-op after
`found = true`.

The rewrite declines unless the flag is a true monotonic flag and the
loop can be left early without changing what it computes:

- The loop is a `for-of`, or a C-style `for` whose header declares its
  own counter (`for (let i = 0; …)`) and whose update touches nothing
  else. A `while` or `do-while` never qualifies, because its counter
  moves in the body.
- The body must be wholly the `if (!flag) { … }` guard, with no side
  effect outside it.
- The flag is set to `true` and never reset to `false`, and its address
  is never taken. A closure that captures it disqualifies it too.

## Loop-invariant hoisting

A `let` at the top level of a loop body whose initialiser doesn't
depend on the iteration is computed once, in front of the loop:

```axle
fn shade(pixels : i32[], n : i32, w : i32, h : i32) {
    for i of 0..n {
        let area = w * h;    // w and h never change in the loop
        pixels[i] = area + i;
    }
}
```

becomes:

```axle
fn shade(pixels : i32[], n : i32, w : i32, h : i32) {
    let area = w * h;
    for i of 0..n {
        pixels[i] = area + i;
    }
}
```

The hoist fires only when it is provably invisible : the binding is a
by-value scalar that is never reassigned in the body, and the initialiser
is non-trapping with every operand defined outside the loop.

| Candidate | Hoists? |
|---|---|
| A pure-arithmetic tree | Yes — unless it divides or takes a modulo by a divisor that could trap: zero, or `-1` against the minimum integer. A literal divisor other than those two is safe to hoist. |
| A field read (`obj.field`) | Yes, but only when the body writes no memory at all — Axle has no alias analysis |
| A call to a function proven pure and non-throwing | Yes, on the same terms |
| An indexed load (`arr[k]`) or a raw dereference (`*p`) | Never, whatever the body does — both can trap on an invalid address, and the hoist would place the load unconditionally ahead of a loop that may run zero times |

The sweep runs top-down through the body, so a chain settles in one pass:
once `let a = w * h` moves out, a following `let b = a * scale` is
invariant too. An invariant subexpression buried inside a larger term is
also extracted, into a fresh temporary placed before the loop. The search
stays within plain arithmetic and locals: it never crosses a call, a
field access, an index or a `match`.

## Bounds-check and nullable elision

Every array or collection index is bounds-checked — an out-of-range
access aborts the process rather than reading wild memory. The compiler
carries an **integer-interval analysis** (a forward abstract interpreter
with a loop fixpoint) that proves, where it can, that an index already
sits in `[0, N)` — and drops the check when it does. Two things it can
prove:

- **A loop guard bounds the index.** A counted loop whose bound is the
  array's own length (`for (i of 0..arr.length)`) or a statically known
  length establishes `0 <= i < len`; a checked `arr[i]` in the body then
  compiles to a bare `getelementptr` with no trap. A bound unrelated to
  `arr.length` (`0..n`) keeps its guard.
- **A computed index is provably non-negative.** The analysis widens a
  loop-carried value against the bounds a modulus or a mask pins it to
  — `x % C` with a literal `C`, `x & mask` — instead of to infinity, so
  the interval stays tight through the loop fixpoint. A remainder is
  signed non-negative on its own when the divisor is a positive
  literal, so `seed % 16` used as an index is known `>= 0` and the
  `index < 0` half of the guard folds too.

The second one has a nice knock-on effect on a **nullable accessor** like
`ArrayList.get`, which returns `T | null` (`null` for an out-of-range
index). When the analysis proves the index in range, the `null` branch is
dead, so `list.get(i) ?? fallback` collapses: the `T | null` box, the
`?? fallback` select, and the conditional load all disappear, leaving a
plain indexed load — the shape a hand-written `arr[i]` would emit.

The whole analysis is **one-directional**: it only ever *removes* a check
it has proven redundant, never adds or weakens one. An index it cannot
bound keeps its guard and its `?? fallback` exactly as written — you lose
the cost, never the safety.

The interval analysis here bounds **each value on its own** (against
constants). A second, complementary analysis reasons **between
variables** — composing `i < n` and `n ≤ len` into `i < len`, and
carrying such a bound across a function call and out of how a
container was built. It removes the checks this per-value pass
cannot; see [Bounds-check elimination](../optimisations/bounds-checks.md).

## `abs` idiom — absolute-value after modulo

```axle
fn slot(e : i32) : i32 {
    var v = e % 16;   // a positive literal divisor ; srem may still go negative
    if (v < 0) { v = -v; }
    return v;
}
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

The branch really does disappear. For `let v = e % 100; if (v < 0)
{ v = -v; }`, `--emit=llvm` ends the computation with a single
intrinsic and no conditional jump over a negation:

```llvm
  ; … the `e % 100` remainder, computed into a value (the literal
  ; divisor is itself a multiply-shift, not a real `srem`) …
  %abs = call i32 @llvm.abs.i32(i32 <that remainder>, i1 false)
```

There is no `br i1` guarding a `sub 0, v` — the whole
`if (v < 0) { v = -v; }` collapsed into that one `@llvm.abs.i32`.

## Arithmetic peepholes

Constant folding and the peephole rewrites walk each expression
bottom-up — inner subtrees are simplified before their parents are
examined, so a cascade like `(x * 1) + 0` collapses in one walk.
They run before the safety walkers, which therefore analyse the
simplest equivalent shape ; the two strength-reduction rows run
after the walkers, alongside the other post-check passes:

| Pattern | Rewritten to | Notes |
|---|---|---|
| `x + 0` / `0 + x` | `x` | drops the no-op add |
| `x - 0` | `x` | `0 - x` folds to the unary `-x` instead |
| `x * 0` / `0 * x` | `0` | the surviving side must be a pure leaf so dropping it is safe |
| `x * 1` / `1 * x` | `x` | drops the no-op multiply |
| `x ^ 0` / `0 ^ x` | `x` | xor-identity |
| `x \| 0` / `0 \| x` | `x` | or-identity |
| `x ^ x` / `x - x` | `0` | both operands must be the same pure leaf |
| `x & x` / `x \| x` | `x` | idempotents — both operands pure leaves |
| `x == x` / `x != x` | `true` / `false` | self-compare of a pure leaf, non-float operands |
| `x / 1` | `x` | a divisor of 1 never traps |
| `x % 1` | `0` | the dividend must be droppable, so a bound check in it is kept |
| `0 - x` | `-x` | integers only: at `+0.0` the float forms differ in sign |
| `x << 0` / `x >> 0` | `x` | shift by zero |
| `-(-x)` / `~(~x)` | `x` | exact for wrapping integers and for IEEE floats |
| `!!b` / `!(!b)` | `b` | bool double-negation |
| `x * 2^n` | `x << n` | strength reduction, any width |
| `x / 2^n`, `x % 2^n` | `x >>> n` / `x & (2^n - 1)` | strength reduction, only when the dividend is proved `>= 0` |
| `<literal> <op> <literal>` | the folded value | with overflow checked against the promoted target type |

The "pure leaf" constraint matters: rewrites that drop one
operand can only fire when that operand has no observable side
effect (a `Call` could still be load-bearing, even if its return
value would have been multiplied by zero).

Strength reduction is visible in the smallest possible program : a
function that returns `x * 8` is rewritten to a shift rather than a
multiply. The rewrite is a HIR transform, so it runs from `-O1` up: at
that level the body under `--emit=hir` reads `x << 3`, and the emitted
module carries the matching instruction —

```llvm
  %shl = shl i32 %x, 3        ; x * 8  →  x << 3
```

— with no `mul` left in that body.

## Common-subexpression elimination

Within a single block, a pure-arithmetic subexpression that
appears more than once is computed into a temporary and reused:

```axle
fn total(r : i32) : i32 {
    return (r * 3) + (r * 3);    // r * 3 written twice
}
```

becomes:

```axle
fn total(r : i32) : i32 {
    let t = r * 3;               // computed once
    return t + t;
}
```

A candidate must be a non-trivial pure-arithmetic tree over locals,
parameters and literals — no memory reads, calls, or allocations —
and a division or modulo in it must be one that cannot trap: a float
division, a literal divisor other than `0` and `-1`, or a divisor proven
at least `1` (materialising it early must not move a divide-by-zero
trap).

The search also looks inside an index,
a call's arguments, a cast or a field's receiver, so `a[r * 3]` and
`f(r * 3)` share their `r * 3`. The pass does not run on the language
server's path.

Its operands must be **stable across
the occurrences that are merged**: a candidate is only merged among
the occurrences that all precede the first write to any of its
operands, so the reuse window is write-free.

The sharing is per-block:
a value repeated across two different blocks is not shared, and each
nested block runs its own elimination.

A temporary left with a
single use is swept up by dead-code elimination right after.

## Dead-code elimination

A fixed-point pass drops bindings whose initialiser is pure and
whose reads were eliminated by earlier rewrites. Function calls
are preserved (their side effects might be load-bearing) ; the
walker only removes locals that the analysis proves contribute
nothing observable.

## Trivial inlining

A function whose whole body is one `return` is substituted at every call
site when the returned expression is either:

- a pure arithmetic expression over literals, locals and parameters, with
  no memory access at all; or
- a struct literal whose every field is a read of a field or an element,
  or arithmetic over such reads, when the struct owns nothing.

Methods are included when the class's method table names their body. Every
argument must be pure, so a parameter read twice can be duplicated. A
scalar accessor such as `size()` or `get(i)` keeps its call, because the
bounds and nullable analyses model the accessor at the call site.

Two separate mechanisms fold these calls, and they run at different
times. Codegen stamps `inlinehint` off the function's inline hint from
`-O1` up, so LLVM's inliner weighs the call sites whether
this pass ran or not. This pass is the sema half — a post-check
transform, off at the `-O0` floor — and what it buys is not the call
overhead but the shape the later passes see.

The inliner runs **after** the ownership and exception walkers so
substituted bodies cannot bypass safety checks: the walkers see
the user's original indirection, then later passes
(strength-reduction, dead-code elimination, slot classification)
get to work on the post-inline shape.

The LSP path disables trivial inlining (`TrivialInlining::Disabled`)
so hover / goto-definition still resolve to the original call
shape — substituted bodies would erase the call site the user is
asking about.

## Auto-vectorised loops

An element-wise loop whose every read and write goes through the
same index —

```axle
fn addInto(c : i32[], a : i32[], b : i32[], n : i32) {
    for i of 0..n {
        c[i] = a[i] + b[i];
    }
}
```

— is rewritten into a SIMD main loop that processes a full vector
of elements per step, plus a scalar tail for the remainder.
Because each lane reads and writes only its own column, the
rewrite is sound even when the destination aliases a source, and
the SIMD shape is guaranteed rather than left to the LLVM cost
model.

The recognised shapes are element-wise:

- a same-index store (`d[i] = …`) built from `+ - *`, negation, shifts by a count the
  loop never changes, a conversion between integer types, from a signed integer of up to 32 bits or an unsigned one of up to 16 into a
  float, or between `f32` and `f64`, and division or remainder by a non-trapping literal;
- the same store chosen by a condition, written as an `if` / `else` that
  stores on both sides or as a ternary;
- a reduction into a scalar local (`sum = sum + a[i]`, a running minimum
  or maximum): integer always, floating point only under `@float(fast)`.

Shifted-index stencils (`a[i-1]`), `%` by a divisor that could trap, and a
shift by a count that changes per element are **not**
covered by this guaranteed rewrite. The rest
stay scalar and get unroll / vectorise hints that LLVM's own
pipeline may act on. The full story — the exact eligible shapes,
the `@vectorize` / `@unroll` annotations, the CPU-dispatch
machinery — lives in the
[vectorisation chapter](../vectorisation/simd.md).

## SSA-vs-stack-slot classifier

Locals and parameters that are never reassigned and never have
their address taken are kept as direct SSA values — they never
materialise as a stack slot. Aggregates (arrays, tuples, by-value structs)
keep one, because their element and field accesses need a base pointer.
The remaining (mutable or
address-taken) bindings get one. The classifier runs **last**,
after every other rewrite, so it sees the final post-inline
shape — a binding that looked mutable before inlining may be
proven single-write after the substituted body lands.

Result : the entry block's slot count stays minimal, and LLVM's
`mem2reg` at `-O1+` has almost nothing left to do. On the
generated IR side, a tight loop that operates on local scalars
shows up as pure SSA register traffic with no `alloca` in sight.

## Upsert fusion — one probe where the source spends two

The counting idiom reads a key, then writes it back:

```axle
use std::collections::HashMap;

fn bump(counts : HashMap<string, i32>, w : string) {
    let c = counts.getOrDefault(w, 0);
    counts.put(w, c + 1);
}
```

Written that way it hashes `w` twice, walks the probe chain twice, and compares
the key twice — for one logical update. On an update-heavy workload the second
probe is a large share of the work, and no allocator work touches it, so
nothing about allocation can remove it.

The compiler fuses the pair into a single probe plus a branch on whether the key
was found:

```text
let __slot = counts.<probe>(w);              // the only probe
let c      = counts.<slot_read>(__slot, 0);  // addresses the slot, no probe
let __upd  = c + 1;                          // evaluated once
if (__slot >= 0) { counts.<slot_write>(__slot, __upd); }
else             { counts.<insert>(w, __upd); }
```

`c` keeps its identity, so every later use of it goes on working unchanged.

The update value is computed once, before the branch, and the miss arm then
re-reads the key for its insert. An update value that **rebinds** the key or the
container is therefore declined: after `counts.put(w, w = other)` the miss arm
would insert under the rebound key, where the source inserted under the one the
probe saw. A write it performs on any other local is fine — the refusal is about
the two names the fused form re-reads.

### Why your container gets this too

The rewrite matches **no method names**. A container declares which of its
methods play the five parts — `probe`, `slot_read`, `slot_write`, `lookup`,
`insert` — with `@upsert("…")` on each, and the compiler reads the declaration:

```text
class MyMap<K, V> {
    @upsert("probe")      fn find(self, key : K) : i64 { … }
    @upsert("slot_read")  fn at(self, slot : i64, fallback : V) : V { … }
    @upsert("slot_write") fn store(mut self, slot : i64, value : V) : void { … }
    @upsert("lookup")     fn read(self, key : K, fallback : V) : V { … }
    @upsert("insert")     fn write(mut self, key : K, value : V) : void { … }
}
```

The standard library's `HashMap` earns the fusion because it declares these:
`__locate` is the probe, `__valueAtOr` the slot read, `__setValueAt` the slot
write, `getOrDefault` the lookup and `put` the insert. Any container of yours
that declares the five roles earns the same fusion. Renaming `getOrDefault`
changes nothing; removing the annotation costs a probe and nothing else.

The slot stays valid across the read and the write because the compiler
**proves** it, not because the annotation says so. A declaration names which
method plays a part; it carries no authority over whether that method rehashes,
and one that did would have the fused form write through a stale index into a
freed buffer. So the two methods that run with the slot live are checked: their
bodies must store no whole field, allocate nothing, free nothing, and call
nothing that fails the same test.

```text
probe   ─▶ hands the index out          ─▶ free to rehash
slot_read  ─┐
            ├─ run with the index live  ─▶ must be proven
slot_write ─┘
insert  ─▶ runs on the arm with no index ─▶ free to rehash
```

A container whose `slot_write` writes a field is simply left alone — two probes
instead of one, never a bad write. What the roles still assert on your word is
semantic: that `probe` names the slot `lookup` would have read, and that
`slot_write` targets an occupied one.

A second saving falls out without being aimed at. Inserting a `string` key into a
container that takes ownership of it costs a copy; because the fusion leaves the
insert in the `else` arm, the pass that inserts that copy places it there — on
the miss path only. An update to a key already present stops paying for it.

## Limits / Uncabled

| Feature | State | Detail / workaround |
|---|---|---|
| Vectorising stencils, `%` by a variable, shifts by a per-element count | Not covered by the guaranteed rewrite | They stay scalar. |
| Floating-point reductions | Vectorised only under `@float(fast)` | Integer `sum = sum + a[i]` reductions vectorise unconditionally; for floats, opt in with `@float(fast)` or write a manual `f64x4` accumulator. |
| Monotonic break for `while` and `do-while` | Not built | Write the loop as a `for`, with its own counter. |
| Hoisting `arr[k]` or `*p` out of a loop | Never | Both can trap, and a loop may run zero times. Keep them in the loop. |
| Bounds check elision for an index read out of an array | Not elided | Nothing states the range of the stored value, so the check stays. Bound the value with `% length` or a loop guard. |
| Inlining a scalar accessor such as `size()` | Keeps its call | The bounds and nullable analyses need the call. LLVM may still inline it. |
| Bulk `memset` / `memcpy` over a buffer of runtime length or a parameter | Declined | The loop runs element by element with its per-element check. |
| Bulk fill/copy beside a statement that writes the range bound or the fill value | Declined | The compiler does not order such a write against the single read of the bound and of the fill value, so a sibling that moves either keeps the loop scalar. |

## See also

- [Escape analysis and promotion](../memory/escape-and-promotion.md) — the
  other rewrite that moves allocations off the heap.
- [Arithmetic strength reduction](../optimisations/arithmetic.md) —
  the user-facing view of the division and peephole rewrites, in the
  optimisations census.
- [Inlining and tail calls](./inlining-and-tail-calls.md) — when
  the compiler stamps `alwaysinline` / `inlinehint` / `tail`.
- [Compiler internals overview](./README.md) — index of all
  internals pages.
- [Concept index](../language/concept-index.md) — every optimisation
  cross-linked.
