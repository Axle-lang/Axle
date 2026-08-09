//! Fixture: the intrinsic table itself — the one place an `llvm.*` spelling
//! is written, in both the fixed and the width-parameterised form. Exempt.

/// Control-dependent proof carrier.
pub const LL_INTR_ASSUME: &str = "llvm.assume";

/// Count-leading-zeros, overloaded on the operand width — the suffix IS the
/// overload, so it is built here and nowhere else.
pub fn ll_ctlz_intrinsic(bits: u32) -> String {
    format!("llvm.ctlz.i{}", bits)
}
