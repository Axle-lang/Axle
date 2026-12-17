//! `llvm.*` intrinsic symbols, fixed-name and width- or lane-parametric.

use axle_codegen_llvm_kernel::module::vector_intrinsic_symbol;
use axle_codegen_llvm_kernel::types::FloatBits;

// ── Fixed-name LLVM intrinsics ───────────────────────────────────────────────
// The non-parametric counterparts of the `ll_*_intrinsic(width)` factories
// below, centralised with them so one file answers "what LLVM intrinsics does
// codegen declare"; the optimisation-intrinsic emitters forward here rather than
// spelling the symbol locally.
/// `@llvm.assume(i1)` — static-fact optimisation hint.
pub const LL_INTR_ASSUME: &str = "llvm.assume";
/// `@llvm.prefetch.p0` — cache hint for a gather the hardware cannot predict.
pub const LL_INTR_PREFETCH: &str = "llvm.prefetch.p0";
/// `@llvm.lifetime.start.p0` — stack-slot live-range start marker.
pub const LL_INTR_LIFETIME_START: &str = "llvm.lifetime.start.p0";
/// `@llvm.lifetime.end.p0` — stack-slot live-range end marker.
pub const LL_INTR_LIFETIME_END: &str = "llvm.lifetime.end.p0";
/// `@llvm.memcpy.inline.p0.p0.i64` — always-inlined constant-length memcpy.
pub const LL_INTR_MEMCPY_INLINE_I64: &str = "llvm.memcpy.inline.p0.p0.i64";
/// `@llvm.memset.inline.p0.i64` — always-inlined constant-length memset.
pub const LL_INTR_MEMSET_INLINE_I64: &str = "llvm.memset.inline.p0.i64";

/// LLVM intrinsic name for the fused-multiply-add over a vector of
/// `lanes` × scalar — e.g. `llvm.fma.v8f32` for `lanes = 8` and
/// `scalar = "f32"`.
pub fn ll_fma_intrinsic(lanes: u32, scalar: &str) -> String {
    vector_intrinsic_symbol("llvm.fma", lanes, scalar)
}

/// LLVM intrinsic name for the masked gather of `lanes` × scalar — e.g.
/// `llvm.masked.gather.v16i32.v16p0`: it is overloaded on the result vector and
/// on the vector of pointers it reads through, the second suffix naming the
/// pointers' address space (`p0`, the only one an Axle program addresses).
pub fn ll_masked_gather_intrinsic(lanes: u32, scalar: &str) -> String {
    format!(
        "{}.v{lanes}p0",
        vector_intrinsic_symbol("llvm.masked.gather", lanes, scalar)
    )
}

// ── Integer-overloaded `llvm.*` intrinsic stems ──────────────────────────
//
// A stem, not a symbol: the width belongs to the call site, and LLVM's own
// mangling joins the two — `axle_codegen_llvm_kernel::module::int_intrinsic_symbol`.
// Naming the stem here and the rule there is what keeps a symbol from being
// built at one width while its signature is built at another.

/// LLVM count-trailing-zeros — `llvm.cttz.i32` at 32 bits. Lowered by the
/// bit-counting builtins (`builtins::bits`).
pub const LL_INTR_CTTZ: &str = "llvm.cttz";

/// LLVM count-leading-zeros — `llvm.ctlz.i64` at 64 bits.
pub const LL_INTR_CTLZ: &str = "llvm.ctlz";

/// LLVM population count — `llvm.ctpop.i32` at 32 bits.
pub const LL_INTR_CTPOP: &str = "llvm.ctpop";

/// LLVM absolute value — `llvm.abs.i32` at 32 bits. Lowered by the `abs`
/// builtin synthesised from sema's `srem` peephole.
pub const LL_INTR_ABS: &str = "llvm.abs";

/// LLVM bit reverse — `llvm.bitreverse.i64` at 64 bits. Lowered by the
/// `bitreverse_i64` builtin the stdlib's `bitReverse64` wrapper calls through.
pub const LL_INTR_BITREVERSE: &str = "llvm.bitreverse";

/// LLVM byte swap — `llvm.bswap.i64` at 64 bits. Lowered by the `bswap_i64`
/// builtin the stdlib's `byteSwap64` wrapper calls through.
pub const LL_INTR_BSWAP: &str = "llvm.bswap";

