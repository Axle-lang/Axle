# Divisor strength reduction + division-guard elision

**What.** How codegen lowers an integer `/` or `%` whose divisor is a constant or a loop-invariant value, and when it can drop the guard that makes a signed division defined.

**Why.** A hardware `idiv` is slow, and below `-O2` no LLVM pass replaces it. The guard costs a branch on every division, and sema often proves it dead.

**How.** Three paths: a constant divisor becomes a multiply and shift, a loop-invariant divisor gets its magic constant hoisted, and the guard is elided when sema or a constant fold proves the division defined.

Three related lowerings that keep integer `/` `%` fast and UB-free:

- **Constant strength reduction** (`axle_codegen_lowering/src/ops/const_div.rs`) — a
  constant divisor becomes a multiply/shift sequence instead of a
  hardware `idiv`.
- **Loop-invariant runtime magic** (`axle_codegen_lowering/src/ops/magic_div.rs`) — a
  *runtime* divisor that a sema pass proved invariant in its loop becomes
  a magic-multiply whose `(M, shift)` prep LLVM's LICM hoists out of the
  loop. Fills the gap LLVM never closes on its own (it strength-reduces
  only *constant* divisors).
- **Guard elision** (`axle_codegen_lowering/src/ops/div_guard.rs`, read by
  `axle_codegen_lowering/src/ops/arith.rs`) — the signed `divisor == 0` /
  `INT_MIN / −1` UB guard is dropped when sema (or a constant fold) proves
  it dead.

```text
                       arith_int / arith  (ops/arith.rs)
                                  │
     ┌────────────────────────────┼─────────────────────────────┐
     │                            │                             │
  const_div                  magic_div                    div_guard
  (constant r)           (loop-invariant r,            (guard plan from the
                          -O2/-O3 only)                 node's DivGuard)
```

`const_div` and the guard plan are reached from `ops::arith::arith_int`, the shared integer-op lowerer (standalone `x / y` and compound `x /= y` both route through it).

`magic_div::try_lower` is reached from `lower_int_node` only: it reads the node's loop-invariance stamp, which a compound target does not carry, so `x /= y` keeps the hardware divide.

The array-bounds guard is the parallel case on the memory side — [`../lowering/memory/addressing.md`](../lowering/memory/addressing.md#bounds-guard).

## In the code

Files are under `crates/3-codegen/axle_codegen_lowering/src/`.

| Step | File | Entry point |
|---|---|---|
| Constant divisor | `ops/const_div.rs` | `const_int_div_strength_reduce` |
| Runtime magic divisor | `ops/magic_div.rs` | `runtime_magic_div` |
| Zero and overflow guard | `ops/div_guard.rs` | `plan`, `emit_div_guard` |

## Why strength-reduce in codegen

A hardware signed `idiv` is a long-latency, poorly pipelined instruction, so it dominates any div-heavy loop.

At `-O ≥ 2` LLVM's own strength reduction replaces a constant-divisor `idiv` with a multiply/shift, but below `-O2` the pipeline is the canonicalisation spec plus the cost-model `inline` (`always-inline,inline,mem2reg,sroa,early-cse,simplifycfg`). None of those strength-reduces a division.

`-O1` runs that spec, and `-O0` runs no pass at all, so the `idiv` survives into the object file at both levels.

`const_div.rs` performs the substitution during lowering, so the profile holds
even in an unoptimised build. This is the one place codegen emits a *shape* the
backend would otherwise reach on its own, done here because that pass is not in
the pipeline below `-O2`. At `-O ≥ 2` the emitted sequence is what LLVM would
have produced anyway, so there is no pessimisation.

The number theory — the Hacker's-Delight magic constant `(M, s)` for a divisor `d` — lives in L0 as `axle_common::strength_reduce::signed_magic_64`.

It manipulates plain machine integers, references no IR value and no Axle type, so L0 owns the arithmetic while `axle_codegen` owns the *decision* to reduce and the LLVM *emission* (R-09).

The runtime (`axle_runtime::strength_reduce`, below) keeps a self-contained copy, pinned to the canonical one by a test, because its native-IR-leaf compile may reference no other crate.

The one shared *IR* primitive — `mulhiₛ(l, M)`, the high 64 bits of the
signed 128-bit product — is `FnBuilder::mulhi_signed` in the LLVM kernel. Both
the constant path (`const_div.rs`) and the runtime path (`magic_div.rs`)
drive it, so the shape LLVM recognises as a single `imul`-and-take-high
lives in exactly one place.

## `const_int_div_strength_reduce` — the emitted shapes

`const_int_div_strength_reduce(cg, operands, signedness)`, where `operands` is an `ArithOperands<Int>` carrying `op`, `lhs` and `rhs`, returns
`Some(value)` when it handled `rhs`, or `None` to fall through to the
guarded `sdiv` / `srem`. The divisor `rhs` must be an LLVM constant
(`sign_extended()`); a non-constant divisor is never reduced.

| Divisor shape | `/` lowering | `%` lowering |
|---|---|---|
| Unsigned `2^k` | `lshr l, k` | `and l, (2^k − 1)` |
| Signed `2^k` (positive) | `q = (l + ((l >>ₛ W−1) >>ᵤ W−k)) >>ₛ k` | `l − (q << k)` |
| Signed `d`, `\|d\| ≥ 2`, not `2^k` | magic-multiply (below) | `l − q·d` |
| Unsigned `d`, not `2^k` | — (`None`, falls through) | — |
| Signed `d ∈ {−1, 0, 1}` | — (`None`, falls through) | — |

- **Power of two, unsigned** — a plain logical shift / mask.
- **Power of two, signed** — signed division rounds *toward zero*, so a
  bias is added before the arithmetic shift: `(l >>ₛ W−1)` broadcasts the
  sign bit, `>>ᵤ W−k` turns it into `2^k − 1` for a negative `l` and `0`
  otherwise. Exact for every input including `INT_MIN`.
- **Any other signed constant** — the magic-multiply
  `q = (mulhiₛ(l, M) [± l]) >>ₛ s` then `+ signbit`, with `(M, s)` the
  `signed_magic_64` constants. `mulhiₛ` is the high 64 bits of the signed
  128-bit product (`FnBuilder::mulhi_signed`: sign-extend to `i128`, `mul`,
  arithmetic shift by 64, `trunc`). The optional `± l` correction fires when
  the numerator's sign disagrees with `M`. The final `+ signbit` (a logical
  shift of the top bit) rounds toward zero. `%` is `l − q·d`.

