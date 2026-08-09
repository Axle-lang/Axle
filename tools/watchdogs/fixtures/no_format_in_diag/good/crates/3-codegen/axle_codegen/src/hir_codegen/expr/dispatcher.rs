//! Fixture: the legitimate call-site forms. Must be accepted.
use crate::error::{internal_err, msg, CodegenError};

fn lower(cg: &mut ProgramCodegen, expr: &HirExpr) -> Result<(), CodegenError> {
    // The wording lives in the factory; the site names it.
    if expr.is_error() {
        return Err(internal_err(msg::HIR_ERROR_REACHED_CODEGEN));
    }
    // A factory taking the varying part as an argument.
    Err(internal_err(msg::no_lowerer_for(expr.kind_name())))
}

fn label_for(id: LocalId) -> String {
    // A value fragment, not a message: no wording to centralise.
    format!("{}", id.0)
}
