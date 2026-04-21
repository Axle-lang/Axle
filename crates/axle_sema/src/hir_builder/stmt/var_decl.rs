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
use crate::error::SemanticError;
use axle_ast::declaration::VariableDecl as AstVarDecl;
use axle_ast::types::AxleType;
use axle_common::Span;
use axle_hir::{HirLocal, HirStmt, HirStmtKind, HirType, HirVariableDecl};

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

    // Port of legacy pass2_typecheck::variable_decl type check: an
    // explicit `let x : T = init` must have `init.ty` assignable to T.
    if declared.is_some() {
        if let Some(init_expr) = &init {
            if !hir_assignable(&init_expr.ty, &ty) {
                ctx.err(SemanticError::type_mismatch(
                    format!(
                        "Type mismatch: declared {:?}, initializer is {:?}",
                        ty, init_expr.ty
                    ),
                    init_expr.span,
                ));
            }
        }
    }

    // Reject duplicate declarations within the same scope frame.
    // Shadowing an outer scope is still allowed — the check is
    // limited to the innermost frame. Ported from legacy
    // pass2_resolution (test_duplicate_variable_same_scope).
    if ctx.scope.has_in_top_frame(&decl.name) {
        ctx.err(SemanticError::new(
            crate::error::ErrorCode::E0003,
            format!("Duplicate variable '{}' in the same scope", decl.name),
            span,
        ));
    }
    let local = ctx.alloc_local_id();
    ctx.scope.declare(
        decl.name.clone(),
        Symbol {
            kind: SymbolKind::Local(local),
            ty: ty.clone(),
            mutability: decl.mutability.clone(),
        },
    );
    ctx.current_locals.push(HirLocal {
        id: local,
        name: decl.name.clone(),
        ty: ty.clone(),
        span,
    });

    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local,
            name: decl.name.clone(),
            ty,
            init,
            mutability: decl.mutability.clone(),
        }),
        span,
    )
}

/// Best-effort assignability check for `let x : T = init`.
/// Matches the permissive rule used by the call-arg checker:
/// numeric widening and pointer-wrapper flexibility go through;
/// a hard mismatch between two unrelated concrete types (e.g.
/// `String` vs `I32`) is rejected.
fn hir_assignable(from: &HirType, to: &HirType) -> bool {
    if from == to {
        return true;
    }
    match (from, to) {
        // Integer widening only (source width ≤ target width).
        // Narrowing needs an explicit `as` cast (legacy
        // test_numeric_type_promotion_i8_to_i16_ok).
        (a, b) if a.is_integer() && b.is_integer() => int_width(a) <= int_width(b),
        // Float widening — f32 → f64 OK, f64 → f32 not.
        (HirType::F32, HirType::F64) | (HirType::F64, HirType::F64) | (HirType::F32, HirType::F32) => true,
        (HirType::HeapOwned(a), b) if a.as_ref() == b => true,
        (a, HirType::HeapOwned(b)) if a == b.as_ref() => true,
        (HirType::HeapShared(a), b) if a.as_ref() == b => true,
        (a, HirType::HeapShared(b)) if a == b.as_ref() => true,
        (HirType::User(_), HirType::User(_)) => true,
        (HirType::HeapOwned(a), HirType::HeapOwned(b)) => hir_assignable(a, b),
        (HirType::HeapShared(a), HirType::HeapShared(b)) => hir_assignable(a, b),
        (HirType::Borrow(a), HirType::Borrow(b)) => hir_assignable(a, b),
        // Array{Static(N)} flows freely into Array{Dynamic}, and the
        // element types must be assignable. Lets `[1, 2, 3]` with
        // Static(3) init satisfy a declared `Array<i32>` slot.
        (
            HirType::Array { elem: a, .. },
            HirType::Array { elem: b, .. },
        ) => hir_assignable(a, b),
        // `null` (Nullable(Unit)) is assignable to any nullable /
        // user / pointer slot.
        (HirType::Nullable(_), _) => true,
        // Unit only escapes on the source side ("already errored").
        (HirType::Unit, _) => true,
        _ => false,
    }
}

fn int_width(ty: &HirType) -> u8 {
    match ty {
        HirType::I8 => 8,
        HirType::I16 => 16,
        HirType::I32 => 32,
        HirType::I64 => 64,
        _ => 0,
    }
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
        let HirStmtKind::VariableDecl(v) = stmt.kind else {
            panic!("expected VariableDecl");
        };
        assert_eq!(v.name, "x");
        assert_eq!(v.ty, HirType::I32);
        let init = v.init.expect("initializer present");
        assert!(matches!(init.kind, HirExprKind::IntLiteral(42)));
        // scope must see the new binding under its LocalId.
        let sym = ctx.scope.lookup("x").unwrap();
        assert!(matches!(sym.kind, SymbolKind::Local(id) if id == v.local));
    }

    #[test]
    fn untyped_decl_infers_from_initializer() {
        let mut ctx = SemaCtx::new();
        let init = Expression::new(ExpressionKind::BoolLiteral(true), sp(), NodeId::new(0));
        let d = decl_with_init("flag", None, Some(init));
        let stmt = check(&mut ctx, &d, sp());
        let HirStmtKind::VariableDecl(v) = stmt.kind else {
            panic!();
        };
        assert_eq!(v.ty, HirType::Bool);
    }

    #[test]
    fn uninitialized_untyped_decl_falls_back_to_unit() {
        let mut ctx = SemaCtx::new();
        let d = decl_with_init("y", None, None);
        let stmt = check(&mut ctx, &d, sp());
        let HirStmtKind::VariableDecl(v) = stmt.kind else {
            panic!();
        };
        assert_eq!(v.ty, HirType::Unit);
        assert!(v.init.is_none());
    }
}