**Narrow widths.** The magic table is 64-bit, so an operand narrower than 64 bits
takes a detour, unless the optimisation level lets LLVM do it better.

| Operand | Lowering |
|---|---|
| `iN`, `N < 64`, a power of two | the shift sequence at every level |
| signed `iN`, `N < 64`, any other constant, at `-O0` / `-O1` | `sext` to i64, the same magic, `trunc` back to `iN` |
| signed `iN`, `N < 64`, any other constant, at `-O2` / `-O3` | falls through: the plain `sdiv` / `srem` stays and LLVM expands it |
| `i64` | the magic sequence directly |
| `i128` and wider | falls through (`None`) |

The widen-and-truncate detour is value-identical. The one quotient that could
overflow is `iN::MIN / −1`, and `d ∉ {−1, 0, 1}` rules it out.

At `-O2` and `-O3` the detour is a loss, so `OptLevel::keeps_narrow_constant_division_plain` sends the operand to the plain division.
A division by a constant needs no guard, and LLVM expands it to a product as wide
as the operand, whereas the i64 table pays a 128-bit product even for an `i32`.

Every intermediate of the magic sequence goes through the guarded `cg.ir()` builder
with `labels::LL_*` opcodes (`LL_ASHR`, `LL_LSHR`, `LL_AND`, `LL_SEXT`, `LL_MUL`,
`LL_TRUNC`, …), never an inline label literal (CONV-006).

## Loop-invariant runtime-divisor magic

LLVM strength-reduces only *constant* divisors; a runtime divisor stays a
hardware `idiv` even at `-O3`. When that divisor is **loop-invariant**, the
magic prep can be computed once and hoisted, turning a per-iteration `idiv` into
a multiply. `magic_div.rs` does exactly this.

**Sema decides** (`hir_analyses::arithmetic::loop_invariant_divisor`): it stamps the magic-multiply half of the node's `DivGuard` on each signed `i64` `/` `%` inside a loop whose divisor reads a parameter or a local that is neither address-taken nor written in any enclosing loop (its body, test and `update` clause included; a `let` in the body counts as a write, and so does a store to a parameter).

A C-`for` `init` and a `for-of` iterable run once, ahead of the first iteration, so a division there is not weighed.

A division whose result is truncated to a narrower int (the `arr.get((v % len) as i32)` index idiom) is *not* stamped — that case belongs to the `range` non-negativity path, whose `assume(idx ≥ 0)` guard-elision the magic branch would break.

