# Perf HIR — Strength-reduce & peephole

**Date:** 2026-06-29
**Lens:** perf

> Consolidation audit. No code edited, no build run. Optimisations below
> are all required to be **semantics-preserving** (exact for int incl.
> wraparound/trap, exact for float incl. NaN/±0.0). Every claim cites a
> real `file:line`; uncertain points are marked `(à confirmer)`.
> Scope: `crates/axle_sema/src/hir_passes/strength_reduce.rs`,
> `hir_passes/peephole.rs`, with the pass ordering in
> `hir_passes/pipeline.rs` as load-bearing context.

---

## Résumé

The two passes are correct and conservative — the float/NaN gates, the
purity gates on operand-dropping rewrites, and the deliberate refusal of
`div/mod → shift` are all sound and well-documented. The misses are about
**reach**, not safety. They cluster in three groups:

- **P1-hot — the catalogue runs at the wrong phase.** `peephole` +
  `const_fold` run in `run_pre_check` (before the sema checks), whereas
  `inline_trivial` and `strength_reduce` run in `run_post_check`. Nothing
  re-folds afterwards, so (a) identities exposed by inlining
  (`0 + y`, `2 + 3` after substituting a literal arg) survive to codegen,
  and (b) `strength_reduce`'s **own** outputs (`x << 0`, `x * -1`,
  `x * <negative>`) are never cleaned. This is the single highest-value
  item because `inline_trivial` is on at every opt level.

- **P2 — narrow literal range + missing reflexive ops.** `strength_reduce`
  bails on any non-positive literal (`lit_value <= 0`), so negative
  powers of two stay full multiplies; `peephole`'s reflexive fold only
  covers `==`/`!=`, leaving `x < x`, `x <= x`, `x > x`, `x >= x`
  un-folded (and `const_fold` cannot reach them — neither side is a
  literal). No constant/copy-propagation pass feeds either, so
  `let k = 8; x * k` is never strength-reduced.

- **P3 — classic peephole entries simply absent.** shift+add for
  `x * (2^k ± 1)`, arithmetic `-(-x)` / `~~x`, `0 - x → neg`, all-ones
  identities (`x & -1`, `x | -1`), boolean-constant simplification
  (`b == true → b`), and identity-cast elimination.

Counts: **P1-hot ×1, P2 ×3, P3 ×6**, plus an Unsound-folds section
(things that look like wins but must stay avoided).

---

## Findings

### [P1] — **pipeline.rs:203-216 / 232-301 (peephole pre-check, strength_reduce + inline_trivial post-check)**

**Optimisation manquée.** `peephole::run` and `const_fold::fold_program`
run only in `run_pre_check` (pipeline.rs:200-216). `inline_trivial`
(pipeline.rs:240-242) and `strength_reduce` (pipeline.rs:253-255) run in
`run_post_check`, *after* peephole/const_fold have already finished.
There is **no second identity/const cleanup** after them. Two concrete
leaks result:

1. **Inliner-exposed identities & literals.** `inline_trivial` substitutes
   parameter → argument verbatim (`structural.md:16-21`). Inlining
   `f(0)` whose body is `param + y` yields `0 + y`; inlining a body that
   is `2 + param` with `param = 3` yields `2 + 3`. Neither `peephole`'s
   `x + 0 → x` (peephole.rs:102-103) nor `const_fold`'s `2+3 → 5`
   (`arithmetic-folds.md:9-13`) ever runs again, so the dead add/literal
   survives into LLVM IR at -O0.

2. **strength_reduce's own residue.** `strength_reduce` emits shapes that
   want a follow-up peephole pass that never comes:
   - `try_rewrite_self_linear_combo` with the commuted `Mul(x,c) - x`
     and `c = 2` folds to `x * (2-1) = x * 1` (strength_reduce.rs:128-131),
     then the same call reaches the `mul → shl` arm:
     `1u64.is_power_of_two()` is **true**, `trailing_zeros() = 0`, so it
     produces **`x << 0`** (strength_reduce.rs:72-92). The test at
     strength_reduce.rs:300-317 only exercises `c = 5` (→ `x << 2`); the
     `c = 2` path emitting a literal `x << 0` is unguarded. `peephole`
     has a `x << 0 → x` rule (peephole.rs:154-155) but it already ran.
   - `Mul(x,c) - x` / `x - Mul(x,c)` with results `<= 0` fall through to
     the `lit_value <= 0` early-return (strength_reduce.rs:68-70), leaving
     `x * -1`, `x * -4`, etc. as full multiplies (see [P2-1]).

