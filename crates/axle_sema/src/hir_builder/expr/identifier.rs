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
use super::access::self_field_ref;
use crate::error::SemanticError;
use axle_common::Span;
use axle_hir::naming::INTERNAL_PREFIX;
use axle_hir::{HirExpr, HirExprKind, HirFieldExpr, HirType};

pub fn check(ctx: &mut SemaCtx, name: &str, span: Span) -> HirExpr {
    // Audit AXLE_STDLIB_REFONTE.md §12.5. `__`-prefixed identifiers
    // are reserved for the compiler / stdlib; user code must not
    // reference them. The stdlib itself does (e.g. `__string_concat`
    // used by factory functions), so the rule is gated on
    // `is_stdlib_module`.
    if !ctx.is_stdlib_module && name.starts_with(INTERNAL_PREFIX) {
        ctx.err(SemanticError::new(
            crate::error::ErrorCode::E0002,
            format!(
                "Identifier `{}` is reserved for the compiler and \
                 standard library — names starting with `__` cannot \
                 be used in user code.",
                name
            ),
            span,
        ));
        return ctx.make_error(span, HirType::Unit);
    }

    let resolved = ctx.scope.lookup(name).cloned();
    match resolved {
        Some(sym) => {
            let kind = match sym.kind {
                SymbolKind::Local(id) => HirExprKind::Local(id),
                SymbolKind::Param(id) => HirExprKind::Param(id),
            };
            ctx.make_expr(span, sym.ty, kind)
        }
        None => {
            // Audit §5.1 — inside a class method, bare names that
            // aren't locals / params resolve to implicit
            // `self.field`. Class-method convert pins
            // `ctx.current_class` to the enclosing TypeId; we look
            // up `name` in that class's field layout and, on hit,
            // rewrite the expression to a `Field { receiver: self,
            // index, origin }` read.
            if let Some(hir) = try_resolve_as_self_field(ctx, name, span) {
                return hir;
            }
            // Top-level `let` globals — seeded in `preregister_ids`.
            // Treat as an opaque read producing a placeholder Local
            // with the declared type. Codegen reads the global via
            // the same name; sema only needs the type to flow.
            if let Some(ty) = ctx.naming.globals_by_name.get(name).cloned() {
                return ctx.make_expr(
                    span,
                    ty,
                    HirExprKind::Local(axle_hir::LocalId::new(u32::MAX)),
                );
            }
            ctx.err(SemanticError::undefined_variable(name, span));
            ctx.make_error(span, HirType::Unit)
        }
    }
}

fn try_resolve_as_self_field(
    ctx: &mut SemaCtx,
    name: &str,
    span: Span,
) -> Option<HirExpr> {
    let r = self_field_ref(ctx, name, span)?;
    Some(ctx.make_expr(span, r.field_ty, HirExprKind::Field(HirFieldExpr {
        receiver: Box::new(r.receiver),
        index: r.index,
        origin: r.class_id,
    })))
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
                mutability: axle_ast::Mutability::Mutable,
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
                mutability: axle_ast::Mutability::Mutable,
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

    // S.12 — keyword reservation (audit §12.5).

    #[test]
    fn double_underscore_identifier_rejected_in_user_code() {
        let mut ctx = SemaCtx::new();
        // Default ctx has is_stdlib_module = false.
        let e = check(&mut ctx, "__string_concat", sp());
        assert!(matches!(e.kind, HirExprKind::Error));
        let errs = ctx.take_errors();
        assert_eq!(errs.len(), 1);
        assert!(errs[0].message.contains("reserved"));
    }

    #[test]
    fn double_underscore_identifier_allowed_in_stdlib_module() {
        let mut ctx = SemaCtx::new();
        ctx.is_stdlib_module = true;
        // Should NOT emit a reserved-identifier error. An
        // undefined-variable diagnostic is still expected because
        // the scope is empty, but the error text differs.
        let _ = check(&mut ctx, "__string_concat", sp());
        let errs = ctx.take_errors();
        assert_eq!(errs.len(), 1);
        assert!(!errs[0].message.contains("reserved"));
    }
}
