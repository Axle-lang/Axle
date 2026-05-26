//! Return-type lookup helpers for resolved call targets.

use crate::hir_builder::ctx::LowerCtx;
use axle_hir::{FunctionId, HirCallTarget, HirType, VectorOp};

/// Best-effort lookup of a call's return type.
///
/// For a `Function(id)` target we read `program.functions[id]`
/// directly. This works as long as the callee has already been
/// lowered — i.e. in program order it sits before the call site.
/// Forward references (calling a function declared later) still
/// land on `Unit`; sharpening those is a later pass that
/// precomputes signatures.
pub(super) fn resolve_return_type(ctx: &LowerCtx, target: &HirCallTarget) -> HirType {
    match target {
        // Prefer the pre-registered signature (populated by
        // `preregister_signatures` between pass 1 and pass 3), then
        // fall back to the live `program.functions` table for callees
        // the pre-pass didn't see. Lets forward references resolve to
        // their real return type instead of the `Unit` placeholder.
        HirCallTarget::Function(id) => fn_return_type(ctx, *id),
        // `HirTypeDef::Class.methods` is a `Vec<FunctionId>` indexed
        // by `MethodId.0` — one O(1) lookup beats the previous
        // `method_tables.get(class).values().find(...)` scan, which
        // walked every method on the class for each call site.
        HirCallTarget::Method { class, method } => match ctx.program.type_def(*class) {
            axle_hir::HirTypeDef::Class { methods, .. } => methods
                .get(method.0 as usize)
                .map(|fid| fn_return_type(ctx, *fid))
                .unwrap_or(HirType::Unit),
            _ => HirType::Unit,
        },
        HirCallTarget::Builtin(id) => {
            axle_hir::builtins::return_type_for(*id).unwrap_or(HirType::Unit)
        }
        HirCallTarget::Constructor(ty_id) => HirType::User(*ty_id),
        HirCallTarget::VectorBuiltin { elem, lanes, op } => {
            vector_builtin_return_type(*elem, *lanes, *op)
        }
        HirCallTarget::Lambda(_) => HirType::Unit,
        HirCallTarget::Import(_) => HirType::Unit,
    }
}

/// Return type of a SIMD vector builtin given its lane shape and op.
///
/// `Splat` / `Load` / `Fma` / `Select` / `Shuffle` /
/// `LiteralConstruct` produce a `Vec<elem, lanes>`. `Sum` / `Max` /
/// `Min` reduce to a `elem` scalar. `Store` returns `Unit`.
fn vector_builtin_return_type(elem: axle_hir::VectorElem, lanes: u32, op: VectorOp) -> HirType {
    let vec_ty = HirType::Vec {
        elem: Box::new(elem.to_hir_type()),
        lanes,
    };
    match op {
        VectorOp::Splat
        | VectorOp::Load
        | VectorOp::Fma
        | VectorOp::Select
        | VectorOp::Shuffle
        | VectorOp::LiteralConstruct => vec_ty,
        VectorOp::Sum | VectorOp::Max | VectorOp::Min => elem.to_hir_type(),
        VectorOp::Store => HirType::Unit,
    }
}

/// Look up a function's declared return type by [`FunctionId`].
///
/// `program.functions[fid].return_type` is the single source of
/// truth: pre-pass 1 (`preregister_ids`) pushes a placeholder
/// `HirFunction`; pre-pass 2 (`preregister_signatures`) overwrites
/// the slot's `return_type` with the resolved type.
///
/// Falls back to `Unit` when the slot is missing — the caller is
/// expected to have already diagnosed the situation.
pub(super) fn fn_return_type(ctx: &LowerCtx, id: FunctionId) -> HirType {
    ctx.program
        .functions
        .get(id.0 as usize)
        .map(|f| f.return_type.clone())
        .unwrap_or(HirType::Unit)
}
