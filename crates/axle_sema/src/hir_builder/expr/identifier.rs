//! `Identifier(name)` — resolve a bare name through [`ScopeEnv`].
//!
//! A hit becomes either `HirExprKind::Local` or `HirExprKind::Param`,
//! typed from the `Symbol`. A miss pushes an
//! [`ErrorCode::E0002`](crate::error::ErrorCode) diagnostic and
//! produces an `Error` placeholder so the rest of the tree still
//! walks.
//!
//! Function / type / constant resolution will plug into this lookup
//! chain when P.8 populates the corresponding tables on
//! `HirProgram`; for now any name that isn't a local or param is an
//! "undefined variable".

use super::super::ctx::SemaCtx;
use super::super::scope::SymbolKind;
use crate::error::SemanticError;
use axle_common::Span;
use axle_hir::{HirExpr, HirExprKind, HirType};

pub fn check(ctx: &mut SemaCtx, name: &str, span: Span) -> HirExpr {
    let resolved = ctx.scope.lookup(name).cloned();
    match resolved {
        Some(sym) => {
            let kind = match sym.kind {
                SymbolKind::Local(id) => HirExprKind::Local(id),
                SymbolKind::Param(id) => HirExprKind::Param(id),
            };
            HirExpr::new(ctx.alloc_hir_node_id(), span, sym.ty, kind)
        }
        None => {
            ctx.err(SemanticError::undefined_variable(name, span));
            HirExpr::error(ctx.alloc_hir_node_id(), span, HirType::Unit)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::super::scope::Symbol;
    use axle_hir::{LocalId, ParamId};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    #[test]
    fn resolves_local_to_local_variant() {
        let mut ctx = SemaCtx::new();
        ctx.scope.declare(
            "x".into(),
            Symbol {
                kind: SymbolKind::Local(LocalId::new(3)),
                ty: HirType::I32,
            },
        );
        let e = check(&mut ctx, "x", sp());
        assert_eq!(e.ty, HirType::I32);
        let HirExprKind::Local(id) = e.kind else {
            panic!("expected Local");
        };
        assert_eq!(id.0, 3);
    }

    #[test]
    fn resolves_param_to_param_variant() {
        let mut ctx = SemaCtx::new();
        ctx.scope.declare(
            "p".into(),
            Symbol {
                kind: SymbolKind::Param(ParamId::new(7)),
                ty: HirType::Bool,
            },
        );
        let e = check(&mut ctx, "p", sp());
        assert_eq!(e.ty, HirType::Bool);
        let HirExprKind::Param(id) = e.kind else {
            panic!("expected Param");
        };
        assert_eq!(id.0, 7);
    }

    #[test]
    fn unresolved_name_emits_error_and_placeholder() {
        let mut ctx = SemaCtx::new();
        let e = check(&mut ctx, "ghost", sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        assert_eq!(e.ty, HirType::Unit);
        let errs = ctx.take_errors();
        assert_eq!(errs.len(), 1);
        assert!(errs[0].message.contains("ghost"));
    }
}
