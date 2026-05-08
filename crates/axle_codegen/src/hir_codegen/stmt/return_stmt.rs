//! `return [value]` lowering — routes through the canonical
//! function-exit chain so cleanups + defers + arena-reset run in
//! the correct order regardless of whether a value is returned.

use super::dispatcher;
use super::exit::ExitReason;
use super::ProgramCodegen;
use crate::error::CodegenError;

pub(in crate::hir_codegen) fn lower_return<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    value: Option<&axle_hir::HirExpr>,
) -> Result<(), CodegenError> {
    // Evaluate the return value (if any) BEFORE the canonical exit
    // chain runs so any locals it reads are still live when defers
    // execute.
    let return_value = match value {
        Some(e) => Some(dispatcher::lower_expr(cg, e)?),
        None => None,
    };
    cg.emit_function_exit(ExitReason::Return {
        value: return_value,
    })
}
