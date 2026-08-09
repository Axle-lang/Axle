//! Fixture: an ad-hoc diagnostic body that happens to fit on one line.
//! The gate only looked for a `format!(` left open at end of line, so a
//! message short enough for rustfmt to keep inline was never inspected —
//! yet it is exactly as un-centralised as the wrapped one.
use crate::error::{internal_err, msg, CodegenError};

fn lower(cg: &mut ProgramCodegen, expr: &HirExpr) -> Result<(), CodegenError> {
    Err(internal_err(format!("no lowerer for {}", expr.kind_name())))
}
