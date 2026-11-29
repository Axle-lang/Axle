# Perf HIR — Strength-reduce & peephole

> Last review: 2026-11-29

**Lens:** perf
**Scope:** `hir_passes/numeric/strength_reduce.rs`, `hir_passes/numeric/peephole.rs` (+ the
folder `hir_passes/numeric/peephole/`), `hir_passes/transforms_schedule/`

---

## Established facts

**Axle's signed arithmetic WRAPS.** `axle_codegen/src/hir_codegen/ops/arith.rs:220-222` (through `builder/arith.rs:124`)
emits bare `int_add` / `int_sub` / `int_mul`, without `nsw` / `nuw` (the kernel documents
"two's-complement wrapping"). `Div` and `Mod` trap, and so does integer negation (a checked `neg`, see `strength_reduce.rs:168-170`). Wrapping `+`, `-` and `*` do not trap. So
`x * -(2^k) = -(x << k)` and `x * (2^k ± 1) = (x << k) ± x` are **exact**, `i64::MIN`
included.

**The scheduling lives in `transforms_schedule/post_check.rs:195`**, where the
`strength_reduce` row declares `requires = &["auto_vectorize"]` (rationale in the comment
at `:187-188`). `strength_reduce` therefore runs **after** `auto_vectorize`: the scalar
tail keeps its shift, and the Vec-typed nodes the rewrite emitted are skipped by the type
guard `I8..I64`. Without this order, `d[i] = s[i] * 2` reduced to `s[i] << 1` would no
longer be vectorisable (`build_vec` has no `BitBinary` arm).

**`UnaryOp = {Neg, LogicalNot, BitNot}`** (`axle_hir/src/ops.rs:83-90`).
`&&` / `||` = `HirExprKind::LogicBinary`.

---

## Remaining work

**`x * (2^k ± 1)` → shift+add — REFUSED (bench-gated).** Exact under wrap, but the gain is
target-dependent: a pipelined `imul` often beats shift+add on an out-of-order core. It
ships only behind a benchmark, never blind.

**`x * -(2^k)` → shift + checked `neg` — NOT DELIVERED.** The product is exact, but the negation of the shift is a checked `neg` that traps on the minimum, so the rewrite is left out (`strength_reduce.rs:168-172`, locked by `mul_by_negative_power_of_two_stays_unchanged`, `strength_reduce.rs:475`).

All other findings of the sheet are delivered: identities exposed by the inliner cleaned up
in post-check, ordered reflexive
comparisons (`numeric/peephole.rs:336`, excluded on floats), `-(-x)` / `~~x`
(`numeric/peephole.rs:262`), integer `0 - x → Neg` (`numeric/peephole.rs:163-171`), all-ones
`x & -1` (`numeric/peephole.rs:230`), bool-constant `b == true` (`numeric/peephole.rs:285`),
constant propagation of const-foldable initialisers via `const_fold`
(`transforms_schedule/pre_check.rs:76`), same-type identity cast `Cast{Reinterpret}`
(`numeric/strength_reduce.rs:111`).

---

## Folds that would be INCORRECT — guards in place

- **`x / x → 1`, `x % x → 0`** — absent. `x` may be `0`: the fold would erase the trap.
  (Only `x / 1 → x`, `numeric/peephole.rs:180`, and `x % 1 → 0`, `:183`, exist.)
- **Float `x + 0.0 → x`** — excluded by the integer guard of `literal_eq`
  (`numeric/peephole.rs:362`, which goes through `as_int_literal()`, so no float literal
  matches): `(-0.0) + 0.0 = +0.0`.
- **Float reflexive `x == x`** — guarded (`!unified_ty.is_float()`,
  `numeric/peephole.rs:336`), NaN.
- **`0 - x → -x` on float** — excluded by the same integer guard (reason stated at
  `numeric/peephole.rs:163-167`): at `x = +0.0`, `0.0 - x` is `+0.0` and `-x` is `-0.0`.
- **`-(-x)` on float** — **allowed**: IEEE negation only flips the sign bit, so the
  involution restores the bit pattern (NaN and ±0.0 included). The only float fold of the
  catalogue (`collapse_involution`, `numeric/peephole.rs:262`, locked by
  `double_negation_collapses_for_floats`, `numeric/peephole.rs:608`).
- **Shifts ≥ width** — no pass touches them.

## Division by a power of two — under a non-negativity proof

`Div(x, 2^k)` and `Mod(x, 2^k)` **are** reduced, but only behind a proof:
`try_rewrite_nonneg_pow2` (`numeric/strength_reduce.rs:212`) requires a positive literal
divisor that is a power of two **and** `dividend_is_nonneg(&ab.lhs)`. The `Div` becomes a
`Ushr` — a **logical** shift, not `ashr` — and the `Mod` a mask `& (2^n − 1)`. This is what
makes both exact: on a negative dividend signed division rounds toward zero and `ashr`
toward −∞, so without the proof the fold would diverge. A constant divisor that is not a
power of two is left to the magic-multiply of `ops::const_div` on the codegen side. Locked by
`div_by_pow2_nonneg_local_becomes_ushr` (`numeric/strength_reduce.rs:664`) and
`mod_by_pow2_nonneg_local_becomes_and_mask` (`numeric/strength_reduce.rs:678`).

---

## Limits / Uncabled

No open item. The two refusals in "Remaining work" have no ledger entry of their own: `x * (2^k ± 1)` is refused pending a benchmark (the refusal row in `.claude/roadmap/optimisations.md`, line 1071, carries no §N id), and `x * -(2^k)` is left unrewritten by the checked-`neg` guard.
