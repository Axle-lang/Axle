# Arithmetic folds — const_fold + peephole + strength_reduce + abs_idiom

Four complementary passes reducing arithmetic expressions. Const_fold + peephole + abs_idiom are pre-check; strength_reduce is post-check.

## `const_fold`

`hir_passes/numeric/const_fold.rs` — folds pure literal **integer** arithmetic
(`2 + 3` becomes `5`) and leaves any expression with a non-literal operand
alone. Strings are not this pass's: see [String concatenation](#string-concatenation-is-folded-at-lowering).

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

The catalogue runs once more in the post-check schedule, under its own
declaration. `inline_trivial` substitutes an argument for its parameter
verbatim, so a callee body `a + k` reached with `x` and `0` yields `x + 0`, and
`2 + k` with a const-propagated `3` yields `2 + 3` — shapes neither the
pre-check `const_fold` nor the pre-check `peephole` ever saw.

What separates the two runs is the **position**, not the pass. Before the
checks, freezing an allocation's count is free: no plan exists to invalidate.
Here the plan is drawn, and a frozen count can move the buffer to the frame
while a `FreeArray` already stands for it. This turn therefore leaves every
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
| `c ? x : x` | `x` (purity-gated) |
| `x - x` | `0` (purity-gated) |
| `x ?? c` | branchless `select` (when `c` is side-effect-free and non-trapping; stamps `NullCoalesce.branchless`) |
| `!!b` | `b` |
| `a.eq(b).movemask()` | one `VectorOp::EqMovemask` node (integer lanes) |
| `(x as N) as M` | `x as M` (both hops truncating) |
| `(a as W) <OP> (b as W)` | `a <OP> b` (widened past every operand) |

The catalogue runs bottom-up: `try_rewrite_in_place` visits children before
the node, so `(x + 0) * 1` collapses to `x` in one pass. `vector.rs` folds the
`eq`/`movemask` pair into one node — the pair's `sext` to the lane width and
the `icmp slt v, 0` back down are both the identity against a comparison result,
so only integer lanes qualify. `narrow.rs` owns the two casting folds: the
double truncation `(x as N) as M → x as M` is exact because a truncation keeps
the low bits and consults no sign; the widened comparison
`(a as W) <OP> (b as W) → a <OP> b` fires only when each side is a widening of
one common narrower type (or a literal that type represents) *and* the widening
is sign-consistent with the predicate — its full condition lives in the file.

### Where the catalogue is worth having

It stops at simplifications LLVM's instcombine also performs, and it runs where
instcombine runs: the pass is `PassTier::Optimise`, so `-O0` drops it and `-O1+`
would have folded the same shapes anyway. The purchase is handing one canonical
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

Gated to same-typed integer operands, the domain where the builtin's result
and the direct predicate agree exactly. Refused: **float** (`compare` is a
NaN-last total order, `fcmp` is IEEE — `NaN == NaN` differs), **char** (the
builtin lowers `char` unsigned while a synthesised `CmpBinary` is stamped
`Signed`, so the two diverge above `2³¹`), **string / bool / user** (sema
lowers no `<` on them; the call must survive), and mixed operand types.

The identity is the builtin named `compare` — a `HirCallTarget::Builtin`
alone, so a user function of that name never reaches the fold — and the
fold assumes that builtin is the three-way order `fn_name::COMPARE`
documents. The synthesised `CmpBinary` carries a `Default` `signedness`:
the witness is `scalar_signedness`'s to stamp, and that analysis runs after
every post-check transform. The order is cross-table (no `requires` edge
can express it), so `whole_order` pins `peephole_cleanup` ahead of
`scalar_signedness` by position.

The comparison folds are gated to non-float operands: NaN makes `x == x`
false, `x != x` true, and every ordered predicate false. Negation is
exempt — it flips the sign bit, so `-(-x)` restores the bit pattern even
for NaN and ±0.0. `0 - x → -x` is integer-only: at `x = +0.0` the float
`0.0 - x` is `+0.0` while `-x` is `-0.0`.

The purity gate (`is_side_effect_free`) accepts only literals / locals /
params / `self` and pure-arith trees over them; it refuses `Field` /
`Index` / `Call` / `Unary`. It guards the rewrites that *drop* an
operand: `x % 1 → 0` may only erase a pure `x` (an impure one might carry
a bound check or call), `c ? x : x → x` may only drop a pure `c`, and
`x == x → true` only when `x` can't throw or side-effect.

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
Gated to the signed integer widths `i8` / `i16` / `i32` / `i64` (Axle has no
unsigned integer types).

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

The negative rewrites are exact because Axle's `*` wraps in two's
complement — codegen emits a bare `mul`, no `nsw` / `nuw`, no trap — so
`x << k` already computes the product mod 2^n and negating it is exact
mod 2^n, `i64::MIN` included. `x * 0` is left to `peephole`, which owns
the purity gate that decides whether `x` may be erased unevaluated.

The pass runs **after** `auto_vectorize`: `build_vec` has no `BitBinary`
arm and codegen's `ops::bit` has no vector path, so reducing `s[i] * 2`
to `s[i] << 1` upstream would leave the loop scalar.

`Div(x, 2^k)` → `x >>> k` and `Mod(x, 2^k)` → `x & (2^k − 1)` are rewritten
**only on a dividend proven ≥ 0** — a non-negative literal, or a local in the
per-body non-negativity set the pass shares with `hir_analyses::index_signedness`.
The guard is what makes the rewrite exact: signed division rounds toward zero
while `ashr` rounds toward negative infinity, and the two agree only where the
dividend cannot be negative. With no such proof the `Div` / `Mod` is left
standing for LLVM's instcombine; the `(x % k).abs()` shape is covered by
codegen's `srem_abs_peephole`.

A **constant non-power-of-two** divisor (`x / C`, `x % C`) is not handled here:
codegen's `ops::const_div::const_int_div_strength_reduce` already lowers it to an
exact magic-multiply at every opt level (the number theory lives in
`axle_common::strength_reduce::signed_magic_64`), so a second producer would be
a drift channel for the same sequence.

The pass is `PassTier::Optimise`. For the shift family that makes it redundant
with instcombine, kept so the cheaper shape is in the HIR the later sema passes
and `--emit=hir` read. The `Div` / `Mod` family is not redundant: it rests on the
per-body non-negativity set shared with `index_signedness`, a proof that reaches
LLVM only as the rewrite itself, so dropping the pass costs the proof — and
costs nothing else, since the `Div` / `Mod` left standing is the shape codegen
lowers on every other path.

## Why not all in LLVM

LLVM would do these optimisations at `-O1+`. Axle aims for `-O0` to beat clang `-O0`, so we run them in sema.

## See also

- [`overview.md`](overview.md)
- [`structural.md`](structural.md) — dce + inline_trivial + uninit_alloc
- [`../lowering/int-eval.md`](../lowering/int-eval.md) — AST-time const-eval (different)
