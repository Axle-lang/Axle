//! `return [value]` lowering — routes through the canonical
//! function-exit chain so cleanups + defers + arena-reset run in
//! the correct order regardless of whether a value is returned.
//!
//! Both zero-substitution for void-promoted returns (`return;` in a
//! `fn main() : void` whose signature was promoted to `i32`) and
//! width coercion (sext / trunc when the value's LLVM type doesn't
//! match the function's effective return type) live in
//! [`ProgramCodegen::emit_function_exit`] so the explicit-`return`,
//! tail-expression, and fall-off-the-end paths share the same shims.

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
    // execute. `value: None` against a non-Unit effective return
    // type is normalised to the canonical zero inside
    // `emit_function_exit::zero_for_promoted_return`.
    let return_value = match value {
        Some(e) => Some(dispatcher::lower_expr(cg, e)?),
        None => None,
    };
    cg.emit_function_exit(ExitReason::Return {
        value: return_value,
    })
}
