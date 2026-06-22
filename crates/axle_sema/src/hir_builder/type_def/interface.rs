//! `InterfaceDecl` → `HirTypeDef::Interface` lowering.

use super::as_named;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::types::resolve_type;
use axle_ast::declaration::InterfaceDecl;
use axle_diagnostics::Span;
use axle_hir::{HirInterfaceMethod, HirParameter, HirType, HirTypeDef, TypeId};

pub(in crate::hir_builder) fn interface_def(
    ctx: &mut LowerCtx,
    decl: &InterfaceDecl,
    span: Span,
) -> HirTypeDef {
    let methods = decl
        .methods
        .iter()
        .map(|m| {
            let params: Vec<HirParameter> = m
                .params
                .iter()
                .map(|p| HirParameter {
                    id: ctx.alloc_param_id(),
                    name: p.name.clone(),
                    ty: resolve_type(ctx, &p.param_type, p.span),
                    ownership: p.ownership,
                    span: p.span,
                    slot_class: axle_hir::SlotClass::default(),
                    abi_attrs: axle_hir::ParamAbiAttrs::default(),
                })
                .collect();
            let return_type = resolve_type(ctx, &m.return_type, m.span);
            let throws = m
                .throws
                .iter()
                .map(|t| resolve_type(ctx, t, m.span))
                .collect();
            HirInterfaceMethod {
                name: m.name.clone(),
                params,
                return_type,
                throws,
                span: m.span,
            }
        })
        .collect();
    let extends = decl
        .extends
        .iter()
        .filter_map(|t| resolve_interface_parent(ctx, t, span))
        .collect();
    HirTypeDef::Interface {
        name: decl.name.clone(),
        methods,
        extends,
        span,
    }
}

/// Resolve one `interface … extends T` parent to its `TypeId`. An
/// `interface` may only extend another interface, which resolves to a
/// `HirType::User(id)`. A *known* non-interface shape (a scalar, a
/// concrete class) is rejected with E0001 and dropped, mirroring the
/// named-base rejection on the class path. An unknown name resolves to
/// `HirType::Error` — `resolve_type` already pushed its own E0014, so
/// it is dropped without a second diagnostic. Stdlib modules drop every
/// unresolved parent silently (a sibling-module parent legitimately
/// fails to resolve during single-module sema).
fn resolve_interface_parent(
    ctx: &mut LowerCtx,
    ty: &axle_ast::AxleType,
    span: Span,
) -> Option<TypeId> {
    match resolve_type(ctx, ty, span) {
        HirType::User(id) => Some(id),
        // `Error` already carries its own diagnostic (E0014 from
        // `resolve_type`) — don't double-report.
        HirType::Error => None,
        _ => {
            if !ctx.is_stdlib_module {
                let name = as_named(ty).unwrap_or("<non-interface>");
                ctx.err(SemanticError::interface_extends_non_interface(name, span));
            }
            None
        }
    }
}
