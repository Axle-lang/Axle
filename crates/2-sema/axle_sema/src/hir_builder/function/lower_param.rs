//! Single-`Parameter` lowering shared by the function / method / constructor
//! entry points, and the name binding lambdas share too.

use axle_ast::declaration::Parameter;
use axle_ast::{Mutability, OwnershipKind};
use axle_common::abi::fn_name;
use axle_diagnostics::Span;
use axle_hir::{HirParameter, HirType, ParamId};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::mem::value_gestures::ArgumentGrant;
use crate::hir_builder::scope::{Symbol, SymbolKind};
use crate::hir_builder::types::resolve_type;

/// Lower one AST `Parameter` into a `HirParameter` and register
/// it in the current scope frame. Shared by `convert`,
/// `convert_method`, and `convert_constructor`.
///
/// `mut` / `own` are recorded in `ownership` (calling convention,
/// no type wrapper). `Shared<T>` arrives as a regular type — sema's
/// type resolver lowers it to `HirType::HeapShared(T)` directly, so
/// nothing extra is needed here.
pub(in crate::hir_builder) fn lower_param(ctx: &mut LowerCtx, p: &Parameter) -> HirParameter {
    let ty = resolve_type(ctx, &p.param_type, p.span);
    let nothing_to_write = !ArgumentGrant::Mutable.applies_to(&ctx.program, &ty);
    if p.ownership == OwnershipKind::Mutable && nothing_to_write {
        let shown = ctx.pretty_type(&ty);
        ctx.err(SemanticError::mut_parameter_has_nothing_to_write(
            &p.name, &shown, p.span,
        ));
    }
    let id = ctx.alloc_param_id();
    bind_param(ctx, &p.name, id, &ty, p.ownership, p.span);
    // `noalias` is a source annotation carried here; `param_abi_attrs::run`
    // keeps it except on a native that does not speak for its symbol, and
    // derives the rest of `abi_attrs` from the type.
    HirParameter::new(id, p.name.clone(), ty, p.ownership, p.span).with_noalias(p.noalias)
}

/// Bind a parameter's name in the current scope frame, for functions and
/// lambdas alike. A repeat is E0003 and the first occurrence keeps the binding,
/// so references agree with its ABI slot; [`fn_name::DISCARD_PARAM`] never binds,
/// so reading `_` is an undefined variable.
///
/// The binding's mutability answers the assignment door's one question about a
/// parameter, whether `p = …` is legal. It is only for a `mut` parameter held by
/// value (a struct, a tuple, a `T[N]`): that name is the caller's value, so the
/// store writes the caller. Every other parameter is bound `Immutable` and never
/// re-bound, since re-binding a handle would leave the caller's untouched.
pub(in crate::hir_builder) fn bind_param(
    ctx: &mut LowerCtx,
    name: &str,
    id: ParamId,
    ty: &HirType,
    ownership: OwnershipKind,
    span: Span,
) {
    if name == fn_name::DISCARD_PARAM {
        return;
    }
    if ctx.fn_ctx.scope.has_in_top_frame(name) {
        ctx.err(SemanticError::duplicate_parameter(name, span));
        return;
    }
    let writes_the_caller =
        ownership == OwnershipKind::Mutable && ctx.program.is_aggregate_value(ty);
    let mutability = match writes_the_caller {
        true => Mutability::Mutable,
        false => Mutability::Immutable,
    };
    ctx.fn_ctx.scope.declare(
        name.to_string(),
        Symbol {
            kind: SymbolKind::Param(id),
            ty: ty.clone(),
            mutability,
        },
    );
}

#[cfg(test)]
mod tests {
    use axle_ast::declaration::Parameter;
    use axle_ast::types::AxleType;
    use axle_ast::OwnershipKind;
    use axle_diagnostics::Span;

    use super::*;
    use crate::error::ErrorCode;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn param(name: &str) -> Parameter {
        Parameter {
            name: name.into(),
            param_type: AxleType::I32,
            ownership: OwnershipKind::default(),
            span: sp(),
            noalias: false,
        }
    }

    #[test]
    fn test_lower_param_repeated_discard_mints_distinct_ids_with_no_errors() {
        let mut ctx = LowerCtx::new();
        let first = lower_param(&mut ctx, &param("_"));
        let second = lower_param(&mut ctx, &param("_"));
        assert_ne!(
            first.id, second.id,
            "each `_` parameter keeps its own ParamId / ABI slot"
        );
        assert!(
            ctx.take_errors().is_empty(),
            "two `_` parameters are not a name collision"
        );
    }

    #[test]
    fn test_lower_param_discard_name_never_resolves_in_scope() {
        let mut ctx = LowerCtx::new();
        let _ = lower_param(&mut ctx, &param("_"));
        let _ = lower_param(&mut ctx, &param("_"));
        assert!(
            ctx.fn_ctx.scope.lookup("_").is_none(),
            "`_` must not bind a name a body can read, even once"
        );
    }

    #[test]
    fn test_lower_param_real_duplicate_name_still_reports_e0003() {
        let mut ctx = LowerCtx::new();
        let _ = lower_param(&mut ctx, &param("x"));
        let _ = lower_param(&mut ctx, &param("x"));
        let errs = ctx.take_errors();
        assert!(
            errs.iter().any(|e| e.code == ErrorCode::E0003),
            "expected E0003 for a real duplicate parameter name, got {errs:?}"
        );
    }
}
