//! Runtime division and remainder guard labels, one family per operand kind.

// ── Signed div / rem runtime guard ───────────────────────────────────────────
pub const LL_SDIV_GUARD_RZERO: &str = "sdiv.guard.rzero";
pub const LL_SDIV_GUARD_RNEG1: &str = "sdiv.guard.rneg1";
pub const LL_SDIV_GUARD_LMIN: &str = "sdiv.guard.lmin";
pub const LL_SDIV_GUARD_OVF: &str = "sdiv.guard.ovf";
pub const LL_SDIV_GUARD_BAD: &str = "sdiv.guard.bad";
pub const LL_SDIV_GUARD_PANIC: &str = "sdiv.guard.panic";
pub const LL_SDIV_GUARD_OK: &str = "sdiv.guard.ok";
pub const LL_SDIV_GUARD_ABORT: &str = "sdiv.guard.abort";

// ── Unsigned div / rem runtime guard (divisor == 0 → abort) ──────────────────
// The unsigned form has no `INT_MIN / -1` overflow shape, so it carries the
// zero-divisor clause alone.
pub const LL_UDIV_GUARD_RZERO: &str = "udiv.guard.rzero";
pub const LL_UDIV_GUARD_PANIC: &str = "udiv.guard.panic";
pub const LL_UDIV_GUARD_OK: &str = "udiv.guard.ok";
pub const LL_UDIV_GUARD_ABORT: &str = "udiv.guard.abort";

// ── Vector div / rem runtime guard (any lane divisor bad → abort) ────────────
pub const LL_VDIV_GUARD_RZERO: &str = "vdiv.guard.rzero";
pub const LL_VDIV_GUARD_RNEG1: &str = "vdiv.guard.rneg1";
pub const LL_VDIV_GUARD_LMIN: &str = "vdiv.guard.lmin";
pub const LL_VDIV_GUARD_OVF: &str = "vdiv.guard.ovf";
pub const LL_VDIV_GUARD_BAD: &str = "vdiv.guard.bad";
pub const LL_VDIV_GUARD_ANY: &str = "vdiv.guard.any";
pub const LL_VDIV_GUARD_PANIC: &str = "vdiv.guard.panic";
pub const LL_VDIV_GUARD_OK: &str = "vdiv.guard.ok";
pub const LL_VDIV_GUARD_ABORT: &str = "vdiv.guard.abort";

// ── Integer overflow guard ───────────────────────────────────────────────────
// The abort of an unproven exact operation under `PlainOverflow::Traps`.
/// The cold block an overflowing operation branches to.
pub const LL_ARITH_OVF_PANIC: &str = "arith.ovf.panic";
/// The block the operation resumes in when it did not overflow.
pub const LL_ARITH_OVF_OK: &str = "arith.ovf.ok";
/// The abort call inside the cold block.
pub const LL_ARITH_OVF_ABORT: &str = "arith.ovf.abort";
/// The overflow call, its wrapped value and its overflow bit.
pub const LL_ARITH_OVF_CALL: &str = "arith.ovf.call";
pub const LL_ARITH_OVF_VALUE: &str = "arith.ovf.value";
pub const LL_ARITH_OVF_BIT: &str = "arith.ovf.bit";
/// The `checked*` result's flag: the exact result fit the width.
pub const LL_ARITH_FITS: &str = "arith.fits";
/// The saturating call, and the bound a saturating product clamps to.
pub const LL_ARITH_SAT_CALL: &str = "arith.sat.call";
pub const LL_ARITH_SAT_BOUND: &str = "arith.sat.bound";
/// Whether the operands of a saturating operation have opposite signs.
pub const LL_ARITH_SAT_SIGNS_DIFFER: &str = "arith.sat.signs.differ";
/// The xor of the operands, whose sign bit says whether their signs differ.
pub const LL_ARITH_SAT_SIGN_BITS: &str = "arith.sat.sign.bits";
pub const LL_ARITH_SAT_PRODUCT: &str = "arith.sat.product";

// Codegen-synthesised panic message (axle_panic_msg).
pub const LL_PANIC_MSG_CSTR: &str = "panic.cstr";