This is purely a profitability gate: the magic is a pure function of the divisor, so an un-stamped node keeps the `idiv` and a mis-stamped one only loses hoisting, never miscompiles.

The verdict (`DivisorVerdict`, `crates/2-sema/axle_sema_passes/src/hir_analyses/arithmetic/loop_invariant_divisor/verdict.rs`) is one value the stamp and the decision journal both read.

Every division the pass weighs files one `DivGuard` line at the node: `DivisorLoopInvariant` when stamped, or the first premise it lacked, in this order: `DivisorNotLoopInvariant` (the divisor is assigned in the loop, has its address taken, or is neither a parameter nor a local) and then `QuotientTruncatedToIndex`.

**Codegen transcribes** (`magic_div::try_lower`, called from `ops::arith::arith`).
A node takes the magic path only when **all** of these hold:

| Condition | Read from |
|---|---|
| signed `i64` `/` or `%` | `HirArithBinary` op, signedness, result type |
| node stamped with a magic-multiply `DivGuard` | `DivGuard::uses_magic_multiply` |
| operands not both proven `≥ 0` | `DivFacts::{lhs_range, rhs_range}` through `div_guard::plan` (both proven keeps `udiv`/`urem`, the `index` idiom; a dividend proven `≥ 0` over an unproven divisor stays signed and is eligible) |
| divisor not a compile-time constant | LLVM constant test (constants go through `const_div`) |
| opt level `-O2` or `-O3` | `OptLevel::wants_runtime_div_magic` |
| host target, not Win64 | `CodegenOptions::runtime_div_magic_ok` |

The last row is a target gate: the magic is a call to a native-IR leaf that
returns `{ i64, i64 }` in two registers. A cross-target build would pull the
monolithic `libaxle_runtime.a`, and the x86-64 Windows C ABI returns that pair
through a hidden `sret` pointer that codegen has no path for. Off those targets
the hardware `idiv` stays.

Once the node qualifies, it emits a divisor-value unswitch:

```text
if |d| ≥ 2  → q = magic sequence over axle_sdiv_magic(d)   (UB-guard-free)
else        → the ordinary guarded hardware idiv           (handles 0 / ±1)
```

`axle_sdiv_magic(d)` (the pure `axle_runtime::strength_reduce` helper) returns `{ magic, aux }`. `aux` packs the shift in byte 0 and `add + 1 ∈ {0,1,2}` in byte 1.

Codegen unpacks `(M, shift, add)` and runs the shared `mulhi_signed` + `shift_and_signbit` (+ `magic_remainder` for `%`) sequence, with `add · l` for the numerator correction. The constant path uses a compile-time `± l` instead, to stay lean.

`axle_sdiv_magic` carries `nounwind nofree nosync willreturn memory(none) speculatable noinline`. It is pure and total, so LICM lifts the whole call past the eligibility branch into the preheader. `noinline` keeps it out-of-line: its body carries its own bounded loop, and inlining it into the caller's loop would sink that loop inside, where LICM cannot hoist it.

Its definition reaches the user module as a `linkonce_odr` native-IR leaf (`RUNTIME_LINKONCE_IR`). `Compiler::import_native_ir` (`compiler/fold.rs`) folds it at `-O ≥ 2` on a host target with no allocation counting, the same gate as the inline leaves.

The leaf is a real in-module symbol, so the monolithic `libaxle_runtime.a` object is never pulled, and `globaldce` drops it when unused. The runtime's `build.rs` rewrites the leaf's `memory(inaccessiblemem: …)` summary, whatever its access kind, to the pure truth `memory(none) speculatable willreturn`.

Gated off below `-O2`: the pipeline runs no LICM there, so the prep would be a per-iteration division-bearing call — a net loss. `axle_runtime`'s `test_axle_sdiv_magic_reproduces_hardware_div_rem` pins the packed `(magic, shift, add)` to hardware `/`/`%` bit-for-bit.

The `loop_invariant_divisor` integration guard asserts that `O2` reaches the magic prep and `O1` does not, and `loop_variant_divisor_stays_idiv` keeps a loop-varying divisor on `idiv`.

## Division-guard elision

A signed `sdiv` / `srem` is UB in LLVM on two operand shapes — `r == 0` (divide by zero) and `l == INT_MIN && r == −1` (signed overflow) — both producing a poison value.

Codegen guards against them with a runtime abort (`emit_signed_div_guard` → `axle_panic_msg`, `labels::LL_SDIV_GUARD_*`), so the user sees a named diagnostic instead of a poisoned result.

