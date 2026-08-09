//! Fixture: the legitimate kernel-side form. The kernel is language-agnostic
//! (R-09) and cannot reach `axle_codegen::labels`, so its own label vocabulary
//! is a file-local `const` — named once, passed by name. Must be accepted.
const MULHI_L128: &str = "mulhi.l128";
const MULHI_PROD: &str = "mulhi.prod";

impl<'ctx, 'a> FnBuilder<'ctx, 'a> {
    fn mulhi_signed(&self, l: IntValue<'ctx>, m: IntValue<'ctx>) -> IrResult<IntValue<'ctx>> {
        let wide = self.ctx.i128_type();
        let l128 = self.builder.build_int_s_extend(l, wide, MULHI_L128)?;
        let prod = self.builder.build_int_mul(l128, l128, MULHI_PROD)?;
        Ok(prod)
    }
}
