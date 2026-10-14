# Divisor strength reduction + division-guard elision

Three related lowerings that keep integer `/` `%` fast and UB-free:

- **Constant strength reduction** (`hir_codegen/ops/const_div.rs`) — a
  constant divisor becomes a multiply/shift sequence instead of a
  hardware `idiv`.
- **Loop-invariant runtime magic** (`hir_codegen/ops/magic_div.rs`) — a
  *runtime* divisor that a sema pass proved invariant in its loop becomes
  a magic-multiply whose `(M, shift)` prep LLVM's LICM hoists out of the
  loop. Fills the gap LLVM never closes on its own (it strength-reduces
  only *constant* divisors).
- **Guard elision** (`hir_codegen/ops/arith.rs`) — the signed
  `divisor == 0` / `INT_MIN / −1` UB guard is dropped when sema (or a
  constant fold) proves it dead.

Both are called from `ops::arith::arith_int`, the shared integer-op
lowerer (standalone `x / y` and compound `x /= y` both route through
it). The array-bounds guard is the parallel case on the memory side —
[`../lowering/memory/addressing.md`](../lowering/memory/addressing.md) §"Bounds guard".

## Why strength-reduce in codegen

A hardware signed `idiv` is a long-latency, poorly pipelined instruction, so
it dominates any div-heavy loop. At `-O ≥ 2` LLVM's
own strength reduction replaces a constant-divisor `idiv` with a
multiply/shift, but below `-O2` the pipeline is the canonicalisation spec plus
the cost-model `inline`
(`always-inline,inline,mem2reg,sroa,early-cse,simplifycfg`), none of which
strength-reduces a division — and it runs at `-O1`
alone, `-O0` running no pass at all — so the `idiv` survives into the object
file and dominates any div-heavy loop. `const_div.rs`
performs the substitution during lowering, so the profile holds even in
an unoptimised build — the one place codegen emits a *shape* the backend
would otherwise reach on its own, done here because that pass is not in the
pipeline below `-O2`. At `-O ≥ 2` the emitted sequence is what LLVM would have
produced anyway, so there is no pessimisation.

The number theory — the Hacker's-Delight magic constant `(M, s)` for a
divisor `d` — lives in L0 as `axle_common::strength_reduce::signed_magic_64`:
it manipulates plain machine integers, references no IR value and no Axle
type, so L0 owns the arithmetic while `axle_codegen` owns the *decision* to
reduce and the LLVM *emission* (R-09). `axle_common::strength_reduce::signed_magic_64`
re-exports it so the kernel API is unchanged; the runtime
(`axle_runtime::strength_reduce`, below) keeps a self-contained copy pinned to
it by a test, since its native-IR-leaf compile may reference no other crate.

The one shared *IR* primitive — `mulhiₛ(l, M)`, the high 64 bits of the
signed 128-bit product — is `FnBuilder::mulhi_signed` in the kernel, driven by
both the constant path (`const_div.rs`) and the runtime path (`magic_div.rs`),
so the shape LLVM recognises as a single `imul`-and-take-high lives in exactly
one place.

## `const_int_div_strength_reduce` — the emitted shapes

`const_int_div_strength_reduce(cg, op, l, r, signed)` returns
`Some(value)` when it handled `r`, or `None` to fall through to the
guarded `sdiv` / `srem`. The divisor `r` must be an LLVM constant
(`get_sign_extended_constant`); a non-constant divisor is never reduced.

| Divisor shape | `/` lowering | `%` lowering |
|---|---|---|
| Unsigned `2^k` | `lshr l, k` | `and l, (2^k − 1)` |
| Signed `2^k` (positive) | `q = (l + ((l >>ₛ W−1) >>ᵤ W−k)) >>ₛ k` | `l − (q << k)` |
| Signed `d`, `\|d\| ≥ 2`, not `2^k` | magic-multiply (below) | `l − q·d` |
| `d ∈ {−1, 0, 1}` | — (`None`, falls through) | — |

- **Power of two, unsigned** — a plain logical shift / mask.
- **Power of two, signed** — signed division rounds *toward zero*, so a
  bias is added before the arithmetic shift: `(l >>ₛ W−1)` broadcasts the
  sign bit, `>>ᵤ W−k` turns it into `2^k − 1` for a negative `l` and `0`
  otherwise. Exact for every input including `INT_MIN`.