/// LLVM funnel shift left — `llvm.fshl.i64` at 64 bits. A rotate-left by `n`
/// is `fshl(x, x, n)`; the shift amount is taken modulo the width, matching
/// the stdlib's `rotateLeft64` contract.
pub const LL_INTR_FSHL: &str = "llvm.fshl";

/// LLVM funnel shift right — `llvm.fshr.i64` at 64 bits. A rotate-right by
/// `n` is `fshr(x, x, n)`; same modulo rule, matching `rotateRight64`.
pub const LL_INTR_FSHR: &str = "llvm.fshr";

/// Checked integer arithmetic — each returns `{ iN, i1 }`, the wrapped result
/// and whether the exact one left the width. `llvm.sadd.with.overflow.i32` at
/// 32 bits.
pub const LL_INTR_SADD_OVERFLOW: &str = "llvm.sadd.with.overflow";
/// Unsigned checked add.
pub const LL_INTR_UADD_OVERFLOW: &str = "llvm.uadd.with.overflow";
/// Signed checked subtract.
pub const LL_INTR_SSUB_OVERFLOW: &str = "llvm.ssub.with.overflow";
/// Unsigned checked subtract.
pub const LL_INTR_USUB_OVERFLOW: &str = "llvm.usub.with.overflow";
/// Signed checked multiply.
pub const LL_INTR_SMUL_OVERFLOW: &str = "llvm.smul.with.overflow";
/// Unsigned checked multiply.
pub const LL_INTR_UMUL_OVERFLOW: &str = "llvm.umul.with.overflow";

// ── Lane-wise `llvm.*` intrinsic stems ───────────────────────────────────
//
// Overloaded on one vector type and mangled by
// `axle_codegen_llvm_kernel::module::vector_intrinsic_symbol`. `llvm.abs`,
// `llvm.ctlz` and `llvm.ctpop` above serve lanes too.

/// Float lane absolute value — `llvm.fabs.v8f32`: the sign bit cleared, so
/// `-0.0` answers `+0.0`.
pub const LL_INTR_FABS: &str = "llvm.fabs";
/// Correctly rounded float lane square root — `llvm.sqrt.v8f32`.
pub const LL_INTR_SQRT: &str = "llvm.sqrt";
/// Float lane round toward −∞ — `llvm.floor.v8f32`.
pub const LL_INTR_FLOOR: &str = "llvm.floor";
/// Float lane round toward +∞ — `llvm.ceil.v8f32`.
pub const LL_INTR_CEIL: &str = "llvm.ceil";
/// Float lane round toward zero — `llvm.trunc.v8f32`.
pub const LL_INTR_TRUNC: &str = "llvm.trunc";
/// Float lane round to nearest, half away from zero — `llvm.round.v8f32`.
pub const LL_INTR_ROUND: &str = "llvm.round";

/// Signed lane minimum — `llvm.smin.v16i32`.
pub const LL_INTR_SMIN: &str = "llvm.smin";
/// Signed lane maximum.
pub const LL_INTR_SMAX: &str = "llvm.smax";
/// Unsigned lane minimum.
pub const LL_INTR_UMIN: &str = "llvm.umin";
/// Unsigned lane maximum.
pub const LL_INTR_UMAX: &str = "llvm.umax";
/// Signed saturating add — `llvm.sadd.sat.v32i16`.
pub const LL_INTR_SADD_SAT: &str = "llvm.sadd.sat";
/// Unsigned saturating add.
pub const LL_INTR_UADD_SAT: &str = "llvm.uadd.sat";
/// Signed saturating subtract.
pub const LL_INTR_SSUB_SAT: &str = "llvm.ssub.sat";
/// Unsigned saturating subtract.
pub const LL_INTR_USUB_SAT: &str = "llvm.usub.sat";
/// Store of the lanes a mask selects, packed together —
/// `llvm.masked.compressstore.v32i16`.
pub const LL_INTR_COMPRESS_STORE: &str = "llvm.masked.compressstore";

/// LLVM unary float math intrinsic — e.g. `llvm.sqrt.f64`. `op` is the
/// intrinsic stem (`"sqrt"` / `"fabs"` / `"floor"` / `"ceil"` /
/// `"trunc"`) and `width` the operand width. Used to lower a faithful
/// libm `extern "C" fn` binding (`HirFunction::intrinsic`) to a single native
/// instruction instead of a `call @<sym>` into libm.
pub fn ll_float_unary_intrinsic(op: &str, width: FloatBits) -> String {
    format!("llvm.{}.f{}", op, width.bits())
}