**Coût.** At -O0 (the level Axle targets to beat clang -O0,
`arithmetic-folds.md:69-71`), each leak is a wasted IR instruction on the
hot path: a redundant `add`/`shl i .. 0`, or a `mul` that should be a
shift/neg. Multiplied across every inlined small accessor, this is
exactly the "pre-optimised IR" advantage the project relies on.

**Où corriger.** Cheapest: re-run `peephole::run` (and ideally a light
`const_fold`) once more in `run_post_check` **after** `strength_reduce`
(pipeline.rs, a new slot after line 255, before `licm` at 256 so the
hoister sees the cleaned form). Alternatively, make `strength_reduce`
self-clean: skip emitting `x << 0` (guard `shift == 0` →leave/return the
var side) and route negative literals to `Neg(Shl)` (see [P2-1]). The
re-run is the robust fix because it also catches inliner-exposed
identities, which a self-clean cannot.

**Gain attendu.** Removes redundant `add`/`shl 0`/`mul` from every
inlined call site and every `Mul±x` rewrite at -O0. Broad, low-risk;
the dominant item by reach. `(à confirmer)` exact bench delta — needs
`axle bench` on an inlining-heavy kernel.

ref: pipeline.rs:200-216, 240-255; strength_reduce.rs:68-92, 128-131,
300-317; peephole.rs:102-103, 154-155; structural.md:16-21.

---

### [P2] — **strength_reduce.rs:68-70 (negative power-of-two multiply)**

**Optimisation manquée.** `if lit_value <= 0 { return; }` bails on every
non-positive literal. So `x * -8` stays a multiply, and the self-linear
combos that fold to a negative constant (`x - x*2 → x*(-1)`,
`x - x*5 → x*(-4)`, strength_reduce.rs:120-124) are emitted as multiplies
and **never further reduced** (no post-pass, see [P1]). In two's
complement these are exact: `x * -(2^k) = -(x << k)` under wraparound,
because `x << k` already computes `x * 2^k mod 2^n` and negation is
exact mod 2^n. The existing positive `mul → shl` rewrite (strength_reduce.rs:72-92)
**already assumes** `<<` and `*` share wraparound semantics, so extending
to negative is consistent with the pass's existing soundness contract
`(à confirmer)` that Axle `*` wraps rather than traps on signed overflow.

**Coût.** A 3–4-cycle multiply where a `shl` + `neg` (≤2 cheap ops, or a
single `neg` after the shift) would do; worse, `x*(-1)` is just `neg x`.

**Où corriger.** In `try_rewrite_in_place` (strength_reduce.rs:68-92):
when `lit_value < 0` and `(-lit_value)` is a power of two, build
`Neg(Shl(x, k))`; special-case `lit_value == -1` → `Neg(x)` directly.
Reuse the same `SyntheticReason::StrengthReduce` span. Keep the `== 0`
case out (peephole already owns `x*0`).

**Gain attendu.** Turns the negative self-combo outputs and explicit
`x * -2^k` into shift+neg / neg at -O0. Moderate frequency, exact.

ref: strength_reduce.rs:68-92, 120-133; arithmetic-folds.md:55-67.

---

### [P2] — **peephole.rs:213-222 (reflexive ordered comparisons not folded)**

**Optimisation manquée.** The reflexive fold only handles `Eq`/`NotEq`
(peephole.rs:216-220); the comment at line 219 says `x < x` etc. are
"left to const_fold or instcombine". But `const_fold` cannot touch them —
neither operand is a literal (`arithmetic-folds.md:15`), and at -O0
instcombine does not run. For non-float pure-leaf operands the ordered
reflexive identities are exact:
`x < x → false`, `x > x → false`, `x <= x → true`, `x >= x → true`.
The float exclusion already in place (`!cb.unified_ty.is_float()`,
peephole.rs:214) keeps NaN-unsafe cases out, so the same gate covers
these.

