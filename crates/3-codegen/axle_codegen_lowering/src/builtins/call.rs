//! Lowering of one `HirCallTarget::Builtin(id)` call.
//!
//! Entry: the builtin id and its arguments. Exit: the lowered value. A word
//! access is routed first; every other id is looked up in the compilation's
//! dispatcher, and an arity sema's check did not see is refused.

use axle_hir_core::ids::BuiltinId;
use axle_hir_core::tables::builtins;

use axle_hir::expr::HirExpr;

use axle_codegen_kernel::dispatch::Arity;
use axle_codegen_llvm_kernel::ir::Value;

use super::table::ToKernelArity;
use super::word;
use crate::error::{internal_err, msg, CodegenError};
use crate::ProgramCodegen;

pub(crate) fn lower_builtin_call<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    id: BuiltinId,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    // A word access is one lowering over the access its row names — the
    // table's width, order, direction and guard — rather than a registry row
    // per combination.
    if let Some(word) = builtins::word_intrinsic(id) {
        let arity = builtins::arity_for(id)
            .map(ToKernelArity::to_kernel)
            .ok_or_else(|| internal_err(msg::builtin_id_out_of_range(id)))?;
        check_arity(id, arity, args)?;
        return word::lower_word(cg, word.access, args);
    }
    // `lookup` copies the entry out so the `&cg.builtins` borrow ends before
    // `lower` re-borrows `cg`; the kernel's in-place `dispatch` would hold it.
    let (arity, lower) = cg
        .builtins
        .lookup(u32::from(id))
        .ok_or_else(|| internal_err(msg::builtin_id_out_of_range(id)))?;
    check_arity(id, arity, args)?;
    lower(cg, args)
}

/// Sema checked the call's arity against the same table; a mismatch here is a
/// node rebuilt after that check, and is refused rather than lowered.
fn check_arity(id: BuiltinId, arity: Arity, args: &[HirExpr]) -> Result<(), CodegenError> {
    if arity.accepts(args.len()) {
        return Ok(());
    }
    Err(internal_err(msg::builtin_arity(id, arity, args.len())))
}
