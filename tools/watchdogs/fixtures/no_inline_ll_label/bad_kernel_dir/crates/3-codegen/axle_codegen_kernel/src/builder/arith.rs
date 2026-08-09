//! Fixture: an inline label minted inside the kernel. The gate's scan root
//! stopped at `axle_codegen/src`, so every label the kernel spells itself
//! sat outside the scan entirely — the dir hole this fixture closes.
impl<'ctx, 'a> FnBuilder<'ctx, 'a> {
    fn mulhi_signed(&self, l: IntValue<'ctx>, m: IntValue<'ctx>) -> IrResult<IntValue<'ctx>> {
        let wide = self.ctx.i128_type();
        let l128 = self.builder.build_int_s_extend(l, wide, "mulhi.l128")?;
        let step = self.builder.build_int_mul(l128, l128, &format!("mulhi.step.{}", 0))?;
        Ok(step)
    }
}
