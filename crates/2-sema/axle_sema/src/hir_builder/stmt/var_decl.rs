//! `let x : T = init;`  /  `const x : T = init;`
//!
//! Allocates a fresh [`LocalId`], resolves the declared (or
//! inferred) type via [`resolve_type`](crate::hir_builder::types::resolve_type),
//! converts the initializer (if any), and registers the binding in
//! the current scope frame so subsequent identifier lookups see it.
//!
//! When no explicit type is given, the type is taken from the
//! initializer's HIR type — that's the MVP rule; richer inference
//! (propagation, default int widening, unification) is a later pass
//! on the HIR itself.

use crate::assignability::AssignContext;
use crate::error::SemanticError;
use crate::hir_builder::bounds::infer;
use crate::hir_builder::bounds::IntRange;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr;
use crate::hir_builder::int_eval::limits;
use crate::hir_builder::scope::{Symbol, SymbolKind};
use crate::hir_builder::types::resolve_type;
use axle_ast::declaration::VariableDecl as AstVarDecl;
use axle_ast::expression::ExpressionKind as AstExprKind;
use axle_ast::types::AxleType;
use axle_diagnostics::Span;
use axle_hir::{HirLocal, HirStmt, HirStmtKind, HirType, HirVariableDecl};

pub(crate) fn check(ctx: &mut LowerCtx, decl: &AstVarDecl, span: Span) -> HirStmt {
    // `auto x = expr` parses as `Some(AxleType::Inferred)` (see
    // axle_parser/src/types.rs). Route it through the same
    // "infer from initializer" path as explicit `None` so the HIR
    // builder doesn't flag a spurious E0001 on the inferred marker.
    let declared = match &decl.var_type {
        Some(AxleType::Inferred) | None => None,
        Some(t) => Some(t),
    };
    // Resolve the declared type first so we can thread it into
    // literal lowering as target context. Without this,
    // `let n : i64 = 600_851_475_143;` would land as an I32 literal
    // that silently wraps before widening.
    let declared_ty: Option<HirType> = declared.map(|t| resolve_type(ctx, t, span));

    let mut init = decl.initializer.as_ref().map(|e| {
        // Propagate the declared type into the initializer as target
        // context. An `IntLiteral` adopts the declared int width; an
        // `ArrayRepeat` (`T[N]` / `T[N](v)`) re-types its fill literal
        // to the declared element type so a narrow element annotation
        // (`f32`, `i8`) isn't shadowed by the literal's wider default.
        match &e.kind {
            AstExprKind::IntLiteral(v) => {
                expr::literals::int_literal_with_target(ctx, *v, declared_ty.as_ref(), e.span)
            }
            AstExprKind::FloatLiteral(v) => {
                expr::literals::float_literal_with_target(ctx, *v, declared_ty.as_ref(), e.span)
            }
            // `let x : i8 = -85;` — the sign is a prefix operator in the AST,
            // so without this the declared type reaches `85` and not `-85`,
            // and the literal takes its own default width. The negation is
            // folded into the literal by `unary::negated_literal`, which is
            // where the two forms are reconciled.
            AstExprKind::Unary { op, operand } => {
                match expr::coerce::unary::negated_literal(op, operand) {
                    Some(v) => expr::literals::int_literal_with_target(
                        ctx,
                        v,
                        declared_ty.as_ref(),
                        e.span,
                    ),
                    None => match expr::coerce::unary::negated_float_literal(op, operand) {
                        Some(v) => expr::literals::float_literal_with_target(
                            ctx,
                            v,
                            declared_ty.as_ref(),
                            e.span,
                        ),
                        None => expr::convert_expression(ctx, e),
                    },
                }
            }
            AstExprKind::ArrayRepeat { value, count } => {
                let target_elem = declared_ty.as_ref().and_then(declared_array_elem);
                expr::collections::array_repeat_with_target(ctx, value, count, target_elem, e.span)
            }
            // `let items : dyn Trait[] = [a, b, c];` — thread the declared
            // element type so each element coerces into the trait slot (a
            // class flows in directly, a struct / enum / primitive is boxed).
            // Without the hint the literal would infer a concrete first-element
            // type and reject the heterogeneous mix.
            AstExprKind::ArrayInit(elems) => {
                let target_elem = declared_ty.as_ref().and_then(declared_array_elem);
                // A `let x : T[] = [a, b, c]` (declared type dynamic) makes the
                // literal a heap `T[]` (`HeapArrayInit`) for a scalar / trait
                // element, so it can flow into a `T[]` parameter and be freed
                // once off its header — instead of a headerless inline array.
                let dynamic = matches!(
                    declared_ty.as_ref(),
                    Some(HirType::Array {
                        size: axle_hir::ArraySize::Dynamic,
                        ..
                    })
                );
                expr::collections::array_init_with_target(ctx, elems, target_elem, dynamic, e.span)
            }
            // `let f : (T) => R = (x) => …` — thread the declared function type
            // so an untyped lambda parameter infers and a block-body lambda
            // adopts the declared return type.
            AstExprKind::Lambda { .. } => {
                if let Some(HirType::Function(sig)) = declared_ty.as_ref() {
                    ctx.fn_ctx.expected_lambda_sig = Some(sig.clone());
                }
                expr::convert_expression(ctx, e)
            }
            _ => expr::convert_expression(ctx, e),
        }
    });

    let ty = match declared_ty {
        Some(t) => promote_array_size(t, init.as_ref().map(|e| &e.ty)),
        None => init.as_ref().map(|e| e.ty.clone()).unwrap_or(HirType::Unit),
    };

    // Explicit `let x : T = init` requires `init.ty` to be assignable to T.
    if declared.is_some() {
        if let Some(init_expr) = init.as_mut() {
            // Primitive→trait coercion (§5.11.5): a primitive initialiser
            // flowing into a trait-typed slot (`let x : D = 42;`) is boxed so
            // it carries the `__type_id` RTTI header trait dispatch needs. The
            // box wrap replaces `init_expr` and stands in for the
            // assignability check — a boxed primitive is no longer a numeric
            // literal, so the overflow check is moot too.
            // A named function initialising a thin `extern "C"` slot takes
            // that shape, for the reason the argument path takes it: the two
            // types differ by exactly the ABI, so the ordinary rule would
            // report a mismatch instead of the reason a degradation was
            // refused. Like the box wrap above, it stands in for the checks.
            let thin = !matches!(
                expr::thin_fn::adopt_thin_fn_type(ctx, init_expr, &ty),
                expr::thin_fn::Adoption::NotApplicable
            );
            if !thin && !expr::dispatch::calls::try_box_coercion(ctx, init_expr, &ty) {
                check_assignability(ctx, init_expr, &ty, span);
                check_const_overflow(ctx, init_expr, &ty);
            }
        }
    }

    // Reject duplicate declarations within the same scope frame.
    // Shadowing an outer scope is still allowed — the check is
    // limited to the innermost frame.
    if ctx.fn_ctx.scope.has_in_top_frame(&decl.name) {
        ctx.err(SemanticError::duplicate_variable_in_scope(&decl.name, span));
    }
    let local = ctx.alloc_local_id();
    ctx.fn_ctx.scope.declare(
        decl.name.clone(),
        Symbol {
            kind: SymbolKind::Local(local),
            ty: ty.clone(),
            mutability: decl.mutability.clone(),
        },
    );
    // Peek the constant element count of an array-init expression
    // (`T[N]` / `T[N](v)` / `malloc<T>(N)` with literal N). Stamped on
    // `HirLocal::static_buf_count` so codegen emits typed `[N x T]`
    // GEPs that preserve SCEV info, reading it via
    // `cg.current_local(id)`.
    let static_buf_count = init.as_ref().and_then(static_array_count);
    ctx.fn_ctx.current_locals.push(HirLocal {
        static_buf_count,
        ..HirLocal::new(local, decl.name.clone(), ty.clone(), span)
    });

    // Bind the local's static range when the initialiser has one.
    // Only `const` bindings carry a range past the declaration site:
    // sema rejects every reassignment through `Mutability::Const`,
    // so the inferred bound stays valid at every read. `let` /
    // `let mut` would need range invalidation on each write, which
    // is intentionally not attempted here — the cost outweighs the
    // current uses of the range.
    if matches!(decl.mutability, axle_ast::Mutability::Const) {
        if let Some(init_expr) = &init {
            let r = infer::infer_range(init_expr, &ctx.fn_ctx.bounds_scope);
            if r != IntRange::unknown() {
                ctx.fn_ctx.bounds_scope.bind_local(local, r);
            }
            // Record a `const b = true` binding's value so a bool `match`
            // whose arms are these consts (`ConstEq`) can prove it covers
            // both `true` and `false`. Safe past the declaration for the same
            // reason as the range: a `const` is never reassigned.
            if let axle_hir::HirExprKind::BoolLiteral(b) = init_expr.kind {
                ctx.fn_ctx.const_bool_locals.insert(local, b);
            }
        }
    }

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

/// Peek the constant element-count of a heap-array init expression,
/// or `None` for any other shape. Recognises `T[N]` / `T[N](v)`
/// (`ArrayRepeat` with a literal count) and `malloc<T>(N)`
/// (`MallocArray` with a literal count). Falls through cleanly on
/// runtime-sized counts and non-array initialisers.
///
/// Moved here from `axle_codegen::stmt::var_decl::static_array_count`
/// so the binding stamps the value once and codegen reads it from
/// `HirLocal::static_buf_count`.
fn static_array_count(init: &axle_hir::HirExpr) -> Option<u64> {
    use axle_hir::HirExprKind;
    let count_expr = match &init.kind {
        HirExprKind::ArrayRepeat { count, .. } => count,
        HirExprKind::MallocArray(m) => &m.count,
        _ => return None,
    };
    if let HirExprKind::IntLiteral(n) = count_expr.kind {
        if n >= 0 {
            return Some(n as u64);
        }
    }
    None
}

/// Element type of a declared array slot — the `T` of `T[N]` / `T[]`
/// (`Array { elem, .. }`) or of the heap-backed `HeapOwned<T>` form a
/// typed array constructor lowers to. `None` for any non-array slot,
/// so the array-repeat target hint stays absent and the fill keeps its
/// default type.
fn declared_array_elem(ty: &HirType) -> Option<&HirType> {
    match ty {
        HirType::Array { elem, .. } | HirType::HeapOwned(elem) => Some(elem),
        _ => None,
    }
}

/// E0001 if `init.ty` is not assignable to the declared `slot_ty`.
/// Pulled out so `check::variable_decl` stays a high-level driver
/// and the type-mismatch path doesn't sit beside an unrelated check.
///
/// `decl_span` covers the whole `let x : T = init;` statement and is
/// attached as a secondary label so the renderer points at the
/// declared-type side as well as the offending expression.
fn check_assignability(
    ctx: &mut LowerCtx,
    init: &axle_hir::HirExpr,
    slot_ty: &HirType,
    decl_span: Span,
) {
    // A plain `let s : Shared<T> = new T(...)` promotes a non-shared
    // allocation (no refcount header) into a refcounted slot — the same
    // unsound tier jump the return path rejects. Give it the dedicated
    // `new shared` hint rather than the generic type-mismatch, and skip
    // the generic path so a single diagnostic fires.
    if let Some(class_id) = crate::assignability::plain_new_into_shared(init, slot_ty) {
        let name = ctx.pretty_type(&HirType::User(class_id));
        ctx.err(SemanticError::plain_new_into_shared(&name, init.span));
        return;
    }
    if ctx.is_assignable_in(&init.ty, slot_ty, AssignContext::VariableInit) {
        return;
    }
    let declared_pretty = ctx.pretty_type(slot_ty);
    let init_pretty = ctx.pretty_type(&init.ty);
    let label = crate::error::msg::types::decl_label::declared_as(&declared_pretty);
    ctx.err(
        SemanticError::var_decl_type_mismatch(&declared_pretty, &init_pretty, init.span)
            .with_label(decl_span, label),
    );
}

/// Detect `let x : iN = constant_expression` where the folded value
/// overflows `iN`'s range. Single integer literals are already
/// caught by `int_literal_with_target` at literal-lowering time;
/// this check fires for arithmetic over literals — `100 + 100` on
/// an `i8` slot, etc. — which the literal path never sees.
fn check_const_overflow(ctx: &mut LowerCtx, init: &axle_hir::HirExpr, slot_ty: &HirType) {
    let Some(value) = crate::hir_builder::int_eval::try_eval(init) else {
        return;
    };
    if limits::fits(value, slot_ty) {
        return;
    }
    let pretty = ctx.pretty_type(slot_ty);
    ctx.err(SemanticError::const_int_overflow(value, &pretty, init.span));
}

/// Reconcile a declared array type with its initializer's actual type.
/// Two shapes need attention:
///
/// * `let arr : T[]  = init` — user left the count to the initializer;
///   bind the local to whatever shape the init produced.
/// * `let arr : T[N] = T[N]` (or `T[N](v)`) — the typed constructor
///   heap-allocates (returns `HeapOwned<T>`) but the user spelled out
///   the inline shape on the LHS. Promote the local to the heap form
///   so indexing routes through the pointer path and codegen never
///   tries to materialise the array as a multi-megabyte SSA value.
fn promote_array_size(declared: HirType, init_ty: Option<&HirType>) -> HirType {
    use axle_hir::ArraySize;
    match (&declared, init_ty) {
        (
            HirType::Array {
                elem,
                size: ArraySize::Dynamic,
            },
            Some(HirType::Array {
                elem: init_elem,
                size: init_size @ ArraySize::Static(_),
            }),
        ) if elem == init_elem => HirType::Array {
            elem: elem.clone(),
            size: *init_size,
        },
        (HirType::Array { elem, .. }, Some(HirType::HeapOwned(init_elem))) if elem == init_elem => {
            HirType::HeapOwned(elem.clone())
        }
        _ => declared,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_builder::scope::SymbolKind;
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
        let mut ctx = LowerCtx::new();
        let init = Expression::new(ExpressionKind::IntLiteral(42), sp(), NodeId::new(0));
        let d = decl_with_init("x", Some(AxleType::I32), Some(init));
        let stmt = check(&mut ctx, &d, sp());
        let HirStmtKind::VariableDecl(v) = stmt.kind else {
            panic!("expected VariableDecl");
        };
        assert_eq!(v.name, "x");
        assert_eq!(v.ty, HirType::I32);
        // This test built the decl with `Some(init)` above, so the
        // `expect` is a test assertion, not a sema invariant.
        // `decl_with_init`'s `init: Option<Expression>` round-trips
        // through to the HIR's `v.init: Option<HirExpr>` 1:1, so
        // there is no place the parser-side `Some(...)` would become
        // `None` between the call site and this point.
        let init = v.init.expect("initializer present");
        assert!(matches!(init.kind, HirExprKind::IntLiteral(42)));
        // scope must see the new binding under its LocalId.
        let sym = ctx.fn_ctx.scope.lookup("x").unwrap();
        assert!(matches!(sym.kind, SymbolKind::Local(id) if id == v.local));
    }

    #[test]
    fn untyped_decl_infers_from_initializer() {
        let mut ctx = LowerCtx::new();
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
        let mut ctx = LowerCtx::new();
        let d = decl_with_init("y", None, None);
        let stmt = check(&mut ctx, &d, sp());
        let HirStmtKind::VariableDecl(v) = stmt.kind else {
            panic!();
        };
        assert_eq!(v.ty, HirType::Unit);
        assert!(v.init.is_none());
    }
}
