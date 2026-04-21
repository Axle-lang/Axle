//! `let x : T = init;`  /  `const x : T = init;`
//!
//! Allocates a fresh [`LocalId`], resolves the declared (or
//! inferred) type via [`resolve_type`](super::super::types::resolve_type),
//! converts the initializer (if any), and registers the binding in
//! the current scope frame so subsequent identifier lookups see it.
//!
//! When no explicit type is given, the type is taken from the
//! initializer's HIR type — that's the MVP rule; richer inference
//! (propagation, default int widening, unification) is a later pass
//! on the HIR itself.

use super::super::ctx::SemaCtx;
use super::super::expr;
use super::super::scope::{Symbol, SymbolKind};
use super::super::types::resolve_type;
use axle_ast::declaration::VariableDecl as AstVarDecl;
use axle_ast::types::AxleType;
use axle_common::Span;
use axle_hir::{HirLocal, HirStmt, HirStmtKind, HirType};

pub fn check(ctx: &mut SemaCtx, decl: &AstVarDecl, span: Span) -> HirStmt {
    let init = decl
        .initializer
        .as_ref()
        .map(|e| expr::convert_expression(ctx, e));

    // `auto x = expr` parses as `Some(AxleType::Inferred)` (see
    // axle_parser/src/types.rs). Route it through the same
    // "infer from initializer" path as explicit `None` so the HIR
    // builder doesn't flag a spurious E0001 on the inferred marker.
    let declared = match &decl.var_type {
        Some(AxleType::Inferred) | None => None,
        Some(t) => Some(t),
    };
    let ty = match declared {
        Some(t) => resolve_type(ctx, t, span),
        None => init
            .as_ref()
            .map(|e| e.ty.clone())
            .unwrap_or(HirType::Unit),
    };

    let local = ctx.alloc_local_id();
    ctx.scope.declare(
        decl.name.clone(),
        Symbol {
            kind: SymbolKind::Local(local),
            ty: ty.clone(),
        },
    );
    ctx.current_locals.push(HirLocal {
        id: local,
        name: decl.name.clone(),
        ty: ty.clone(),
        span,
    });

    HirStmt::new(
        HirStmtKind::VariableDecl {
            local,
            name: decl.name.clone(),
            ty,
            init,
            mutability: decl.mutability.clone(),
        },
        span,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::declaration::Mutability;
    use axle_ast::expression::{Expression, ExpressionKind};
    use axle_ast::types::AxleType;
    use axle_common::NodeId;
    use axle_hir::HirExprKind;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn decl_with_init(name: &str, ty: Option<AxleType>, init: Option<Expression>) -> AstVarDecl {
        AstVarDecl {
            name: name.to_string(),
            var_type: ty,
            initializer: init,
            mutability: Mutability::Mutable,
            is_shared: false,
            is_atomic: false,
            is_volatile: false,
            span: sp(),
        }
    }

    #[test]
    fn typed_decl_with_initializer() {
        let mut ctx = SemaCtx::new();
        let init = Expression::new(ExpressionKind::IntLiteral(42), sp(), NodeId::new(0));
        let d = decl_with_init("x", Some(AxleType::I32), Some(init));
        let stmt = check(&mut ctx, &d, sp());
        let HirStmtKind::VariableDecl {
            local,
            name,
            ty,
            init,
            ..
        } = stmt.kind
        else {
            panic!("expected VariableDecl");
        };
        assert_eq!(name, "x");
        assert_eq!(ty, HirType::I32);
        let init = init.expect("initializer present");
        assert!(matches!(init.kind, HirExprKind::IntLiteral(42)));
        // scope must see the new binding under its LocalId.
        let sym = ctx.scope.lookup("x").unwrap();
        assert!(matches!(sym.kind, SymbolKind::Local(id) if id == local));
    }

    #[test]
    fn untyped_decl_infers_from_initializer() {
        let mut ctx = SemaCtx::new();
        let init = Expression::new(ExpressionKind::BoolLiteral(true), sp(), NodeId::new(0));
        let d = decl_with_init("flag", None, Some(init));
        let stmt = check(&mut ctx, &d, sp());
        let HirStmtKind::VariableDecl { ty, .. } = stmt.kind else {
            panic!();
        };
        assert_eq!(ty, HirType::Bool);
    }

    #[test]
    fn uninitialized_untyped_decl_falls_back_to_unit() {
        let mut ctx = SemaCtx::new();
        let d = decl_with_init("y", None, None);
        let stmt = check(&mut ctx, &d, sp());
        let HirStmtKind::VariableDecl { ty, init, .. } = stmt.kind else {
            panic!();
        };
        assert_eq!(ty, HirType::Unit);
        assert!(init.is_none());
    }
}