- **Any other constant** — the magic-multiply
  `q = (mulhiₛ(l, M) [± l]) >>ₛ s` then `+ signbit`, with `(M, s)` the
  `signed_magic_64` constants. `mulhiₛ` is the high 64 bits of the signed
  128-bit product (emitted as an `i128` `mul` + `ashr 64` + `trunc`). The
  optional `± l` correction fires when the numerator's sign disagrees
  with `M` (`c > 0 && M < 0` → `+ l`; `c < 0 && M > 0` → `− l`); the final
  `+ signbit` (a logical shift of the top bit) rounds toward zero. `%` is
  `l − q·d`.

**Narrow widths.** The magic table is 64-bit. An `iN` operand
(`N < 64`) is `sext`ed to i64, lowered by the same magic, and the i64
result `trunc`ated back to `iN` — value-identical because `d ∉ {−1,0,1}`
rules out the one overflowing quotient (`iN::MIN / −1`). `i128`+ operands
fall through (`None`). Every intermediate goes through the guarded
`cg.ir()` builder with `labels::LL_*` opcodes (`LL_ASHR`, `LL_LSHR`,
`LL_AND`, `LL_SEXT`, `LL_MUL`, `LL_TRUNC`, …) — no inline label literal
(CONV-006).

## Loop-invariant runtime-divisor magic

LLVM strength-reduces only *constant* divisors; a runtime divisor stays a
hardware `idiv` even at `-O3`. When that divisor is **loop-invariant**, the
magic prep can be computed once and hoisted, turning a per-iteration `idiv` into
a multiply. `magic_div.rs` does exactly this.

**Sema decides** (`hir_analyses::loop_invariant_divisor`): it stamps the
magic-multiply half of the node's `DivGuard` on each signed `i64` `/` `%` inside
a loop whose divisor reads a parameter (immutable) or a local that is neither
address-taken nor assigned in any enclosing loop. A division whose result is
truncated to a narrower int (the `arr.get((v % len) as i32)` index idiom) is
*not* stamped — that case belongs to the `range` non-negativity path, whose
`assume(idx ≥ 0)` guard-elision the magic branch would break. This is purely a
profitability gate: the magic is a pure function of the divisor, so an
un-stamped node keeps the `idiv` and a mis-stamped one only loses hoisting,
never miscompiles.

**Codegen transcribes** (`magic_div::try_lower`, read by `ops::arith::arith`):
for a stamped, non-constant, negative-capable-dividend, signed `i64` node at
`OptLevel::wants_runtime_div_magic()` (`-O2` / `-O3`), it emits a divisor-value
unswitch —

```text
if |d| ≥ 2  → q = magic sequence over axle_sdiv_magic(d)   (UB-guard-free)
else        → the ordinary guarded hardware idiv           (handles 0 / ±1)
```

`axle_sdiv_magic(d)` (the pure `axle_runtime::strength_reduce` helper) returns
`{ magic, aux }` — `aux` packs the shift in byte 0 and `add + 1 ∈ {0,1,2}` in
byte 1. Codegen unpacks `(M, shift, add)` and runs the shared
`const_div::{mulhi via `mulhi_signed`, shift_and_signbit, magic_remainder}`
sequence with `add · l` for the numerator correction (the const path uses a
compile-time `± l` instead, to stay lean at `-O0`).

`axle_sdiv_magic` is `memory(none) speculatable willreturn noinline`: pure and
total, so LICM lifts the whole call past the eligibility branch into the
preheader; `noinline` keeps it out-of-line (its body carries its own bounded
loop — inlining it into the caller's loop would sink that loop inside,
unhoistable). It reaches the user module as an inlinable-but-out-of-line
`linkonce_odr` native-IR leaf (`RUNTIME_LINKONCE_IR`, folded by
`import_native_ir` at `-O ≥ 2` on host): a real in-module symbol so the
monolithic `libaxle_runtime.a` object is never pulled (which would clash with
the folded `runtime.bc`), dropped by `globaldce` when unused. `build.rs`
rewrites `rustc`'s conservative `memory(inaccessiblemem: write)` on the leaf to
the truth (`memory(none) speculatable willreturn`).

Gated off at `-O0`: the pipeline runs no LICM there, so the prep would be a
per-iteration division-bearing call — a net loss. `axle_runtime`'s
`test_axle_sdiv_magic_reproduces_hardware_div_rem` pins the packed
`(magic, shift, add)` to hardware `/`/`%` bit-for-bit, and the `lcg_nonneg` /
`loop_invariant_divisor` integration IR guards lock the interaction and the
`-O2`-fires-`-O0`-doesn't gate.

## Division-guard elision

