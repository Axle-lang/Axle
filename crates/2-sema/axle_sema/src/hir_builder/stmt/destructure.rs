//! `let (a, b) = expr;` — one initialiser taken apart into several names.
//!
//! # It is the hand-written form, written for you
//!
//! This lowers to exactly what an author would write without the sugar:
//!
//! ```text
//! let __destructured = expr;      // the initialiser, evaluated once
//! let a = __destructured.0;
//! let b = __destructured.1;
//! ```
//!
//! That equality is the design, not an implementation shortcut. Everything
//! downstream — ownership, drop insertion, bounds, the borrow rules on the
//! elements — sees element reads off a local, which is a shape it already
//! decides correctly. A destructuring binding therefore cannot open a hole
//! that `t.0` does not already have, and it cannot need a rule of its own.
//!
//! The temporary is unconditional rather than elided when the initialiser is
//! already a local. Both forms are correct, and one rule is worth more than
//! the saved `alloca`: `mem2reg` removes it before any of it reaches the
//! object file.
//!
//! # Why it splices
//!
//! One AST statement becomes N+1 HIR statements, so this returns a `Vec` and
//! the three places that lower a *list* of statements extend with it. Only
//! one position in the grammar lowers a statement on its own — the body of a
//! `defer` — and the parser refuses a destructuring binding there, since the
//! names would be bound inside the deferred statement and readable nowhere.

use axle_ast::declaration::{DestructureDecl as AstDestructureDecl, Mutability};
use axle_diagnostics::Span;
use axle_hir::{
    HirExpr, HirExprKind, HirStmt, HirStmtKind, HirType, HirVariableDecl, LocalId, TupleShape,
};

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr;
use crate::hir_builder::scope::{Symbol, SymbolKind};

/// The name the initialiser is parked under. `__`-prefixed, so
/// `naming::is_internal` keeps it out of anything that reports on the
/// author's bindings.
const TEMP_NAME: &str = "__destructured";

/// Lower `let (a, b) = init;` into the temporary plus one binding per name.
pub(crate) fn lower(ctx: &mut LowerCtx, decl: &AstDestructureDecl) -> Vec<HirStmt> {
    let span = decl.span;
    let init = expr::convert_expression(ctx, &decl.initializer);

    // `None` when there is no shape to bind against: either the receiver
    // failed to type — a prior error already said so, and reporting its
    // shape would name a consequence — or it is not a tuple at all. Either
    // way the names below are still declared, so a later reference resolves
    // instead of adding an "unknown identifier" per use.
    let elems: Option<TupleShape> = match &init.ty {
        HirType::Tuple(shape) => Some(shape.clone()),
        HirType::Error => None,
        other => {
            let pretty = ctx.pretty_type(other);
            ctx.err(SemanticError::destructure_of_non_tuple(&pretty, span));
            None
        }
    };

    if let Some(shape) = &elems {
        if shape.len() != decl.bindings.len() {
            ctx.err(SemanticError::destructure_arity_mismatch(
                decl.bindings.len(),
                shape.len(),
                span,
            ));
        }
    }

    let temp = ctx.alloc_local_id();
    let temp_ty = init.ty.clone();
    ctx.push_local(temp, TEMP_NAME, temp_ty.clone(), span);

    let mut out = Vec::with_capacity(decl.bindings.len() + 1);
    // The temporary is `const`: it is written by this statement and read by
    // the ones after it, and nothing can reach it to write again.
    out.push(let_stmt(
        temp,
        TEMP_NAME,
        temp_ty.clone(),
        Some(init),
        Mutability::Const,
        span,
    ));

    for (index, binding) in decl.bindings.iter().enumerate() {
        // A name past the tuple's arity has no element to read. The arity
        // mismatch was already reported, so it is bound to `Error` — which
        // reports nothing further — and the block below reads as written.
        let element = elems.as_ref().and_then(|s| s.get(index)).cloned();
        let elem_ty = element.clone().unwrap_or(HirType::Error);
        let read = element
            .map(|_| element_read(ctx, temp, &temp_ty, index, elem_ty.clone(), binding.span));
        let local = declare(ctx, binding, elem_ty.clone(), &decl.mutability);
        out.push(let_stmt(
            local,
            &binding.name,
            elem_ty,
            read,
            decl.mutability.clone(),
            binding.span,
        ));
    }
    out
}

/// `__destructured.<index>`, typed as that element.
fn element_read(
    ctx: &mut LowerCtx,
    temp: LocalId,
    temp_ty: &HirType,
    index: usize,
    elem_ty: HirType,
    span: Span,
) -> HirExpr {
    let base = ctx.make_expr(span, temp_ty.clone(), HirExprKind::Local(temp));
    ctx.make_expr(
        span,
        elem_ty,
        HirExprKind::TupleAccess {
            base: Box::new(base),
            index: index as u32,
        },
    )
}

/// Allocate the binding's local and register it in the current scope, with
/// the same redeclaration rule a single-name `let` follows: shadowing an
/// outer frame is fine, a second name in this one is not.
fn declare(
    ctx: &mut LowerCtx,
    binding: &axle_ast::DestructureBinding,
    ty: HirType,
    mutability: &Mutability,
) -> LocalId {
    if ctx.fn_ctx.scope.has_in_top_frame(&binding.name) {
        ctx.err(SemanticError::duplicate_variable_in_scope(
            &binding.name,
            binding.span,
        ));
    }
    let local = ctx.alloc_local_id();
    ctx.push_local(local, &binding.name, ty.clone(), binding.span);
    ctx.fn_ctx.scope.declare(
        binding.name.clone(),
        Symbol {
            kind: SymbolKind::Local(local),
            ty,
            mutability: mutability.clone(),
        },
    );
    local
}

/// `let <name> : <ty> = <init>;`
fn let_stmt(
    local: LocalId,
    name: &str,
    ty: HirType,
    init: Option<HirExpr>,
    mutability: Mutability,
    span: Span,
) -> HirStmt {
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local,
            name: name.to_string(),
            ty,
            init,
            mutability,
        }),
        span,
    )
}