The guard is skipped when it is provably dead, or shrunk to its zero clause when only the overflow clause is, along one of four paths, in this order:

1. **Constant-divisor strength reduction** — when
   `const_int_div_strength_reduce` returns `Some`, the divisor was a
   constant `≠ 0, ±1`: neither UB shape can fire, and the multiply/shift
   sequence has no `sdiv` to guard. The guard is never reached.
2. **Sema `DivGuard` stamp** — `div_guard::plan` reads the node's stamped
   `DivGuard`, and `clauses_of` answers `DivGuardClauses::Elided` when the
   stamp proves the divisor `≥ 1` (so both `== 0` and `INT_MIN / −1` are
   impossible). This is the CONV-001 read: codegen consults the field the
   node carries, never re-deriving the range. The compound `x /= y` path
   carries no per-node stamp and always passes `DivGuardClauses::Full`.
3. **One operand proven `>= 0`** — `plan` reads the node's `lhs_range` /
   `rhs_range`. A dividend `>= 0` is never `INT_MIN` and a divisor `>= 0` is
   never `-1`, so `INT_MIN / -1` cannot occur and the guard shrinks to the
   zero-divisor compare (`DivGuardClauses::ZeroDivisorOnly`). Both operands
   `>= 0` select `udiv`/`urem` instead, which carries the same single clause.
4. **Constant-fold fallback** — `is_const_signed_div_safe(l, r)` catches
   a constant non-zero, non-`−1` divisor (both UB shapes dead regardless
   of the dividend), or a constant `−1` divisor with a constant dividend
   that is not `INT_MIN`. A non-constant divisor returns `false` and keeps
   the guard.

```text
                          l / r   or   l % r    (signed)
                                │
   const_int_div_strength_reduce(r)?  ── Some ──▶ multiply/shift sequence,
                                │                  no sdiv/srem — no guard
                                │ None (r not a usable constant)
                                ▼
   the node's DivGuard proves r ≥ 1?  ── yes ──▶ DivGuardClauses::Elided
                                │                 (sema proved r ≥ 1)
                                │ no (or the node-less `/=` path)
                                ▼
   one operand proven ≥ 0?  ── yes ──▶ DivGuardClauses::ZeroDivisorOnly
                                │        (no INT_MIN / -1 clause)
                                │ no
                                ▼
   is_const_signed_div_safe(l, r)?  ── true ──▶ guard skipped
                                │                (constant-fold fallback)
                                │ false
                                ▼
                    emit_signed_div_guard → axle_panic_msg on r==0 or
                    (l==INT_MIN && r==-1), labels::LL_SDIV_GUARD_*
```

`arith_int` runs `emit_div_guard` only when the op is `Div`/`Mod` and the guard is not `Elided`. For a signed operation the guard is `emit_signed_div_guard` (zero and `INT_MIN / −1` clauses, the zero clause alone under `ZeroDivisorOnly`), skipped when `is_const_signed_div_safe` holds.

For an unsigned operation the guard is the zero clause alone (`emit_unsigned_div_guard`), skipped when `is_const_unsigned_div_safe` holds, because `udiv` has no `INT_MIN / −1` shape.

An integer vector `/` `%` reads the same stamp. `div_guard` (sema) proves a `splat` or literal-list divisor whose lanes are all literals in `1..=lane_max`, and `arith_vector` takes a `DivPlan` whose `clauses` come from `div_guard::stamped_clauses`; `Elided` skips `emit_vector_div_guard`.

The vector form has no operand-range plan, so only the guard fact applies, and the compound `v /= d` passes `Full`.

A float `/` `%` has no guard: it follows IEEE-754 (`x / 0.0` is `±Inf`,
`0.0 / 0.0` and `x % 0.0` are `NaN`) and lowers to a bare `fdiv` / `frem`, in
the stand-alone, the compound and the vector form alike. The lane-wise guard of
`ops/vector_div_guard.rs` is integer-only; it folds its per-lane mask to one
`i1`.

## Fact table

