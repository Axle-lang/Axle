//! `InterfaceDecl` → `HirTypeDef::Interface` lowering.

use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::types::resolve_type;
use axle_ast::declaration::InterfaceDecl;
use axle_diagnostics::Span;
use axle_hir::{HirInterfaceMethod, HirParameter, HirTypeDef};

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
                    noalias: false,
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
        .filter_map(|t| match resolve_type(ctx, t, span) {
            axle_hir::HirType::User(id) => Some(id),
            _ => None,
        })
        .collect();
    HirTypeDef::Interface {
        name: decl.name.clone(),
        methods,
        extends,
        span,
    }
}