A signed `sdiv` / `srem` is UB in LLVM on two operand shapes — `r == 0`
(divide by zero) and `l == INT_MIN && r == −1` (signed overflow) — both
producing a poison value. Codegen guards against them with a runtime
abort (`emit_signed_div_guard` → `axle_panic_msg`,
`labels::LL_SDIV_GUARD_*`), so the user sees a named diagnostic instead
of a poisoned result. The guard is skipped only when it is provably
dead, along one of three paths, in this order:

1. **Constant-divisor strength reduction** — when
   `const_int_div_strength_reduce` returns `Some`, the divisor was a
   constant `≠ 0, ±1`: neither UB shape can fire, and the multiply/shift
   sequence has no `sdiv` to guard. The guard is never reached.
2. **Sema `div_guard` stamp** — `arith` reads the node's stamped
   `DivGuard` and passes `SignedDivGuard::Elide` when it proves the divisor
   `≥ 1` (so both `== 0` and `INT_MIN / −1` are impossible). This is the
   CONV-001 read: codegen consults the field the node carries, never
   re-deriving the range.
   The compound `x /= y` path carries no per-node stamp and always passes
   `SignedDivGuard::Emit`.
3. **Constant-fold fallback** — `is_const_signed_div_safe(l, r)` catches
   a constant non-zero, non-`−1` divisor (both UB shapes dead regardless
   of the dividend), or a constant `−1` divisor with a constant dividend
   that isn't `INT_MIN`. Same conclusion clang / rustc reach on constant
   operands. A non-constant divisor returns `false` and keeps the guard.

```
                          l / r   or   l % r    (signed)
                                │
   const_int_div_strength_reduce(r)?  ── Some ──▶ multiply/shift sequence,
                                │                  no sdiv/srem — no guard
                                │ None (r not a usable constant)
                                ▼
   the node's `DivGuard` proves r ≥ 1?  ── yes ──▶ SignedDivGuard::Elide
                                │                 (sema proved r ≥ 1)
                                │ no (or the node-less `/=` path)
                                ▼
   is_const_signed_div_safe(l, r)?  ── true ──▶ guard skipped
                                │                (constant-fold fallback)
                                │ false
                                ▼
                    emit_signed_div_guard → axle_panic_msg on r==0 or
                    (l==INT_MIN && r==-1), labels::LL_SDIV_GUARD_*
```

`arith_int` emits the guard only when *all* of: the op is `Div`/`Mod`,
the operands are signed, `guard == Emit`, and `is_const_signed_div_safe`
is `false`. Every current scalar integer is signed, so the signed path
is the one taken; `udiv`/`urem` carry no `INT_MIN / −1` shape and need no
overflow guard (the vector-lane guard is `ops/vector_div_guard.rs`, and
the float `f / 0.0` guard is `emit_float_div_guard`, both in
`ops/arith.rs`).

## Facts read off the HIR (CONV-001)

| Fact | Source field | Producer |
|---|---|---|
| Divisor proven `≥ 1` → drop signed guard | `HirArithBinary::div` (`DivFacts.guard`) | `hir_analyses::div_guard` |
| Signed vs unsigned `div`/`rem` | `ScalarSignedness` on the arith node | `hir_analyses::scalar_signedness` |
| Divisor loop-invariant → magic-multiply | `HirArithBinary::div` (`DivFacts.guard`) | `hir_analyses::loop_invariant_divisor` |
| Dividend / operands proven `≥ 0` → `udiv`/`urem` | `HirProgram::nonneg_values` | `hir_analyses::range` |
| Float divisor proven not `±0.0` → drop the zero compare | `HirArithBinary::div` (`DivFacts.guard`), read by `ops::div_guard::float_guard` | `hir_analyses::float_divisor` |

Codegen never inspects the operand range or re-classifies signedness at
the emission site; it reads the stamped fact and emits the matching
shape. See
[`../../sema/analyses/lowering-stamps.md`](../../sema/analyses/lowering-stamps.md)
for the producer side and
[`../../sema/typing/bounds-analysis.md`](../../sema/typing/bounds-analysis.md)
for the value-range interval that backs `div_guard`.

## See also

- [`overview.md`](overview.md) — the optimization catalogue + pass pipeline
- [`../lowering/memory/addressing.md`](../lowering/memory/addressing.md) — the parallel array-bounds guard + `BoundsCheckPolicy` elision
- [`../pipeline/dispatch.md`](../pipeline/dispatch.md) — the `ArithBinary` routing into `ops::arith`
- `crates/3-codegen/axle_codegen_kernel/README.md` — `signed_magic_64` (the number theory, R-09)