| Lowering | Emitted on | Licensing fact | Stamped by | Read by |
|---|---|---|---|---|
| constant strength reduction | `/` `%` by an LLVM constant: signed other than `0`, `±1`; unsigned a power of two from 2 up | the divisor is a compile-time constant (a codegen test on the operand; no sema stamp) | codegen | `ops/const_div.rs::const_int_div_strength_reduce` |
| loop-invariant runtime magic | a signed `i64` `/` `%` in a loop, at `-O2` and `-O3` on a host target that is not Win64 | `DivGuard::uses_magic_multiply` on the node; the operands are not both proven `>= 0` | `hir_analyses::arithmetic::loop_invariant_divisor`, fused by `hir_analyses::shared::div_facts` | `ops/magic_div.rs::try_lower` |
| guard elision | a signed or unsigned `/` `%` with a runtime guard | the stamped `DivGuard` proves the divisor `>= 1`; a `DivFacts` operand interval proves `>= 0` | `hir_analyses::arithmetic::{div_guard, positive_range}`, `hir_analyses::range` | `ops/div_guard.rs::plan` and `clauses_of` |

## Facts read off the HIR (CONV-001)

| Fact | Source field | Producer |
|---|---|---|
| Divisor proven `≥ 1` → drop signed guard | `HirArithBinary::div` (`DivFacts.guard`) | `hir_analyses::arithmetic::div_guard` (literal) and `hir_analyses::arithmetic::positive_range` (interval) |
| Signed vs unsigned `div`/`rem` | `ScalarSignedness` on the arith node | `hir_analyses::arithmetic::scalar_signedness` |
| Divisor loop-invariant → magic-multiply | `HirArithBinary::div` (`DivFacts.guard`) | `hir_analyses::arithmetic::loop_invariant_divisor` |
| Both operands proven `≥ 0` → `udiv`/`urem`; either one → no `INT_MIN / -1` clause | `DivFacts::{lhs_range, rhs_range}` on the node, read by `ops::div_guard::plan` | `hir_analyses::range` |

Codegen never walks an operand to classify it: the guard, the signedness and the proven ranges are all fields on the node, and `ops::div_guard::plan` turns them into the plan the emitters follow.

The `DivGuard` is written only through `hir_analyses::shared::div_facts`, which fuses the three producers above into one plan on the node.

See [`../../sema/analyses/lowering-stamps.md`](../../sema/analyses/lowering-stamps.md) for the producer side, and [`../../sema/analyses/value-range/div-guard.md`](../../sema/analyses/value-range/div-guard.md) for the value-range interval that backs `div_guard`.

## Signedness of an integer operation

Three places pick `sdiv` against `udiv`, `ashr` against `lshr`, or a signed
against an unsigned predicate. Each reads the signedness of the type that owns
the answer, never a default.

| Place | Rule |
|---|---|
| Compound targets (`x /= y`, `x %= y`, `x >>= y`) | The target's own type names the instruction family, as the stand-alone operator does with its left operand. `assignment/assign.rs` passes `result_ty.scalar_signedness()`; no `DivFacts` node exists there, so every guard clause stays. |
| Range patterns | `PatternSubject` carries the scrutinee's `Signedness` through `pattern_matches` and the struct sub-patterns, and the bounds compare in it. Each bound is extended by its own type, so an unsigned bound with its high bit set is not negative. |
| Arithmetic reuse | The per-block integer cache (`ops/arith.rs`) keys on operator and operand SSA ids alone, so it stands only for an instruction with no signedness: a wrapping `+` `-` `*`. A `/` `%` is never reused, and neither is a flagged `+` `-` that carries `nsw` or `nuw`. |

## See also

- [`overview.md`](overview.md) — the optimization catalogue + pass pipeline
- [`../lowering/memory/addressing.md`](../lowering/memory/addressing.md) — the parallel array-bounds guard + `BoundsCheckPolicy` elision
- [`../pipeline/dispatch.md`](../pipeline/dispatch.md) — the `ArithBinary` routing into `ops::arith`
- `crates/0-base/axle_common/src/strength_reduce.rs` — `signed_magic_64` (the number theory, R-09)

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| Runtime magic on Win64 and on cross targets | Gated off by `runtime_div_magic_ok`: the leaf returns a pair that Win64 passes through `sret`, and cross builds would pull the monolithic archive | a register-pair return path or an `sret` lowering in `ops::magic_div`, read against `CodegenOptions::runtime_div_magic_ok` |
| Compound `x /= y` and `x %= y` guard elision | No arithmetic node carries a `DivGuard`, so the compound path always emits the guard | the compound assignment lowering in `assignment/assign.rs` would need a node that carries `DivFacts` |
| Compound `x /= y` and `x %= y` magic multiply | `magic_div::try_lower` reads a node's loop-invariance stamp and is reached from `lower_int_node` alone; the compound path calls `arith_int` directly | the same node carrying the stamp |
