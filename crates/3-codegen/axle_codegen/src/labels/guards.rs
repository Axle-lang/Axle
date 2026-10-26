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

// ── Float div / rem runtime guard (divisor == 0.0 → abort) ───────────────────
pub const LL_FDIV_GUARD_RZERO: &str = "fdiv.guard.rzero";
pub const LL_FDIV_GUARD_PANIC: &str = "fdiv.guard.panic";
pub const LL_FDIV_GUARD_OK: &str = "fdiv.guard.ok";
pub const LL_FDIV_GUARD_ABORT: &str = "fdiv.guard.abort";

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

// Codegen-synthesised panic message (axle_panic_msg).
pub const LL_PANIC_MSG_CSTR: &str = "panic.cstr";
