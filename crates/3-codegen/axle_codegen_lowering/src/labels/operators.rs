//! Labels of arithmetic, comparison, bitwise, unary and cast instructions.

// ── Arithmetic — integer ─────────────────────────────────────────────────────
pub const LL_ADD: &str = "add";
pub const LL_SUB: &str = "sub";
pub const LL_MUL: &str = "mul";
pub const LL_SDIV: &str = "sdiv";
pub const LL_SREM: &str = "srem";
/// Unsigned integer div / rem SSA names — back `u8x16 / u8x16` etc. on
/// the unsigned vector lanes (`udiv` / `urem` opcodes).
pub const LL_UDIV: &str = "udiv";
pub const LL_UREM: &str = "urem";
/// SSA name for the `@llvm.abs.iN` call site (the `abs` builtin).
pub const LL_ABS: &str = "abs";

// ── Magic-multiply division (`ops::const_div` + `ops::magic_div`) ─────────────
/// The `mulhiₛ(l, M)` high-multiply result feeding a magic-division quotient.
pub const LL_MAGIC_MULHI: &str = "magic.mulhi";
/// The magic quotient after correction + shift + sign-bit fold.
pub const LL_MAGIC_Q: &str = "magic.q";
/// The `shift` amount unpacked from `axle_sdiv_magic`'s `aux` word.
pub const LL_MAGIC_SHIFT: &str = "magic.shift";
/// The numerator-correction addend (`add ∈ {−1, 0, 1}`) unpacked from `aux`.
pub const LL_MAGIC_ADD: &str = "magic.add";
/// The `add · l` numerator correction term.
pub const LL_MAGIC_CORR: &str = "magic.corr";
/// `magic ≠ 0` predicate selecting the magic path over the guarded `idiv`.
pub const LL_MAGIC_ELIGIBLE: &str = "magic.eligible";
/// The `axle_sdiv_magic(d)` aggregate return, and its unpacked fields.
pub const LL_MAGIC_CALL: &str = "magic.call";
pub const LL_MAGIC_M: &str = "magic.m";
pub const LL_MAGIC_AUX: &str = "magic.aux";
/// Basic-block labels for the runtime magic / small-divisor unswitch.
pub const LL_MAGIC_BB: &str = "sdiv.magic";
pub const LL_MAGIC_SMALL_BB: &str = "sdiv.small";
pub const LL_MAGIC_MERGE_BB: &str = "sdiv.merge";
/// The merged quotient/remainder φ at the unswitch join.
pub const LL_MAGIC_RESULT: &str = "magic.result";

// ── Arithmetic — float ───────────────────────────────────────────────────────
pub const LL_FADD: &str = "fadd";
pub const LL_FSUB: &str = "fsub";
pub const LL_FMUL: &str = "fmul";
pub const LL_FDIV: &str = "fdiv";
pub const LL_FREM: &str = "frem";

// ── Compare ──────────────────────────────────────────────────────────────────
pub const LL_ICMP: &str = "icmp";
pub const LL_FCMP: &str = "fcmp";
pub const LL_PTR_TO_INT: &str = "ptrtoint";
pub const LL_INT_TO_PTR: &str = "inttoptr";

// ── Bitwise ──────────────────────────────────────────────────────────────────
pub const LL_AND: &str = "and";
pub const LL_OR: &str = "or";
pub const LL_XOR: &str = "xor";
pub const LL_SHL: &str = "shl";
pub const LL_ASHR: &str = "ashr";
pub const LL_LSHR: &str = "lshr";
pub const LL_SHIFT_COUNT_ZEXT: &str = "shift.count.zext";
pub const LL_SHIFT_COUNT_TRUNC: &str = "shift.count.trunc";
/// The widening of a `& | ^` operand to the other's width. Named for what it
/// does and not for the opcode, because the opcode is the operand type's to
/// choose: `sext` on a signed operand, `zext` on an unsigned one.
pub const LL_BITOP_LHS_WIDEN: &str = "bitop.lhs.widen";
pub const LL_BITOP_RHS_WIDEN: &str = "bitop.rhs.widen";

// ── Unary ────────────────────────────────────────────────────────────────────
pub const LL_NEG: &str = "neg";
pub const LL_FNEG: &str = "fneg";
pub const LL_LNOT: &str = "lnot";
pub const LL_BNOT: &str = "bnot";

// ── Casts ────────────────────────────────────────────────────────────────────
pub const LL_SEXT: &str = "sext";
pub const LL_ZEXT: &str = "zext";
pub const LL_TRUNC: &str = "trunc";
pub const LL_SITOFP: &str = "sitofp";
pub const LL_UITOFP: &str = "uitofp";
pub const LL_FPTOSI_SAT: &str = "fptosi.sat";
pub const LL_FPEXT: &str = "fpext";
pub const LL_FPTRUNC: &str = "fptrunc";
pub const LL_BITCAST: &str = "bitcast";

// ── Compound assignment / inc-dec / deref ────────────────────────────────────
pub const LL_DEREF: &str = "deref";

// ── Super / ctor dispatch ────────────────────────────────────────────────────
pub const LL_SUPER_SELF: &str = "super.self";
pub const LL_SUPER_CTOR: &str = "super.ctor";
pub const LL_STDLIB_HANDLE_NEW: &str = "stdlib_handle_new";