**Coût.** A full `icmp` + branch materialised at -O0 for a constant
predicate, plus the dead branch it guards (which `dce`'s const-branch
arm, `structural.md:11`, would then eliminate if the predicate were a
literal — but it isn't until this fold fires).

**Où corriger.** Extend the `match cb.op` at peephole.rs:216-220 with the
four ordered arms producing `BoolLiteral(false/true)`. The enclosing
guard (pure leaf + non-float) is already correct; no new gate needed.

**Gain attendu.** Folds reflexive ordered comparisons (common after
generic/inline expansion) to a constant, then lets `dce` drop the dead
branch. Low frequency in hand-written code, but the fix is ~4 lines and
shares the proven gate. Cheap, exact.

ref: peephole.rs:213-222; arithmetic-folds.md:15, 33; structural.md:11.

---

### [P2] — **(no constant/copy-propagation pass feeds strength_reduce/peephole)** — pipeline.rs:18-79

**Optimisation manquée.** Both passes detect literals only via
`as_int_literal()` on the operand node itself (strength_reduce.rs:63-67,
peephole.rs:241-243). The pass list (`mod.rs:6-26`, `pipeline.rs`
toggles) has `const_fold` but **no constant- or copy-propagation pass**.
So `let k = 8; … x * k …` never strength-reduces (the `k` operand is a
`Local`, `as_int_literal` returns `None`), and `let z = 0; a + z` never
folds. `inline_trivial` partially compensates by substituting literal
args into tiny callees, but only for inlinable calls and — per [P1] — the
substituted literals are not re-folded anyway.

**Coût.** Every "named constant then arithmetic" idiom (stride, mask,
shift amount bound to a `let`) keeps a full multiply/op at -O0.

**Où corriger.** Out of these two files: a small intra-block
copy/const-propagation pass before `strength_reduce` (or folding the [P1]
re-run into a fixpoint of const_fold+peephole) would make the literal
reach the existing `as_int_literal` checks. Document the limitation in
`arithmetic-folds.md` if not addressed.

**Gain attendu.** Unlocks the existing `mul → shl` / identity machinery
for the common `let`-bound-constant case. `(à confirmer)` scope — this is
a new pass, larger than the others; flagged here for completeness of the
"constant propagation reach" lens.

ref: strength_reduce.rs:63-67; peephole.rs:241-243; mod.rs:6-26;
pipeline.rs:18-79.

---

### [P3] — **strength_reduce.rs:72-92 (multiply by 2^k ± 1 → shift + add/sub)**

**Optimisation manquée.** Only exact powers of two are reduced
(`value.is_power_of_two()`, line 72). The classic `x * (2^k + 1)` →
`(x << k) + x` and `x * (2^k - 1)` → `(x << k) - x` (e.g. `x*9`, `x*7`,
`x*3`, `x*5`) are not. These require **duplicating `x`**, so they are
sound only when `x` is a pure leaf — exactly the constraint
`is_pure_leaf` / `same_pure_leaf` already encode for the self-linear
combo (strength_reduce.rs:164-187). Under wraparound the rewrite is
exact.

**Coût / Gain attendu.** `(à confirmer)` — on modern out-of-order cores a
pipelined `imul` is 3–4 cycle latency and the shift+add may not win;
LLVM's own decision here is target-dependent. Real benefit is mostly at
-O0 and on in-order targets. Flag as opportunistic, not a guaranteed win.

**Où corriger.** New arm in `try_rewrite_in_place` after the power-of-two
check: when `value-1` or `value+1` is a power of two and the var side is a
pure leaf, build `Add/Sub(Shl(x,k), x)`. Gate behind a measured benefit
before enabling.

ref: strength_reduce.rs:72-92, 164-187.

---

### [P3] — **peephole.rs (arithmetic double-negation `-(-x)` and `~~x` absent)**

**Optimisation manquée.** Only the boolean `!!b → b` is folded
(peephole.rs:201-208). Arithmetic `Neg(Neg(x)) → x` is not. It is exact
for integers under wraparound (`-(-INT_MIN) = INT_MIN`) **and** for float
(IEEE negation only flips the sign bit, so `-(-x) = x` bit-for-bit incl.
NaN and ±0.0 — one of the few float folds that *is* safe). Likewise
`BitNot(BitNot(x)) → x` is exact for integers. `(à confirmer)` the
`UnaryOp` variant names for arithmetic negate / bitwise-not (only
`UnaryOp::LogicalNot` is referenced in this file, peephole.rs:177).

**Coût.** Two unary ops where zero are needed.

**Où corriger.** Add a unary-collapse arm mirroring the `!!b` shape
(peephole.rs:201-208) for `Neg(Neg(x))` (gate float-OK explicitly) and
`BitNot(BitNot(x))` (integer gate already covers it).

**Gain attendu.** Removes redundant unary pairs; low frequency, exact.

ref: peephole.rs:176-208.

---

### [P3] — **peephole.rs:104-105 (`0 - x` left as subtraction)**

**Optimisation manquée.** The comment at peephole.rs:104 explicitly skips
`0 - x` ("that's negation"). At -O0 `0 - x` materialises the `0` constant
and a `sub`, whereas `Neg(x)` is a single instruction with no constant
load. Exact for integers (and for float, `0.0 - x` is *not* `-x` for
`x = 0.0` under IEEE, so this must stay **integer-only** — the existing
`expr.ty.is_integer()` gate at peephole.rs:76 already enforces that).

**Coût.** One extra constant materialisation at -O0.

**Où corriger.** In `rewrite_arith` (peephole.rs:91-131), add
`ArithOp::Sub if lhs_zero` → `Unary(Neg, rhs)` (integer-gated). `(à
confirmer)` `UnaryOp::Neg` exists.

**Gain attendu.** Small, exact, integer-only.

ref: peephole.rs:76, 104-105.

---

### [P3] — **peephole.rs:136-166 (all-ones bitwise identities `x & -1`, `x | -1`)**

**Optimisation manquée.** `rewrite_bitwise` handles `& 0` / `| 0` / `^ 0`
but not the all-ones constant. For signed integers `-1` is all-ones, so
`x & -1 → x` (identity) and `x | -1 → -1` (purity-gated, drops `x`).
`literal_eq(&bb.lhs, -1)` reuses the existing helper (peephole.rs:241).

**Coût.** A redundant `and`/`or` against an all-ones mask, common in
generated masking code.

**Où corriger.** Extend `rewrite_bitwise` (peephole.rs:143-164): `And`
with an all-ones side → other side; `Or` with all-ones (other side pure
via `is_side_effect_free`) → `IntLiteral(-1)`. `(à confirmer)` `-1` is
the canonical all-ones for every gated width (`i8..i64`); the literal is
stored sign-extended so `-1` matches at any width.

**Gain attendu.** Drops mask-with-all-ones ops; low–moderate frequency,
exact (purity-gated where it erases an operand).

ref: peephole.rs:136-166, 241-243, 251-253.

---

### [P3] — **peephole.rs:171-225 (boolean-constant simplification absent)**

**Optimisation manquée.** The bool handler does `!!b`, reflexive
`==`/`!=`, and `!(cmp)` inversion, but not comparison-with-bool-literal:
`b == true → b`, `b != false → b`, `b == false → !b`, `b != true → !b`
(bool operands are exactly {0,1}, so these are exact and need no float
gate). If short-circuit `&&`/`||` are represented as a logical-binary HIR
node `(à confirmer — they may lower to control flow / `Ternary`)`, then
`b && true → b`, `b || false → b`, `b && false → false`,
`b || true → true` are also missed.

**Coût.** A redundant `icmp` (for the bool-literal compare) or a
constant-folded branch at -O0.

**Où corriger.** In `try_rewrite_bool_pattern` (peephole.rs:171-225), add
a `CmpBinary` arm where one side is a `BoolLiteral`: fold to the other
operand or its `LogicalNot`. `(à confirmer)` HIR shape of `&&`/`||`
before adding the logical-binary arms.

**Gain attendu.** Removes `== true`/`== false` boilerplate (common in
user `if (flag == true)` and generated code); exact.

ref: peephole.rs:171-225.

---

### [P3] — **peephole.rs (identity / no-op cast elimination absent)**

**Optimisation manquée.** Neither pass touches casts. An identity cast
`x as T` where `x` already has type `T` is a pure no-op and can be
replaced by `x`. `(à confirmer)` the HIR variant name for casts
(`HirExprKind::Cast`?) and whether sema already elides same-type casts at
lowering — if it does, this is a non-issue. Widening-then-narrowing
chains (`(x as i64) as i32`) are **not** generally collapsible and must be
left alone (truncation is lossy), so only the strict identity case is
safe.

**Coût.** A redundant `trunc`/`sext`/`bitcast` (or nothing, if codegen
already no-ops same-type casts).

**Où corriger.** A new arm in `peephole::try_rewrite_in_place`: if the
node is a cast whose operand type equals `expr.ty`, replace with the
operand. Verify first that sema doesn't already drop it.

**Gain attendu.** `(à confirmer)` — likely already handled upstream;
listed for the "redundant casts" lens completeness.

ref: peephole.rs:58-86; arithmetic-folds.md (no cast entry).

---

## Folds qui seraient INCORRECTS — à ne pas faire (validation des gates existants)

These look like wins but are **unsound**; the passes correctly avoid
them, and any future contributor should keep avoiding them:

- **`x / x → 1` and `x % x → 0`** — unsound: `x` may be `0`, where the
  division *traps*. Folding erases the trap. Never add. (Not present —
  good.)
- **`Div(x, 2^k) → ashr` / `Mod(x, 2^k) → and`** — unsound for signed:
  division rounds toward zero, `ashr` toward −∞ (strength_reduce.rs:8-14,
  arithmetic-folds.md:63-67). Correctly excluded.
- **Float `x + 0.0 → x` / `x - 0.0 → x`** — unsound: `(-0.0) + 0.0 = +0.0`,
  so the result differs for `x = -0.0`. Correctly excluded by the
  integer-only gate (peephole.rs:76).
- **Float reflexive `x == x → true` / `x != x → false`** and float
  `!(cmp)` inversion — unsound under NaN. Correctly gated
  (peephole.rs:182-184, 213-214; tests peephole.rs:332-344).
- **Shift folds with shift amount ≥ bit-width** (`x << 32` for `i32`) —
  result is poison/UB-shaped in LLVM; do not introduce a "fold large
  shift to 0" rule without confirming Axle's defined shift semantics.
  `(à confirmer)` Axle shift-overflow semantics; neither pass touches it.
- **`x * -(2^k)` extension ([P2-1])** is only sound if signed `*`
  **wraps** (not traps) on overflow — the same assumption the existing
  positive `mul → shl` already makes. Confirm the overflow model before
  shipping it. `(à confirmer)`.

---

## Synthèse priorisée

| Prio | Finding | Fichier:ligne | Fix (résumé) | Gain |
|------|---------|---------------|--------------|------|
| **P1-hot** | No identity/const cleanup after inline_trivial + strength_reduce | pipeline.rs:200-255 | Re-run `peephole` (+light `const_fold`) in `run_post_check` after `strength_reduce`; or self-clean strength_reduce | Broad — drops redundant add/`shl 0`/mul from every inlined site at -O0 |
| **P2** | Negative power-of-two multiply not reduced | strength_reduce.rs:68-70 | `< 0` & `-v` pow2 → `Neg(Shl)`; `-1` → `Neg` | shift+neg/neg instead of imul; exact |
| **P2** | Reflexive ordered cmp (`<,<=,>,>=`) not folded | peephole.rs:213-222 | Add 4 arms under existing pure+non-float gate | const predicate + dead-branch removal |
| **P2** | No const/copy-prop feeds the literal checks | mod.rs / pipeline.rs | New light prop pass (or [P1] fixpoint) | Unlocks `let k=8; x*k` reduction |
| **P3** | `x * (2^k ± 1)` → shift+add/sub | strength_reduce.rs:72-92 | Pure-leaf arm; gate behind measurement | imul → shift+add (target-dependent) |
| **P3** | `-(-x)` / `~~x` not folded | peephole.rs:176-208 | Unary-collapse arm (float-OK for Neg) | removes redundant unary pair |
| **P3** | `0 - x` not turned into `Neg` | peephole.rs:104-105 | integer-gated `Sub if lhs_zero` → `Neg` | one fewer const+sub at -O0 |
| **P3** | All-ones identities `x & -1`, `x | -1` | peephole.rs:136-166 | `& -1 → x`; `| -1 → -1` (purity-gated) | drops mask-with-all-ones ops |
| **P3** | Bool-const simplification `b == true → b`, … | peephole.rs:171-225 | CmpBinary-with-BoolLiteral arm | removes `== true/false` boilerplate |
| **P3** | Identity cast `T as T → x` | peephole.rs:58-86 | drop same-type cast (if not already) | `(à confirmer)` likely upstream |

**Ordre d'attaque recommandé:** [P1] first (one ordering change unlocks
the widest reach and also realises part of [P2-1]'s residue cleanup),
then the two cheap exact [P2] peephole/strength extensions, then the
const-prop investigation, then the [P3] entries opportunistically with a
bench gate on the shift+add one.
