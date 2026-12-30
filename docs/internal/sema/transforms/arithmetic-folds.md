# Arithmetic folds — const_fold + peephole + strength_reduce + abs_idiom + mersenne_modulo

**What.** Five passes that rewrite arithmetic in the HIR into a simpler
equivalent before any code is emitted.

**Why.** Every rewrite must preserve the program's values exactly, including on
wrapping and on NaN.

**How to read it.** One section per pass. Four are transforms; the fifth,
[`mersenne_modulo`](#mersenne_modulo), is a rewrite row of the **analyses** table,
because the fact it needs does not exist until `range` has run.

They come in two flavours:

| Flavour | What it does |
|---|---|
| **Fold** | evaluate or simplify an expression whose result is already known (`2 + 3` → `5`, `x * 1` → `x`) |
| **Reduce** | replace an expensive operation with a cheaper one that gives the same answer (`x * 8` → `x << 3`) |

`const_fold`, `peephole` and `abs_idiom` run in the pre-check schedule;
`strength_reduce` runs in the post-check schedule, after
`auto_vectorize`.

```text
Pre-check    const_fold ─▶ peephole ─▶ abs_idiom       (shape the source)
Post-check   … ─▶ auto_vectorize ─▶ strength_reduce    (cheaper shapes)
```

## `const_fold`

`hir_passes/numeric/const_fold.rs` folds two things:

- pure literal **integer** arithmetic (`2 + 3` becomes `5`);
- a conversion of a constant into a float (`fold_literal_float_cast`): an integer
  literal cast to `f32`/`f64` becomes that float literal, and an `f64` literal
  narrowed to `f32` is rounded once.

A conversion that cannot represent the value exactly, or whose operand is not a
constant, stays a `Cast`. Any expression with a non-literal operand is left alone.
Strings are not this pass's: see
[String concatenation](#string-concatenation-is-folded-at-lowering).

Its pre-check row is `PassTier::Lower` and declares the drop plan: the pass
reports a change only when a fold makes an allocation's count or fill constant,
the one fact `alloc_routing` reads from it.

A `const x : iN = <init>` binding whose `init` is const-foldable (any tree
`int_eval::try_eval` evaluates, not only a bare literal — e.g. `const K =
2 * 8`) is recorded, so later `Local(x)` references fold to the value. The
value must fit the binding's declared integer type, or it is not recorded
(a substitution that overflowed the type would miscompile).

On the codegen path (`LetPropagation::Substitute`) a read of an integer
top-level global becomes the literal sema stamped on its `HirGlobal`, under the
same fit rule. Every global is a constant — `HirLValue` has no `Global`
variant — so `for (i of 0..N)` and `a[base + i * K]` reach every later pass as
the literal loop they are: the vectoriser's bound gate and the bounds hoist's
stride reader see one spelling of a constant and read no globals table. The
editor path (`ConstOnly`) leaves the name standing, as it does for a `let`, so
hover still resolves it.

### String concatenation is folded at lowering

Not a pass: `hir_builder/expr/coerce/string_concat.rs` builds every
`StringConcat` (a `+` chain or an interpolation) in normal form, at every `-O`.

- **Flat.** A nested concatenation on either side is spliced, so
  `a + b + c` is one three-part node (codegen joins it with the single-pass
  `axle_string_concat_n`). Operands keep their left-to-right order and are
  evaluated once.
- **Constant runs merge.** Adjacent constant parts become one `StringLiteral`:
  `"a" + "b"` → `"ab"`, `"a/" + 3 + x + ".wav"` → `["a/3", x, ".wav"]`.
- **What is constant.** String literals, `i32` / `i64` literals (decimal,
  `-` sign, no padding, as `__i32ToString` / `__i64ToString` render them) and
  `bool` literals (`true` / `false`). Floats, chars and narrower integers go
  through the runtime stringifier.
- **Ownership.** An all-constant concatenation is a borrowed static literal,
  never freed; any other node still yields an owned buffer.

### The second turn — `const_fold_cleanup`

The catalogue runs once more in the post-check schedule, as the
`PassTier::Optimise` row `const_fold_cleanup`. `inline_trivial` substitutes an argument for its parameter
verbatim, so a callee body `a + k` reached with `x` and `0` yields `x + 0`, and
`2 + k` with a const-propagated `3` yields `2 + 3` — shapes neither the
pre-check `const_fold` nor the pre-check `peephole` ever saw.

What separates the two runs is the **position**, not the pass. Before the
checks, freezing an allocation's count is free: no plan exists to invalidate.
Here the plan is drawn, and a frozen count can move the buffer to the frame
while a `FreeArray` already stands for it.

This turn therefore leaves every
tier-deciding operand alone, and that costs it nothing — the `x + 0` and
`2 + 3` that `inline_trivial` created are untouched by the refusal.

## `peephole`

`hir_passes/numeric/peephole.rs` — expression rewriting patterns.

| Pattern | Rewrite |
|---|---|
| `x + 0` / `x - 0` | `x` |
| `0 - x` | `-x` (integer only) |
| `x * 1` / `1 * x` | `x` |
| `x * 0` / `0 * x` | `0` |
| `x / 1` | `x` |
| `x % 1` | `0` (purity-gated) |
| `x \| 0` / `x ^ 0` | `x` |
| `x & 0` | `0` |
| `x & -1` | `x` |
| `x \| -1` | `-1` (purity-gated) |
| `x & x` / `x \| x` | `x` |
| `x ^ x` | `0` |
| `x << 0` / `x >> 0` | `x` |
| `x == x` / `x != x` | `true` / `false` (purity-gated) |
| `x < x` / `x > x` | `false` (idem) |
| `x <= x` / `x >= x` | `true` (idem) |
| `-(-x)` / `~(~x)` | `x` |
| `b == true` / `b != false` | `b` |
| `b == false` / `b != true` | `!b` |
| `b && true` / `b \|\| false` | `b` |
| `b && false` / `b \|\| true` | `false` / `true` (purity-gated) |
| `!(x < y)` | `x >= y` (integer comparisons only; De Morgan is unsound under IEEE NaN ordering) |
| `c ? x : x` | `x` (purity-gated) |
| `x - x` | `0` (purity-gated) |
| `x ?? c` | branchless `select` (when `c` is side-effect-free and non-trapping; stamps `NullCoalesce.branchless`) |
| `!!b` | `b` |
| `a.eq(b).movemask()` | one `VectorOp::EqMovemask` node (integer lanes) |
| `(x as N) as M` | `x as M` (both hops truncating) |
| `(a as W) <OP> (b as W)` | `a <OP> b` (widened past every operand) |

The catalogue runs bottom-up: `try_rewrite_in_place` visits children before
the node, so `(x + 0) * 1` collapses to `x` in one pass.

`vector.rs` folds the `eq`/`movemask` pair into one node — the pair's `sext` to the lane width and
the `icmp slt v, 0` back down are both the identity against a comparison result,
so only integer lanes qualify.

`narrow.rs` owns the two casting folds: the
double truncation `(x as N) as M → x as M` is exact because a truncation keeps
the low bits and consults no sign; the widened comparison
`(a as W) <OP> (b as W) → a <OP> b` fires only when each side is a widening of
one common narrower type (or a literal that type represents) *and* the widening
is sign-consistent with the predicate — its full condition lives in the file.

### Order of the gates

`try_rewrite_in_place` tries its folds in a fixed order, because a node's type
decides which arm may read it.

| Gate | Why it sits there | What goes wrong otherwise |
|---|---|---|
| vector and narrowing folds first | they match a `Call` typed `i32` and a cast, which no scalar arm reads; a narrowed comparison stays a `CmpBinary` | the catalogue never sees them |
| `c ? x : x` and `x ?? c` before the type gates | a ternary is typed by its branches, not bool; `??` turns branchless only when the fallback is droppable | the fold is skipped, or a trapping fallback runs on the non-null path |
| bool patterns before the integer gate | they hold whatever the operand type | a bool pattern is skipped as non-integer |
| `-(-x)` before the integer gate | double negation is exact on IEEE floats, NaN payloads and ±0.0 included | floats keep a pair of negations |
| `!cmp` inverts before `!!b` collapses | `!(!cmp)` then folds in two bottom-up visits | one fold is left for another pass |
| inversion and the reflexive fold are non-float only | `!(x < y)` is true for a NaN `x` and `x >= y` is not; `x == x` is false for a NaN | a changed result on NaN |

`-1` is the all-ones mask at every gated width, since an `IntLiteral` is stored
sign-extended. A fold that erases an operand needs it droppable; `x - x`,
`x & x`, `x | x` and `x ^ x` need a pure leaf.

### Where the catalogue is worth having

It stops at simplifications LLVM's instcombine also performs. The pre-check
`peephole` row is `PassTier::Lower`: every row of that table is, by position
ahead of the checks, so it runs at every `-O`. Its post-check copy,
`peephole_cleanup`, is `PassTier::Optimise` and may be left out without
changing a diagnostic.

The purchase is handing one canonical
shape to the **sema** passes behind it — `licm` and `cse` hoist and share one
spelling rather than several, `three_way`'s fold leaves a `CmpBinary` for
`scalar_signedness` to stamp, and `--emit=hir` reads as what the program means.

What it catches that the const-folder cannot is the identity whose operand is a
variable (`x * 1`, `x + 0`): neither side is a literal, so there is nothing
there to evaluate.

### `three_way` — `compare(a, b) <OP> 0` → `a <OP> b`

`hir_passes/numeric/peephole/three_way.rs`, a sibling file of the catalogue. The
builtin `compare(a, b)` (the introsort driver, -1/0/1) compared against a
literal `0` on either side folds to the direct comparison of its operands —
the mirror `0 <OP> compare(a, b)` flips the predicate. One `icmp` replaces
the three-way lowering's two `icmp` + two `zext` + `sub` + `icmp`, which is
what matters at `-O0`, where LLVM runs no instcombine.

```text
before   CmpBinary(Lt, Call(compare, [a, b]), IntLiteral 0)
after    CmpBinary(Lt, Local(a), Local(b))
```

Gated to same-typed integer operands, the domain where the builtin's result
and the direct predicate agree exactly. Refused:

| Operand | Why it is refused |
|---|---|
| **float** | `compare` is a NaN-last total order, `fcmp` is IEEE — `NaN == NaN` differs |
| **char** | the builtin lowers `char` unsigned while a synthesised `CmpBinary` is stamped `Signed`, so the two diverge above `2³¹` |
| **string / bool / user** | sema lowers no `<` on them; the call must survive |

Mixed operand types are refused too.

The identity is the builtin named `compare` — a `HirCallTarget::Builtin`
alone, so a user function of that name never reaches the fold — and the
fold assumes that builtin is the three-way order `fn_name::COMPARE`
documents.

The synthesised `CmpBinary` carries a `Default` `signedness`:
the witness is `scalar_signedness`'s to stamp, and that analysis runs after
every post-check transform.

The order is cross-table (no `requires` edge
can express it), so `whole_order` pins `peephole_cleanup` ahead of
`scalar_signedness` by position.

The comparison folds are gated to non-float operands: NaN makes `x == x`
false, `x != x` true, and every ordered predicate false. Negation is
exempt — it flips the sign bit, so `-(-x)` restores the bit pattern even
for NaN and ±0.0. `0 - x → -x` is integer-only: at `x = +0.0` the float
`0.0 - x` is `+0.0` while `-x` is `-0.0`.

The purity gate is `is_droppable_arith` in `hir_passes/numeric/peephole.rs`.
It accepts literals, locals, params and `self`, recursively through `Unary`,
`ArithBinary`, `CmpBinary` and `BitBinary`, and it refuses every integer
`Div` / `Mod` (those can trap on a zero divisor, which is an observable
effect).

It refuses `Field`, `Index` and `Call` outright. The identity
rewrites that keep their operand (`x + 0`, `x * 1`) use the weaker
`is_pure_arith_leaf`, which the inliner shares.

The refusal ignores the division's `DivGuard` stamp, where
`HirExpr::can_be_discarded` (used by `dce`) reads it.

The two agree today:
the stamp is written by the analyses, which run after both peephole rows, so
every division these rewrites meet is still `Checked`. The blanket refusal is
kept so that an early stamp cannot make a trapping division disappear.

The gate guards the rewrites that *drop* an operand: `x % 1 → 0` may only
erase a droppable `x` (an impure one might carry a bound check or call),
`c ? x : x → x` may only drop a droppable `c`, and `x == x → true` only when
`x` can't throw or side-effect.

## `abs_idiom`

`hir_passes/numeric/abs_idiom.rs` — statement-level pattern, seen wherever an
LCG-style PRNG feeds a positive array index:

```axle
let v = e % c;          v = e % c;
if v < 0 { v = -v; }    if v < 0 { v = -v; }
```

Both collapse to one statement whose RHS is `Call(Builtin(abs), [e % c])`;
codegen routes `Builtin(abs)` to `@llvm.abs.iN`. The matching lives in sema — the
source-level pair is what is recognised — and codegen sees only the rewritten
form.

Three gates, all required, all declining toward leaving the `if` (a branch)
rather than accepting a shape outside them (a wrong value):

- the induction variable's HIR type is a signed integer (`i8` / `i16` / `i32` /
  `i64`) — unsigned and float modulo do not share abs semantics;
- the divisor is a *positive* integer literal — srem is UB at `c == 0`, and the
  proof that `srem(x, c) ∈ [-(|c|-1), |c|-1]` never reaches `INT_MIN` (so
  `@llvm.abs` with `is_int_min_poison = false` is safe) holds only for `c > 0`;
- the negation is `0 - v` or `-v`, with no `else` / `else if` — either could
  write a different value to `v`.

A pre-check row sharing the `peephole` toggle with its two sibling
canonicalisers. It carries no fact past itself, so a program that skips it
computes the same values through the branch; its `PassTier::Lower` records the
position ahead of the verifiers, not a dependency.

## `strength_reduce`

`hir_passes/numeric/strength_reduce.rs` — substitutes expensive ops with cheaper ones.
Gated to integer types (`HirType::is_integer`), signed and unsigned.

| Pattern | Rewrite |
|---|---|
| `x * 2^k` | `x << k` |
| `x * -(2^k)` | `-(x << k)` |
| `x * -1` | `-x` |
| `x * 1` | `x` (never the degenerate `x << 0`) |
| `x + x*c` / `x*c + x` | `x*(c+1)` (then folds to `x << k` when `c+1` is a power of two) |
| `x - x*c` / `x*c - x` | `x*(1-c)` (same fall-through into the `mul → shl` rewrite) |
| `x as T` where `T == typeof(x)`, `Reinterpret` | `x` (identity bitcast elided; any type, checked ahead of the integer-width gate) |
| `x / 2^k`, dividend proven ≥ 0 | `x >>> k` |
| `x % 2^k`, dividend proven ≥ 0 | `x & (2^k − 1)` |

A before/after pair, for the shift family:

```text
let y = x * 8    (source HIR, ArithBinary Mul)
let y = x << 3   (after strength_reduce, BitBinary Shl)
```

The negative rewrites are exact because Axle's `*` wraps in two's
complement — codegen emits a bare `mul`, no `nsw` / `nuw`, no trap — so
`x << k` already computes the product mod 2^n and negating it is exact
mod 2^n, `i64::MIN` included. `x * 0` is left to `peephole`, which owns
the purity gate that decides whether `x` may be erased unevaluated.

The pass runs **after** `auto_vectorize`: `build_vec` has no `BitBinary`
arm and codegen's `ops::bit` has no vector path, so reducing `s[i] * 2`
to `s[i] << 1` upstream would leave the loop scalar.

`Div(x, 2^k)` → `x >>> k` and `Mod(x, 2^k)` → `x & (2^k − 1)` are rewritten
**only on a dividend proven ≥ 0**: an unsigned dividend (answered by its
type), a non-negative literal, or a local `relational::proven_nonneg_locals`
proves under `NonnegPremise::ValuesOnly`: a proof that holds on every run. The
division premise is values-only, and loop counters are refused on purpose.

The bounds elisions also accept a loop counter stepped by a small constant, on the
premise that no run steps it past its type's top; this pass does not, because
`+` wraps and a counter started near the top is negative after one step
(`tests/samples/compile_pass/integers/wrapped_counter_divides_with_signed_rounding.axle`).

The guard is what makes the rewrite exact: signed division rounds toward zero
while `ashr` rounds toward negative infinity, and the two agree only where the
dividend cannot be negative. With no such proof the `Div` / `Mod` is left
standing for LLVM's instcombine. No dedicated rewrite covers the
`(x % k).abs()` shape (see [Limits / Uncabled](#limits--uncabled)).

A **constant non-power-of-two** divisor (`x / C`, `x % C`) is not handled here:
codegen's `ops::const_div::const_int_div_strength_reduce` already lowers it to an
exact magic-multiply at every opt level (the number theory lives in
`axle_common::strength_reduce::signed_magic_64`), so a second producer would be
a drift channel for the same sequence.

The pass is `PassTier::Optimise`. For the shift family that makes it redundant
with instcombine, kept so the cheaper shape is in the HIR the later sema passes
and `--emit=hir` read.

The `Div` / `Mod` family is not redundant: it rests on the
per-body non-negativity set shared with `index_signedness`, a proof that reaches
LLVM only as the rewrite itself, so dropping the pass costs the proof — and
costs nothing else, since the `Div` / `Mod` left standing is the shape codegen
lowers on every other path.

## `mersenne_modulo`

`hir_passes/numeric/mersenne_modulo/` — `x % M` with `M = 2^k - 1` a literal
(`seed % 2147483647`, `x % 255`) on a dividend `range` proved to be inside a
window where a mask, a shift, an add and one conditional subtract compute the
same value.

```text
before   x % M
after    (s - (s >= M ? M : 0)) & M      where s = (x & M) + (x >>> k)
```

A remainder by a constant lowers to a widening multiply by a reciprocal, and in
a generator that feeds each result into the next draw that latency is the
critical path.

The fold replaces it with operations a core executes in a handful
of cycles. Sema proves the window, which is what licenses the fold.

The outer `& M` changes no value. It records that the result has no bit above
the divisor's width, which is what a later remainder by a runtime divisor needs
to stay the unsigned instruction: the `urem` this fold replaces was visibly
non-negative to the back end, and the select-and-subtract is not.

### Why it is exact, and where it stops

Write `x = h * 2^k + l` with `l = x & M` and `h = x >> k`. Because
`2^k == 1 (mod M)`, `x == h + l (mod M)`. One conditional subtract reduces a sum
in `[0, 2M - 1]` exactly (a sum equal to `M` becomes `0`), so the fold is right
while `h + l <= 2M - 1`:

- for `h <= M - 1` it holds for every `l <= M`;
- at `h = M` it holds for `l <= M - 1` and fails at `l = M`, where the sum is
  `2M` and the subtract leaves `M` instead of `0`.

The first failing dividend is `M * 2^k + M = 2^(2k) - 1`, so the fold is exact
for every `0 <= x <= 2^(2k) - 2` and for no larger window. `MersenneDivisor`
(`mersenne_modulo/divisor.rs`) holds that bound; the unit tests check the whole
window value by value for `k = 2..=8`, check that the value one past it is
wrong, and walk boundary and pseudo-random dividends for `2^31 - 1`, against a
reference evaluator of the emitted nodes.

### What it acts on

The proof is the interval `range` stamps on the dividend of the `Mod`
(`DivFacts::lhs_range`) and nothing else. The gate admits a site when all of
these hold:

- the divisor is a literal `2^k - 1` with `k >= 2` and `k` below the type's
  width, and the dividend and the result are one integer type (the literal may
  be spelled in a narrower one: `2147483647` reaches an `i64` remainder as an
  `i32`);
- the interval, met with the type's window, has `lo >= 0` and
  `hi <= 2^(2k) - 2` (a signed dividend that may be negative keeps `%`, which
  truncates toward zero where the mask and shift do not);
- the largest possible `(x & M) + (x >> k)` fits the type, so the sum cannot
  wrap;
- the dividend is a small tree (at most eight nodes) of `+ - *`, bit operations
  and shifts by a literal over locals, parameters and literals. The fold reads
  it four times, so it must be effect-free and cheap to repeat; a division, a
  call, a field or an index keeps the remainder.

Which way "conservative" runs: a missed fold keeps the reciprocal multiply; a
wrong one changes a value, so every refusal above errs toward the remainder. The
bench generator `(seed * 48271) % 2147483647` is admitted because `seed` is the
result of the previous reduction, `[0, 2^31 - 2]`, and the product stays inside
`i64`, far under `2^62 - 2`.

### Where it sits

A `rewrite!` row of the analyses table, `PassTier::Optimise` (skipped at the
floor: the remainder it replaces is the conservative answer and computes the
same value), declaring that it destroys no fact. It is placed after
`assume_utility`, the last reader of `range`'s intervals: the folded shape is one
`range` cannot bound again, so running earlier would cost every later reader the
`[0, M - 1]` the remainder carried.

The new nodes are stamped with the operand
type's signedness, carry fresh ids, and the result keeps the id of the remainder
it replaces, so a fact recorded against that value stays about the same value.

### What it files

Every `%` of an integer type files one [decision-journal](../analyses/decision-journal.md)
line under the remainder's node, subject `RemainderFold`: the rule a fold was
admitted under, or the first premise the site lacks, in the order a reader
repairs them. An expression that is not an integer `%` was never a candidate and
files nothing. The gate and the journal read one value (`crates/2-sema/axle_sema_passes/src/hir_passes/numeric/mersenne_modulo/verdict.rs`),
so the line filed is the decision taken.

| outcome | when | `detail` |
|---|---|---|
| applied, `DividendInsideMersenneWindow` | every premise below holds | the divisor, the shift and the interval `range` proved |
| declined, `OperandTypesDiffer` | the dividend, the unified operand type and the result are not one type | — |
| declined, `DivisorNotLiteral` | the divisor is not an integer literal | — |
| declined, `DivisorNotMersenne` | the literal is not `2^k - 1`, or `k < 2` | the literal |
| declined, `DivisorShiftOutsideWidth` | `k` is not below the type's width | the width |
| declined, `DividendRangeNotProven` | `range` recorded no interval for the dividend | — |
| declined, `DividendOutsideExactWindow` | the interval is not inside `[0, 2^(2k) - 2]` with a sum the type holds | the interval and the window |
| declined, `DividendNotCheapToRepeat` | a call, a memory read, a division, a variable shift count, or more than eight nodes | which one, and the node count |

Guarded by `optimize/mersenne_modulo_folds.axle` (ten thousand draws ending on
the value the `minstd_rand` generator is specified to reach) and
`optimize/mersenne_modulo_unproven_keeps_remainder.axle`, read as raw IR by
`crates/6-tools/axle_cli/tests/integration/mersenne_modulo_ir.rs`: the first
must carry no reduction by the divisor, the control must keep one.

## Why not all in LLVM

LLVM performs most of these at `-O1+`. The design goal is for `-O0` output to
already carry them, so the rewrites run in sema, where the HIR passes that
follow can read the cheaper shape.

## See also

- [`overview.md`](overview.md)
- [`structural.md`](structural.md) — dce + inline_trivial + unzeroed_alloc
- [`../lowering/int-eval.md`](../lowering/int-eval.md) — AST-time const-eval (different)

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `(x % k).abs()` shape | No dedicated rewrite exists in the tree, and no codegen `srem_abs_peephole` is defined. At `-O1+` LLVM's instcombine may still fold it. Unverified: whether instcombine does. | A sema row in `hir_passes/numeric/` beside `abs_idiom`, or a codegen-side match on `Builtin(abs)` |
