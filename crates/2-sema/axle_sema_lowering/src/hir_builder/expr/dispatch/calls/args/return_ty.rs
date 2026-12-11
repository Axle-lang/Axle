//! Return-type lookup helpers for resolved call targets.

use axle_hir_core::ids::FunctionId;
use axle_hir_core::tables::builtins;
use axle_hir_core::ty::HirType;

use axle_hir::expr::HirCallTarget;
use axle_hir::program::HirTypeDef;

use crate::hir_builder::ctx::LowerCtx;

/// Type a call takes when its target names no result: a registry hole the
/// lowering already diagnosed or that a statement-position builtin leaves
/// empty. `Unit` rather than `Error` because a builtin without a declared
/// result is a legitimate statement, and the two cases share this door.
const NO_DECLARED_RESULT: HirType = HirType::Unit;

/// Return type of a call to a resolved target.
///
/// Total over `HirCallTarget` (CONV-003): the sole caller
/// (`free_function::function_call`) produces `Function` / `Builtin` /
/// `Import`, and the other variants are typed here so this stays the one
/// table the inline `Method` / `TraitMethod` sites can be checked against.
pub(crate) fn resolve_return_type(ctx: &LowerCtx, target: &HirCallTarget) -> HirType {
    match target {
        HirCallTarget::Function(id) => fn_return_type(ctx, *id),
        HirCallTarget::Method { class, method } => match ctx.program.type_def(*class) {
            HirTypeDef::Class { methods, .. } | HirTypeDef::Exception { methods, .. } => methods
                .get(method.0 as usize)
                .map(|fid| fn_return_type(ctx, *fid))
                .unwrap_or(NO_DECLARED_RESULT),
            HirTypeDef::Struct { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => NO_DECLARED_RESULT,
        },
        // The call types by the trait contract, not by any one implementing
        // class body.
        HirCallTarget::TraitMethod {
            trait_id,
            method_index,
        } => match ctx.program.type_def(*trait_id) {
            HirTypeDef::Trait { methods, .. } => methods
                .get(*method_index as usize)
                .map(|m| m.return_type.clone())
                .unwrap_or(NO_DECLARED_RESULT),
            HirTypeDef::Class { .. }
            | HirTypeDef::Exception { .. }
            | HirTypeDef::Struct { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => NO_DECLARED_RESULT,
        },
        HirCallTarget::Builtin(id) => builtins::return_type_for(*id).unwrap_or(NO_DECLARED_RESULT),
        HirCallTarget::Constructor(ty_id) => HirType::User(*ty_id),
        HirCallTarget::VectorBuiltin { shape, op } => op.result_type(*shape),
        HirCallTarget::Indirect(callee) => match &callee.ty {
            HirType::Function(sig) => (*sig.return_type).clone(),
            _ => NO_DECLARED_RESULT,
        },
        HirCallTarget::Import(_) => NO_DECLARED_RESULT,
    }
}

/// Call-site type of a function by [`FunctionId`].
///
/// `program.functions[fid].return_type` is the single source of
/// truth: pre-pass 1 (`preregister_ids`) pushes a placeholder
/// `HirFunction`; pre-pass 2 (`preregister_signatures`) overwrites
/// the slot's `return_type` with the resolved type.
///
/// An `async fn f() : T` call types as `Future<T>` — calling it mints the
/// handle, it does not run the body. The declaration side keeps the bare `T`
/// (the body's `return e` is checked against it), so the wrap lives here, at
/// the one helper every call-typing site goes through.
///
/// A missing slot types as [`NO_DECLARED_RESULT`]: ids come from the name
/// table the pre-passes filled, so a miss means the lookup already failed
/// with its own diagnostic.
pub(crate) fn fn_return_type(ctx: &LowerCtx, id: FunctionId) -> HirType {
    let Some(f) = ctx.program.functions.get(id.0 as usize) else {
        return NO_DECLARED_RESULT;
    };
    if f.is_async {
        HirType::Future(Box::new(f.return_type.clone()))
    } else {
        f.return_type.clone()
    }
}
