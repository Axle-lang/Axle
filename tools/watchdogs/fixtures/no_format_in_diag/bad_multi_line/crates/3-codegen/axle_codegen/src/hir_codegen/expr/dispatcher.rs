//! Fixture: the originally-covered shape — a diagnostic body wrapped by
//! rustfmt across several lines. Must stay rejected.
use crate::error::{internal_err, msg, CodegenError};

fn lower(cg: &mut ProgramCodegen, expr: &HirExpr) -> Result<(), CodegenError> {
    Err(internal_err(format!(
        "no lowerer for {} in {}",
        expr.kind_name(),
        cg.current_function_name()
    )))
}