/// LLVM saturating float→signed-int intrinsic name — e.g.
/// `llvm.fptosi.sat.i32.f64`. The sanctioned float→int conversion
/// lowers through this so out-of-range inputs clamp to the int bounds
/// and NaN maps to `0` (no poison). `int_bits` is the target integer
/// width, `float_bits` the source float width.
pub fn ll_fptosi_sat_intrinsic(int_bits: u32, float_bits: u32) -> String {
    format!("llvm.fptosi.sat.i{}.f{}", int_bits, float_bits)
}

/// LLVM saturating float→**unsigned**-int intrinsic name — e.g.
/// `llvm.fptoui.sat.i32.f64`. The unsigned twin of
/// [`ll_fptosi_sat_intrinsic`]: same saturating contract (out of range clamps,
/// NaN maps to `0`), and it clamps to `[0, 2^N - 1]` where the signed one
/// clamps to `[-2^(N-1), 2^(N-1) - 1]`. A negative float reaching the unsigned
/// form saturates to `0` rather than wrapping to a huge value.
pub fn ll_fptoui_sat_intrinsic(int_bits: u32, float_bits: u32) -> String {
    format!("llvm.fptoui.sat.i{}.f{}", int_bits, float_bits)
}

/// The lane form of [`ll_fptosi_sat_intrinsic`] — e.g.
/// `llvm.fptosi.sat.v4i32.v4f32`: overloaded on the result bundle, then on
/// the operand bundle, the order LLVM names a two-type intrinsic in.
pub fn ll_vector_fptosi_sat_intrinsic(lanes: u32, int_bits: u32, float_bits: u32) -> String {
    format!("llvm.fptosi.sat.v{lanes}i{int_bits}.v{lanes}f{float_bits}")
}

/// The lane form of [`ll_fptoui_sat_intrinsic`] — e.g.
/// `llvm.fptoui.sat.v4i32.v4f32`.
pub fn ll_vector_fptoui_sat_intrinsic(lanes: u32, int_bits: u32, float_bits: u32) -> String {
    format!("llvm.fptoui.sat.v{lanes}i{int_bits}.v{lanes}f{float_bits}")
}

/// LLVM intrinsic name for the horizontal bool-OR reduction over a
/// `<N x i1>` predicate vector — e.g. `llvm.vector.reduce.or.v4i1`.
/// The vector div/mod guard folds its per-lane "bad divisor" mask to
/// one `i1` through this.
pub fn ll_reduce_or_i1_intrinsic(lanes: u32) -> String {
    vector_intrinsic_symbol("llvm.vector.reduce.or", lanes, "i1")
}

/// LLVM intrinsic name for the horizontal signed-int-max reduction —
/// e.g. `llvm.vector.reduce.smax.v4i32`. `scalar` is the integer
/// width tag (`i8` / `i16` / `i32` / `i64`).
pub fn ll_reduce_smax_intrinsic(lanes: u32, scalar: &str) -> String {
    vector_intrinsic_symbol("llvm.vector.reduce.smax", lanes, scalar)
}

/// LLVM intrinsic name for the horizontal signed-int-min reduction.
pub fn ll_reduce_smin_intrinsic(lanes: u32, scalar: &str) -> String {
    vector_intrinsic_symbol("llvm.vector.reduce.smin", lanes, scalar)
}

/// LLVM intrinsic name for the horizontal unsigned-int-max
/// reduction — `umax`/`umin` back `u8x16.max()` / `.min()` on the
/// unsigned lanes.
pub fn ll_reduce_umax_intrinsic(lanes: u32, scalar: &str) -> String {
    vector_intrinsic_symbol("llvm.vector.reduce.umax", lanes, scalar)
}

/// LLVM intrinsic name for the horizontal unsigned-int-min reduction.
pub fn ll_reduce_umin_intrinsic(lanes: u32, scalar: &str) -> String {
    vector_intrinsic_symbol("llvm.vector.reduce.umin", lanes, scalar)
}

/// LLVM intrinsic name for the horizontal int-add reduction —
/// e.g. `llvm.vector.reduce.add.v4i32`. Same intrinsic for signed
/// and unsigned (two's complement addition).
pub fn ll_reduce_iadd_intrinsic(lanes: u32, scalar: &str) -> String {
    vector_intrinsic_symbol("llvm.vector.reduce.add", lanes, scalar)
}
