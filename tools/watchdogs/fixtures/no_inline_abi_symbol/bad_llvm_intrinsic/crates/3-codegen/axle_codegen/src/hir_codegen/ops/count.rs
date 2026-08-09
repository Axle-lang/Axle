//! Fixture: an `llvm.*` intrinsic name minted at the emit site. The gate
//! knew only the `__axle_*` convention, so the intrinsic surface — under the
//! same kind of contract, and renamed by LLVM across releases — sat outside
//! it entirely. Both shapes are planted: the fixed spelling, and the
//! `format!`-built one that picks an overload from the operand width, which
//! is the one that links and then miscompiles when it picks wrong.

fn count_leading_zeros(cg: &mut ProgramCodegen, bits: u32) -> Result<(), CodegenError> {
    let assume = cg.declare_intrinsic("llvm.assume")?;
    let ctlz = cg.declare_intrinsic(&format!("llvm.ctlz.i{}", bits))?;
    Ok(())
}
